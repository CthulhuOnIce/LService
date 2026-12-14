//! Input injection backends (XTest on X11, SendInput on Windows, CGEvent on macOS).
#[cfg(target_os = "linux")]
pub mod x11;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "macos")]
pub mod macos;

use super::capture::Target;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl Button {
    pub fn from_index(b: u8) -> Option<Self> {
        Some(match b {
            0 => Button::Left,
            1 => Button::Middle,
            2 => Button::Right,
            3 => Button::Back,
            4 => Button::Forward,
            _ => return None,
        })
    }
}

pub trait Injector: Send {
    /// Absolute move in virtual-desktop coordinates.
    fn move_abs(&mut self, x: i32, y: i32) -> anyhow::Result<()>;
    fn move_rel(&mut self, dx: i32, dy: i32) -> anyhow::Result<()>;
    fn button(&mut self, b: Button, down: bool) -> anyhow::Result<()>;
    /// Scroll by whole notches (positive dy = down, positive dx = right).
    fn wheel(&mut self, dx: i32, dy: i32) -> anyhow::Result<()>;
    /// Smooth scroll in 1/120 notch units where supported; default: accumulate into notches.
    fn wheel_fine(&mut self, dx120: i32, dy120: i32) -> anyhow::Result<()> {
        self.wheel(dx120 / 120, dy120 / 120)
    }
    fn supports_fine_wheel(&self) -> bool {
        false
    }
    /// Press/release a physical key by `KeyboardEvent.code`.
    fn key(&mut self, code: &str, down: bool) -> anyhow::Result<()>;
    /// Type text independent of the keyboard layout.
    fn text(&mut self, s: &str) -> anyhow::Result<()>;
    fn cursor_pos(&mut self) -> Option<(i32, i32)>;
}

/// Records events; used by tests and the synthetic desktop.
#[derive(Default)]
pub struct NullInjector {
    pub log: Vec<String>,
    pub pos: (i32, i32),
}

impl Injector for NullInjector {
    fn move_abs(&mut self, x: i32, y: i32) -> anyhow::Result<()> {
        self.pos = (x, y);
        self.log.push(format!("move {x} {y}"));
        Ok(())
    }
    fn move_rel(&mut self, dx: i32, dy: i32) -> anyhow::Result<()> {
        self.pos = (self.pos.0 + dx, self.pos.1 + dy);
        self.log.push(format!("rel {dx} {dy}"));
        Ok(())
    }
    fn button(&mut self, b: Button, down: bool) -> anyhow::Result<()> {
        self.log.push(format!("button {b:?} {down}"));
        Ok(())
    }
    fn wheel(&mut self, dx: i32, dy: i32) -> anyhow::Result<()> {
        self.log.push(format!("wheel {dx} {dy}"));
        Ok(())
    }
    fn key(&mut self, code: &str, down: bool) -> anyhow::Result<()> {
        self.log.push(format!("key {code} {down}"));
        Ok(())
    }
    fn text(&mut self, s: &str) -> anyhow::Result<()> {
        self.log.push(format!("text {s}"));
        Ok(())
    }
    fn cursor_pos(&mut self) -> Option<(i32, i32)> {
        Some(self.pos)
    }
}

pub fn open(target: &Target) -> anyhow::Result<Box<dyn Injector>> {
    if std::env::var("LSERVICE_FAKE_DESKTOP").map(|v| v == "1").unwrap_or(false) {
        return Ok(Box::new(NullInjector::default()));
    }
    #[cfg(target_os = "linux")]
    {
        return Ok(Box::new(x11::X11Input::open(target)?));
    }
    #[cfg(windows)]
    {
        let _ = target;
        return Ok(Box::new(windows::WinInput::new()));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = target;
        return Ok(Box::new(macos::MacInput::new()));
    }
    #[allow(unreachable_code)]
    {
        let _ = target;
        Ok(Box::new(NullInjector::default()))
    }
}
