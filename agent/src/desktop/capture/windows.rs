//! Windows capture: DXGI Desktop Duplication per output with a GDI fallback.
//!
//! Each display (monitor) keeps its own last image and a generation counter. A capture request
//! for a region (one display, or "All") polls the outputs it overlaps; outputs DXGI can't
//! duplicate (RDP sessions without a GPU, rotated outputs, some secure desktops) are grabbed
//! with GDI `BitBlt` instead. The thread follows the input desktop, so the lock screen and UAC
//! prompts are visible when the helper runs as SYSTEM in the user's session.
use super::{Capturer, CursorShape, CursorState, DisplayInfo, Frame};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn open() -> Result<Box<dyn Capturer>> {
    unsafe {
        // Physical pixels everywhere (capture, cursor, input).
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    crate::platform::windows::attach_input_desktop();
    let mut c = WinCapture::default();
    c.refresh_displays()?;
    Ok(Box::new(c))
}

struct Mon {
    info: DisplayInfo,
    device: String,
}

/// Per-output DXGI state.
struct Dup {
    dup: IDXGIOutputDuplication,
    ctx: ID3D11DeviceContext,
    device: ID3D11Device,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
}

#[derive(Default)]
struct Out {
    /// Tightly packed BGRA of the display.
    buf: Vec<u8>,
    w: u32,
    h: u32,
    gen: u64,
    dup: Option<Dup>,
    /// DXGI refused this output; use GDI until the desktop changes.
    gdi_only: bool,
    last_try: Option<Instant>,
}

#[derive(Default)]
struct WinCapture {
    mons: Vec<Mon>,
    outs: HashMap<String, Out>,
    /// generations last returned per region index
    served: HashMap<usize, Vec<u64>>,
    last_check: Option<Instant>,
    secure: bool,
    cursor_handle: isize,
    shape_id: u32,
    shape: Option<CursorShape>,
    shape_cache: HashMap<isize, CursorShape>,
    used_gdi: bool,
    used_dxgi: bool,
}

unsafe impl Send for WinCapture {}

struct MonEnum(Vec<(HMONITOR, MONITORINFOEXW)>);

unsafe extern "system" fn enum_mon(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let v = &mut *(data.0 as *mut MonEnum);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(m, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
        v.0.push((m, mi));
    }
    TRUE
}

fn wstr(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

impl WinCapture {
    fn refresh_displays(&mut self) -> Result<()> {
        let mut e = MonEnum(vec![]);
        unsafe {
            let _ = EnumDisplayMonitors(HDC::default(), None, Some(enum_mon), LPARAM(&mut e as *mut _ as isize));
        }
        let mut mons: Vec<Mon> = e
            .0
            .iter()
            .map(|(h, mi)| {
                let r = mi.monitorInfo.rcMonitor;
                let (mut dx, mut dy) = (96u32, 96u32);
                unsafe {
                    let _ = GetDpiForMonitor(*h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
                }
                let device = wstr(&mi.szDevice);
                Mon {
                    info: DisplayInfo {
                        index: 0,
                        name: device.clone(),
                        x: r.left,
                        y: r.top,
                        width: (r.right - r.left).max(1) as u32,
                        height: (r.bottom - r.top).max(1) as u32,
                        primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                        scale: dx as f32 / 96.0,
                    },
                    device,
                }
            })
            .collect();
        if mons.is_empty() {
            return Err(anyhow!("no displays (is a user session attached to a monitor?)"));
        }
        // Left to right, then top to bottom, so Ctrl+Alt+1..9 follow the physical layout.
        mons.sort_by_key(|m| (m.info.x, m.info.y));
        for (i, m) in mons.iter_mut().enumerate() {
            m.info.index = i;
        }
        let changed = mons.len() != self.mons.len() || mons.iter().zip(&self.mons).any(|(a, b)| a.info != b.info);
        if changed {
            self.outs.retain(|k, _| mons.iter().any(|m| &m.device == k));
            for o in self.outs.values_mut() {
                o.dup = None;
                o.gdi_only = false;
            }
            self.served.clear();
        }
        self.mons = mons;
        Ok(())
    }

    /// Follow the input desktop; on a switch every duplication must be recreated.
    fn check_desktop(&mut self) {
        if self.last_check.map(|t| t.elapsed() < Duration::from_millis(250)).unwrap_or(false) {
            return;
        }
        self.last_check = Some(Instant::now());
        if crate::platform::windows::attach_input_desktop() {
            tracing::debug!("input desktop changed");
            for o in self.outs.values_mut() {
                o.dup = None;
                o.gdi_only = false;
                o.last_try = None;
            }
        }
        self.secure = crate::platform::windows::input_desktop_is_secure();
    }

    fn update_output(&mut self, mi: usize) {
        let (device, info) = (self.mons[mi].device.clone(), self.mons[mi].info.clone());
        let out = self.outs.entry(device.clone()).or_default();
        if !out.gdi_only && out.dup.is_none() && out.last_try.map(|t| t.elapsed() > Duration::from_secs(2)).unwrap_or(true) {
            out.last_try = Some(Instant::now());
            match create_dup(&device) {
                Ok(Some(d)) => out.dup = Some(d),
                Ok(None) => out.gdi_only = true,
                Err(e) => {
                    tracing::debug!("DXGI duplication of {device} unavailable: {e}");
                    // E_ACCESSDENIED happens briefly on desktop switches: retry later, use GDI meanwhile.
                    if e.code() != E_ACCESSDENIED {
                        out.gdi_only = true;
                    }
                }
            }
        }
        if let Some(d) = out.dup.as_mut() {
            match dxgi_grab(d, &mut out.buf) {
                Ok(Some((w, h))) => {
                    out.w = w;
                    out.h = h;
                    out.gen += 1;
                    self.used_dxgi = true;
                }
                Ok(None) => {
                    self.used_dxgi = true;
                }
                Err(e) => {
                    if e.code() != DXGI_ERROR_ACCESS_LOST {
                        tracing::debug!("DXGI capture of {device}: {e}");
                    }
                    out.dup = None;
                }
            }
            if out.dup.is_some() {
                return;
            }
        }
        // GDI path
        if let Some(buf) = gdi_grab(info.x, info.y, info.width, info.height) {
            if buf.len() != out.buf.len() || buf != out.buf || out.gen == 0 {
                out.buf = buf;
                out.w = info.width;
                out.h = info.height;
                out.gen += 1;
            }
            self.used_gdi = true;
        }
    }
}

/// Duplicate the DXGI output with this GDI device name. `Ok(None)` = use GDI for it (rotated).
fn create_dup(device: &str) -> windows::core::Result<Option<Dup>> {
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut ai = 0;
        while let Ok(adapter) = f.EnumAdapters1(ai) {
            ai += 1;
            let mut oi = 0;
            while let Ok(output) = adapter.EnumOutputs(oi) {
                oi += 1;
                let desc = output.GetDesc()?;
                if wstr(&desc.DeviceName) != device {
                    continue;
                }
                if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED {
                    return Ok(None);
                }
                let mut dev: Option<ID3D11Device> = None;
                let mut ctx: Option<ID3D11DeviceContext> = None;
                D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx))?;
                let (dev, ctx) = (dev.ok_or(windows::core::Error::from(E_FAIL))?, ctx.ok_or(windows::core::Error::from(E_FAIL))?);
                let o1: IDXGIOutput1 = output.cast()?;
                let dup = o1.DuplicateOutput(&dev)?;
                return Ok(Some(Dup { dup, ctx, device: dev, staging: None }));
            }
        }
        // Not attached to any adapter DXGI knows (e.g. indirect displays in an RDP session).
        Ok(None)
    }
}

