//! Remote desktop.
//!
//! [`DesktopHub`] owns one backend per desktop session. A backend is either the engine running
//! in this process ([`engine::Desktop`]) or a helper process started inside the session and
//! driven over [`ipc`] (Windows service → user session; Linux root daemon → the user's X
//! session). Viewers connect over a WebSocket and get the same protocol either way.
pub mod audio;
pub mod capture;
pub mod clipboard;
pub mod display_mode;
pub mod encode;
pub mod engine;
pub mod input;
pub mod ipc;
pub mod keymap;
pub mod indicator;
pub mod privacy;
pub mod proto;
pub mod rtc;
pub mod sessions;

use crate::api::{bad, ApiResult};
use crate::auth::Ctx;
use crate::events::Events;
use crate::state::Shared;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use capture::{DisplayInfo, Target};
use engine::{Desktop, ViewerParams};
use ipc::{Hello, Reply, Req};
use once_cell::sync::Lazy;
use parking_lot::{Mutex, RwLock};
use proto::OutMsg;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot};

static SESSION_EVENTS: Lazy<broadcast::Sender<String>> = Lazy::new(|| broadcast::channel(32).0);

/// Session events ("logon", "logoff", "lock", "unlock", "connect", "disconnect") for action triggers.
pub fn session_events() -> broadcast::Receiver<String> {
    SESSION_EVENTS.subscribe()
}

pub fn fake_desktop() -> bool {
    fake()
}

fn fake() -> bool {
    std::env::var("LSERVICE_FAKE_DESKTOP").map(|v| v == "1").unwrap_or(false)
}

// ---------------- backends ----------------

pub enum Backend {
    Local(Arc<Desktop>),
    Remote(Arc<Remote>),
}

impl Backend {
    fn open_viewer(&self, params: ViewerParams, out: mpsc::Sender<OutMsg>) -> anyhow::Result<u64> {
        match self {
            Backend::Local(d) => Ok(d.open_viewer(params, out)),
            Backend::Remote(r) => r.open_viewer(params, out),
        }
    }
    fn client_msg(&self, vid: u64, text: &str) {
        match self {
            Backend::Local(d) => d.client_msg(vid, text),
            Backend::Remote(r) => r.send(ipc::CLIENT, vid, text.as_bytes()),
        }
    }
    fn close_viewer(&self, vid: u64) {
        match self {
            Backend::Local(d) => d.close_viewer(vid),
            Backend::Remote(r) => {
                r.viewers.lock().remove(&vid);
                r.send(ipc::CLOSE, vid, &[]);
                *r.idle_since.lock() = Some(Instant::now());
            }
        }
    }
    fn alive(&self) -> bool {
        match self {
            Backend::Local(_) => true,
            Backend::Remote(r) => r.alive.load(Ordering::Relaxed),
        }
    }
    fn viewer_count(&self) -> usize {
        match self {
            Backend::Local(d) => d.viewer_count(),
            Backend::Remote(r) => r.viewers.lock().len(),
        }
    }
    fn shutdown(&self) {
        match self {
            Backend::Local(d) => d.shutdown(),
            Backend::Remote(r) => r.shutdown(),
        }
    }
    fn displays(&self) -> Vec<DisplayInfo> {
        match self {
            Backend::Local(d) => d.displays(),
            Backend::Remote(r) => r.hello.read().displays.clone(),
        }
    }
    fn codecs(&self) -> Vec<proto::Codec> {
        match self {
            Backend::Local(d) => d.codecs.clone(),
            Backend::Remote(r) => r.hello.read().codecs.clone(),
        }
    }
    async fn request(&self, req: Req) -> anyhow::Result<Value> {
        match self {
            Backend::Local(d) => {
                match req {
                    Req::Combo { s } => d.inject_combo(&s).await?,
                    Req::Text { s } => d.inject_text(&s).await?,
                    Req::Mouse { x, y, display, button, action } => d.inject_mouse(x, y, display, &button, &action).await?,
                    Req::Displays => return Ok(json!(d.displays())),
                    Req::Ping => {}
                }
                Ok(Value::Null)
            }
            Backend::Remote(r) => r.request(req).await,
        }
    }
}

enum HelperChild {
    Std(std::process::Child),
    #[cfg(windows)]
    Win(crate::platform::windows::SessionProcess),
}

impl HelperChild {
    fn kill(&mut self) {
        match self {
            HelperChild::Std(c) => {
                let _ = c.kill();
                let _ = c.wait();
            }
            #[cfg(windows)]
            HelperChild::Win(p) => p.kill(),
        }
    }
}

