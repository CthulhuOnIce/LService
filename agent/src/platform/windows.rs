//! Windows implementation of the platform layer.
//!
//! LService normally runs as a LocalSystem service in session 0, which has no desktop. Anything
//! that must happen in the user's session is done one of three ways:
//! - processes the user should own (terminals, action-app commands, opened files) are created
//!   with the session user's token (`WTSQueryUserToken` + `CreateProcessAsUserW`), optionally
//!   the linked elevated token;
//! - the desktop helper (capture/input) runs as SYSTEM but inside the user's session, so it can
//!   follow the input desktop onto the lock screen and UAC prompts;
//! - file operations impersonate the user so ACLs apply as they would at the PC.
//!
//! When LService is started by hand from a normal desktop (not as a service) everything simply
//! runs as the current user.
#![allow(clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::{anyhow, bail, Context};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Console::HPCON;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Threading::*;

// ---------------------------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------------------------

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn from_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    p.to_string().unwrap_or_default()
}

/// Owned kernel handle, closed on drop.
pub(crate) struct Handle(pub HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}
impl Handle {
    /// Give up ownership (e.g. when the handle moves into a `File`).
    fn into_raw(self) -> HANDLE {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

/// Quote one argument the way `CommandLineToArgvW` / the MSVC runtime parse it.
pub(crate) fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.chars().any(|c| matches!(c, ' ' | '\t' | '"' | '\n' | '\x0b')) {
        return a.to_string();
    }
    let mut out = String::from("\"");
    let mut bs = 0usize;
    for c in a.chars() {
        match c {
            '\\' => bs += 1,
            '"' => {
                out.push_str(&"\\".repeat(bs * 2 + 1));
                out.push('"');
                bs = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(bs));
                bs = 0;
                out.push(c);
            }
        }
    }
    out.push_str(&"\\".repeat(bs * 2));
    out.push('"');
    out
}

fn command_line(program: &str, args: &[String]) -> String {
    let mut s = quote_arg(program);
    for a in args {
        s.push(' ');
        s.push_str(&quote_arg(a));
    }
    s
}

// ---------------------------------------------------------------------------------------------
// identity
// ---------------------------------------------------------------------------------------------

/// True when running in session 0 (as a service), where there is no interactive desktop.
pub fn is_service_context() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        let mut sid = 0u32;
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid).is_ok() && sid == 0 }
    })
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let tok = Handle(tok);
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        GetTokenInformation(tok.0, TokenElevation, Some(&mut e as *mut _ as *mut c_void), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len).is_ok()
            && e.TokenIsElevated != 0
    }
}

fn current_session() -> u32 {
    let mut sid = 0u32;
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut sid);
    }
    sid
}

/// The session a person is using: the physical console when someone is logged on there,
/// otherwise the first active RDP session.
pub fn active_session_id() -> Option<u32> {
    if !is_service_context() {
        return Some(current_session());
    }
    let console = unsafe { WTSGetActiveConsoleSessionId() };
    let sessions = wts_sessions();
    if console != u32::MAX {
        if sessions.iter().any(|s| s.id == console && !s.user.is_empty()) {
            return Some(console);
        }
    }
    sessions.iter().find(|s| s.state == "active" && !s.user.is_empty() && s.id != 0).map(|s| s.id)
}

fn session_string(id: u32, class: WTS_INFO_CLASS) -> String {
    unsafe {
        let mut buf = PWSTR::null();
        let mut len = 0u32;
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, id, class, &mut buf, &mut len).is_err() {
            return String::new();
        }
        let s = from_pwstr(buf);
        WTSFreeMemory(buf.0 as *mut c_void);
        s
    }
}

pub fn active_session_user() -> Option<String> {
    let id = active_session_id()?;
    let u = session_string(id, WTSUserName);
    (!u.is_empty()).then_some(u)
}

/// Primary token of the user logged on to `session`; the linked admin token when `elevated`.
fn user_token(session: u32, elevated: bool) -> anyhow::Result<Handle> {
    unsafe {
        let mut t = HANDLE::default();
        WTSQueryUserToken(session, &mut t).context("no user is logged on to that session")?;
        let t = Handle(t);
        let t = if elevated {
            let mut kind = TOKEN_ELEVATION_TYPE::default();
            let mut len = 0u32;
            GetTokenInformation(t.0, TokenElevationType, Some(&mut kind as *mut _ as *mut c_void), 4, &mut len)?;
            if kind == TokenElevationTypeLimited {
                let mut linked = TOKEN_LINKED_TOKEN::default();
                GetTokenInformation(t.0, TokenLinkedToken, Some(&mut linked as *mut _ as *mut c_void), std::mem::size_of::<TOKEN_LINKED_TOKEN>() as u32, &mut len)?;
                Handle(linked.LinkedToken)
            } else if kind == TokenElevationTypeFull {
                t
            } else {
                // TokenElevationTypeDefault: UAC off, or a standard user.
                let mut e = TOKEN_ELEVATION::default();
                GetTokenInformation(t.0, TokenElevation, Some(&mut e as *mut _ as *mut c_void), 4, &mut len)?;
                if e.TokenIsElevated == 0 {
                    bail!("the logged-on user is not an administrator");
                }
                t
            }
        } else {
            t
        };
        // Make sure it is a primary token (the linked token may come back as impersonation).
        let mut p = HANDLE::default();
        DuplicateTokenEx(t.0, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut p)?;
        Ok(Handle(p))
    }
}

/// SYSTEM's own token re-targeted at another session (for the desktop helper).
fn system_token_for_session(session: u32) -> anyhow::Result<Handle> {
    unsafe {
        let mut own = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)?;
        let own = Handle(own);
        let mut dup = HANDLE::default();
        DuplicateTokenEx(own.0, TOKEN_ALL_ACCESS, None, SecurityIdentification, TokenPrimary, &mut dup)?;
        let dup = Handle(dup);
        SetTokenInformation(dup.0, TokenSessionId, &session as *const u32 as *const c_void, 4).context("SetTokenInformation(TokenSessionId)")?;
        Ok(dup)
    }
}

/// Environment block for `token`, plus extra variables. Returns a UTF-16 double-NUL block.
fn env_block(token: Option<&Handle>, extra: &[(String, String)]) -> Vec<u16> {
    let mut vars: Vec<(String, String)> = vec![];
    unsafe {
        let mut p: *mut c_void = std::ptr::null_mut();
        let ok = match token {
            Some(t) => CreateEnvironmentBlock(&mut p, t.0, false).is_ok(),
            None => false,
        };
        if ok && !p.is_null() {
            let mut q = p as *const u16;
            loop {
                let mut n = 0;
                while *q.add(n) != 0 {
                    n += 1;
                }
                if n == 0 {
                    break;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(q, n));
                // entries like "=C:=C:\" start with '=': keep them as they are
                if let Some(i) = s[1..].find('=').map(|i| i + 1) {
                    vars.push((s[..i].to_string(), s[i + 1..].to_string()));
                }
                q = q.add(n + 1);
            }
            let _ = DestroyEnvironmentBlock(p);
        } else {
            vars.extend(std::env::vars());
        }
    }
    for (k, v) in extra {
        vars.retain(|(a, _)| !a.eq_ignore_ascii_case(k));
        vars.push((k.clone(), v.clone()));
    }
    vars.sort_by_key(|a| a.0.to_uppercase());
    let mut out = vec![];
    for (k, v) in vars {
        out.extend(format!("{k}={v}").encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// A proc-thread attribute list (pseudo console and/or inherited handle list).
struct AttrList {
    buf: Vec<u8>,
    _handles: Vec<HANDLE>,
}

impl AttrList {
    fn new(count: u32) -> anyhow::Result<Self> {
        unsafe {
            let mut size = 0usize;
            let _ = InitializeProcThreadAttributeList(LPPROC_THREAD_ATTRIBUTE_LIST(std::ptr::null_mut()), count, 0, &mut size);
            let mut buf = vec![0u8; size];
            InitializeProcThreadAttributeList(LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr() as *mut c_void), count, 0, &mut size)?;
            Ok(AttrList { buf, _handles: vec![] })
        }
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.buf.as_mut_ptr() as *mut c_void)
    }
    fn set_pseudoconsole(&mut self, hpc: HPCON) -> anyhow::Result<()> {
        unsafe {
            UpdateProcThreadAttribute(self.ptr(), 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, Some(hpc.0 as *const c_void), std::mem::size_of::<HPCON>(), None, None)?;
        }
        Ok(())
    }
    fn set_handles(&mut self, h: Vec<HANDLE>) -> anyhow::Result<()> {
        self._handles = h;
        unsafe {
            UpdateProcThreadAttribute(
                self.ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(self._handles.as_ptr() as *const c_void),
                self._handles.len() * std::mem::size_of::<HANDLE>(),
                None,
                None,
            )?;
        }
        Ok(())
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.ptr()) }
    }
}

