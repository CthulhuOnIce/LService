//! Terminal sessions: PTYs (ConPTY on Windows) that live in the agent and survive browser
//! disconnects. Each session keeps a bounded scrollback buffer that is replayed on reattach.
use crate::api::{bad, not_found, stepup, ApiResult};
use crate::auth::Ctx;
use crate::platform::RunAs;
use crate::state::Shared;
use axum::{
    extract::{ws::Message, Path, State, WebSocketUpgrade},
    response::Response,
    routing::get,
    Extension, Json, Router,
};
use bytes::Bytes;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::broadcast;

#[derive(Serialize, Clone, Debug)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub icon: String,
}

pub fn detect_profiles(custom: &[crate::config::CustomProfile]) -> Vec<Profile> {
    let mut v = vec![];
    let p = |id: &str, name: &str, cmd: &str, args: &[&str], icon: &str| Profile {
        id: id.into(),
        name: name.into(),
        command: cmd.into(),
        args: args.iter().map(|s| s.to_string()).collect(),
        icon: icon.into(),
    };
    #[cfg(windows)]
    {
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        let pwsh = format!(r"{pf}\PowerShell\7\pwsh.exe");
        if std::path::Path::new(&pwsh).exists() {
            v.push(p("pwsh", "PowerShell 7", &pwsh, &["-NoLogo"], "powershell"));
        }
        let sysroot = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        v.push(p("powershell", "Windows PowerShell", &format!(r"{sysroot}\System32\WindowsPowerShell\v1.0\powershell.exe"), &["-NoLogo"], "powershell"));
        v.push(p("cmd", "Command Prompt", &format!(r"{sysroot}\System32\cmd.exe"), &[], "cmd"));
        let gitbash = format!(r"{pf}\Git\bin\bash.exe");
        if std::path::Path::new(&gitbash).exists() {
            v.push(p("gitbash", "Git Bash", &gitbash, &["--login", "-i"], "bash"));
        }
        let wsl = format!(r"{sysroot}\System32\wsl.exe");
        if std::path::Path::new(&wsl).exists() {
            let mut c = std::process::Command::new(&wsl);
            c.args(["-l", "-q"]);
            crate::platform::hide_console_std(&mut c);
            if let Ok(o) = c.output() {
                // wsl.exe prints UTF-16LE
                let u16s: Vec<u16> = o.stdout.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                for d in String::from_utf16_lossy(&u16s).lines().map(|l| l.trim().trim_matches('\0')).filter(|l| !l.is_empty()) {
                    v.push(Profile { id: format!("wsl-{d}"), name: format!("WSL · {d}"), command: wsl.clone(), args: vec!["-d".into(), d.into()], icon: "linux".into() });
                }
            }
        }
    }
    #[cfg(unix)]
    {
        let mut seen = std::collections::HashSet::new();
        let login = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        let shells = std::fs::read_to_string("/etc/shells").unwrap_or_default();
        let mut cands: Vec<String> = vec![login.clone()];
        for s in ["bash", "zsh", "fish", "sh"] {
            if let Some(path) = shells.lines().find(|l| l.ends_with(&format!("/{s}")) && std::path::Path::new(l).exists()) {
                cands.push(path.to_string());
            } else if std::path::Path::new(&format!("/bin/{s}")).exists() {
                cands.push(format!("/bin/{s}"));
            }
        }
        for c in cands {
            let name = std::path::Path::new(&c).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(c.clone());
            if seen.insert(name.clone()) {
                v.push(p(&name, &name, &c, &["-l"], "terminal"));
            }
        }
    }
    for c in custom {
        v.push(Profile { id: c.id.clone(), name: c.name.clone(), command: c.command.clone(), args: c.args.clone(), icon: "terminal".into() });
    }
    v
}

/// Platform-neutral handle to a process running on a pseudo terminal.
pub trait PtyControl: Send {
    fn resize(&self, cols: u16, rows: u16);
    fn kill(&mut self);
}

pub struct SpawnedPty {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub control: Box<dyn PtyControl>,
    /// Blocks until exit and returns the exit code.
    pub wait: Box<dyn FnOnce() -> Option<i32> + Send>,
}

struct PortablePty {
    master: Box<dyn portable_pty::MasterPty + Send>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
}

impl PtyControl for PortablePty {
    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.master.resize(portable_pty::PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    }
    fn kill(&mut self) {
        let _ = self.killer.kill();
    }
}