/// A desktop helper process in another session.
pub struct Remote {
    down: mpsc::UnboundedSender<Vec<u8>>,
    viewers: Mutex<HashMap<u64, mpsc::Sender<OutMsg>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    next: AtomicU64,
    hello: RwLock<Hello>,
    alive: Arc<AtomicBool>,
    child: Mutex<Option<HelperChild>>,
    idle_since: Mutex<Option<Instant>>,
}

impl Remote {
    fn send(&self, tag: u8, vid: u64, data: &[u8]) {
        let _ = self.down.send(ipc::encode(tag, vid, data));
    }
    fn open_viewer(&self, params: ViewerParams, out: mpsc::Sender<OutMsg>) -> anyhow::Result<u64> {
        if !self.alive.load(Ordering::Relaxed) {
            anyhow::bail!("desktop helper is not running");
        }
        let vid = self.next.fetch_add(1, Ordering::Relaxed);
        self.viewers.lock().insert(vid, out);
        *self.idle_since.lock() = None;
        self.send(ipc::OPEN, vid, &serde_json::to_vec(&params)?);
        Ok(vid)
    }
    async fn request(&self, req: Req) -> anyhow::Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        self.send(ipc::REQ, id, &serde_json::to_vec(&req)?);
        let r = tokio::time::timeout(Duration::from_secs(30), rx).await.map_err(|_| anyhow::anyhow!("desktop helper did not answer"))??;
        if r.ok {
            Ok(r.data)
        } else {
            anyhow::bail!(r.error.unwrap_or_else(|| "failed".into()))
        }
    }
    fn shutdown(&self) {
        self.send(ipc::SHUTDOWN, 0, &[]);
        let child = self.child.lock().take();
        if let Some(mut c) = child {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                c.kill();
            });
        }
        self.alive.store(false, Ordering::Relaxed);
    }

    async fn reader(self: Arc<Self>, mut up: impl tokio::io::AsyncRead + Unpin) {
        loop {
            let f = match ipc::read_frame_async(&mut up).await {
                Ok(f) => f,
                Err(e) => {
                    tracing::info!("desktop helper disconnected: {e}");
                    break;
                }
            };
            match f.tag {
                ipc::OUT_BIN | ipc::OUT_TEXT => {
                    let tx = self.viewers.lock().get(&f.vid).cloned();
                    if let Some(tx) = tx {
                        let m = if f.tag == ipc::OUT_BIN { OutMsg::Bin(f.data) } else { OutMsg::Text(String::from_utf8_lossy(&f.data).into_owned()) };
                        // bounded wait so one stuck viewer cannot stall the others for long
                        let _ = tokio::time::timeout(Duration::from_secs(2), tx.send(m)).await;
                    }
                }
                ipc::OUT_CLOSE => {
                    if let Some(tx) = self.viewers.lock().remove(&f.vid) {
                        let _ = tx.try_send(OutMsg::Close(String::from_utf8_lossy(&f.data).into_owned()));
                    }
                }
                ipc::REPLY => {
                    if let Some(tx) = self.pending.lock().remove(&f.vid) {
                        let _ = tx.send(serde_json::from_slice(&f.data).unwrap_or_default());
                    }
                }
                ipc::HELLO => {
                    if let Ok(h) = serde_json::from_slice::<Hello>(&f.data) {
                        *self.hello.write() = h;
                    }
                }
                _ => {}
            }
        }
        self.alive.store(false, Ordering::Relaxed);
        for (_, tx) in self.viewers.lock().drain() {
            let _ = tx.try_send(OutMsg::Close("desktop helper exited".into()));
        }
        self.pending.lock().clear();
    }
}