struct Spawn<'a> {
    token: Option<&'a Handle>,
    cmdline: String,
    cwd: Option<&'a str>,
    env: Option<Vec<u16>>,
    flags: PROCESS_CREATION_FLAGS,
    desktop: bool,
    attrs: Option<&'a mut AttrList>,
    std_handles: Option<(HANDLE, HANDLE, HANDLE)>,
    show: Option<u16>,
}

fn spawn_process(s: Spawn) -> anyhow::Result<(Handle, u32)> {
    unsafe {
        let mut desk = wide("winsta0\\default");
        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        if s.desktop {
            si.StartupInfo.lpDesktop = PWSTR(desk.as_mut_ptr());
        }
        if let Some(show) = s.show {
            si.StartupInfo.dwFlags |= STARTF_USESHOWWINDOW;
            si.StartupInfo.wShowWindow = show;
        }
        let mut inherit = false;
        if let Some((i, o, e)) = s.std_handles {
            si.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = i;
            si.StartupInfo.hStdOutput = o;
            si.StartupInfo.hStdError = e;
            inherit = true;
        }
        let mut flags = s.flags | CREATE_UNICODE_ENVIRONMENT;
        if let Some(a) = s.attrs {
            si.lpAttributeList = a.ptr();
            flags |= EXTENDED_STARTUPINFO_PRESENT;
        }
        let mut cmd = wide(&s.cmdline);
        let cwd_w = s.cwd.map(wide);
        let cwd_p = cwd_w.as_ref().map(|c| PCWSTR(c.as_ptr())).unwrap_or(PCWSTR::null());
        let env = s.env.unwrap_or_else(|| env_block(s.token, &[]));
        let mut pi = PROCESS_INFORMATION::default();
        match s.token {
            Some(t) => CreateProcessAsUserW(
                t.0,
                PCWSTR::null(),
                PWSTR(cmd.as_mut_ptr()),
                None,
                None,
                inherit,
                flags,
                Some(env.as_ptr() as *const c_void),
                cwd_p,
                &si.StartupInfo,
                &mut pi,
            ),
            None => CreateProcessW(PCWSTR::null(), PWSTR(cmd.as_mut_ptr()), None, None, inherit, flags, Some(env.as_ptr() as *const c_void), cwd_p, &si.StartupInfo, &mut pi),
        }
        .with_context(|| format!("cannot start {}", s.cmdline))?;
        let _ = CloseHandle(pi.hThread);
        Ok((Handle(pi.hProcess), pi.dwProcessId))
    }
}

fn wait_exit(h: &Handle) -> Option<i32> {
    unsafe {
        WaitForSingleObject(h.0, INFINITE);
        let mut code = 0u32;
        GetExitCodeProcess(h.0, &mut code).ok()?;
        Some(code as i32)
    }
}

fn pipe(inherit_write: bool, inherit_read: bool) -> anyhow::Result<(Handle, Handle)> {
    unsafe {
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: TRUE };
        let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
        CreatePipe(&mut r, &mut w, Some(&sa), 0)?;
        let (r, w) = (Handle(r), Handle(w));
        if !inherit_read {
            SetHandleInformation(r.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?;
        }
        if !inherit_write {
            SetHandleInformation(w.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?;
        }
        Ok((r, w))
    }
}

fn file_from(h: Handle) -> std::fs::File {
    use std::os::windows::io::FromRawHandle;
    unsafe { std::fs::File::from_raw_handle(h.into_raw().0) }
}

// ---------------------------------------------------------------------------------------------
// terminals and commands as the user
// ---------------------------------------------------------------------------------------------

struct ConPty {
    hpc: HPCON,
    process: Arc<Handle>,
    closed: bool,
}
unsafe impl Send for ConPty {}

impl crate::shell::PtyControl for ConPty {
    fn resize(&self, cols: u16, rows: u16) {
        unsafe {
            let _ = windows::Win32::System::Console::ResizePseudoConsole(self.hpc, windows::Win32::System::Console::COORD { X: cols as i16, Y: rows as i16 });
        }
    }
    fn kill(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process.0, 1);
        }
        self.close();
    }
}

impl ConPty {
    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            unsafe { windows::Win32::System::Console::ClosePseudoConsole(self.hpc) };
        }
    }
}

impl Drop for ConPty {
    fn drop(&mut self) {
        self.close();
    }
}

/// A ConPTY terminal owned by the logged-on user (the service itself is SYSTEM).
pub fn spawn_pty_as_user(cmd: &str, args: &[String], cwd: Option<&str>, cols: u16, rows: u16, elevated: bool) -> anyhow::Result<crate::shell::SpawnedPty> {
    use windows::Win32::System::Console::{CreatePseudoConsole, COORD};
    let session = active_session_id().ok_or_else(|| anyhow!("nobody is logged on at the PC"))?;
    let token = user_token(session, elevated)?;
    let (in_r, in_w) = pipe(false, false)?;
    let (out_r, out_w) = pipe(false, false)?;
    let hpc = unsafe { CreatePseudoConsole(COORD { X: cols.max(2) as i16, Y: rows.max(2) as i16 }, in_r.0, out_w.0, 0)? };
    drop(in_r);
    drop(out_w);
    let mut attrs = AttrList::new(1)?;
    attrs.set_pseudoconsole(hpc)?;
    let home = profile_dir(&token);
    let cwd = cwd.map(|s| s.to_string()).or_else(|| home.as_ref().map(|p| p.to_string_lossy().into_owned()));
    let env = env_block(Some(&token), &[("TERM".into(), "xterm-256color".into())]);
    let (process, _pid) = spawn_process(Spawn {
        token: Some(&token),
        cmdline: command_line(cmd, args),
        cwd: cwd.as_deref(),
        env: Some(env),
        flags: PROCESS_CREATION_FLAGS(0),
        desktop: true,
        attrs: Some(&mut attrs),
        std_handles: None,
        show: None,
    })
    .inspect_err(|_| unsafe { windows::Win32::System::Console::ClosePseudoConsole(hpc) })?;
    let process = Arc::new(process);
    let p2 = process.clone();
    Ok(crate::shell::SpawnedPty {
        reader: Box::new(file_from(out_r)),
        writer: Box::new(file_from(in_w)),
        control: Box::new(ConPty { hpc, process, closed: false }),
        wait: Box::new(move || wait_exit(&p2)),
    })
}