fn spawn_portable(cmd: &str, args: &[String], cwd: Option<&str>, cols: u16, rows: u16, env: &[(String, String)]) -> anyhow::Result<SpawnedPty> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    let pair = native_pty_system().openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
    let mut cb = CommandBuilder::new(cmd);
    cb.args(args);
    cb.env("TERM", "xterm-256color");
    cb.env("COLORTERM", "truecolor");
    cb.env("LSERVICE", "1");
    for (k, v) in env {
        cb.env(k, v);
    }
    if let Some(d) = cwd.filter(|d| std::path::Path::new(d).is_dir()) {
        cb.cwd(d);
    } else if let Some(h) = crate::platform::interactive_home() {
        cb.cwd(h);
    }
    let mut child = pair.slave.spawn_command(cb)?;
    drop(pair.slave);
    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    let killer = child.clone_killer();
    Ok(SpawnedPty {
        reader,
        writer,
        control: Box::new(PortablePty { master: pair.master, killer }),
        wait: Box::new(move || child.wait().ok().map(|s| s.exit_code() as i32)),
    })
}

pub fn spawn_pty(cmd: &str, args: &[String], cwd: Option<&str>, cols: u16, rows: u16, run_as: RunAs) -> anyhow::Result<SpawnedPty> {
    #[cfg(windows)]
    {
        if crate::platform::windows::is_service_context() && run_as != RunAs::System {
            return crate::platform::windows::spawn_pty_as_user(cmd, args, cwd, cols, rows, run_as == RunAs::Elevated);
        }
        if run_as == RunAs::Elevated && !crate::platform::windows::is_elevated() {
            anyhow::bail!("LService is not running elevated; install it as a service to open elevated terminals");
        }
        return spawn_portable(cmd, args, cwd, cols, rows, &[]);
    }
    #[cfg(unix)]
    {
        let root = nix::unistd::geteuid().is_root();
        match run_as {
            RunAs::System if !root => anyhow::bail!("LService is not running as root"),
            RunAs::Elevated => anyhow::bail!("use 'system' to open a root shell on this OS"),
            RunAs::User if root => {
                if let Some(u) = crate::platform::interactive_user() {
                    // runuser gives a proper login environment for the desktop user.
                    let mut a = vec!["-l".to_string(), u, "-s".into(), cmd.to_string()];
                    if !args.is_empty() {
                        a.push("--".into());
                        a.extend(args.iter().filter(|x| *x != "-l").cloned());
                    }
                    return spawn_portable("runuser", &a, cwd, cols, rows, &[]);
                }
                spawn_portable(cmd, args, cwd, cols, rows, &[])
            }
            _ => spawn_portable(cmd, args, cwd, cols, rows, &[]),
        }
    }
}

struct Inner {
    buf: VecDeque<u8>,
    cap: usize,
    tx: broadcast::Sender<Bytes>,
    exited: Option<i32>,
    title: String,
    attached: usize,
    last_detach: Instant,
}

pub struct Session {
    pub id: String,
    pub profile: String,
    pub run_as: RunAs,
    pub created: i64,
    inner: Mutex<Inner>,
    writer: Mutex<Box<dyn Write + Send>>,
    control: Mutex<Box<dyn PtyControl>>,
    size: Mutex<(u16, u16)>,
}

#[derive(Serialize)]
pub struct SessionInfo {
    pub id: String,
    pub profile: String,
    pub title: String,
    pub run_as: RunAs,
    pub created: i64,
    pub attached: usize,
    pub exited: Option<i32>,
    pub cols: u16,
    pub rows: u16,
}

impl Session {
    fn info(&self) -> SessionInfo {
        let i = self.inner.lock();
        let (cols, rows) = *self.size.lock();
        SessionInfo {
            id: self.id.clone(),
            profile: self.profile.clone(),
            title: i.title.clone(),
            run_as: self.run_as,
            created: self.created,
            attached: i.attached,
            exited: i.exited,
            cols,
            rows,
        }
    }
    pub fn write(&self, data: &[u8]) {
        let _ = self.writer.lock().write_all(data);
    }
    pub fn resize(&self, cols: u16, rows: u16) {
        let cols = cols.clamp(2, 1000);
        let rows = rows.clamp(2, 500);
        *self.size.lock() = (cols, rows);
        self.control.lock().resize(cols, rows);
    }
    pub fn kill(&self) {
        self.control.lock().kill();
    }
}

pub struct Terminals {
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    scrollback: usize,
}

