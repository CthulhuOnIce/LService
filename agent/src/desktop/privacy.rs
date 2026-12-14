//! Privacy while connected: blank the PC's physical screen and/or block its local keyboard and
//! mouse. Remote input keeps working in both cases.
//!
//! - Windows: a black topmost window on every monitor that is excluded from capture
//!   (`WDA_EXCLUDEFROMCAPTURE`, Windows 10 2004+), and low-level hooks that drop non-injected
//!   input. Pressing Ctrl+Alt+Del at the PC (secure desktop) cancels both.
//! - Linux/X11: DPMS forced off (re-asserted, since injected input wakes the monitor), and the
//!   physical input devices disabled through XInput ("Device Enabled" = 0) while the XTEST
//!   devices used for remote input stay enabled.
//! - Everything is undone when the last viewer disconnects or LService stops.
use super::capture::Target;

pub trait Privacy: Send {
    fn set(&mut self, blank: bool, block: bool) -> anyhow::Result<()>;
    /// Called periodically while active (re-assert, detect cancel conditions).
    fn tick(&mut self) {}
}

pub fn open(target: &Target) -> anyhow::Result<Box<dyn Privacy>> {
    #[cfg(target_os = "linux")]
    {
        return Ok(Box::new(linux::X11Privacy::open(target)?));
    }
    #[cfg(windows)]
    {
        let _ = target;
        return Ok(Box::new(win::WinPrivacy::default()));
    }
    #[allow(unreachable_code)]
    {
        let _ = target;
        anyhow::bail!("blank screen and input blocking are not supported on this OS yet")
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use x11rb::connection::Connection;
    use x11rb::protocol::dpms::{ConnectionExt as _, DPMSMode};
    use x11rb::protocol::xinput::{ConnectionExt as _, DeviceType, XIChangePropertyAux};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
    use x11rb::rust_connection::RustConnection;

    pub struct X11Privacy {
        conn: RustConnection,
        blank: bool,
        disabled: Vec<u16>,
    }

    impl X11Privacy {
        pub fn open(target: &Target) -> anyhow::Result<Self> {
            let (conn, _) = crate::desktop::capture::x11::connect(target)?;
            Ok(Self { conn, blank: false, disabled: vec![] })
        }

        fn set_enabled(&self, dev: u16, on: bool) -> anyhow::Result<()> {
            let atom = self.conn.intern_atom(false, b"Device Enabled")?.reply()?.atom;
            self.conn
                .xinput_xi_change_property(dev, PropMode::REPLACE, atom, AtomEnum::INTEGER.into(), 1, &XIChangePropertyAux::Data8(vec![on as u8]))?
                .check()?;
            Ok(())
        }

        fn physical_devices(&self) -> anyhow::Result<Vec<u16>> {
            let r = self.conn.xinput_xi_query_device(0u16)?.reply()?;
            Ok(r.infos
                .iter()
                .filter(|d| (d.type_ == DeviceType::SLAVE_POINTER || d.type_ == DeviceType::SLAVE_KEYBOARD) && d.enabled)
                .filter(|d| {
                    let n = String::from_utf8_lossy(&d.name).to_lowercase();
                    // keep XTEST (our injection path) and power/video buttons enabled
                    !n.contains("xtest") && !n.contains("power button") && !n.contains("sleep button")
                })
                .map(|d| d.deviceid)
                .collect())
        }

        fn force_off(&self) -> anyhow::Result<()> {
            if !self.conn.dpms_capable()?.reply()?.capable {
                anyhow::bail!("this display server cannot switch the monitor off (no DPMS)");
            }
            self.conn.dpms_enable()?.check()?;
            self.conn.dpms_force_level(DPMSMode::OFF)?.check()?;
            Ok(())
        }
    }

    impl Privacy for X11Privacy {
        fn set(&mut self, blank: bool, block: bool) -> anyhow::Result<()> {
            if blank && !self.blank {
                self.force_off()?;
            } else if !blank && self.blank {
                let _ = self.conn.dpms_force_level(DPMSMode::ON);
                let _ = self.conn.flush();
            }
            self.blank = blank;
            if block && self.disabled.is_empty() {
                let devs = self.physical_devices()?;
                for d in &devs {
                    if let Err(e) = self.set_enabled(*d, false) {
                        tracing::warn!("disable input device {d}: {e}");
                    } else {
                        self.disabled.push(*d);
                    }
                }
            } else if !block {
                for d in std::mem::take(&mut self.disabled) {
                    let _ = self.set_enabled(d, true);
                }
            }
            self.conn.flush()?;
            Ok(())
        }

        fn tick(&mut self) {
            if self.blank {
                let on = self.conn.dpms_info().ok().and_then(|c| c.reply().ok()).map(|i| i.power_level != DPMSMode::OFF).unwrap_or(false);
                if on {
                    let _ = self.conn.dpms_force_level(DPMSMode::OFF);
                    let _ = self.conn.flush();
                }
            }
        }
    }

    impl Drop for X11Privacy {
        fn drop(&mut self) {
            let _ = self.set(false, false);
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use windows::core::w;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::*;

    static BLOCK: AtomicBool = AtomicBool::new(false);
    static THREAD: AtomicU32 = AtomicU32::new(0);
    /// What the UI thread achieved for the last request: blanking windows up, hooks installed,
    /// and a counter of handled requests so `set` can wait for the answer.
    static BLANKED: AtomicUsize = AtomicUsize::new(0);
    static HOOKED: AtomicBool = AtomicBool::new(false);
    static APPLIED: AtomicUsize = AtomicUsize::new(0);
    const WM_APPLY: u32 = WM_APP + 1;

    #[derive(Default)]
    pub struct WinPrivacy {
        thread: Option<std::thread::JoinHandle<()>>,
        blank: bool,
        block: bool,
    }

    unsafe extern "system" fn kb_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 && BLOCK.load(Ordering::Relaxed) {
            let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
            if k.flags.0 & LLKHF_INJECTED.0 == 0 {
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, w, l)
    }

    unsafe extern "system" fn mouse_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 && BLOCK.load(Ordering::Relaxed) {
            let m = &*(l.0 as *const MSLLHOOKSTRUCT);
            if m.flags & LLMHF_INJECTED == 0 {
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, w, l)
    }

    unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                FillRect(dc, &ps.rcPaint, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_SETCURSOR => {
                SetCursor(None);
                LRESULT(1)
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }

    unsafe extern "system" fn add_monitor(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let v = &mut *(data.0 as *mut Vec<RECT>);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() {
            v.push(mi.rcMonitor);
        }
        TRUE
    }

    /// UI thread: owns hooks and the blanking windows. wparam of WM_APPLY: bit0 blank, bit1 block.
    fn ui_thread(ready: std::sync::mpsc::Sender<anyhow::Result<()>>) {
        unsafe {
            THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: w!("LServicePrivacy"), ..Default::default() };
            RegisterClassW(&cls);
            let mut windows: Vec<HWND> = vec![];
            let mut hooks: Vec<HHOOK> = vec![];
            let mut msg = MSG::default();
            // make sure the thread has a message queue before reporting ready
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let _ = ready.send(Ok(()));
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_APPLY {
                    let (blank, block) = (msg.wParam.0 & 1 != 0, msg.wParam.0 & 2 != 0);
                    if blank && windows.is_empty() {
                        let mut rects: Vec<RECT> = vec![];
                        let _ = EnumDisplayMonitors(None, None, Some(add_monitor), LPARAM(&mut rects as *mut _ as isize));
                        for r in rects {
                            if let Ok(h) = CreateWindowExW(
                                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                                w!("LServicePrivacy"),
                                w!("LService privacy"),
                                WS_POPUP | WS_VISIBLE,
                                r.left,
                                r.top,
                                r.right - r.left,
                                r.bottom - r.top,
                                None,
                                None,
                                hinst,
                                None,
                            ) {
                                if SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE).is_err() {
                                    // Older Windows would capture the black window too: refuse instead.
                                    let _ = DestroyWindow(h);
                                    continue;
                                }
                                windows.push(h);
                            }
                        }
                    } else if !blank {
                        for h in windows.drain(..) {
                            let _ = DestroyWindow(h);
                        }
                    }
                    BLOCK.store(block, Ordering::Relaxed);
                    if block && hooks.is_empty() {
                        if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook), hinst, 0) {
                            hooks.push(h);
                        }
                        if let Ok(h) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), hinst, 0) {
                            hooks.push(h);
                        }
                    } else if !block {
                        for h in hooks.drain(..) {
                            let _ = UnhookWindowsHookEx(h);
                        }
                    }
                    BLANKED.store(windows.len(), Ordering::SeqCst);
                    HOOKED.store(!hooks.is_empty(), Ordering::SeqCst);
                    APPLIED.fetch_add(1, Ordering::SeqCst);
                    if !blank && !block {
                        break;
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            for h in windows {
                let _ = DestroyWindow(h);
            }
            for h in hooks {
                let _ = UnhookWindowsHookEx(h);
            }
            BLOCK.store(false, Ordering::Relaxed);
            THREAD.store(0, Ordering::Relaxed);
        }
    }

    impl Privacy for WinPrivacy {
        fn set(&mut self, blank: bool, block: bool) -> anyhow::Result<()> {
            if (blank || block) && self.thread.as_ref().map(|t| t.is_finished()).unwrap_or(true) {
                let (tx, rx) = std::sync::mpsc::channel();
                self.thread = Some(std::thread::spawn(move || ui_thread(tx)));
                rx.recv()??;
            }
            let tid = THREAD.load(Ordering::Relaxed);
            if tid != 0 {
                let seen = APPLIED.load(Ordering::SeqCst);
                unsafe {
                    PostThreadMessageW(tid, WM_APPLY, WPARAM((blank as usize) | ((block as usize) << 1)), LPARAM(0))?;
                }
                // wait for the UI thread, so a screen that couldn't be blanked isn't reported as private
                let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
                while APPLIED.load(Ordering::SeqCst) == seen && std::time::Instant::now() < until {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                let (blanked, hooked) = (BLANKED.load(Ordering::SeqCst) > 0, HOOKED.load(Ordering::SeqCst));
                if (blank && !blanked) || (block && !hooked) {
                    let (b, k) = (blank && blanked, block && hooked);
                    let _ = self.set(b, k);
                    if blank && !blanked {
                        anyhow::bail!("couldn't blank the screen: Windows refused to hide the black window from capture (needs Windows 10 version 2004 or later)");
                    }
                    anyhow::bail!("couldn't install the keyboard and mouse hooks that block local input");
                }
            }
            if !blank && !block {
                if let Some(t) = self.thread.take() {
                    let _ = t.join();
                }
            }
            self.blank = blank;
            self.block = block;
            Ok(())
        }

        fn tick(&mut self) {
            // Ctrl+Alt+Del / lock at the PC switches to the secure desktop: cancel privacy mode.
            if (self.blank || self.block) && crate::platform::windows::input_desktop_is_secure() {
                tracing::info!("secure desktop shown at the PC: leaving privacy mode");
                let _ = self.set(false, false);
            }
        }
    }

    impl Drop for WinPrivacy {
        fn drop(&mut self) {
            let _ = self.set(false, false);
        }
    }
}