fn profile_dir(token: &Handle) -> Option<PathBuf> {
    unsafe {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        windows::Win32::UI::Shell::GetUserProfileDirectoryW(token.0, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
    }
}

/// Run a program as the logged-on user with stdout/stderr captured (action apps).
pub fn spawn_captured_as_user(program: &str, args: &[String], elevated: bool, env: &[(String, String)], cwd: Option<&str>) -> anyhow::Result<super::Captured> {
    let session = active_session_id().ok_or_else(|| anyhow!("nobody is logged on at the PC"))?;
    let token = user_token(session, elevated)?;
    let (out_r, out_w) = pipe(true, false)?;
    let (err_r, err_w) = pipe(true, false)?;
    let mut attrs = AttrList::new(1)?;
    attrs.set_handles(vec![out_w.0, err_w.0])?;
    let home = profile_dir(&token);
    let cwd = cwd.map(|s| s.to_string()).or_else(|| home.as_ref().map(|p| p.to_string_lossy().into_owned()));
    let (process, pid) = spawn_process(Spawn {
        token: Some(&token),
        cmdline: command_line(program, args),
        cwd: cwd.as_deref(),
        env: Some(env_block(Some(&token), env)),
        flags: CREATE_NO_WINDOW,
        desktop: true,
        attrs: Some(&mut attrs),
        std_handles: Some((HANDLE::default(), out_w.0, err_w.0)),
        show: None,
    })?;
    drop(out_w);
    drop(err_w);
    let process = Arc::new(process);
    Ok(super::Captured {
        stdout: Box::new(tokio::fs::File::from_std(file_from(out_r))),
        stderr: Box::new(tokio::fs::File::from_std(file_from(err_r))),
        wait: Box::pin(async move { tokio::task::spawn_blocking(move || wait_exit(&process).unwrap_or(-1)).await.map_err(|e| anyhow!(e)) }),
        kill: Box::new(move || crate::sysmon::kill_tree(pid)),
    })
}

/// Run `lservice user-action ...` as the logged-on user in `session` (for things that only work
/// from inside the session: ShellExecute, LockWorkStation, monitor power).
fn run_user_action(session: u32, args: &[String], wait: bool) -> anyhow::Result<()> {
    let token = user_token(session, false)?;
    let exe = std::env::current_exe()?;
    let mut a = vec!["user-action".to_string()];
    a.extend(args.iter().cloned());
    let (p, _) = spawn_process(Spawn {
        token: Some(&token),
        cmdline: command_line(&exe.to_string_lossy(), &a),
        cwd: None,
        env: None,
        flags: CREATE_NO_WINDOW,
        desktop: true,
        attrs: None,
        std_handles: None,
        show: None,
    })?;
    if wait {
        let code = wait_exit(&p).unwrap_or(-1);
        if code != 0 {
            bail!("user action failed (exit code {code})");
        }
    }
    Ok(())
}

fn shell_open(target: &str, args: &[String], visible: bool) -> anyhow::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
    let t = wide(target);
    let params = args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
    let p = wide(&params);
    let r = unsafe { ShellExecuteW(HWND::default(), w!("open"), PCWSTR(t.as_ptr()), if params.is_empty() { PCWSTR::null() } else { PCWSTR(p.as_ptr()) }, PCWSTR::null(), if visible { SW_SHOWNORMAL } else { SW_HIDE }) };
    if (r.0 as isize) <= 32 {
        bail!("cannot open {target} (ShellExecute error {})", r.0 as isize);
    }
    Ok(())
}

/// Open a file/folder/URL/program on the user's desktop.
pub fn launch_in_session(target: &str, args: &[String], visible: bool) -> anyhow::Result<()> {
    if !is_service_context() {
        return shell_open(target, args, visible);
    }
    let session = active_session_id().ok_or_else(|| anyhow!("nobody is logged on at the PC"))?;
    let mut a = vec![if visible { "open" } else { "open-hidden" }.to_string(), target.to_string()];
    a.extend(args.iter().cloned());
    run_user_action(session, &a, true)
}

/// Body of the hidden `lservice user-action` command (runs inside the user's session).
pub fn user_action(action: &str, args: &[String]) -> anyhow::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    match action {
        "open" | "open-hidden" => {
            let t = args.first().ok_or_else(|| anyhow!("missing target"))?;
            shell_open(t, &args[1..], action == "open")
        }
        "lock" => unsafe { Ok(windows::Win32::System::Shutdown::LockWorkStation()?) },
        "monitor-off" => unsafe {
            // SC_MONITORPOWER, 2 = off
            SendMessageTimeoutW(HWND_BROADCAST, WM_SYSCOMMAND, WPARAM(0xF170), LPARAM(2), SMTO_ABORTIFHUNG, 2000, None);
            Ok(())
        },
        other => bail!("unknown user action {other}"),
    }
}

/// Start this executable again with a UAC prompt (used by `setup --dialog`).
pub fn relaunch_elevated(args: &[String]) -> anyhow::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = wide(&std::env::current_exe()?.to_string_lossy());
    let params = wide(&args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" "));
    let r = unsafe { ShellExecuteW(HWND::default(), w!("runas"), PCWSTR(exe.as_ptr()), PCWSTR(params.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL) };
    if (r.0 as isize) <= 32 {
        bail!("elevation was cancelled");
    }
    Ok(())
}

/// A modal OK/Cancel box on the current desktop; true for OK.
pub fn ask_ok_cancel(title: &str, text: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let t = wide(title);
    let b = wide(text);
    unsafe { MessageBoxW(HWND::default(), PCWSTR(b.as_ptr()), PCWSTR(t.as_ptr()), MB_OKCANCEL | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST) == IDOK }
}

/// Only SYSTEM and Administrators may read the data folder (database, sessions, claim code).
fn lock_down_data_dir(dir: &Path) {
    let mut c = std::process::Command::new("icacls.exe");
    c.arg(dir).args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "/grant:r", "*S-1-5-32-544:(OI)(CI)F", "/T", "/C", "/Q"]);
    super::hide_console_std(&mut c);
    match c.output() {
        Ok(o) if o.status.success() => {}
        Ok(o) => eprintln!("warning: could not restrict {}: {}", dir.display(), String::from_utf8_lossy(&o.stdout).trim()),
        Err(e) => eprintln!("warning: icacls: {e}"),
    }
}

// ---------------------------------------------------------------------------------------------
// power, sessions
// ---------------------------------------------------------------------------------------------

fn enable_privilege(name: PCWSTR) -> anyhow::Result<()> {
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok)?;
        let tok = Handle(tok);
        let mut luid = LUID::default();
        LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid)?;
        let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        AdjustTokenPrivileges(tok.0, false, Some(&tp), 0, None, None)?;
        Ok(())
    }
}

pub async fn power(action: &str) -> anyhow::Result<()> {
    let action = action.to_string();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        match action.as_str() {
            "lock" | "monitor_off" => {
                let a = if action == "lock" { "lock" } else { "monitor-off" };
                if is_service_context() {
                    let s = active_session_id().ok_or_else(|| anyhow!("nobody is logged on at the PC"))?;
                    run_user_action(s, &[a.to_string()], true)
                } else {
                    user_action(a, &[])
                }
            }
            "sleep" | "hibernate" => {
                enable_privilege(SE_SHUTDOWN_NAME)?;
                let ok = unsafe { windows::Win32::System::Power::SetSuspendState(action == "hibernate", false, false) };
                if !ok.as_bool() {
                    bail!("the PC refused to {action}: {}", std::io::Error::last_os_error());
                }
                Ok(())
            }
            "restart" | "shutdown" => {
                let flag = if action == "restart" { "/r" } else { "/s" };
                let mut c = std::process::Command::new("shutdown.exe");
                c.args([flag, "/t", "0", "/d", "p:0:0"]);
                super::hide_console_std(&mut c);
                let o = c.output()?;
                if !o.status.success() {
                    bail!("shutdown.exe: {}", String::from_utf8_lossy(&o.stderr).trim());
                }
                Ok(())
            }
            "logoff" => {
                let s = active_session_id().ok_or_else(|| anyhow!("nobody is logged on at the PC"))?;
                unsafe { WTSLogoffSession(WTS_CURRENT_SERVER_HANDLE, s, false)? };
                Ok(())
            }
            other => bail!("unknown power action {other}"),
        }
    })
    .await?
}

