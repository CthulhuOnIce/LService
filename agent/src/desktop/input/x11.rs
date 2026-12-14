//! XTest input injection. Physical keys use evdev keycodes (+8); text is typed by keysym, and
//! characters missing from the current keymap are temporarily mapped onto spare keycodes.
use super::{Button, Injector};
use crate::desktop::capture::Target;
use crate::desktop::keymap;
use anyhow::Result;
use std::collections::HashMap;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;
const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION: u8 = 6;
const SHIFT_KEYCODE: u8 = 50; // evdev 42 + 8

pub struct X11Input {
    conn: RustConnection,
    root: Window,
    min_kc: u8,
    max_kc: u8,
    per: u8,
    syms: Vec<u32>,
    /// keysym → (keycode, needs shift)
    index: HashMap<u32, (u8, bool)>,
    spare: Vec<u8>,
    next_spare: usize,
}

impl X11Input {
    pub fn open(target: &Target) -> Result<Self> {
        let (conn, screen) = crate::desktop::capture::x11::connect(target)?;
        let root = conn.setup().roots[screen].root;
        conn.xtest_get_version(2, 2)?.reply().map_err(|e| anyhow::anyhow!("XTEST extension missing: {e}"))?;
        let (min_kc, max_kc) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let mut s = Self { conn, root, min_kc, max_kc, per: 0, syms: vec![], index: HashMap::new(), spare: vec![], next_spare: 0 };
        s.load_keymap()?;
        Ok(s)
    }

    fn load_keymap(&mut self) -> Result<()> {
        let count = self.max_kc - self.min_kc + 1;
        let m = self.conn.get_keyboard_mapping(self.min_kc, count)?.reply()?;
        self.per = m.keysyms_per_keycode;
        self.syms = m.keysyms;
        self.index.clear();
        self.spare.clear();
        for i in 0..count as usize {
            let kc = self.min_kc + i as u8;
            let row = &self.syms[i * self.per as usize..(i + 1) * self.per as usize];
            if row.iter().all(|s| *s == 0) {
                // keep a few high, unused keycodes for remapping
                if kc > 200 {
                    self.spare.push(kc);
                }
                continue;
            }
            for (level, sym) in row.iter().take(2).enumerate() {
                if *sym != 0 {
                    self.index.entry(*sym).or_insert((kc, level == 1));
                }
            }
        }
        self.spare.truncate(10);
        Ok(())
    }

    fn fake(&self, typ: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.conn.xtest_fake_input(typ, detail, 0, if typ == MOTION { self.root } else { 0 }, x, y, 0)?;
        Ok(())
    }

    fn tap(&self, kc: u8, shift: bool) -> Result<()> {
        if shift {
            self.fake(KEY_PRESS, SHIFT_KEYCODE, 0, 0)?;
        }
        self.fake(KEY_PRESS, kc, 0, 0)?;
        self.fake(KEY_RELEASE, kc, 0, 0)?;
        if shift {
            self.fake(KEY_RELEASE, SHIFT_KEYCODE, 0, 0)?;
        }
        Ok(())
    }

    fn keysym_for(c: char) -> u32 {
        let cp = c as u32;
        match c {
            '\n' | '\r' => 0xff0d, // Return
            '\t' => 0xff09,
            '\u{8}' => 0xff08,
            _ if (0x20..=0x7e).contains(&cp) || (0xa0..=0xff).contains(&cp) => cp,
            _ => 0x0100_0000 | cp,
        }
    }

    fn type_char(&mut self, c: char) -> Result<()> {
        let sym = Self::keysym_for(c);
        if let Some(&(kc, shift)) = self.index.get(&sym) {
            return self.tap(kc, shift);
        }
        // Map the keysym onto a spare keycode (round-robin, so recent mappings stay valid
        // until the client has processed the event).
        if self.spare.is_empty() {
            anyhow::bail!("no spare keycodes to type '{c}'");
        }
        let kc = self.spare[self.next_spare % self.spare.len()];
        self.next_spare += 1;
        let mut row = vec![0u32; self.per as usize];
        row[0] = sym;
        if row.len() > 1 {
            row[1] = sym;
        }
        self.conn.change_keyboard_mapping(1, kc, self.per, &row)?;
        self.conn.sync()?;
        // forget whatever this keycode was mapped to before
        self.index.retain(|_, v| v.0 != kc);
        self.index.insert(sym, (kc, false));
        self.tap(kc, false)
    }
}

impl Injector for X11Input {
    fn move_abs(&mut self, x: i32, y: i32) -> Result<()> {
        self.fake(MOTION, 0, x.clamp(i16::MIN as i32, i16::MAX as i32) as i16, y.clamp(i16::MIN as i32, i16::MAX as i32) as i16)?;
        self.conn.flush()?;
        Ok(())
    }
    fn move_rel(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.fake(MOTION, 1, dx as i16, dy as i16)?;
        self.conn.flush()?;
        Ok(())
    }
    fn button(&mut self, b: Button, down: bool) -> Result<()> {
        let detail = match b {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
            Button::Back => 8,
            Button::Forward => 9,
        };
        self.fake(if down { BUTTON_PRESS } else { BUTTON_RELEASE }, detail, 0, 0)?;
        self.conn.flush()?;
        Ok(())
    }
    fn wheel(&mut self, dx: i32, dy: i32) -> Result<()> {
        let clicks = |n: i32, neg: u8, pos: u8| -> Result<()> {
            let b = if n < 0 { neg } else { pos };
            for _ in 0..n.unsigned_abs().min(50) {
                self.fake(BUTTON_PRESS, b, 0, 0)?;
                self.fake(BUTTON_RELEASE, b, 0, 0)?;
            }
            Ok(())
        };
        clicks(dy, 4, 5)?;
        clicks(dx, 6, 7)?;
        self.conn.flush()?;
        Ok(())
    }
    fn key(&mut self, code: &str, down: bool) -> Result<()> {
        let k = keymap::lookup(code).ok_or_else(|| anyhow::anyhow!("unknown key {code}"))?;
        let kc = (k.evdev + 8).min(255) as u8;
        self.fake(if down { KEY_PRESS } else { KEY_RELEASE }, kc, 0, 0)?;
        self.conn.flush()?;
        Ok(())
    }
    fn text(&mut self, s: &str) -> Result<()> {
        for c in s.chars() {
            self.type_char(c)?;
        }
        self.conn.flush()?;
        Ok(())
    }
    fn cursor_pos(&mut self) -> Option<(i32, i32)> {
        let p = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((p.root_x as i32, p.root_y as i32))
    }
}