/// Grab a new frame if there is one. Returns the size when the image changed.
fn dxgi_grab(d: &mut Dup, buf: &mut Vec<u8>) -> windows::core::Result<Option<(u32, u32)>> {
    unsafe {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        match d.dup.AcquireNextFrame(0, &mut info, &mut res) {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(e) => return Err(e),
        }
        let result = (|| {
            if info.LastPresentTime == 0 || res.is_none() {
                return Ok(None); // pointer-only update
            }
            let tex: ID3D11Texture2D = res.as_ref().unwrap().cast()?;
            let mut td = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut td);
            if d.staging.as_ref().map(|s| (s.1, s.2) != (td.Width, td.Height)).unwrap_or(true) {
                let sd = D3D11_TEXTURE2D_DESC {
                    Width: td.Width,
                    Height: td.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut t: Option<ID3D11Texture2D> = None;
                d.device.CreateTexture2D(&sd, None, Some(&mut t))?;
                d.staging = Some((t.ok_or(windows::core::Error::from(E_FAIL))?, td.Width, td.Height));
            }
            let (st, w, h) = d.staging.as_ref().unwrap();
            d.ctx.CopyResource(st, &tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            d.ctx.Map(st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let row = *w as usize * 4;
            buf.resize(row * *h as usize, 0);
            for y in 0..*h as usize {
                let src = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), row);
                buf[y * row..(y + 1) * row].copy_from_slice(src);
            }
            d.ctx.Unmap(st, 0);
            Ok(Some((*w, *h)))
        })();
        let _ = d.dup.ReleaseFrame();
        result
    }
}