#[derive(Clone, Debug)]
pub struct WtsSession {
    pub id: u32,
    pub user: String,
    /// active | connected | disconnected | listen | other
    pub state: String,
    /// console | rdp | services | listener | other
    pub kind: String,
}

pub fn wts_sessions() -> Vec<WtsSession> {
    let mut out = vec![];
    unsafe {
        let mut p: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
        let mut n = 0u32;
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut p, &mut n).is_err() {
            return out;
        }
        for s in std::slice::from_raw_parts(p, n as usize) {
            let station = from_pwstr(s.pWinStationName);
            #[allow(non_upper_case_globals)]
            let state = match s.State {
                WTSActive => "active",
                WTSConnected => "connected",
                WTSDisconnected => "disconnected",
                WTSListen => "listen",
                _ => "other",
            };
            let kind = if s.SessionId == 0 {
                "services"
            } else if state == "listen" {
                "listener"
            } else if station.eq_ignore_ascii_case("console") {
                "console"
            } else if station.to_ascii_uppercase().starts_with("RDP") {
                "rdp"
            } else {
                "other"
            };
            out.push(WtsSession { id: s.SessionId, user: session_string(s.SessionId, WTSUserName), state: state.into(), kind: kind.into() });
        }
        WTSFreeMemory(p as *mut c_void);
    }
    out
}

pub fn session_action(sid: u32, action: &str, msg: &str) -> anyhow::Result<()> {
    unsafe {
        match action {
            "disconnect" => WTSDisconnectSession(WTS_CURRENT_SERVER_HANDLE, sid, false)?,
            "logoff" => WTSLogoffSession(WTS_CURRENT_SERVER_HANDLE, sid, false)?,
            "lock" => {
                if is_service_context() {
                    run_user_action(sid, &["lock".into()], true)?
                } else {
                    user_action("lock", &[])?
                }
            }
            "message" => send_message(sid, "Message from LService", if msg.is_empty() { "(empty message)" } else { msg }, 0)?,
            other => bail!("unknown session action {other}"),
        }
    }
    Ok(())
}

fn send_message(sid: u32, title: &str, body: &str, timeout: u32) -> anyhow::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MESSAGEBOX_RESULT};
    let t = wide(title);
    let b = wide(body);
    let mut resp = MESSAGEBOX_RESULT::default();
    unsafe {
        WTSSendMessageW(
            WTS_CURRENT_SERVER_HANDLE,
            sid,
            PCWSTR(t.as_ptr()),
            ((t.len() - 1) * 2) as u32,
            PCWSTR(b.as_ptr()),
            ((b.len() - 1) * 2) as u32,
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
            timeout,
            &mut resp,
            false,
        )?;
    }
    Ok(())
}

/// Notification for whoever is at the PC (a message box that closes itself after 30 s).
pub fn notify(title: &str, body: &str) -> anyhow::Result<()> {
    let sid = active_session_id().ok_or_else(|| anyhow!("nobody is logged on at the PC"))?;
    send_message(sid, title, body, 30)
}

/// Move a session onto the physical console (`tscon`), so a disconnected or RDP session can be
/// captured. Must run as SYSTEM.
pub fn session_to_console(id: u32) -> anyhow::Result<()> {
    let mut c = std::process::Command::new("tscon.exe");
    c.args([id.to_string(), "/dest:console".into()]);
    super::hide_console_std(&mut c);
    let o = c.output().context("tscon.exe")?;
    if !o.status.success() {
        let msg = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        bail!("tscon failed: {}", msg.trim());
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// desktop helper
// ---------------------------------------------------------------------------------------------

pub struct SessionProcess {
    process: Handle,
}

impl SessionProcess {
    pub fn kill(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process.0, 1);
            WaitForSingleObject(self.process.0, 2000);
        }
    }
}

/// Start the capture/input helper as SYSTEM inside `session` (on the interactive window station,
/// so it can follow the input desktop onto the lock screen and UAC prompts).
pub fn spawn_in_session(id: u32, exe: &Path, args: &[String], env: &[(String, String)]) -> anyhow::Result<SessionProcess> {
    let token = system_token_for_session(id)?;
    let mut vars: Vec<(String, String)> = std::env::vars().collect();
    vars.extend(env.iter().cloned());
    let (process, _) = spawn_process(Spawn {
        token: Some(&token),
        cmdline: command_line(&exe.to_string_lossy(), args),
        cwd: None,
        env: Some(env_block(None, &vars)),
        flags: CREATE_NO_WINDOW,
        desktop: true,
        attrs: None,
        std_handles: None,
        show: None,
    })?;
    Ok(SessionProcess { process })
}

thread_local! {
    static THREAD_DESK: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

fn desktop_name(d: windows::Win32::System::StationsAndDesktops::HDESK) -> String {
    use windows::Win32::System::StationsAndDesktops::*;
    unsafe {
        let mut buf = [0u16; 128];
        let mut need = 0u32;
        if GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(buf.as_mut_ptr() as *mut c_void), (buf.len() * 2) as u32, Some(&mut need)).is_err() {
            return String::new();
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..n])
    }
}

/// Switch the calling thread to the current input desktop (Default, Winlogon or the UAC secure
/// desktop). Returns true when the thread moved to a different desktop.
pub fn attach_input_desktop() -> bool {
    use windows::Win32::System::StationsAndDesktops::*;
    unsafe {
        let Ok(d) = OpenInputDesktop(DF_ALLOWOTHERACCOUNTHOOK, false, DESKTOP_ACCESS_FLAGS(0x1000_0000)) else {
            return false;
        };
        let name = desktop_name(d);
        let cur = THREAD_DESK.with(|c| c.get());
        if cur != 0 && desktop_name(HDESK(cur as *mut c_void)).eq_ignore_ascii_case(&name) {
            let _ = CloseDesktop(d);
            return false;
        }
        if SetThreadDesktop(d).is_err() {
            let _ = CloseDesktop(d);
            return false;
        }
        if cur != 0 {
            let _ = CloseDesktop(HDESK(cur as *mut c_void));
        }
        THREAD_DESK.with(|c| c.set(d.0 as isize));
        true
    }
}

/// True while the lock screen, Ctrl+Alt+Del screen or a UAC prompt has the input.
pub fn input_desktop_is_secure() -> bool {
    use windows::Win32::System::StationsAndDesktops::*;
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) {
            Ok(d) => {
                let n = desktop_name(d);
                let _ = CloseDesktop(d);
                !n.eq_ignore_ascii_case("default")
            }
            // A non-SYSTEM process cannot open the secure desktops at all.
            Err(_) => true,
        }
    }
}