/// Start a helper for `session` and wait for its hello.
async fn spawn_remote(session: &sessions::SessionInfo) -> anyhow::Result<Arc<Remote>> {
    let token = crate::auth::random_token(24);
    let exe = std::env::current_exe()?;
    #[cfg(unix)]
    let (down_l, up_l, base, dir) = {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lservice-{}", &token[..12]));
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        #[cfg(target_os = "linux")]
        if let Some(u) = session.user.as_deref().and_then(crate::platform::linux::user_by_name) {
            let _ = nix::unistd::chown(&dir, Some(nix::unistd::Uid::from_raw(u.uid)), Some(nix::unistd::Gid::from_raw(u.gid)));
        }
        let base = dir.join("desk");
        let down = tokio::net::UnixListener::bind(base.with_extension("down"))?;
        let up = tokio::net::UnixListener::bind(base.with_extension("up"))?;
        (down, up, base.to_string_lossy().into_owned(), dir)
    };
    #[cfg(windows)]
    let (base, down_s, up_s) = {
        use tokio::net::windows::named_pipe::ServerOptions;
        let base = format!(r"\\.\pipe\lservice-desk-{}", &token[..16]);
        let down = ServerOptions::new().first_pipe_instance(true).create(format!("{base}.down"))?;
        let up = ServerOptions::new().first_pipe_instance(true).create(format!("{base}.up"))?;
        (base, down, up)
    };

    let args = vec!["desktop-helper".to_string(), "--pipe".to_string(), base.clone()];
    let mut env: Vec<(String, String)> = vec![("LSERVICE_HELPER_TOKEN".into(), token.clone())];
    if let Ok(d) = std::env::var("LSERVICE_DATA") {
        env.push(("LSERVICE_DATA".into(), d));
    }
    let child = {
        #[cfg(windows)]
        {
            let id: u32 = session.id.parse()?;
            HelperChild::Win(crate::platform::windows::spawn_in_session(id, &exe, &args, &env)?)
        }
        #[cfg(not(windows))]
        {
            let mut c = std::process::Command::new(&exe);
            c.args(&args).envs(env.iter().cloned()).stdin(std::process::Stdio::null());
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::process::CommandExt;
                c.env("DISPLAY", &session.id);
                if let Some(x) = crate::platform::linux::x_sessions().into_iter().find(|s| s.id == session.id).and_then(|s| s.xauthority) {
                    c.env("XAUTHORITY", x);
                }
                if crate::platform::linux::is_root() {
                    if let Some(u) = session.user.as_deref().and_then(crate::platform::linux::user_by_name) {
                        c.uid(u.uid).gid(u.gid);
                        c.env("HOME", &u.home).env("USER", &u.name).env("LOGNAME", &u.name);
                        let run = format!("/run/user/{}", u.uid);
                        if std::path::Path::new(&run).exists() {
                            c.env("XDG_RUNTIME_DIR", &run).env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={run}/bus"));
                        }
                    }
                }
            }
            HelperChild::Std(c.spawn()?)
        }
    };

    let connect = async {
        #[cfg(unix)]
        {
            let (down, _) = down_l.accept().await?;
            let (up, _) = up_l.accept().await?;
            let _ = std::fs::remove_dir_all(&dir);
            anyhow::Ok((down, up))
        }
        #[cfg(windows)]
        {
            down_s.connect().await?;
            up_s.connect().await?;
            anyhow::Ok((down_s, up_s))
        }
    };
    let mut child = Some(child);
    let (down, mut up) = match tokio::time::timeout(Duration::from_secs(20), connect).await {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => {
            child.take().unwrap().kill();
            return Err(e);
        }
        Err(_) => {
            child.take().unwrap().kill();
            anyhow::bail!("desktop helper did not start");
        }
    };
    // first frame: hello with the token (or an error)
    let f = tokio::time::timeout(Duration::from_secs(20), ipc::read_frame_async(&mut up)).await;
    let hello: Hello = match f {
        Ok(Ok(f)) if f.tag == ipc::HELLO => {
            let v: Value = serde_json::from_slice(&f.data)?;
            if v.get("token").and_then(|t| t.as_str()) != Some(token.as_str()) {
                child.take().unwrap().kill();
                anyhow::bail!("desktop helper failed authentication");
            }
            serde_json::from_value(v)?
        }
        Ok(Ok(f)) if f.tag == ipc::OUT_CLOSE => {
            child.take().unwrap().kill();
            anyhow::bail!("{}", String::from_utf8_lossy(&f.data));
        }
        _ => {
            child.take().unwrap().kill();
            anyhow::bail!("desktop helper did not say hello");
        }
    };
    tracing::info!("desktop helper for session {} ready (pid {}, {} display(s))", session.id, hello.pid, hello.displays.len());
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let r = Arc::new(Remote {
        down: tx,
        viewers: Mutex::new(HashMap::new()),
        pending: Mutex::new(HashMap::new()),
        next: AtomicU64::new(1),
        hello: RwLock::new(hello),
        alive: Arc::new(AtomicBool::new(true)),
        child: Mutex::new(child),
        idle_since: Mutex::new(Some(Instant::now())),
    });
    let alive = r.alive.clone();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let mut down = down;
        while let Some(b) = rx.recv().await {
            if down.write_all(&b).await.is_err() {
                break;
            }
        }
        alive.store(false, Ordering::Relaxed);
    });
    tokio::spawn(r.clone().reader(up));
    Ok(r)
}

