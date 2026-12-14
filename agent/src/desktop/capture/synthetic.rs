//! Animated test pattern used when no real display is available (CI, demos).
use super::*;
use std::time::Instant;

pub struct Synthetic {
    t0: Instant,
    displays: Vec<DisplayInfo>,
    pub pointer: (i32, i32),
}

impl Default for Synthetic {
    fn default() -> Self {
        Self::new()
    }
}

impl Synthetic {
    pub fn new() -> Self {
        Self {
            t0: Instant::now(),
            displays: vec![
                DisplayInfo { index: 0, name: "Synthetic 1".into(), x: 0, y: 0, width: 1280, height: 720, primary: true, scale: 1.0 },
                DisplayInfo { index: 1, name: "Synthetic 2".into(), x: 1280, y: 0, width: 800, height: 600, primary: false, scale: 1.0 },
            ],
            pointer: (100, 100),
        }
    }
}

impl Capturer for Synthetic {
    fn displays(&mut self) -> anyhow::Result<Vec<DisplayInfo>> {
        Ok(self.displays.clone())
    }
    fn capture(&mut self, r: &DisplayInfo) -> anyhow::Result<Option<Frame>> {
        let t = self.t0.elapsed().as_millis() as u32;
        let (w, h) = (r.width, r.height);
        let mut data = vec![0u8; (w * h * 4) as usize];
        let bar = (t / 8) % w.max(1);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let gx = (r.x + x as i32).rem_euclid(256) as u8;
                let gy = (r.y + y as i32).rem_euclid(256) as u8;
                let on_bar = x.abs_diff(bar) < 6;
                data[i] = if on_bar { 255 } else { gx };
                data[i + 1] = if on_bar { 255 } else { gy };
                data[i + 2] = if on_bar { 255 } else { 90 };
                data[i + 3] = 255;
            }
        }
        Ok(Some(Frame { width: w, height: h, stride: (w * 4) as usize, data }))
    }
    fn cursor(&mut self) -> Option<CursorState> {
        Some(CursorState { x: self.pointer.0, y: self.pointer.1, visible: true, shape_id: 1 })
    }
    fn cursor_shape(&mut self) -> Option<CursorShape> {
        let (w, h) = (12u32, 18u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w.min(y + 1) {
                let i = ((y * w + x) * 4) as usize;
                let edge = x == 0 || x == y.min(w - 1) || y == h - 1;
                let c = if edge { 0 } else { 255 };
                rgba[i..i + 4].copy_from_slice(&[c, c, c, 255]);
            }
        }
        Some(CursorShape { id: 1, width: w, height: h, hot_x: 0, hot_y: 0, rgba })
    }
    fn name(&self) -> String {
        "synthetic".into()
    }
}