/// Ctrl+Alt+Del (needs the SoftwareSASGeneration policy, set by `service install`).
pub fn send_sas() -> anyhow::Result<()> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe {
        let lib = LoadLibraryW(w!("sas.dll")).context("sas.dll is not available on this edition of Windows")?;
        let f = GetProcAddress(lib, windows::core::s!("SendSAS")).ok_or_else(|| anyhow!("SendSAS not found"))?;
        let f: extern "system" fn(BOOL) = std::mem::transmute(f);
        f(BOOL(0));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// files as the user
// ---------------------------------------------------------------------------------------------

struct Revert;
impl Drop for Revert {
    fn drop(&mut self) {
        unsafe {
            let _ = RevertToSelf();
        }
    }
}

/// Run `f` impersonating the logged-on user, so file access follows their permissions.
pub fn with_impersonation<T>(f: impl FnOnce() -> T) -> T {
    if !is_service_context() {
        return f();
    }
    let tok = active_session_id().and_then(|s| user_token(s, false).ok());
    let Some(tok) = tok else {
        tracing::debug!("nobody logged on: file operation runs as the service account");
        return f();
    };
    unsafe {
        if ImpersonateLoggedOnUser(tok.0).is_err() {
            tracing::warn!("ImpersonateLoggedOnUser failed: file operation runs as the service account");
            return f();
        }
    }
    let _guard = Revert;
    f()
}

// ---------------------------------------------------------------------------------------------
// network
// ---------------------------------------------------------------------------------------------

fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let h = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
        let p = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
        p.file_stem().map(|s| s.to_string_lossy().to_lowercase())
    }
}

/// Owner process of a loopback client connection (to recognise `tailscaled` proxying for
/// Tailscale Serve).
pub fn tcp_owner_name(peer: SocketAddr, local_port: u16) -> Option<String> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    unsafe {
        let v6 = matches!(peer.ip(), IpAddr::V6(_));
        let af = if v6 { AF_INET6.0 as u32 } else { AF_INET.0 as u32 };
        let mut size = 0u32;
        let _ = GetExtendedTcpTable(None, &mut size, false, af, TCP_TABLE_OWNER_PID_ALL, 0);
        let mut buf = vec![0u8; size as usize + 256];
        size = buf.len() as u32;
        if GetExtendedTcpTable(Some(buf.as_mut_ptr() as *mut c_void), &mut size, false, af, TCP_TABLE_OWNER_PID_ALL, 0) != 0 {
            return None;
        }
        let port = |p: u32| u16::from_be((p & 0xffff) as u16);
        let pid = if v6 {
            let t = &*(buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
            let rows = std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize);
            let IpAddr::V6(ip) = peer.ip() else { return None };
            rows.iter().find(|r| r.ucLocalAddr == ip.octets() && port(r.dwLocalPort) == peer.port() && port(r.dwRemotePort) == local_port).map(|r| r.dwOwningPid)
        } else {
            let t = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            let rows = std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize);
            let IpAddr::V4(ip) = peer.ip() else { return None };
            rows.iter().find(|r| r.dwLocalAddr == u32::from_ne_bytes(ip.octets()) && port(r.dwLocalPort) == peer.port() && port(r.dwRemotePort) == local_port).map(|r| r.dwOwningPid)
        }?;
        process_name(pid)
    }
}

// ---------------------------------------------------------------------------------------------
// processes
// ---------------------------------------------------------------------------------------------

#[link(name = "ntdll")]
extern "system" {
    fn NtSuspendProcess(h: HANDLE) -> i32;
    fn NtResumeProcess(h: HANDLE) -> i32;
}

pub fn suspend_process(pid: u32, on: bool) -> anyhow::Result<()> {
    unsafe {
        let h = Handle(OpenProcess(PROCESS_SUSPEND_RESUME, false, pid).context("cannot open the process")?);
        let st = if on { NtSuspendProcess(h.0) } else { NtResumeProcess(h.0) };
        if st < 0 {
            bail!("NTSTATUS {st:#x}");
        }
    }
    Ok(())
}

pub fn set_priority(pid: u32, prio: &str) -> anyhow::Result<()> {
    let class = match prio {
        "idle" => IDLE_PRIORITY_CLASS,
        "below" => BELOW_NORMAL_PRIORITY_CLASS,
        "normal" => NORMAL_PRIORITY_CLASS,
        "above" => ABOVE_NORMAL_PRIORITY_CLASS,
        "high" => HIGH_PRIORITY_CLASS,
        "realtime" => REALTIME_PRIORITY_CLASS,
        other => bail!("unknown priority {other}"),
    };
    unsafe {
        let h = Handle(OpenProcess(PROCESS_SET_INFORMATION, false, pid).context("cannot open the process")?);
        SetPriorityClass(h.0, class)?;
    }
    Ok(())
}

pub fn set_affinity(pid: u32, mask: usize) -> anyhow::Result<()> {
    if mask == 0 {
        bail!("pick at least one CPU");
    }
    unsafe {
        let h = Handle(OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).context("cannot open the process")?);
        SetProcessAffinityMask(h.0, mask)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// GPU (DXGI for adapters, PDH for utilisation like Task Manager)
// ---------------------------------------------------------------------------------------------

struct Pdh {
    query: isize,
    util: isize,
    mem: isize,
}
unsafe impl Send for Pdh {}

fn pdh() -> &'static parking_lot::Mutex<Option<Pdh>> {
    static P: OnceLock<parking_lot::Mutex<Option<Pdh>>> = OnceLock::new();
    P.get_or_init(|| {
        use windows::Win32::System::Performance::*;
        let mut p = None;
        unsafe {
            let mut q = 0isize;
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut q) == 0 {
                let (mut u, mut m) = (0isize, 0isize);
                let a = PdhAddEnglishCounterW(q, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut u);
                let b = PdhAddEnglishCounterW(q, w!("\\GPU Adapter Memory(*)\\Dedicated Usage"), 0, &mut m);
                if a == 0 && b == 0 {
                    PdhCollectQueryData(q);
                    p = Some(Pdh { query: q, util: u, mem: m });
                }
            }
        }
        parking_lot::Mutex::new(p)
    })
}

fn pdh_array(counter: isize) -> Vec<(String, f64)> {
    use windows::Win32::System::Performance::*;
    unsafe {
        let (mut size, mut count) = (0u32, 0u32);
        let r = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
        if r != PDH_MORE_DATA || size == 0 {
            return vec![];
        }
        let mut buf = vec![0u8; size as usize];
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W)) != 0 {
            return vec![];
        }
        let items = std::slice::from_raw_parts(buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize);
        items.iter().map(|i| (from_pwstr(i.szName), i.FmtValue.Anonymous.doubleValue)).collect()
    }
}

/// "luid_0x00000000_0x0000D1F2_phys_0_eng_3_engtype_3D" -> ("0x00000000_0x0000D1F2", "3D")
fn parse_gpu_instance(name: &str) -> Option<(String, String)> {
    let rest = name.strip_prefix("pid_").map(|r| r.split_once("_luid_").map(|x| x.1).unwrap_or(r)).unwrap_or(name);
    let rest = rest.strip_prefix("luid_").unwrap_or(rest);
    let mut it = rest.splitn(3, '_');
    let luid = format!("{}_{}", it.next()?, it.next()?).to_lowercase();
    let engtype = name.split("engtype_").nth(1).unwrap_or("").to_string();
    Some((luid, engtype))
}