impl Terminals {
    pub fn new(scrollback: usize) -> Self {
        Self { sessions: Mutex::new(HashMap::new()), scrollback: scrollback.max(64 * 1024) }
    }
    pub fn count(&self) -> usize {
        self.sessions.lock().len()
    }
    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().get(id).cloned()
    }
    pub fn list(&self) -> Vec<SessionInfo> {
        let mut v: Vec<_> = self.sessions.lock().values().map(|s| s.info()).collect();
        v.sort_by_key(|s| s.created);
        v
    }

    pub fn create(&self, profile: &Profile, run_as: RunAs, cwd: Option<&str>, cols: u16, rows: u16, initial: Option<String>) -> anyhow::Result<Arc<Session>> {
        let sp = spawn_pty(&profile.command, &profile.args, cwd, cols, rows, run_as)?;
        let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        let (tx, _) = broadcast::channel(512);
        let sess = Arc::new(Session {
            id: id.clone(),
            profile: profile.id.clone(),
            run_as,
            created: crate::db::now(),
            inner: Mutex::new(Inner {
                buf: VecDeque::with_capacity(64 * 1024),
                cap: self.scrollback,
                tx,
                exited: None,
                title: profile.name.clone(),
                attached: 0,
                last_detach: Instant::now(),
            }),
            writer: Mutex::new(sp.writer),
            control: Mutex::new(sp.control),
            size: Mutex::new((cols, rows)),
        });
        let s2 = sess.clone();
        let mut reader = sp.reader;
        let wait = sp.wait;
        std::thread::Builder::new().name(format!("pty-{id}")).spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = &buf[..n];
                        let mut i = s2.inner.lock();
                        if let Some(t) = osc_title(chunk) {
                            i.title = t;
                        }
                        i.buf.extend(chunk);
                        let over = i.buf.len().saturating_sub(i.cap);
                        if over > 0 {
                            i.buf.drain(..over);
                        }
                        let _ = i.tx.send(Bytes::copy_from_slice(chunk));
                    }
                }
            }
            let code = wait();
            let mut i = s2.inner.lock();
            i.exited = Some(code.unwrap_or(-1));
            let _ = i.tx.send(Bytes::new()); // empty = exit marker
        })?;
        if let Some(cmd) = initial.filter(|c| !c.is_empty()) {
            let s3 = sess.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(400));
                s3.write(cmd.as_bytes());
                s3.write(if cfg!(windows) { b"\r" } else { b"\n" });
            });
        }
        self.sessions.lock().insert(id, sess.clone());
        Ok(sess)
    }

    pub fn remove(&self, id: &str) -> bool {
        if let Some(s) = self.sessions.lock().remove(id) {
            s.kill();
            return true;
        }
        false
    }

    pub fn reap_idle(&self, idle_min: u64) {
        let mut dead = vec![];
        for (id, s) in self.sessions.lock().iter() {
            let i = s.inner.lock();
            let idle = i.attached == 0 && idle_min > 0 && i.last_detach.elapsed().as_secs() > idle_min * 60;
            let exited_long = i.exited.is_some() && i.attached == 0 && i.last_detach.elapsed().as_secs() > 600;
            if idle || exited_long {
                dead.push(id.clone());
            }
        }
        for id in dead {
            self.remove(&id);
        }
    }
}

/// Extract an OSC 0/2 window title from a chunk of terminal output.
fn osc_title(chunk: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(chunk).ok()?;
    for pfx in ["\x1b]0;", "\x1b]2;"] {
        if let Some(start) = s.rfind(pfx) {
            let rest = &s[start + 4..];
            let end = rest.find(['\x07', '\x1b'])?;
            let t = rest[..end].trim();
            if !t.is_empty() {
                return Some(t.chars().take(80).collect());
            }
        }
    }
    None
}

// ---------------- HTTP ----------------

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/term/profiles", get(profiles))
        .route("/api/term", get(list).post(create))
        .route("/api/term/{id}", axum::routing::delete(remove).patch(rename))
        .route("/api/term/{id}/ws", get(attach))
}

async fn profiles(State(st): State<Shared>) -> Json<Value> {
    let cfg = st.config.read().terminal.clone();
    let p = detect_profiles(&cfg.custom_profiles);
    Json(json!({ "profiles": p, "default": if cfg.default_profile.is_empty() { p.first().map(|x| x.id.clone()).unwrap_or_default() } else { cfg.default_profile } }))
}

async fn list(State(st): State<Shared>) -> Json<Value> {
    Json(json!(st.terminals.list()))
}

#[derive(Deserialize)]
struct CreateReq {
    profile: Option<String>,
    #[serde(default)]
    run_as: RunAs,
    cwd: Option<String>,
    #[serde(default = "d_cols")]
    cols: u16,
    #[serde(default = "d_rows")]
    rows: u16,
    command: Option<String>,
}
fn d_cols() -> u16 {
    100
}
fn d_rows() -> u16 {
    30
}

