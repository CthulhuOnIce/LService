//! X11 capture: MIT-SHM GetImage (falls back to plain GetImage), RandR monitors, XFixes cursor.
use super::*;
use anyhow::{bail, Context, Result};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};
use x11rb::rust_connection::RustConnection;

static ENV_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Connect to an X display, optionally with a specific Xauthority file.
pub fn connect(target: &Target) -> Result<(RustConnection, usize)> {
    let _g = ENV_LOCK.lock();
    let prev = std::env::var_os("XAUTHORITY");
    if let Some(x) = &target.xauthority {
        std::env::set_var("XAUTHORITY", x);
    }
    let r = x11rb::connect(target.display.as_deref()).with_context(|| format!("cannot connect to X display {:?}", target.display.as_deref().or(std::env::var("DISPLAY").ok().as_deref())));
    if target.xauthority.is_some() {
        match prev {
            Some(p) => std::env::set_var("XAUTHORITY", p),
            None => std::env::remove_var("XAUTHORITY"),
        }
    }
    r
}

struct Shm {
    id: i32,
    addr: *mut u8,
    size: usize,
    seg: u32,
}
unsafe impl Send for Shm {}

pub struct X11Capture {
    conn: RustConnection,
    root: Window,
    root_w: u16,
    root_h: u16,
    shm: Option<Shm>,
    shm_ok: bool,
    xfixes: bool,
    randr: bool,
    last_serial: u32,
    shape: Option<CursorShape>,
    name: String,
}

impl X11Capture {
    pub fn open(target: &Target) -> Result<Self> {
        let (conn, screen) = connect(target)?;
        let s = &conn.setup().roots[screen];
        let root = s.root;
        let (root_w, root_h) = (s.width_in_pixels, s.height_in_pixels);
        if s.root_depth != 24 && s.root_depth != 32 {
            bail!("unsupported X depth {}", s.root_depth);
        }
        let shm_ok = conn.shm_query_version().ok().and_then(|c| c.reply().ok()).is_some();
        let xfixes = conn.xfixes_query_version(5, 0).ok().and_then(|c| c.reply().ok()).is_some();
        let randr = conn.randr_query_version(1, 5).ok().and_then(|c| c.reply().ok()).map(|r| r.major_version >= 1 && r.minor_version >= 5).unwrap_or(false);
        Ok(Self { conn, root, root_w, root_h, shm: None, shm_ok, xfixes, randr, last_serial: 0, shape: None, name: format!("x11{}", if shm_ok { "-shm" } else { "" }) })
    }

    fn ensure_shm(&mut self, size: usize) -> Option<&Shm> {
        if !self.shm_ok {
            return None;
        }
        if self.shm.as_ref().map(|s| s.size >= size).unwrap_or(false) {
            return self.shm.as_ref();
        }
        self.drop_shm();
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600);
            if id < 0 {
                self.shm_ok = false;
                return None;
            }
            let addr = libc::shmat(id, std::ptr::null(), 0);
            if addr as isize == -1 {
                libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
                self.shm_ok = false;
                return None;
            }
            let seg = match self.conn.generate_id() {
                Ok(s) => s,
                Err(_) => {
                    self.shm_ok = false;
                    return None;
                }
            };
            let attached = self.conn.shm_attach(seg, id as u32, false).ok().and_then(|c| c.check().ok()).is_some();
            // The segment is freed once both sides detach.
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if !attached {
                libc::shmdt(addr);
                tracing::info!("MIT-SHM attach failed (different user?), using GetImage");
                self.shm_ok = false;
                self.name = "x11".into();
                return None;
            }
            self.shm = Some(Shm { id, addr: addr as *mut u8, size, seg });
        }
        self.shm.as_ref()
    }

    fn drop_shm(&mut self) {
        if let Some(s) = self.shm.take() {
            let _ = self.conn.shm_detach(s.seg);
            let _ = self.conn.flush();
            unsafe {
                libc::shmdt(s.addr as *const libc::c_void);
            }
            let _ = s.id;
        }
    }
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        self.drop_shm();
    }
}