pub fn gpu_info() -> Vec<crate::sysmon::GpuInfo> {
    use windows::Win32::Graphics::Dxgi::*;
    let mut adapters = vec![];
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return vec![] };
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let n = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
            let name = String::from_utf16_lossy(&d.Description[..n]);
            if name.contains("Microsoft Basic Render") {
                continue;
            }
            let luid = format!("0x{:08x}_0x{:08x}", d.AdapterLuid.HighPart as u32, d.AdapterLuid.LowPart);
            adapters.push((luid, name, d.DedicatedVideoMemory as u64));
        }
    }
    let mut util: std::collections::HashMap<(String, String), f64> = Default::default();
    let mut mem: std::collections::HashMap<String, f64> = Default::default();
    if let Some(p) = pdh().lock().as_ref() {
        unsafe { windows::Win32::System::Performance::PdhCollectQueryData(p.query) };
        for (n, v) in pdh_array(p.util) {
            if let Some(k) = parse_gpu_instance(&n) {
                *util.entry(k).or_default() += v;
            }
        }
        for (n, v) in pdh_array(p.mem) {
            if let Some((l, _)) = parse_gpu_instance(&n) {
                *mem.entry(l).or_default() += v;
            }
        }
    }
    adapters
        .into_iter()
        .map(|(luid, name, total)| {
            let u = util.iter().filter(|((l, _), _)| *l == luid).map(|(_, v)| *v).fold(0.0, f64::max);
            crate::sysmon::GpuInfo { name, util: u.clamp(0.0, 100.0) as f32, mem_used: mem.get(&luid).copied().unwrap_or(0.0) as u64, mem_total: total }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// services
// ---------------------------------------------------------------------------------------------

mod svc {
    use super::*;
    use windows::Win32::System::Services::*;

    pub struct Sc(pub SC_HANDLE);
    impl Drop for Sc {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }

    pub fn manager(access: u32) -> anyhow::Result<Sc> {
        unsafe { Ok(Sc(OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access).context("cannot open the service manager")?)) }
    }

    pub fn open(m: &Sc, name: &str, access: u32) -> anyhow::Result<Sc> {
        let n = wide(name);
        unsafe { Ok(Sc(OpenServiceW(m.0, PCWSTR(n.as_ptr()), access).with_context(|| format!("cannot open service {name}"))?)) }
    }

    fn config(s: &Sc) -> Option<(u32, bool)> {
        unsafe {
            let mut need = 0u32;
            let _ = QueryServiceConfigW(s.0, None, 0, &mut need);
            let mut buf = vec![0u64; (need as usize).div_ceil(8).max(1)];
            QueryServiceConfigW(s.0, Some(buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW), need, &mut need).ok()?;
            let c = &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW);
            let mut delayed = SERVICE_DELAYED_AUTO_START_INFO::default();
            let mut b = [0u8; 8];
            let d = QueryServiceConfig2W(s.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(&mut b), &mut need).is_ok();
            if d {
                delayed = *(b.as_ptr() as *const SERVICE_DELAYED_AUTO_START_INFO);
            }
            Some((c.dwStartType.0, delayed.fDelayedAutostart.as_bool()))
        }
    }

    fn description(s: &Sc) -> String {
        unsafe {
            let mut need = 0u32;
            let _ = QueryServiceConfig2W(s.0, SERVICE_CONFIG_DESCRIPTION, None, &mut need);
            if need == 0 {
                return String::new();
            }
            let mut buf = vec![0u8; need as usize + 8];
            if QueryServiceConfig2W(s.0, SERVICE_CONFIG_DESCRIPTION, Some(&mut buf), &mut need).is_err() {
                return String::new();
            }
            let d = &*(buf.as_ptr() as *const SERVICE_DESCRIPTIONW);
            from_pwstr(d.lpDescription)
        }
    }

    pub fn list() -> anyhow::Result<Vec<crate::sysmon::ServiceInfo>> {
        let m = manager(SC_MANAGER_ENUMERATE_SERVICE)?;
        let mut out = vec![];
        unsafe {
            let (mut need, mut count, mut resume) = (0u32, 0u32, 0u32);
            let _ = EnumServicesStatusExW(m.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, None, &mut need, &mut count, Some(&mut resume), PCWSTR::null());
            let mut buf = vec![0u8; need as usize + 4096];
            resume = 0;
            EnumServicesStatusExW(m.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, Some(&mut buf), &mut need, &mut count, Some(&mut resume), PCWSTR::null())?;
            let rows = std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, count as usize);
            for r in rows {
                let name = from_pwstr(r.lpServiceName);
                let st = r.ServiceStatusProcess;
                #[allow(non_upper_case_globals)]
                let state = match st.dwCurrentState {
                    SERVICE_RUNNING => "running",
                    SERVICE_STOPPED if st.dwWin32ExitCode != 0 && st.dwWin32ExitCode != 1077 => "failed",
                    SERVICE_STOPPED => "stopped",
                    SERVICE_START_PENDING => "starting",
                    SERVICE_STOP_PENDING => "stopping",
                    _ => "other",
                };
                let (start, desc) = match open(&m, &name, SERVICE_QUERY_CONFIG) {
                    Ok(s) => {
                        let start = match config(&s) {
                            Some((2, true)) => "delayed",
                            Some((2, false)) => "auto",
                            Some((3, _)) => "manual",
                            Some((4, _)) => "disabled",
                            Some((0 | 1, _)) => "static",
                            _ => "other",
                        };
                        (start, description(&s))
                    }
                    Err(_) => ("other", String::new()),
                };
                out.push(crate::sysmon::ServiceInfo {
                    name,
                    display: from_pwstr(r.lpDisplayName),
                    description: desc,
                    state: state.into(),
                    start: start.into(),
                    pid: (st.dwProcessId != 0).then_some(st.dwProcessId),
                });
            }
        }
        out.sort_by_key(|s| s.display.to_lowercase());
        Ok(out)
    }

    /// (services and groups this one needs, services that need this one)
    pub fn deps(name: &str) -> anyhow::Result<(Vec<String>, Vec<String>)> {
        let m = manager(SC_MANAGER_CONNECT)?;
        let s = open(&m, name, SERVICE_QUERY_CONFIG | SERVICE_ENUMERATE_DEPENDENTS)?;
        let mut on = vec![];
        let mut by = vec![];
        unsafe {
            let mut need = 0u32;
            let _ = QueryServiceConfigW(s.0, None, 0, &mut need);
            let mut buf = vec![0u64; (need as usize).div_ceil(8).max(1)];
            QueryServiceConfigW(s.0, Some(buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW), need, &mut need)?;
            let c = &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW);
            // a list of NUL-terminated names ending with an empty one; groups start with '+'
            let mut p = c.lpDependencies.0 as *const u16;
            if !p.is_null() {
                loop {
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    if n == 0 {
                        break;
                    }
                    let d = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                    on.push(d.strip_prefix('+').map(|g| format!("{g} (group)")).unwrap_or(d));
                    p = p.add(n + 1);
                }
            }
            let (mut need, mut count) = (0u32, 0u32);
            let _ = EnumDependentServicesW(s.0, SERVICE_STATE_ALL, None, 0, &mut need, &mut count);
            if need > 0 {
                let mut buf = vec![0u64; (need as usize).div_ceil(8)];
                EnumDependentServicesW(s.0, SERVICE_STATE_ALL, Some(buf.as_mut_ptr() as *mut ENUM_SERVICE_STATUSW), need, &mut need, &mut count)?;
                let rows = std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUSW, count as usize);
                by = rows.iter().map(|r| from_pwstr(r.lpServiceName)).collect();
            }
        }
        Ok((on, by))
    }

    fn wait_state(s: &Sc, want: SERVICE_STATUS_CURRENT_STATE, secs: u64) -> anyhow::Result<()> {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        loop {
            let mut st = SERVICE_STATUS::default();
            unsafe { QueryServiceStatus(s.0, &mut st)? };
            if st.dwCurrentState == want {
                return Ok(());
            }
            if std::time::Instant::now() > end {
                bail!("timed out waiting for the service");
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }

    pub fn action(name: &str, action: &str) -> anyhow::Result<()> {
        let m = manager(SC_MANAGER_CONNECT)?;
        let s = open(&m, name, SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS | SERVICE_CHANGE_CONFIG)?;
        unsafe {
            let set_start = |t: SERVICE_START_TYPE, delayed: bool| -> anyhow::Result<()> {
                ChangeServiceConfigW(s.0, ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE), t, SERVICE_ERROR(SERVICE_NO_CHANGE), PCWSTR::null(), PCWSTR::null(), None, PCWSTR::null(), PCWSTR::null(), PCWSTR::null(), PCWSTR::null())?;
                let mut info = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: delayed.into() };
                if t == SERVICE_AUTO_START {
                    ChangeServiceConfig2W(s.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(&mut info as *mut _ as *const c_void))?;
                }
                Ok(())
            };
            match action {
                "start" => StartServiceW(s.0, None)?,
                "stop" => {
                    let mut st = SERVICE_STATUS::default();
                    ControlService(s.0, SERVICE_CONTROL_STOP, &mut st)?;
                }
                "restart" => {
                    let mut st = SERVICE_STATUS::default();
                    if ControlService(s.0, SERVICE_CONTROL_STOP, &mut st).is_ok() {
                        wait_state(&s, SERVICE_STOPPED, 30)?;
                    }
                    StartServiceW(s.0, None)?;
                }
                "auto" => set_start(SERVICE_AUTO_START, false)?,
                "delayed" => set_start(SERVICE_AUTO_START, true)?,
                "manual" => set_start(SERVICE_DEMAND_START, false)?,
                "disabled" => set_start(SERVICE_DISABLED, false)?,
                other => bail!("unknown service action {other}"),
            }
        }
        Ok(())
    }
}