/// How a session's desktop is reached from this process.
enum Mode {
    Local(Target),
    Helper,
}

fn mode_for(#[allow(unused_variables)] s: &sessions::SessionInfo) -> Mode {
    if fake() {
        return Mode::Local(Target::default());
    }
    if std::env::var("LSERVICE_FORCE_HELPER").map(|v| v == "1").unwrap_or(false) {
        return Mode::Helper;
    }
    #[cfg(windows)]
    {
        if crate::platform::windows::is_service_context() {
            return Mode::Helper;
        }
        return Mode::Local(Target::default());
    }
    #[cfg(target_os = "linux")]
    {
        let x = crate::platform::linux::x_sessions().into_iter().find(|x| x.id == s.id);
        let own_uid = nix::unistd::getuid().as_raw();
        let other_user = s.user.as_deref().and_then(crate::platform::linux::user_by_name).map(|u| u.uid != own_uid).unwrap_or(false);
        if crate::platform::linux::is_root() && other_user {
            return Mode::Helper;
        }
        return Mode::Local(Target { display: Some(s.id.clone()), xauthority: x.and_then(|x| x.xauthority) });
    }
    #[allow(unreachable_code)]
    {
        let _ = s;
        Mode::Local(Target::default())
    }
}

// ---------------- hub ----------------

pub struct DesktopHub {
    events: Events,
    backends: tokio::sync::Mutex<HashMap<String, Arc<Backend>>>,
    snapshot: Mutex<Vec<Arc<Backend>>>,
    viewers: AtomicUsize,
    stop: AtomicBool,
}

impl DesktopHub {
    pub fn new(events: Events) -> Self {
        Self { events, backends: tokio::sync::Mutex::new(HashMap::new()), snapshot: Mutex::new(vec![]), viewers: AtomicUsize::new(0), stop: AtomicBool::new(false) }
    }

    pub fn viewer_count(&self) -> usize {
        self.viewers.load(Ordering::Relaxed)
    }

    pub fn sessions(&self) -> Vec<sessions::SessionInfo> {
        if fake() {
            return vec![sessions::SessionInfo {
                id: "console".into(),
                user: crate::platform::interactive_user(),
                kind: "test".into(),
                state: "active".into(),
                attachable: true,
                can_bring_to_console: false,
                default: true,
            }];
        }
        sessions::list()
    }

    /// The backend for a session (default session when `None`), started on demand.
    pub async fn backend(&self, session: Option<&str>) -> anyhow::Result<Arc<Backend>> {
        let list = tokio::task::spawn_blocking({
            let fake = fake();
            move || if fake { vec![] } else { sessions::list() }
        })
        .await?;
        let list = if list.is_empty() { self.sessions() } else { list };
        let info = match session.filter(|s| !s.is_empty()) {
            Some(id) => list.iter().find(|s| s.id == id).cloned().ok_or_else(|| anyhow::anyhow!("session {id} not found"))?,
            None => list
                .iter()
                .find(|s| s.default)
                .or_else(|| list.iter().find(|s| s.attachable))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("no graphical session found on this PC (log in at the PC, or start a virtual display in Settings → Desktop)"))?,
        };
        if !info.attachable {
            anyhow::bail!("session {} is disconnected; bring it to the console first", info.id);
        }
        let mut map = self.backends.lock().await;
        if let Some(b) = map.get(&info.id) {
            if b.alive() {
                return Ok(b.clone());
            }
            map.remove(&info.id);
        }
        let b = match mode_for(&info) {
            Mode::Local(t) => {
                let d = tokio::task::spawn_blocking(move || Desktop::new(t)).await??;
                Arc::new(Backend::Local(d))
            }
            Mode::Helper => Arc::new(Backend::Remote(spawn_remote(&info).await?)),
        };
        map.insert(info.id.clone(), b.clone());
        *self.snapshot.lock() = map.values().cloned().collect();
        Ok(b)
    }

    pub fn start(&self, st: Shared) {
        let st2 = st.clone();
        tokio::spawn(async move {
            let mut prev: Option<Vec<sessions::SessionInfo>> = None;
            let mut tick = tokio::time::interval(Duration::from_secs(3));
            loop {
                tick.tick().await;
                let hub = &st2.desktop;
                if hub.stop.load(Ordering::Relaxed) {
                    break;
                }
                let now = match tokio::task::spawn_blocking(sessions::list).await {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if let Some(p) = &prev {
                    for e in sessions::diff_events(p, &now) {
                        tracing::info!("session event: {e}");
                        let _ = SESSION_EVENTS.send(e);
                    }
                    if *p != now {
                        hub.events.emit("desktop_sessions", &now);
                    }
                }
                prev = Some(now);
                // stop helpers nobody has used for a while
                let mut map = hub.backends.lock().await;
                let before = map.len();
                map.retain(|_, b| {
                    if !b.alive() {
                        return false;
                    }
                    if let Backend::Remote(r) = &**b {
                        let idle = r.viewers.lock().is_empty() && r.idle_since.lock().map(|t| t.elapsed() > Duration::from_secs(120)).unwrap_or(false);
                        if idle {
                            r.shutdown();
                            return false;
                        }
                    }
                    true
                });
                if map.len() != before {
                    *hub.snapshot.lock() = map.values().cloned().collect();
                }
            }
        });
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        for b in self.snapshot.lock().drain(..) {
            b.shutdown();
        }
    }

    pub async fn inject_combo(&self, combo: &str) -> anyhow::Result<()> {
        self.backend(None).await?.request(Req::Combo { s: combo.into() }).await.map(|_| ())
    }
    pub async fn inject_text(&self, text: &str) -> anyhow::Result<()> {
        self.backend(None).await?.request(Req::Text { s: text.into() }).await.map(|_| ())
    }
    pub async fn inject_mouse(&self, x: i32, y: i32, display: Option<usize>, button: &str, action: &str) -> anyhow::Result<()> {
        self.backend(None).await?.request(Req::Mouse { x, y, display, button: button.into(), action: action.into() }).await.map(|_| ())
    }
    /// Show a notification to whoever sits at the PC.
    pub async fn notify_on_pc(&self, title: &str, body: &str) {
        let (t, b) = (title.to_string(), body.to_string());
        match tokio::task::spawn_blocking(move || crate::platform::notify(&t, &b)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("notification on PC failed: {e}"),
            Err(e) => tracing::warn!("notification on PC failed: {e}"),
        }
    }
}