/// BitBlt a rectangle of the virtual screen (works in RDP sessions and on any desktop).
fn gdi_grab(x: i32, y: i32, w: u32, h: u32) -> Option<Vec<u8>> {
    unsafe {
        let screen = GetDC(HWND::default());
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let out = match CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) {
            Ok(bmp) => {
                let old = SelectObject(mem, bmp);
                let ok = BitBlt(mem, 0, 0, w as i32, h as i32, screen, x, y, SRCCOPY | CAPTUREBLT).is_ok();
                let _ = GdiFlush();
                let v = ok.then(|| std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec());
                SelectObject(mem, old);
                let _ = DeleteObject(bmp);
                v
            }
            Err(_) => None,
        };
        let _ = DeleteDC(mem);
        ReleaseDC(HWND::default(), screen);
        out
    }
}

impl Capturer for WinCapture {
    fn displays(&mut self) -> Result<Vec<DisplayInfo>> {
        self.check_desktop();
        self.refresh_displays()?;
        Ok(self.mons.iter().map(|m| m.info.clone()).collect())
    }

    fn capture(&mut self, region: &DisplayInfo) -> Result<Option<Frame>> {
        self.check_desktop();
        if self.mons.is_empty() {
            self.refresh_displays()?;
        }
        let (rx, ry, rw, rh) = (region.x, region.y, region.width as i32, region.height as i32);
        let hits: Vec<usize> = (0..self.mons.len())
            .filter(|&i| {
                let m = &self.mons[i].info;
                m.x < rx + rw && m.x + m.width as i32 > rx && m.y < ry + rh && m.y + m.height as i32 > ry
            })
            .collect();
        if hits.is_empty() {
            return Err(anyhow!("display {} is gone", region.name));
        }
        for &i in &hits {
            self.update_output(i);
        }
        let gens: Vec<u64> = hits.iter().map(|&i| self.outs.get(&self.mons[i].device).map(|o| o.gen).unwrap_or(0)).collect();
        if self.served.get(&region.index) == Some(&gens) {
            return Ok(None);
        }
        // Compose the region from the per-output images (black where nothing is).
        let stride = region.width as usize * 4;
        let mut data = vec![0u8; stride * region.height as usize];
        for &i in &hits {
            let m = &self.mons[i];
            let Some(o) = self.outs.get(&m.device) else { continue };
            if o.buf.is_empty() || o.w == 0 {
                continue;
            }
            let (ox, oy) = (m.info.x, m.info.y);
            let x0 = rx.max(ox);
            let x1 = (rx + rw).min(ox + o.w as i32);
            let y0 = ry.max(oy);
            let y1 = (ry + rh).min(oy + o.h as i32);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let n = (x1 - x0) as usize * 4;
            for y in y0..y1 {
                let s = ((y - oy) as usize * o.w as usize + (x0 - ox) as usize) * 4;
                let d = (y - ry) as usize * stride + (x0 - rx) as usize * 4;
                data[d..d + n].copy_from_slice(&o.buf[s..s + n]);
            }
        }
        // DXGI leaves alpha undefined on some drivers; the encoders ignore it but keep it opaque.
        self.served.insert(region.index, gens);
        Ok(Some(Frame { width: region.width, height: region.height, stride, data }))
    }