pub fn list_services() -> anyhow::Result<Vec<crate::sysmon::ServiceInfo>> {
    svc::list()
}

pub fn service_deps(name: &str) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    svc::deps(name)
}

pub fn service_action(name: &str, action: &str) -> anyhow::Result<()> {
    if name.eq_ignore_ascii_case(super::service::NAME) && matches!(action, "stop" | "disabled") {
        bail!("stopping LService from inside LService would cut this connection; use the PC");
    }
    svc::action(name, action)
}

// ---------------------------------------------------------------------------------------------
// startup apps
// ---------------------------------------------------------------------------------------------

mod startup {
    use super::*;
    use winreg::enums::*;
    use winreg::{RegKey, RegValue};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

    /// The logged-on user's registry hive (HKU\<SID> from a service, HKCU otherwise).
    fn user_root() -> Option<RegKey> {
        if !is_service_context() {
            return Some(RegKey::predef(HKEY_CURRENT_USER));
        }
        let sid = user_sid()?;
        RegKey::predef(HKEY_USERS).open_subkey_with_flags(&sid, KEY_READ | KEY_WRITE).ok()
    }

    fn user_sid() -> Option<String> {
        let s = active_session_id()?;
        let tok = user_token(s, false).ok()?;
        unsafe {
            let mut need = 0u32;
            let _ = GetTokenInformation(tok.0, TokenUser, None, 0, &mut need);
            let mut buf = vec![0u64; (need as usize).div_ceil(8)];
            GetTokenInformation(tok.0, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), need, &mut need).ok()?;
            let tu = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut p = PWSTR::null();
            windows::Win32::Security::Authorization::ConvertSidToStringSidW(tu.User.Sid, &mut p).ok()?;
            let s = from_pwstr(p);
            let _ = LocalFree(HLOCAL(p.0 as *mut c_void));
            Some(s)
        }
    }

    fn user_startup_folder() -> Option<PathBuf> {
        let home = super::super::interactive_home()?;
        Some(home.join(r"AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup"))
    }

    fn common_startup_folder() -> PathBuf {
        let pd = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into());
        PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs\StartUp")
    }

    fn approved(root: &RegKey, sub: &str, name: &str) -> bool {
        root.open_subkey(format!(r"{APPROVED}\{sub}"))
            .and_then(|k| k.get_raw_value(name))
            .map(|v| v.bytes.first().map(|b| b & 1 == 0).unwrap_or(true))
            .unwrap_or(true)
    }

    struct Loc {
        prefix: &'static str,
        root: RegKey,
        label: &'static str,
        key: &'static str,
        approved: &'static str,
    }

    fn locations() -> Vec<Loc> {
        let mut v = vec![];
        if let Some(u) = user_root() {
            v.push(Loc { prefix: "hkcu-run", root: u, label: "Registry (user)", key: RUN, approved: "Run" });
        }
        let hklm = || RegKey::predef(HKEY_LOCAL_MACHINE);
        v.push(Loc { prefix: "hklm-run", root: hklm(), label: "Registry (all users)", key: RUN, approved: "Run" });
        v.push(Loc { prefix: "hklm-run32", root: hklm(), label: "Registry (all users, 32-bit)", key: RUN32, approved: "Run32" });
        v
    }

    pub fn list() -> Vec<crate::sysmon::StartupApp> {
        let mut out = vec![];
        for l in locations() {
            let Ok(k) = l.root.open_subkey(l.key) else { continue };
            for (name, val) in k.enum_values().flatten() {
                let cmd = match val.vtype {
                    REG_SZ | REG_EXPAND_SZ => String::from_utf16_lossy(&val.bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()).trim_end_matches('\0').to_string(),
                    _ => continue,
                };
                out.push(crate::sysmon::StartupApp { id: format!("{}|{}", l.prefix, name), enabled: approved(&l.root, l.approved, &name), name, command: cmd, location: l.label.into() });
            }
        }
        let folders: Vec<(&str, Option<PathBuf>, &str)> = vec![("user-folder", user_startup_folder(), "Startup folder (user)"), ("common-folder", Some(common_startup_folder()), "Startup folder (all users)")];
        for (prefix, dir, label) in folders {
            let Some(dir) = dir else { continue };
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let root = if prefix == "user-folder" { user_root() } else { Some(RegKey::predef(HKEY_LOCAL_MACHINE)) };
            for e in rd.flatten() {
                let file = e.file_name().to_string_lossy().to_string();
                if file.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let enabled = root.as_ref().map(|r| approved(r, "StartupFolder", &file)).unwrap_or(true);
                let name = Path::new(&file).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(file.clone());
                out.push(crate::sysmon::StartupApp { id: format!("{prefix}|{file}"), name, command: e.path().to_string_lossy().into(), location: label.into(), enabled });
            }
        }
        out.sort_by_key(|a| a.name.to_lowercase());
        out
    }

    pub fn set(id: &str, enabled: bool) -> anyhow::Result<()> {
        let (prefix, name) = id.split_once('|').ok_or_else(|| anyhow!("bad id"))?;
        let (root, sub) = match prefix {
            "hkcu-run" => (user_root().ok_or_else(|| anyhow!("nobody is logged on"))?, "Run"),
            "hklm-run" => (RegKey::predef(HKEY_LOCAL_MACHINE), "Run"),
            "hklm-run32" => (RegKey::predef(HKEY_LOCAL_MACHINE), "Run32"),
            "user-folder" => (user_root().ok_or_else(|| anyhow!("nobody is logged on"))?, "StartupFolder"),
            "common-folder" => (RegKey::predef(HKEY_LOCAL_MACHINE), "StartupFolder"),
            _ => bail!("bad id"),
        };
        let (k, _) = root.create_subkey(format!(r"{APPROVED}\{sub}"))?;
        // Explorer's format: 12 bytes, first byte 02 = enabled, 03 = disabled (+ FILETIME when it was disabled).
        let mut bytes = vec![0u8; 12];
        if enabled {
            bytes[0] = 2;
        } else {
            bytes[0] = 3;
            let ft = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() / 100) as u64 + 116_444_736_000_000_000;
            bytes[4..12].copy_from_slice(&ft.to_le_bytes());
        }
        k.set_raw_value(name, &RegValue { bytes, vtype: REG_BINARY })?;
        Ok(())
    }
}

pub fn list_startup() -> Vec<crate::sysmon::StartupApp> {
    startup::list()
}