// ---------------- helper process ----------------

/// Entry point of `lservice desktop-helper --pipe <base>`.
pub fn helper_main(base: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let token = std::env::var("LSERVICE_HELPER_TOKEN").unwrap_or_default();
    std::env::remove_var("LSERVICE_HELPER_TOKEN");
    #[cfg(unix)]
    let (mut down, up): (Box<dyn std::io::Read + Send>, Box<dyn Write + Send>) = {
        let d = std::os::unix::net::UnixStream::connect(format!("{base}.down"))?;
        let u = std::os::unix::net::UnixStream::connect(format!("{base}.up"))?;
        (Box::new(d), Box::new(u))
    };
    #[cfg(windows)]
    let (mut down, up): (Box<dyn std::io::Read + Send>, Box<dyn Write + Send>) = {
        let open = |name: String, write: bool| -> anyhow::Result<std::fs::File> {
            for _ in 0..50 {
                match std::fs::OpenOptions::new().read(!write).write(write).open(&name) {
                    Ok(f) => return Ok(f),
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
            anyhow::bail!("cannot open {name}")
        };
        (Box::new(open(format!("{base}.down"), false)?), Box::new(open(format!("{base}.up"), true)?))
    };
    let up = Arc::new(Mutex::new(std::io::BufWriter::with_capacity(256 << 10, up)));
    let write = {
        let up = up.clone();
        move |tag: u8, vid: u64, data: &[u8]| -> bool {
            let mut w = up.lock();
            ipc::write_frame(&mut *w, tag, vid, data).is_ok()
        }
    };

    #[cfg(windows)]
    crate::platform::windows::attach_input_desktop();
    let target = Target { display: std::env::var("DISPLAY").ok(), xauthority: std::env::var("XAUTHORITY").ok() };
    let desk = match Desktop::new(target) {
        Ok(d) => d,
        Err(e) => {
            write(ipc::OUT_CLOSE, 0, format!("cannot open the desktop: {e}").as_bytes());
            return Err(e);
        }
    };
    let mut hello = serde_json::to_value(Hello { pid: std::process::id(), displays: desk.displays(), codecs: desk.codecs.clone(), version: env!("CARGO_PKG_VERSION").into() })?;
    hello["token"] = json!(token);
    write(ipc::HELLO, 0, &serde_json::to_vec(&hello)?);

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let map: Arc<Mutex<HashMap<u64, u64>>> = Arc::default();
    loop {
        let f = match ipc::read_frame(&mut down) {
            Ok(f) => f,
            Err(_) => break,
        };
        match f.tag {
            ipc::OPEN => {
                let params: ViewerParams = serde_json::from_slice(&f.data).unwrap_or_default();
                let (tx, mut rx) = mpsc::channel::<OutMsg>(16);
                let local = desk.open_viewer(params, tx);
                map.lock().insert(f.vid, local);
                let write = write.clone();
                let hub_vid = f.vid;
                std::thread::spawn(move || {
                    while let Some(m) = rx.blocking_recv() {
                        let ok = match m {
                            OutMsg::Bin(b) => write(ipc::OUT_BIN, hub_vid, &b),
                            OutMsg::Text(t) => write(ipc::OUT_TEXT, hub_vid, t.as_bytes()),
                            OutMsg::Close(r) => {
                                write(ipc::OUT_CLOSE, hub_vid, r.as_bytes());
                                break;
                            }
                        };
                        if !ok {
                            break;
                        }
                    }
                });
            }
            ipc::CLIENT => {
                if let Some(l) = map.lock().get(&f.vid).copied() {
                    desk.client_msg(l, &String::from_utf8_lossy(&f.data));
                }
            }
            ipc::CLOSE => {
                if let Some(l) = map.lock().remove(&f.vid) {
                    desk.close_viewer(l);
                }
            }
            ipc::REQ => {
                let d = desk.clone();
                let write = write.clone();
                rt.spawn(async move {
                    let reply = match serde_json::from_slice::<Req>(&f.data) {
                        Ok(req) => match Backend::Local(d).request(req).await {
                            Ok(data) => Reply { ok: true, error: None, data },
                            Err(e) => Reply { ok: false, error: Some(e.to_string()), data: Value::Null },
                        },
                        Err(e) => Reply { ok: false, error: Some(e.to_string()), data: Value::Null },
                    };
                    write(ipc::REPLY, f.vid, &serde_json::to_vec(&reply).unwrap_or_default());
                });
            }
            ipc::SHUTDOWN => break,
            _ => {}
        }
    }
    desk.shutdown();
    rt.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}

// ---------------- HTTP ----------------

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/desktop/sessions", get(list_sessions))
        .route("/api/desktop/sessions/{id}/to-console", post(to_console))
        .route("/api/desktop/displays", get(displays))
        .route("/api/desktop/drop-dir", get(drop_dir))
        .route("/api/desktop/ws", get(ws))
}

#[derive(Deserialize, Default)]
struct SessQ {
    #[serde(default)]
    session: Option<String>,
    /// JSON-encoded ViewerParams.
    #[serde(default)]
    p: Option<String>,
}

async fn list_sessions(State(st): State<Shared>) -> ApiResult<Json<Value>> {
    let st2 = st.clone();
    let s = tokio::task::spawn_blocking(move || st2.desktop.sessions()).await?;
    Ok(Json(json!({ "sessions": s, "caps": crate::platform::caps() })))
}

async fn to_console(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || sessions::bring_to_console(&id2)).await??;
    st.db.audit(&ctx.ip, "desktop", &format!("session {id} brought to console"));
    Ok(Json(json!({ "ok": true })))
}

