//! macOS capture with CoreGraphics display images (needs the Screen Recording permission for
//! the LService binary). The virtual desktop is in pixels; see `platform::macos::MacDisplay`.
use super::{Capturer, CursorShape, CursorState, DisplayInfo, Frame};
use crate::platform::macos::{displays, pt_to_px, MacDisplay};
use anyhow::{anyhow, Result};
use core_graphics::display::CGDisplay;
use std::collections::HashMap;

#[derive(Default)]
pub struct MacCapture {
    ds: Vec<MacDisplay>,
    last: HashMap<usize, Frame>,
}

impl MacCapture {
    pub fn new() -> Self {
        MacCapture { ds: displays(), last: HashMap::new() }
    }
}

/// BGRA pixels of one display, tightly packed.
fn grab(id: u32) -> Option<(u32, u32, Vec<u8>)> {
    let img = CGDisplay::new(id).image()?;
    if img.bits_per_pixel() != 32 {
        return None;
    }
    let (w, h, bpr) = (img.width(), img.height(), img.bytes_per_row());
    let data = img.data();
    let bytes = data.bytes();
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        out.extend_from_slice(&bytes[y * bpr..y * bpr + w * 4]);
    }
    Some((w as u32, h as u32, out))
}

impl Capturer for MacCapture {
    fn displays(&mut self) -> Result<Vec<DisplayInfo>> {
        self.ds = displays();
        let mut v: Vec<DisplayInfo> = self
            .ds
            .iter()
            .map(|d| DisplayInfo { index: 0, name: format!("Display {}", d.id), x: d.px.0, y: d.px.1, width: d.px.2, height: d.px.3, primary: d.main, scale: d.scale as f32 })
            .collect();
        v.sort_by_key(|d| (d.x, d.y));
        for (i, d) in v.iter_mut().enumerate() {
            d.index = i;
        }
        Ok(v)
    }

    fn capture(&mut self, r: &DisplayInfo) -> Result<Option<Frame>> {
        if self.ds.is_empty() {
            self.ds = displays();
        }
        let stride = r.width as usize * 4;
        let mut data = vec![0u8; stride * r.height as usize];
        let mut any = false;
        for d in &self.ds {
            let (ox, oy, ow, oh) = (d.px.0, d.px.1, d.px.2 as i32, d.px.3 as i32);
            let x0 = r.x.max(ox);
            let x1 = (r.x + r.width as i32).min(ox + ow);
            let y0 = r.y.max(oy);
            let y1 = (r.y + r.height as i32).min(oy + oh);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let Some((w, h, px)) = grab(d.id) else { continue };
            any = true;
            let x1 = x1.min(ox + w as i32);
            let y1 = y1.min(oy + h as i32);
            if x0 >= x1 {
                continue;
            }
            let n = (x1 - x0) as usize * 4;
            for y in y0..y1 {
                let s = ((y - oy) as usize * w as usize + (x0 - ox) as usize) * 4;
                let t = (y - r.y) as usize * stride + (x0 - r.x) as usize * 4;
                data[t..t + n].copy_from_slice(&px[s..s + n]);
            }
        }
        if !any {
            return Err(anyhow!("cannot capture the screen: grant LService the Screen Recording permission in System Settings > Privacy & Security"));
        }
        let f = Frame { width: r.width, height: r.height, stride, data };
        if self.last.get(&r.index).map(|l| l.same_as(&f)).unwrap_or(false) {
            return Ok(None);
        }
        self.last.insert(r.index, Frame { width: f.width, height: f.height, stride: f.stride, data: f.data.clone() });
        Ok(Some(f))
    }

    fn cursor(&mut self) -> Option<CursorState> {
        use core_graphics::event::CGEvent;
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        let src = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok()?;
        let p = CGEvent::new(src).ok()?.location();
        let (x, y) = pt_to_px(&self.ds, p.x, p.y);
        // The cursor image needs AppKit; the viewer draws its own arrow (shape_id 0).
        Some(CursorState { x, y, visible: true, shape_id: 0 })
    }

    fn cursor_shape(&mut self) -> Option<CursorShape> {
        None
    }

    fn name(&self) -> String {
        "coregraphics".into()
    }
}