pub fn set_startup(id: &str, enabled: bool) -> anyhow::Result<()> {
    startup::set(id, enabled)
}

// ---------------------------------------------------------------------------------------------
// the LService service itself
// ---------------------------------------------------------------------------------------------

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

windows_service::define_windows_service!(ffi_service_main, service_main);

fn service_main(_args: Vec<std::ffi::OsString>) {
    if let Err(e) = run_service() {
        tracing::error!("service failed: {e:#}");
    }
}

fn run_service() -> anyhow::Result<()> {
    use windows_service::service::*;
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let tx = parking_lot::Mutex::new(Some(tx));
    let handle = service_control_handler::register(super::service::NAME, move |ev| match ev {
        ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
            if let Some(t) = tx.lock().take() {
                let _ = t.send(());
            }
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    let status = |state: ServiceState, accept: ServiceControlAccept, code: u32| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accept,
        exit_code: ServiceExitCode::Win32(code),
        checkpoint: 0,
        wait_hint: std::time::Duration::from_secs(10),
        process_id: None,
    };
    handle.set_service_status(status(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN, 0))?;
    let data = DATA_DIR.get().cloned().unwrap_or_else(crate::paths::default_data_dir);
    let r = crate::server::run_blocking(data, None, None, Some(rx));
    if let Err(e) = &r {
        tracing::error!("server stopped: {e:#}");
    }
    handle.set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty(), if r.is_ok() { 0 } else { 1 }))?;
    Ok(())
}

const FIREWALL_RULE: &str = "LService (Tailscale)";

fn netsh(args: &[&str]) -> bool {
    let mut c = std::process::Command::new("netsh.exe");
    c.args(args);
    super::hide_console_std(&mut c);
    c.output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn service_cmd(cmd: crate::ServiceCmd, data_dir: PathBuf) -> anyhow::Result<()> {
    use crate::ServiceCmd;
    use windows_service::service::*;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    let name = super::service::NAME;
    if let ServiceCmd::WinMain = cmd {
        let _ = DATA_DIR.set(data_dir);
        windows_service::service_dispatcher::start(name, ffi_service_main).context("not started by the service control manager")?;
        return Ok(());
    }
    if !is_elevated() {
        bail!("run this from an elevated (administrator) prompt");
    }
    let mgr = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let all = ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::CHANGE_CONFIG;
    let stop = |s: &windows_service::service::Service| {
        if let Ok(st) = s.query_status() {
            if st.current_state != ServiceState::Stopped {
                let _ = s.stop();
                for _ in 0..100 {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    if s.query_status().map(|x| x.current_state == ServiceState::Stopped).unwrap_or(true) {
                        break;
                    }
                }
            }
        }
    };
    match cmd {
        ServiceCmd::Install => {
            std::fs::create_dir_all(&data_dir)?;
            lock_down_data_dir(&data_dir);
            let exe = std::env::current_exe()?;
            let info = ServiceInfo {
                name: name.into(),
                display_name: "LService".into(),
                service_type: ServiceType::OWN_PROCESS,
                start_type: ServiceStartType::AutoStart,
                error_control: ServiceErrorControl::Normal,
                executable_path: exe.clone(),
                launch_arguments: vec!["--data-dir".into(), data_dir.clone().into_os_string(), "service".into(), "win-main".into()],
                dependencies: vec![],
                account_name: None,
                account_password: None,
            };
            let s = match mgr.open_service(name, all) {
                Ok(s) => {
                    stop(&s);
                    s.change_config(&info)?;
                    s
                }
                Err(_) => mgr.create_service(&info, all)?,
            };
            s.set_description("Remote desktop, terminal, files, tasks and action apps over your tailnet.")?;
            s.update_failure_actions(ServiceFailureActions {
                reset_period: ServiceFailureResetPeriod::After(std::time::Duration::from_secs(86400)),
                reboot_msg: None,
                command: None,
                actions: Some(vec![
                    ServiceAction { action_type: ServiceActionType::Restart, delay: std::time::Duration::from_secs(3) },
                    ServiceAction { action_type: ServiceActionType::Restart, delay: std::time::Duration::from_secs(10) },
                    ServiceAction { action_type: ServiceActionType::Restart, delay: std::time::Duration::from_secs(60) },
                ]),
            })?;
            s.set_failure_actions_on_non_crash_failures(true)?;
            // Software Ctrl+Alt+Del: 1 = services may call SendSAS.
            {
                use winreg::enums::*;
                let (k, _) = winreg::RegKey::predef(HKEY_LOCAL_MACHINE).create_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System")?;
                let cur: u32 = k.get_value("SoftwareSASGeneration").unwrap_or(0);
                k.set_value("SoftwareSASGeneration", &(cur | 1))?;
            }
            // Accept connections from the tailnet only (CGNAT range + Tailscale ULA).
            let prog = format!("program={}", exe.display());
            netsh(&["advfirewall", "firewall", "delete", "rule", &format!("name={FIREWALL_RULE}")]);
            if !netsh(&["advfirewall", "firewall", "add", "rule", &format!("name={FIREWALL_RULE}"), "dir=in", "action=allow", &prog, "protocol=TCP", "remoteip=100.64.0.0/10,fd7a:115c:a1e0::/48", "profile=any"]) {
                eprintln!("warning: could not add the firewall rule; allow {} on your Tailscale network manually", exe.display());
            }
            // WebRTC media (remote desktop over lossy links) arrives as UDP on the tailnet
            netsh(&["advfirewall", "firewall", "delete", "rule", &format!("name={FIREWALL_RULE} UDP")]);
            netsh(&["advfirewall", "firewall", "add", "rule", &format!("name={FIREWALL_RULE} UDP"), "dir=in", "action=allow", &prog, "protocol=UDP", "remoteip=100.64.0.0/10,fd7a:115c:a1e0::/48", "profile=any"]);
            s.start::<&str>(&[])?;
            println!("LService installed and started. Data: {}", data_dir.display());
            match crate::setup::gather(data_dir.clone(), true) {
                Ok(i) => println!("\n{}", crate::setup::message(&i)),
                Err(e) => println!("Run `lservice setup` to finish ({e})."),
            }
        }
        ServiceCmd::Uninstall => {
            let s = mgr.open_service(name, all)?;
            stop(&s);
            s.delete()?;
            netsh(&["advfirewall", "firewall", "delete", "rule", &format!("name={FIREWALL_RULE}")]);
            netsh(&["advfirewall", "firewall", "delete", "rule", &format!("name={FIREWALL_RULE} UDP")]);
            println!("LService removed. Your data stays in {}", data_dir.display());
        }
        ServiceCmd::Start => {
            mgr.open_service(name, all)?.start::<&str>(&[])?;
            println!("started");
        }
        ServiceCmd::Stop => {
            stop(&mgr.open_service(name, all)?);
            println!("stopped");
        }
        ServiceCmd::Status => match mgr.open_service(name, ServiceAccess::QUERY_STATUS) {
            Ok(s) => println!("{:?}", s.query_status()?.current_state),
            Err(_) => println!("not installed"),
        },
        ServiceCmd::WinMain => unreachable!(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote_arg("abc"), "abc");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_arg(r"C:\dir with space\"), r#""C:\dir with space\\""#);
    }

    #[test]
    fn gpu_instances() {
        let (l, e) = parse_gpu_instance("pid_1234_luid_0x00000000_0x0000D1F2_phys_0_eng_3_engtype_3D").unwrap();
        assert_eq!(l, "0x00000000_0x0000d1f2");
        assert_eq!(e, "3D");
        let (l, _) = parse_gpu_instance("luid_0x00000000_0x0000D1F2_phys_0").unwrap();
        assert_eq!(l, "0x00000000_0x0000d1f2");
    }
}