    fn cursor(&mut self) -> Option<CursorState> {
        unsafe {
            let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
            GetCursorInfo(&mut ci).ok()?;
            let visible = ci.flags.0 & CURSOR_SHOWING.0 != 0 && !ci.hCursor.is_invalid();
            let h = ci.hCursor.0 as isize;
            if visible && h != self.cursor_handle {
                self.cursor_handle = h;
                if let Some(s) = self.shape_cache.get(&h) {
                    self.shape = Some(s.clone());
                    self.shape_id = s.id;
                } else if let Some(mut s) = cursor_image(ci.hCursor) {
                    self.shape_id = self.shape_id.wrapping_add(1).max(1);
                    s.id = self.shape_id;
                    if self.shape_cache.len() > 64 {
                        self.shape_cache.clear();
                    }
                    self.shape_cache.insert(h, s.clone());
                    self.shape = Some(s);
                }
            }
            Some(CursorState { x: ci.ptScreenPos.x, y: ci.ptScreenPos.y, visible, shape_id: self.shape_id })
        }
    }

    fn cursor_shape(&mut self) -> Option<CursorShape> {
        self.shape.clone()
    }

    fn secure_desktop(&self) -> bool {
        self.secure
    }

    fn name(&self) -> String {
        match (self.used_dxgi, self.used_gdi) {
            (true, true) => "dxgi+gdi".into(),
            (false, true) => "gdi".into(),
            _ => "dxgi".into(),
        }
    }
}

/// Read a cursor's image as straight RGBA. Monochrome cursors (AND/XOR masks) are converted;
/// "invert" pixels become black with a white outline so they show on any background.
fn cursor_image(hc: HCURSOR) -> Option<CursorShape> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(HICON(hc.0), &mut ii).ok()?;
        let dc = GetDC(HWND::default());
        let read = |bmp: HBITMAP| -> Option<(u32, u32, Vec<u8>)> {
            let mut bm = BITMAP::default();
            if GetObjectW(bmp, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut std::ffi::c_void)) == 0 {
                return None;
            }
            let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            if GetDIBits(dc, bmp, 0, h, Some(px.as_mut_ptr() as *mut std::ffi::c_void), &mut bi, DIB_RGB_COLORS) == 0 {
                return None;
            }
            Some((w, h, px))
        };
        let mask = if !ii.hbmMask.is_invalid() { read(ii.hbmMask) } else { None };
        let color = if !ii.hbmColor.is_invalid() { read(ii.hbmColor) } else { None };
        ReleaseDC(HWND::default(), dc);
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask);
        }
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor);
        }
        let (mw, mh, mpx) = mask?;
        let (w, h, rgba) = if let Some((w, h, c)) = color {
            let has_alpha = c.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
            let mut out = vec![0u8; (w * h * 4) as usize];
            for i in 0..(w * h) as usize {
                let (b, g, r, a) = (c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]);
                let alpha = if has_alpha {
                    a
                } else {
                    let and = mpx.get(i * 4).copied().unwrap_or(0) != 0;
                    if and {
                        if r | g | b != 0 {
                            255 // XOR over screen: approximate as opaque
                        } else {
                            0
                        }
                    } else {
                        255
                    }
                };
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, alpha]);
            }
            (w, h, out)
        } else {
            // Monochrome: top half AND mask, bottom half XOR mask.
            let h = mh / 2;
            let w = mw;
            let mut out = vec![0u8; (w * h * 4) as usize];
            let mut invert = vec![false; (w * h) as usize];
            for i in 0..(w * h) as usize {
                let and = mpx[i * 4] != 0;
                let xor = mpx[((w * h) as usize + i) * 4] != 0;
                let px: [u8; 4] = match (and, xor) {
                    (false, false) => [0, 0, 0, 255],
                    (false, true) => [255, 255, 255, 255],
                    (true, false) => [0, 0, 0, 0],
                    (true, true) => {
                        invert[i] = true;
                        [0, 0, 0, 255]
                    }
                };
                out[i * 4..i * 4 + 4].copy_from_slice(&px);
            }
            // white outline around inverted pixels
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let i = (y as u32 * w + x as u32) as usize;
                    if out[i * 4 + 3] != 0 {
                        continue;
                    }
                    let near = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|(dx, dy)| {
                        let (nx, ny) = (x + dx, y + dy);
                        nx >= 0 && ny >= 0 && nx < w as i32 && ny < h as i32 && invert[(ny as u32 * w + nx as u32) as usize]
                    });
                    if near {
                        out[i * 4..i * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
                    }
                }
            }
            (w, h, out)
        };
        Some(CursorShape { id: 0, width: w, height: h, hot_x: ii.xHotspot, hot_y: ii.yHotspot, rgba })
    }
}
