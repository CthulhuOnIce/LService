//! "Someone is viewing this screen" indicator for people at the PC (Settings → Desktop →
//! privacy indicator).
//!
//! - Windows: a small always-on-top badge at the top of the primary monitor. It ignores the
//!   mouse and is excluded from capture, so the remote viewer doesn't see it.
//! - Elsewhere: a desktop notification when viewing starts.
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// A viewer that wants the indicator connected.
pub fn viewer_started() {
    if COUNT.fetch_add(1, Ordering::SeqCst) == 0 {
        show(true);
    }
}

/// A viewer that wanted the indicator disconnected.
pub fn viewer_stopped() {
    let mut n = COUNT.load(Ordering::SeqCst);
    while n > 0 {
        match COUNT.compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => break,
            Err(cur) => n = cur,
        }
    }
    if n == 1 {
        show(false);
    }
}

#[cfg(not(windows))]
fn show(on: bool) {
    if on {
        std::thread::spawn(|| {
            if let Err(e) = crate::platform::notify("LService", "Someone is viewing this screen remotely.") {
                tracing::debug!("privacy indicator: {e}");
            }
        });
    }
}

#[cfg(windows)]
fn show(on: bool) {
    win::show(on)
}

#[cfg(windows)]
mod win {
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows::core::w;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::*;

    static THREAD: AtomicU32 = AtomicU32::new(0);
    const W: i32 = 260;
    const H: i32 = 30;

    unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut r = RECT { left: 0, top: 0, right: W, bottom: H };
                let bg = CreateSolidBrush(COLORREF(0x002b2bd9)); // BGR: red
                FillRect(dc, &r, bg);
                let _ = DeleteObject(bg);
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00ffffff));
                let mut text: Vec<u16> = "●  Remote session (LService)".encode_utf16().collect();
                DrawTextW(dc, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }

    fn run() {
        unsafe {
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            crate::platform::windows::attach_input_desktop();
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: w!("LServiceIndicator"), ..Default::default() };
            RegisterClassW(&cls);
            let sw = GetSystemMetrics(SM_CXSCREEN);
            let Ok(h) = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("LServiceIndicator"),
                w!("LService remote session"),
                WS_POPUP,
                (sw - W) / 2,
                0,
                W,
                H,
                None,
                None,
                hinst,
                None,
            ) else {
                THREAD.store(0, Ordering::SeqCst);
                return;
            };
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 220, LWA_ALPHA);
            // Hidden from capture so it doesn't cover what the remote viewer sees.
            let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_APP {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = DestroyWindow(h);
            THREAD.store(0, Ordering::SeqCst);
        }
    }

    pub fn show(on: bool) {
        let tid = THREAD.load(Ordering::SeqCst);
        if on && tid == 0 {
            std::thread::spawn(run);
        } else if !on && tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
            }
        }
    }
}