impl Capturer for X11Capture {
    fn displays(&mut self) -> Result<Vec<DisplayInfo>> {
        // root size may change (xrandr)
        if let Ok(g) = self.conn.get_geometry(self.root).map_err(anyhow::Error::from).and_then(|c| c.reply().map_err(Into::into)) {
            self.root_w = g.width;
            self.root_h = g.height;
        }
        if self.randr {
            if let Ok(m) = self.conn.randr_get_monitors(self.root, true)?.reply() {
                let mut out: Vec<DisplayInfo> = m
                    .monitors
                    .iter()
                    .map(|mon| {
                        let name = self.conn.get_atom_name(mon.name).ok().and_then(|c| c.reply().ok()).map(|r| String::from_utf8_lossy(&r.name).to_string()).unwrap_or_default();
                        DisplayInfo { index: 0, name, x: mon.x as i32, y: mon.y as i32, width: mon.width as u32, height: mon.height as u32, primary: mon.primary, scale: 1.0 }
                    })
                    .filter(|d| d.width > 0 && d.height > 0)
                    .collect();
                if !out.is_empty() {
                    // primary first, then left-to-right
                    out.sort_by_key(|d| (!d.primary, d.x, d.y));
                    for (i, d) in out.iter_mut().enumerate() {
                        d.index = i;
                    }
                    if !out.iter().any(|d| d.primary) {
                        out[0].primary = true;
                    }
                    return Ok(out);
                }
            }
        }
        Ok(vec![DisplayInfo { index: 0, name: "Screen".into(), x: 0, y: 0, width: self.root_w as u32, height: self.root_h as u32, primary: true, scale: 1.0 }])
    }

    fn capture(&mut self, r: &DisplayInfo) -> Result<Option<Frame>> {
        // clamp to the root window
        let x = r.x.clamp(0, self.root_w as i32 - 1);
        let y = r.y.clamp(0, self.root_h as i32 - 1);
        let w = (r.width as i32).min(self.root_w as i32 - x).max(1) as u16;
        let h = (r.height as i32).min(self.root_h as i32 - y).max(1) as u16;
        let size = w as usize * h as usize * 4;
        let root = self.root;
        if let Some(seg) = self.ensure_shm(size).map(|s| (s.seg, s.addr)) {
            let reply = self.conn.shm_get_image(root, x as i16, y as i16, w, h, !0, ImageFormat::Z_PIXMAP.into(), seg.0, 0)?.reply();
            match reply {
                Ok(_) => {
                    let data = unsafe { std::slice::from_raw_parts(seg.1, size) }.to_vec();
                    return Ok(Some(Frame { width: w as u32, height: h as u32, stride: w as usize * 4, data }));
                }
                Err(e) => {
                    tracing::warn!("shm_get_image failed: {e}; falling back to GetImage");
                    self.drop_shm();
                    self.shm_ok = false;
                }
            }
        }
        let img = self.conn.get_image(ImageFormat::Z_PIXMAP, root, x as i16, y as i16, w, h, !0)?.reply()?;
        if img.data.len() < size {
            bail!("short image ({} < {size})", img.data.len());
        }
        Ok(Some(Frame { width: w as u32, height: h as u32, stride: w as usize * 4, data: img.data }))
    }

    fn cursor(&mut self) -> Option<CursorState> {
        let p = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        if self.xfixes {
            // serial check is cheap enough at frame rate only when shape changes; poll image lazily
            if let Ok(Ok(img)) = self.conn.xfixes_get_cursor_image().map(|c| c.reply()) {
                if img.cursor_serial != self.last_serial {
                    self.last_serial = img.cursor_serial;
                    let mut rgba = Vec::with_capacity(img.cursor_image.len() * 4);
                    for px in &img.cursor_image {
                        let a = (px >> 24) & 0xff;
                        let un = |c: u32| (c * 255 + a / 2).checked_div(a).map(|v| v.min(255) as u8).unwrap_or(0);
                        rgba.extend_from_slice(&[un((px >> 16) & 0xff), un((px >> 8) & 0xff), un(px & 0xff), a as u8]);
                    }
                    self.shape = Some(CursorShape { id: img.cursor_serial, width: img.width as u32, height: img.height as u32, hot_x: img.xhot as u32, hot_y: img.yhot as u32, rgba });
                }
            }
        }
        Some(CursorState { x: p.root_x as i32, y: p.root_y as i32, visible: true, shape_id: self.last_serial })
    }

    fn cursor_shape(&mut self) -> Option<CursorShape> {
        self.shape.clone()
    }

    fn name(&self) -> String {
        self.name.clone()
    }
}
