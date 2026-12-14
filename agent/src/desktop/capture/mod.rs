//! Screen capture backends.
//!
//! - X11 (Linux): MIT-SHM GetImage, RandR monitors, XFixes cursor.
//! - Windows: DXGI Desktop Duplication per output, following the input desktop (lock screen,
//!   UAC); GDI BitBlt fallback (RDP sessions, Winlogon when DDA is unavailable).
//! - macOS: CoreGraphics display images.
//! - Synthetic: animated test pattern for headless CI (`LSERVICE_FAKE_DESKTOP=1`).
#[cfg(target_os = "linux")]
pub mod x11;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod synthetic;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DisplayInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    /// Scale factor reported by the OS (1.0 = 96 DPI).
    pub scale: f32,
}

/// A captured BGRA (or BGRX) frame.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub data: Vec<u8>,
}

impl Frame {
    pub fn row(&self, y: u32) -> &[u8] {
        let s = y as usize * self.stride;
        &self.data[s..s + self.width as usize * 4]
    }
    /// Compare pixel content with another frame of the same size.
    pub fn same_as(&self, o: &Frame) -> bool {
        if self.width != o.width || self.height != o.height {
            return false;
        }
        (0..self.height).all(|y| self.row(y) == o.row(y))
    }
    /// Tightly packed copy (stride == width*4).
    pub fn packed(self) -> Frame {
        if self.stride == self.width as usize * 4 {
            return self;
        }
        let mut data = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for y in 0..self.height {
            data.extend_from_slice(self.row(y));
        }
        Frame { width: self.width, height: self.height, stride: self.width as usize * 4, data }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CursorState {
    /// Virtual-desktop coordinates of the pointer.
    pub x: i32,
    pub y: i32,
    pub visible: bool,
    /// Changes whenever the shape changes.
    pub shape_id: u32,
}

#[derive(Debug, Clone)]
pub struct CursorShape {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    /// Straight (non-premultiplied) RGBA.
    pub rgba: Vec<u8>,
}

pub trait Capturer: Send {
    fn displays(&mut self) -> anyhow::Result<Vec<DisplayInfo>>;
    /// Capture a rectangle of the virtual desktop (a display, or all displays).
    /// Returns `Ok(None)` when nothing changed since the previous call for this region
    /// (backends that can't tell always return a frame).
    fn capture(&mut self, region: &DisplayInfo) -> anyhow::Result<Option<Frame>>;
    fn cursor(&mut self) -> Option<CursorState>;
    fn cursor_shape(&mut self) -> Option<CursorShape>;
    /// True while a secure desktop (UAC / lock screen) is shown, where the OS has one.
    fn secure_desktop(&self) -> bool {
        false
    }
    /// The backend's own name for diagnostics ("dxgi", "gdi", "x11-shm", ...).
    fn name(&self) -> String;
}

/// Bounding box of all displays.
pub fn virtual_bounds(d: &[DisplayInfo]) -> DisplayInfo {
    if d.is_empty() {
        return DisplayInfo { index: usize::MAX, name: "All".into(), x: 0, y: 0, width: 1, height: 1, primary: false, scale: 1.0 };
    }
    let x0 = d.iter().map(|d| d.x).min().unwrap();
    let y0 = d.iter().map(|d| d.y).min().unwrap();
    let x1 = d.iter().map(|d| d.x + d.width as i32).max().unwrap();
    let y1 = d.iter().map(|d| d.y + d.height as i32).max().unwrap();
    DisplayInfo { index: usize::MAX, name: "All displays".into(), x: x0, y: y0, width: (x1 - x0) as u32, height: (y1 - y0) as u32, primary: false, scale: 1.0 }
}

/// Target for a capture context: which session/display server to attach to.
#[derive(Debug, Clone, Default)]
pub struct Target {
    /// X11 display (":0") on Linux; ignored elsewhere.
    pub display: Option<String>,
    pub xauthority: Option<String>,
}

pub fn open(target: &Target) -> anyhow::Result<Box<dyn Capturer>> {
    if std::env::var("LSERVICE_FAKE_DESKTOP").map(|v| v == "1").unwrap_or(false) {
        return Ok(Box::new(synthetic::Synthetic::new()));
    }
    #[cfg(target_os = "linux")]
    {
        return Ok(Box::new(x11::X11Capture::open(target)?));
    }
    #[cfg(windows)]
    {
        let _ = target;
        return windows::open();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = target;
        return Ok(Box::new(macos::MacCapture::new()));
    }
    #[allow(unreachable_code)]
    {
        let _ = target;
        Ok(Box::new(synthetic::Synthetic::new()))
    }
}
