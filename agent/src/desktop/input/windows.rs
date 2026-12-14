//! Windows input injection with `SendInput`.
//!
//! Keys are sent as scan codes so the PC's keyboard layout decides the character (like a real
//! keyboard); text uses `KEYEVENTF_UNICODE` so any character (emoji, IME output) arrives as is.
//! The thread re-attaches to the input desktop before injecting, so typing works on the lock
//! screen and UAC prompts when the helper runs as SYSTEM.
use super::{Button, Injector};
use crate::desktop::keymap;
use anyhow::{bail, Result};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct WinInput {
    last_attach: Option<Instant>,
    /// Remainders of fine wheel deltas are sent as-is (Windows supports sub-notch deltas).
    _priv: (),
}

impl WinInput {
    pub fn new() -> Self {
        WinInput { last_attach: None, _priv: () }
    }

    fn attach(&mut self) {
        if self.last_attach.map(|t| t.elapsed() < Duration::from_millis(200)).unwrap_or(false) {
            return;
        }
        self.last_attach = Some(Instant::now());
        crate::platform::windows::attach_input_desktop();
    }

    fn send(&mut self, inputs: &[INPUT]) -> Result<()> {
        self.attach();
        let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        if n as usize != inputs.len() {
            // Fails when the input desktop changed under us (UAC / lock): re-attach once and retry.
            self.last_attach = None;
            self.attach();
            let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
            if n as usize != inputs.len() {
                bail!("SendInput was blocked ({})", std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

impl Default for WinInput {
    fn default() -> Self {
        Self::new()
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn kbd(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

/// Map a virtual-desktop pixel to SendInput's 0..65535 range over the virtual screen.
pub fn normalize(x: i32, y: i32, vx: i32, vy: i32, vw: i32, vh: i32) -> (i32, i32) {
    let nx = ((x - vx) as i64 * 65535 + (vw as i64 - 1) / 2) / (vw.max(2) as i64 - 1);
    let ny = ((y - vy) as i64 * 65535 + (vh as i64 - 1) / 2) / (vh.max(2) as i64 - 1);
    (nx.clamp(0, 65535) as i32, ny.clamp(0, 65535) as i32)
}

impl Injector for WinInput {
    fn move_abs(&mut self, x: i32, y: i32) -> Result<()> {
        let (vx, vy, vw, vh) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) };
        let (nx, ny) = normalize(x, y, vx, vy, vw, vh);
        self.send(&[mouse(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)])
    }

    fn move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
        // Relative SendInput moves are subject to pointer acceleration; move to an absolute
        // target instead so trackpad mode feels the same on every PC.
        let (x, y) = self.cursor_pos().unwrap_or((0, 0));
        self.move_abs(x + dx, y + dy)
    }

    fn button(&mut self, b: Button, down: bool) -> Result<()> {
        let (flags, data) = match (b, down) {
            (Button::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
            (Button::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
            (Button::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
            (Button::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
            (Button::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
            (Button::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
            (Button::Back, true) => (MOUSEEVENTF_XDOWN, 1),
            (Button::Back, false) => (MOUSEEVENTF_XUP, 1),
            (Button::Forward, true) => (MOUSEEVENTF_XDOWN, 2),
            (Button::Forward, false) => (MOUSEEVENTF_XUP, 2),
        };
        self.send(&[mouse(0, 0, data, flags)])
    }

    fn wheel(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.wheel_fine(dx * 120, dy * 120)
    }

    fn wheel_fine(&mut self, dx120: i32, dy120: i32) -> Result<()> {
        let mut v = vec![];
        if dy120 != 0 {
            // Windows: positive = away from the user (up).
            v.push(mouse(0, 0, -dy120, MOUSEEVENTF_WHEEL));
        }
        if dx120 != 0 {
            v.push(mouse(0, 0, dx120, MOUSEEVENTF_HWHEEL));
        }
        if v.is_empty() {
            return Ok(());
        }
        self.send(&v)
    }

    fn supports_fine_wheel(&self) -> bool {
        true
    }

    fn key(&mut self, code: &str, down: bool) -> Result<()> {
        let k = keymap::lookup(code).ok_or_else(|| anyhow::anyhow!("unknown key {code}"))?;
        let up = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
        let input = if k.win_scan != 0xFFFF && k.win_scan != 0 {
            let ext = k.win_scan & 0xFF00 == 0xE000;
            let mut f = KEYEVENTF_SCANCODE | up;
            if ext {
                f |= KEYEVENTF_EXTENDEDKEY;
            }
            // Also pass the VK: some apps (and the secure desktop) look at it.
            kbd(k.win_vk, k.win_scan & 0xFF, f)
        } else {
            kbd(k.win_vk, 0, up)
        };
        self.send(&[input])
    }

    fn text(&mut self, s: &str) -> Result<()> {
        let mut v = Vec::with_capacity(s.len() * 2);
        for c in s.chars() {
            match c {
                '\n' | '\r' => {
                    v.push(kbd(VK_RETURN.0, 0x1C, KEYBD_EVENT_FLAGS(0)));
                    v.push(kbd(VK_RETURN.0, 0x1C, KEYEVENTF_KEYUP));
                }
                '\t' => {
                    v.push(kbd(VK_TAB.0, 0x0F, KEYBD_EVENT_FLAGS(0)));
                    v.push(kbd(VK_TAB.0, 0x0F, KEYEVENTF_KEYUP));
                }
                '\u{8}' => {
                    v.push(kbd(VK_BACK.0, 0x0E, KEYBD_EVENT_FLAGS(0)));
                    v.push(kbd(VK_BACK.0, 0x0E, KEYEVENTF_KEYUP));
                }
                _ => {
                    let mut buf = [0u16; 2];
                    for u in c.encode_utf16(&mut buf) {
                        v.push(kbd(0, *u, KEYEVENTF_UNICODE));
                        v.push(kbd(0, *u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                    }
                }
            }
        }
        for chunk in v.chunks(64) {
            self.send(chunk)?;
        }
        Ok(())
    }

    fn cursor_pos(&mut self) -> Option<(i32, i32)> {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p).ok()? };
        Some((p.x, p.y))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn normalize_edges() {
        use super::normalize;
        assert_eq!(normalize(0, 0, 0, 0, 1920, 1080), (0, 0));
        assert_eq!(normalize(1919, 1079, 0, 0, 1920, 1080), (65535, 65535));
        // left monitor at negative coordinates
        assert_eq!(normalize(-1920, 0, -1920, 0, 3840, 1080).0, 0);
    }
}
