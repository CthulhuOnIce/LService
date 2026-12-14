//! macOS input with CGEvent (needs the Accessibility permission for the LService binary).
use super::{Button, Injector};
use crate::desktop::keymap;
use crate::platform::macos::{displays, pt_to_px, px_to_pt, MacDisplay};
use anyhow::{anyhow, Result};
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField, ScrollEventUnit};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use std::time::{Duration, Instant};

pub struct MacInput {
    ds: Vec<MacDisplay>,
    ds_at: Instant,
    pos: CGPoint,
    held: Vec<Button>,
    flags: CGEventFlags,
    last_click: Option<(Instant, Button, CGPoint, i64)>,
}

impl MacInput {
    pub fn new() -> Self {
        MacInput { ds: displays(), ds_at: Instant::now(), pos: CGPoint::new(0.0, 0.0), held: vec![], flags: CGEventFlags::empty(), last_click: None }
    }

    fn src() -> Result<CGEventSource> {
        CGEventSource::new(CGEventSourceStateID::HIDSystemState).map_err(|_| anyhow!("CGEventSource unavailable"))
    }

    fn refresh(&mut self) {
        if self.ds_at.elapsed() > Duration::from_secs(2) {
            self.ds = displays();
            self.ds_at = Instant::now();
        }
    }

    fn mouse(&self, t: CGEventType, b: CGMouseButton, number: Option<i64>, clicks: i64) -> Result<()> {
        let e = CGEvent::new_mouse_event(Self::src()?, t, self.pos, b).map_err(|_| anyhow!("cannot create mouse event"))?;
        if let Some(n) = number {
            e.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, n);
        }
        if clicks > 0 {
            e.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, clicks);
        }
        e.set_flags(self.flags);
        e.post(CGEventTapLocation::HID);
        Ok(())
    }
}

impl Default for MacInput {
    fn default() -> Self {
        Self::new()
    }
}

fn flag_for(code: &str) -> Option<CGEventFlags> {
    Some(match code {
        "ShiftLeft" | "ShiftRight" => CGEventFlags::CGEventFlagShift,
        "ControlLeft" | "ControlRight" => CGEventFlags::CGEventFlagControl,
        "AltLeft" | "AltRight" => CGEventFlags::CGEventFlagAlternate,
        "MetaLeft" | "MetaRight" => CGEventFlags::CGEventFlagCommand,
        "CapsLock" => CGEventFlags::CGEventFlagAlphaShift,
        _ => return None,
    })
}

impl Injector for MacInput {
    fn move_abs(&mut self, x: i32, y: i32) -> Result<()> {
        self.refresh();
        let (px, py) = px_to_pt(&self.ds, x, y);
        self.pos = CGPoint::new(px, py);
        let (t, b) = match self.held.first() {
            Some(Button::Left) => (CGEventType::LeftMouseDragged, CGMouseButton::Left),
            Some(Button::Right) => (CGEventType::RightMouseDragged, CGMouseButton::Right),
            Some(_) => (CGEventType::OtherMouseDragged, CGMouseButton::Center),
            None => (CGEventType::MouseMoved, CGMouseButton::Left),
        };
        self.mouse(t, b, None, 0)
    }

    fn move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
        let (x, y) = self.cursor_pos().unwrap_or((0, 0));
        self.move_abs(x + dx, y + dy)
    }

    fn button(&mut self, b: Button, down: bool) -> Result<()> {
        if let Some((x, y)) = self.cursor_pos() {
            self.pos = { let p = px_to_pt(&self.ds, x, y); CGPoint::new(p.0, p.1) };
        }
        let (t, mb, num) = match (b, down) {
            (Button::Left, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left, None),
            (Button::Left, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left, None),
            (Button::Right, true) => (CGEventType::RightMouseDown, CGMouseButton::Right, None),
            (Button::Right, false) => (CGEventType::RightMouseUp, CGMouseButton::Right, None),
            (Button::Middle, d) => (if d { CGEventType::OtherMouseDown } else { CGEventType::OtherMouseUp }, CGMouseButton::Center, Some(2)),
            (Button::Back, d) => (if d { CGEventType::OtherMouseDown } else { CGEventType::OtherMouseUp }, CGMouseButton::Center, Some(3)),
            (Button::Forward, d) => (if d { CGEventType::OtherMouseDown } else { CGEventType::OtherMouseUp }, CGMouseButton::Center, Some(4)),
        };
        // Double/triple clicks need the click count, like a real mouse reports.
        let clicks = if down {
            let n = match self.last_click {
                Some((t0, b0, p0, n)) if b0 == b && t0.elapsed() < Duration::from_millis(500) && (p0.x - self.pos.x).abs() < 5.0 && (p0.y - self.pos.y).abs() < 5.0 => n + 1,
                _ => 1,
            };
            self.last_click = Some((Instant::now(), b, self.pos, n));
            self.held.retain(|x| *x != b);
            self.held.push(b);
            n
        } else {
            self.held.retain(|x| *x != b);
            self.last_click.map(|c| c.3).unwrap_or(1)
        };
        self.mouse(t, mb, num, clicks)
    }

    fn wheel(&mut self, dx: i32, dy: i32) -> Result<()> {
        let e = CGEvent::new_scroll_event(Self::src()?, ScrollEventUnit::LINE, 2, -dy, -dx, 0).map_err(|_| anyhow!("cannot create scroll event"))?;
        e.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn wheel_fine(&mut self, dx120: i32, dy120: i32) -> Result<()> {
        // one notch (120) = 40 px, close to a mouse wheel line step
        let e = CGEvent::new_scroll_event(Self::src()?, ScrollEventUnit::PIXEL, 2, -dy120 / 3, -dx120 / 3, 0).map_err(|_| anyhow!("cannot create scroll event"))?;
        e.set_integer_value_field(EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS, 1);
        e.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn supports_fine_wheel(&self) -> bool {
        true
    }

    fn key(&mut self, code: &str, down: bool) -> Result<()> {
        let k = keymap::lookup(code).ok_or_else(|| anyhow!("unknown key {code}"))?;
        if k.mac == 0xFFFF {
            return Err(anyhow!("{code} has no macOS key"));
        }
        if let Some(f) = flag_for(code) {
            if code == "CapsLock" {
                if down {
                    self.flags.toggle(f);
                }
            } else if down {
                self.flags.insert(f);
            } else {
                self.flags.remove(f);
            }
        }
        let e = CGEvent::new_keyboard_event(Self::src()?, k.mac, down).map_err(|_| anyhow!("cannot create key event"))?;
        e.set_flags(self.flags);
        e.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn text(&mut self, s: &str) -> Result<()> {
        let units: Vec<u16> = s.encode_utf16().collect();
        // CGEventKeyboardSetUnicodeString accepts up to 20 UTF-16 units per event.
        for chunk in units.chunks(20) {
            let chunk = String::from_utf16_lossy(chunk);
            for down in [true, false] {
                let e = CGEvent::new_keyboard_event(Self::src()?, 0, down).map_err(|_| anyhow!("cannot create key event"))?;
                e.set_string(&chunk);
                e.post(CGEventTapLocation::HID);
            }
        }
        Ok(())
    }

    fn cursor_pos(&mut self) -> Option<(i32, i32)> {
        self.refresh();
        let src = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok()?;
        let p = CGEvent::new(src).ok()?.location();
        Some(pt_to_px(&self.ds, p.x, p.y))
    }
}