async fn create(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<CreateReq>) -> ApiResult<Json<Value>> {
    if r.run_as != RunAs::User && !ctx.stepped_up() {
        return Err(stepup());
    }
    let cfg = st.config.read().terminal.clone();
    let profiles = detect_profiles(&cfg.custom_profiles);
    let want = r.profile.clone().filter(|p| !p.is_empty()).unwrap_or(cfg.default_profile.clone());
    let p = profiles.iter().find(|p| p.id == want).or(profiles.first()).ok_or_else(|| bad("no shells found"))?.clone();
    let st2 = st.clone();
    let s = tokio::task::spawn_blocking(move || st2.terminals.create(&p, r.run_as, r.cwd.as_deref(), r.cols, r.rows, r.command))
        .await
        .map_err(|e| bad(e.to_string()))?
        .map_err(|e| bad(e.to_string()))?;
    st.db.audit(&ctx.ip, "terminal_open", &format!("{} as {:?}", s.profile, s.run_as));
    Ok(Json(serde_json::to_value(s.info())?))
}

async fn remove(State(st): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !st.terminals.remove(&id) {
        return Err(not_found("no such terminal"));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct Rename {
    title: String,
}

async fn rename(State(st): State<Shared>, Path(id): Path<String>, Json(r): Json<Rename>) -> ApiResult<Json<Value>> {
    let s = st.terminals.get(&id).ok_or_else(|| not_found("no such terminal"))?;
    s.inner.lock().title = r.title.chars().take(80).collect();
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum ClientMsg {
    Input { d: String },
    Resize { cols: u16, rows: u16 },
}

async fn attach(State(st): State<Shared>, Path(id): Path<String>, ws: WebSocketUpgrade) -> ApiResult<Response> {
    let s = st.terminals.get(&id).ok_or_else(|| not_found("no such terminal"))?;
    Ok(ws.on_upgrade(move |mut sock| async move {
        let (replay, mut rx, exited) = {
            let mut i = s.inner.lock();
            i.attached += 1;
            let (a, b) = i.buf.as_slices();
            let mut v = Vec::with_capacity(a.len() + b.len());
            v.extend_from_slice(a);
            v.extend_from_slice(b);
            (v, i.tx.subscribe(), i.exited)
        };
        let info = serde_json::to_string(&s.info()).unwrap_or_default();
        let _ = sock.send(Message::Text(format!(r#"{{"t":"info","info":{info}}}"#).into())).await;
        if !replay.is_empty() {
            let _ = sock.send(Message::Binary(replay.into())).await;
        }
        if let Some(code) = exited {
            let _ = sock.send(Message::Text(json!({ "t": "exit", "code": code }).to_string().into())).await;
        }
        loop {
            tokio::select! {
                out = rx.recv() => match out {
                    Ok(b) if b.is_empty() => {
                        let code = s.inner.lock().exited;
                        let _ = sock.send(Message::Text(json!({ "t": "exit", "code": code }).to_string().into())).await;
                    }
                    Ok(b) => if sock.send(Message::Binary(b)).await.is_err() { break },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
                m = sock.recv() => match m {
                    Some(Ok(Message::Binary(b))) => s.write(&b),
                    Some(Ok(Message::Text(t))) => match serde_json::from_str::<ClientMsg>(&t) {
                        Ok(ClientMsg::Input { d }) => s.write(d.as_bytes()),
                        Ok(ClientMsg::Resize { cols, rows }) => s.resize(cols, rows),
                        Err(_) => {}
                    },
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                },
            }
        }
        let mut i = s.inner.lock();
        i.attached = i.attached.saturating_sub(1);
        i.last_detach = Instant::now();
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_parse() {
        assert_eq!(osc_title(b"\x1b]0;user@host: ~\x07$ ").as_deref(), Some("user@host: ~"));
        assert_eq!(osc_title(b"plain"), None);
    }

    #[cfg(unix)]
    #[test]
    fn pty_roundtrip_and_replay() {
        let t = Terminals::new(64 * 1024);
        let p = Profile { id: "sh".into(), name: "sh".into(), command: "/bin/sh".into(), args: vec![], icon: String::new() };
        let s = t.create(&p, RunAs::User, Some("/"), 80, 24, None).unwrap();
        s.write(b"echo lservice-$((40+2))\n");
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let buf: Vec<u8> = s.inner.lock().buf.iter().copied().collect();
            if String::from_utf8_lossy(&buf).contains("lservice-42") {
                break;
            }
            assert!(Instant::now() < deadline, "no output: {}", String::from_utf8_lossy(&buf));
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        s.resize(120, 40);
        assert_eq!(s.info().cols, 120);
        assert!(t.remove(&s.id));
    }
}