async fn displays(State(st): State<Shared>, Query(q): Query<SessQ>) -> ApiResult<Json<Value>> {
    let b = st.desktop.backend(q.session.as_deref()).await.map_err(|e| bad(e.to_string()))?;
    let d = match &*b {
        Backend::Remote(_) => serde_json::from_value(b.request(Req::Displays).await?).unwrap_or_else(|_| b.displays()),
        Backend::Local(_) => b.displays(),
    };
    Ok(Json(json!({ "displays": d, "codecs": b.codecs() })))
}

async fn drop_dir() -> ApiResult<Json<Value>> {
    let home = crate::platform::interactive_home().or_else(dirs::home_dir).ok_or_else(|| bad("no home folder"))?;
    let desk = home.join("Desktop");
    let dir = if desk.is_dir() { desk } else { home };
    Ok(Json(json!({ "path": dir })))
}

async fn ws(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Query(q): Query<SessQ>, up: WebSocketUpgrade) -> Response {
    let mut params: ViewerParams = q.p.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or_default();
    params.max_fps = st.config.read().desktop.max_fps;
    params.indicator = st.config.read().desktop.privacy_indicator;
    up.max_message_size(8 << 20).on_upgrade(move |socket| viewer(st, ctx, q.session, params, socket))
}

async fn viewer(st: Shared, ctx: Ctx, session: Option<String>, params: ViewerParams, mut socket: WebSocket) {
    let backend = match st.desktop.backend(session.as_deref()).await {
        Ok(b) => b,
        Err(e) => {
            let _ = socket.send(Message::Text(json!({ "t": "fatal", "error": e.to_string() }).to_string().into())).await;
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    let (tx, mut rx) = mpsc::channel::<OutMsg>(24);
    let vid = match backend.open_viewer(params, tx) {
        Ok(v) => v,
        Err(e) => {
            let _ = socket.send(Message::Text(json!({ "t": "fatal", "error": e.to_string() }).to_string().into())).await;
            return;
        }
    };
    st.desktop.viewers.fetch_add(1, Ordering::Relaxed);
    st.db.audit(&ctx.ip, "desktop", &format!("viewer connected to session {}", session.as_deref().unwrap_or("default")));
    st.events.emit("desktop_viewers", json!({ "count": st.desktop.viewer_count() }));
    let transport = st.config.read().desktop.transport.clone();
    let _ = socket.send(Message::Text(json!({ "t": "hello", "session": session, "caps": crate::platform::caps(), "transport": transport }).to_string().into())).await;
    // WebRTC media transport (see rtc.rs); the socket stays the control channel
    let (rtc_tx, mut rtc_rx) = mpsc::channel::<rtc::Event>(8);
    #[cfg(feature = "webrtc")]
    let mut rtc: Option<rtc::Rtc> = None;
    #[cfg(not(feature = "webrtc"))]
    let _ = &rtc_tx;
    loop {
        tokio::select! {
            e = rtc_rx.recv() => {
                #[cfg(feature = "webrtc")]
                match e {
                    Some(rtc::Event::Up) => {
                        if let Some(r) = rtc.as_mut() {
                            r.up = true;
                            backend.client_msg(vid, r#"{"t":"kf"}"#);
                            let _ = socket.send(Message::Text(json!({ "t": "rtc_up" }).to_string().into())).await;
                        }
                    }
                    Some(rtc::Event::Down(why)) => {
                        if let Some(r) = rtc.take() {
                            r.close().await;
                            backend.client_msg(vid, r#"{"t":"kf"}"#);
                            let _ = socket.send(Message::Text(json!({ "t": "rtc_down", "reason": why }).to_string().into())).await;
                        }
                    }
                    None => {}
                }
                #[cfg(not(feature = "webrtc"))]
                let _ = e;
            }
            m = rx.recv() => match m {
                Some(OutMsg::Bin(b)) => {
                    #[cfg(feature = "webrtc")]
                    if matches!(b.first(), Some(&proto::T_VIDEO) | Some(&proto::T_AUDIO)) {
                        if let Some(r) = rtc.as_mut().filter(|r| r.up) {
                            if let Err(e) = r.send(&b).await {
                                let _ = rtc_tx.send(rtc::Event::Down(e.to_string())).await;
                            }
                            continue;
                        }
                    }
                    if socket.send(Message::Binary(b.into())).await.is_err() { break }
                }
                Some(OutMsg::Text(t)) => if socket.send(Message::Text(t.into())).await.is_err() { break },
                Some(OutMsg::Close(reason)) => {
                    let _ = socket.send(Message::Text(json!({ "t": "closed", "reason": reason }).to_string().into())).await;
                    break;
                }
                None => break,
            },
            r = socket.recv() => match r {
                Some(Ok(Message::Text(t))) => {
                    let t = t.as_str();
                    if t.starts_with(r#"{"t":"rtc_"#) {
                        let reply = rtc_message(t, &st, &rtc_tx, #[cfg(feature = "webrtc")] &mut rtc).await;
                        if let Some(r) = reply {
                            let _ = socket.send(Message::Text(r.to_string().into())).await;
                        }
                        continue;
                    }
                    if t.contains("\"sas\"") && handle_sas_locally() {
                        #[cfg(windows)]
                        if let Err(e) = crate::platform::windows::send_sas() {
                            let _ = socket.send(Message::Text(json!({ "t": "error", "error": format!("Ctrl+Alt+Del: {e}") }).to_string().into())).await;
                        }
                        continue;
                    }
                    backend.client_msg(vid, t);
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            }
        }
    }
    #[cfg(feature = "webrtc")]
    if let Some(r) = rtc.take() {
        r.close().await;
    }
    backend.close_viewer(vid);
    st.desktop.viewers.fetch_sub(1, Ordering::Relaxed);
    st.events.emit("desktop_viewers", json!({ "count": st.desktop.viewer_count() }));
}

/// Handles the WebRTC signalling messages: `rtc_offer` (answered with `rtc_answer`) and
/// `rtc_close`.
async fn rtc_message(
    text: &str,
    st: &Shared,
    events: &mpsc::Sender<rtc::Event>,
    #[cfg(feature = "webrtc")] rtc: &mut Option<rtc::Rtc>,
) -> Option<Value> {
    let m: Value = serde_json::from_str(text).ok()?;
    match m["t"].as_str()? {
        #[cfg(feature = "webrtc")]
        "rtc_offer" => {
            if let Some(old) = rtc.take() {
                old.close().await;
            }
            let sdp = m["sdp"].as_str()?.to_string();
            let bind = st.config.read().bind.clone();
            let tailnet_only = bind.parse::<std::net::IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false) || bind == "localhost";
            match rtc::Rtc::answer(sdp, tailnet_only, events.clone()).await {
                Ok((r, answer)) => {
                    *rtc = Some(r);
                    Some(json!({ "t": "rtc_answer", "sdp": answer }))
                }
                Err(e) => {
                    tracing::warn!("webrtc: {e}");
                    Some(json!({ "t": "rtc_down", "reason": e.to_string() }))
                }
            }
        }
        #[cfg(feature = "webrtc")]
        "rtc_close" => {
            if let Some(r) = rtc.take() {
                r.close().await;
            }
            None
        }
        _ => {
            let _ = (st, events);
            Some(json!({ "t": "rtc_down", "reason": "WebRTC isn't built into this LService" }))
        }
    }
}

/// Ctrl+Alt+Del must come from a service on Windows (SendSAS); elsewhere it is a key combo.
fn handle_sas_locally() -> bool {
    #[cfg(windows)]
    {
        return crate::platform::windows::is_service_context();
    }
    #[allow(unreachable_code)]
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Runs the real helper binary over the IPC with the synthetic desktop.
    #[tokio::test(flavor = "multi_thread")]
    async fn helper_over_ipc() {
        // target/debug/deps/<test> → target/debug/lservice (built by `cargo build`)
        let exe = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("lservice");
        if !exe.exists() {
            eprintln!("skipping: {} not built", exe.display());
            return;
        }
        std::env::set_var("LSERVICE_FAKE_DESKTOP", "1");
        // spawn_remote uses current_exe (the test binary); exercise the protocol by hand instead
        let token = "t0k".to_string();
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("desk");
        let down_l = tokio::net::UnixListener::bind(base.with_extension("down")).unwrap();
        let up_l = tokio::net::UnixListener::bind(base.with_extension("up")).unwrap();
        let mut child = tokio::process::Command::new(&exe)
            .args(["desktop-helper", "--pipe", base.to_str().unwrap()])
            .env("LSERVICE_HELPER_TOKEN", &token)
            .env("LSERVICE_FAKE_DESKTOP", "1")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (mut down, _) = down_l.accept().await.unwrap();
        let (mut up, _) = up_l.accept().await.unwrap();
        let h = ipc::read_frame_async(&mut up).await.unwrap();
        assert_eq!(h.tag, ipc::HELLO);
        let v: Value = serde_json::from_slice(&h.data).unwrap();
        assert_eq!(v["token"], "t0k");
        assert_eq!(v["displays"].as_array().unwrap().len(), 2);
        let p = serde_json::to_vec(&ViewerParams { codecs: "jpeg".into(), ..Default::default() }).unwrap();
        ipc::write_frame_async(&mut down, ipc::OPEN, 5, &p).await.unwrap();
        let mut got_video = false;
        for _ in 0..200 {
            let f = tokio::time::timeout(Duration::from_secs(10), ipc::read_frame_async(&mut up)).await.unwrap().unwrap();
            if f.tag == ipc::OUT_BIN && f.data[0] == proto::T_VIDEO {
                assert_eq!(f.vid, 5);
                got_video = true;
                break;
            }
        }
        assert!(got_video);
        ipc::write_frame_async(&mut down, ipc::REQ, 77, br#"{"op":"ping"}"#).await.unwrap();
        loop {
            let f = ipc::read_frame_async(&mut up).await.unwrap();
            if f.tag == ipc::REPLY {
                assert_eq!(f.vid, 77);
                break;
            }
        }
        ipc::write_frame_async(&mut down, ipc::SHUTDOWN, 0, &[]).await.unwrap();
        let st = tokio::time::timeout(Duration::from_secs(10), child.wait()).await.unwrap().unwrap();
        assert!(st.success());
    }
}
