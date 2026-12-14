//! Action apps: user-defined tiles that run commands, macros and integrations.
pub mod cond;
pub mod model;

use crate::api::{bad, not_found, stepup, ApiResult};
use crate::auth::Ctx;
use crate::db::{now, RunRow};
use crate::events::Events;
use crate::platform::RunAs;
use crate::state::Shared;
use axum::{
    extract::{ws::Message, Path, Query, State, WebSocketUpgrade},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use model::{AppDef, Step};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::broadcast;

pub fn parse_cron(expr: &str) -> Result<cron::Schedule, String> {
    use std::str::FromStr;
    let e = expr.trim();
    let fields = e.split_whitespace().count();
    let full = if fields == 5 { format!("0 {e}") } else { e.to_string() };
    cron::Schedule::from_str(&full).map_err(|e| e.to_string())
}

#[derive(Serialize, Clone)]
pub struct AppSummary {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub color: String,
    pub description: String,
    pub pinned: bool,
    pub has_inputs: bool,
    pub confirm: model::Confirm,
    pub output: String,
    pub schedule: String,
    pub webhook: bool,
    pub error: Option<String>,
    pub file: String,
}

struct Loaded {
    def: Option<AppDef>,
    error: Option<String>,
    file: PathBuf,
    mtime: SystemTime,
}

struct Run {
    row: Mutex<RunRow>,
    tx: broadcast::Sender<Value>,
    cancel: tokio::sync::watch::Sender<bool>,
}

pub struct Actions {
    dir: PathBuf,
    apps: Mutex<HashMap<String, Loaded>>,
    runs: Mutex<HashMap<String, Arc<Run>>>,
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    last_scan: Mutex<Instant>,
    events: Events,
}

impl Actions {
    pub fn new(dir: PathBuf, events: Events) -> Self {
        let a = Self {
            dir,
            apps: Mutex::new(HashMap::new()),
            runs: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
            last_scan: Mutex::new(Instant::now() - Duration::from_secs(60)),
            events,
        };
        a.rescan(true);
        a
    }

    /// Reload changed YAML files (cheap: compares mtimes, at most every 2 s).
    fn rescan(&self, force: bool) {
        {
            let mut l = self.last_scan.lock();
            if !force && l.elapsed() < Duration::from_secs(2) {
                return;
            }
            *l = Instant::now();
        }
        let mut seen = std::collections::HashSet::new();
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        let mut apps = self.apps.lock();
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            if ext != "yaml" && ext != "yml" {
                continue;
            }
            let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
            seen.insert(stem.clone());
            let mtime = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            if apps.get(&stem).map(|l| l.mtime == mtime).unwrap_or(false) {
                continue;
            }
            let res = std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| serde_yaml::from_str::<AppDef>(&s).map_err(|e| e.to_string())).and_then(|mut d| {
                d.id = stem.clone();
                d.validate().map(|_| d)
            });
            let (def, error) = match res {
                Ok(d) => (Some(d), None),
                Err(e) => (None, Some(e)),
            };
            apps.insert(stem, Loaded { def, error, file: p, mtime });
        }
        apps.retain(|k, _| seen.contains(k));
    }

    pub fn list(&self) -> Vec<AppSummary> {
        self.rescan(false);
        let mut v: Vec<AppSummary> = self
            .apps
            .lock()
            .iter()
            .map(|(id, l)| match &l.def {
                Some(d) => AppSummary {
                    id: id.clone(),
                    name: d.name.clone(),
                    icon: d.icon.clone(),
                    color: d.color.clone(),
                    description: d.description.clone(),
                    pinned: d.pinned,
                    has_inputs: !d.inputs.is_empty(),
                    confirm: d.confirm.clone(),
                    output: d.output.clone(),
                    schedule: d.triggers.schedule.clone(),
                    webhook: d.triggers.webhook,
                    error: None,
                    file: l.file.display().to_string(),
                },
                None => AppSummary {
                    id: id.clone(),
                    name: id.clone(),
                    icon: "lucide:triangle-alert".into(),
                    color: "#ef4444".into(),
                    description: String::new(),
                    pinned: false,
                    has_inputs: false,
                    confirm: model::Confirm::Flag(false),
                    output: "none".into(),
                    schedule: String::new(),
                    webhook: false,
                    error: l.error.clone(),
                    file: l.file.display().to_string(),
                },
            })
            .collect();
        v.sort_by_key(|a| a.name.to_lowercase());
        v
    }

    pub fn get(&self, id: &str) -> Option<AppDef> {
        self.rescan(false);
        self.apps.lock().get(id).and_then(|l| l.def.clone())
    }

    fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.yaml"))
    }

    pub fn save(&self, def: &AppDef, raw_yaml: Option<&str>) -> anyhow::Result<()> {
        let yaml = match raw_yaml {
            Some(y) => y.to_string(),
            None => {
                let mut d = def.clone();
                d.id = String::new(); // the file name is the id
                serde_yaml::to_string(&d)?
            }
        };
        let p = self.path_for(&def.id);
        let tmp = p.with_extension("yaml.tmp");
        std::fs::write(&tmp, yaml)?;
        std::fs::rename(tmp, &p)?;
        self.rescan(true);
        Ok(())
    }

    /// Every app's YAML as written on disk, by id (for backups).
    pub fn export_all(&self) -> std::collections::BTreeMap<String, String> {
        self.rescan(true);
        self.apps.lock().iter().filter_map(|(id, l)| std::fs::read_to_string(&l.file).ok().map(|y| (id.clone(), y))).collect()
    }

    /// Parses and validates an app for import under the given id.
    pub fn check_import(id: &str, yaml: &str) -> Result<AppDef, String> {
        if id.is_empty() || model::slug(id) != id {
            return Err(format!("invalid app id {id:?}"));
        }
        let mut d: AppDef = serde_yaml::from_str(yaml).map_err(|e| format!("{id}: {e}"))?;
        d.id = id.to_string();
        d.validate().map_err(|e| format!("{id}: {e}"))?;
        Ok(d)
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<()> {
        let p = self.apps.lock().get(id).map(|l| l.file.clone()).unwrap_or_else(|| self.path_for(id));
        std::fs::remove_file(p)?;
        self.rescan(true);
        Ok(())
    }

    pub fn active_runs(&self) -> Vec<RunRow> {
        self.runs.lock().values().map(|r| r.row.lock().clone()).collect()
    }
}

// ---------------- runner ----------------

const MAX_OUTPUT: usize = 512 * 1024;

fn emit_line(run: &Run, stream: &str, text: &str) {
    {
        let mut r = run.row.lock();
        if r.output.len() < MAX_OUTPUT {
            r.output.push_str(text);
            if !text.ends_with('\n') {
                r.output.push('\n');
            }
        }
    }
    let _ = run.tx.send(json!({ "t": "line", "stream": stream, "text": text }));
}

/// Replace `{{inputs.x}}` in non-shell fields (URLs, launch args, messages).
fn template(s: &str, inputs: &BTreeMap<String, Value>) -> String {
    let re = regex::Regex::new(r"\{\{\s*inputs\.([A-Za-z0-9_]+)\s*\}\}").unwrap();
    re.replace_all(s, |c: &regex::Captures| match inputs.get(&c[1]) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    })
    .to_string()
}

fn input_env(inputs: &BTreeMap<String, Value>) -> Vec<(String, String)> {
    inputs
        .iter()
        .map(|(k, v)| {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            (format!("LS_INPUT_{}", k.to_uppercase()), s)
        })
        .collect()
}

/// Build (program, args, temp script file) for a command step.
fn command_line(st: &Shared, shell: &str, script: &str, program: &str, args: &[String], inputs: &BTreeMap<String, Value>) -> anyhow::Result<(String, Vec<String>, Option<PathBuf>)> {
    let tmpdir = st.data.root.join("tmp");
    std::fs::create_dir_all(&tmpdir)?;
    let write_tmp = |ext: &str, body: &str| -> anyhow::Result<PathBuf> {
        let p = tmpdir.join(format!("run-{}.{ext}", uuid::Uuid::new_v4().simple()));
        std::fs::write(&p, body)?;
        Ok(p)
    };
    Ok(match shell {
        "exe" => (template(program, inputs), args.iter().map(|a| template(a, inputs)).collect(), None),
        "pwsh" | "powershell" => {
            // UTF-8 BOM so Windows PowerShell reads non-ASCII scripts correctly.
            let p = write_tmp("ps1", &format!("\u{feff}$ErrorActionPreference = 'Continue'\n{script}"))?;
            let exe = if shell == "pwsh" { find_pwsh() } else { "powershell".to_string() };
            (exe, vec!["-NoLogo".into(), "-NoProfile".into(), "-NonInteractive".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into(), p.to_string_lossy().into()], Some(p))
        }
        "cmd" => {
            let p = write_tmp("cmd", &format!("@echo off\r\n{}", script.replace('\n', "\r\n")))?;
            ("cmd.exe".into(), vec!["/d".into(), "/c".into(), p.to_string_lossy().into()], Some(p))
        }
        "python" => {
            let p = write_tmp("py", script)?;
            (if cfg!(windows) { "python".into() } else { "python3".into() }, vec![p.to_string_lossy().into()], Some(p))
        }
        "sh" | "bash" | "zsh" => {
            let p = write_tmp("sh", script)?;
            (shell.to_string(), vec![p.to_string_lossy().into()], Some(p))
        }
        other => anyhow::bail!("unknown shell {other}"),
    })
}

fn find_pwsh() -> String {
    #[cfg(windows)]
    {
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        let p = format!(r"{pf}\PowerShell\7\pwsh.exe");
        if std::path::Path::new(&p).exists() {
            return p;
        }
        return "powershell".into();
    }
    #[allow(unreachable_code)]
    "pwsh".into()
}

async fn wait_cancel(rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            futures::future::pending::<()>().await;
        }
    }
}

/// Execute one step. Returns (ok, exit code).
async fn exec_step(st: &Shared, run: &Arc<Run>, step: &Step, inputs: &BTreeMap<String, Value>, depth: u32) -> anyhow::Result<cond::StepResult> {
    let ok = |b: bool| cond::StepResult { ok: b, exit: if b { 0 } else { 1 } };
    let mut cancel = run.cancel.subscribe();
    match step {
        Step::Command { shell, script, program, args, run_as, window, cwd, timeout_s, env, .. } => {
            let (prog, argv, tmp) = command_line(st, shell, script, program, args, inputs)?;
            let mut envs = input_env(inputs);
            envs.extend(env.iter().map(|(k, v)| (k.clone(), template(v, inputs))));
            envs.push(("LS_RUN_ID".into(), run.row.lock().id.clone()));
            let cwd = if cwd.is_empty() { None } else { Some(template(cwd, inputs)) };
            if window == "visible" {
                crate::platform::launch_visible(&prog, &argv)?;
                emit_line(run, "info", &format!("started {prog} on the desktop"));
                return Ok(ok(true));
            }
            let c = crate::platform::spawn_captured(&prog, &argv, *run_as, &envs, cwd.as_deref())?;
            let r2 = run.clone();
            let out = tokio::spawn(async move {
                let mut l = BufReader::new(c.stdout).lines();
                while let Ok(Some(line)) = l.next_line().await {
                    emit_line(&r2, "stdout", &line);
                }
            });
            let r3 = run.clone();
            let err = tokio::spawn(async move {
                let mut l = BufReader::new(c.stderr).lines();
                while let Ok(Some(line)) = l.next_line().await {
                    emit_line(&r3, "stderr", &line);
                }
            });
            let res = tokio::select! {
                r = c.wait => r,
                _ = tokio::time::sleep(Duration::from_secs((*timeout_s).max(1))) => {
                    (c.kill)();
                    emit_line(run, "error", &format!("timed out after {timeout_s}s"));
                    Ok(-1)
                }
                _ = wait_cancel(&mut cancel) => {
                    (c.kill)();
                    Ok(-1)
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let _ = out.await;
                let _ = err.await;
            })
            .await;
            if let Some(t) = tmp {
                let _ = std::fs::remove_file(t);
            }
            let code = res?;
            Ok(cond::StepResult { ok: code == 0, exit: code })
        }
        Step::Launch { target, args, .. } => {
            let t = template(target, inputs);
            let a: Vec<String> = args.iter().map(|x| template(x, inputs)).collect();
            tokio::task::spawn_blocking(move || crate::platform::launch_visible(&t, &a)).await??;
            Ok(ok(true))
        }
        Step::Keys { combo, text, delay_ms, .. } => {
            if !combo.is_empty() {
                for c in combo.split_whitespace() {
                    st.desktop.inject_combo(c).await?;
                    if *delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(*delay_ms)).await;
                    }
                }
            }
            if !text.is_empty() {
                st.desktop.inject_text(&template(text, inputs)).await?;
            }
            Ok(ok(true))
        }
        Step::Mouse { x, y, display, button, action, .. } => {
            st.desktop.inject_mouse(*x, *y, *display, button, action).await?;
            Ok(ok(true))
        }
        Step::Wait { ms, process, port, timeout_s, .. } => {
            if *ms > 0 {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(*ms)) => {}
                    _ = wait_cancel(&mut cancel) => return Ok(ok(false)),
                }
            }
            let deadline = Instant::now() + Duration::from_secs(*timeout_s);
            if !process.is_empty() {
                let name = process.to_lowercase();
                loop {
                    let found = {
                        let n = name.clone();
                        tokio::task::spawn_blocking(move || {
                            let mut s = sysinfo::System::new();
                            s.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
                            s.processes().values().any(|p| {
                                let pn = p.name().to_string_lossy().to_lowercase();
                                pn == n || pn.trim_end_matches(".exe") == n.trim_end_matches(".exe")
                            })
                        })
                        .await?
                    };
                    if found {
                        break;
                    }
                    if Instant::now() > deadline {
                        emit_line(run, "error", &format!("process {process} did not appear within {timeout_s}s"));
                        return Ok(ok(false));
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            if *port > 0 {
                loop {
                    if tokio::net::TcpStream::connect(("127.0.0.1", *port)).await.is_ok() {
                        break;
                    }
                    if Instant::now() > deadline {
                        emit_line(run, "error", &format!("port {port} did not open within {timeout_s}s"));
                        return Ok(ok(false));
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            Ok(ok(true))
        }
        Step::Service { name, action, .. } => {
            let (n, a) = (template(name, inputs), action.clone());
            tokio::task::spawn_blocking(move || crate::sysmon::service_action(&n, &a)).await??;
            Ok(ok(true))
        }
        Step::Power { action, .. } => {
            crate::platform::power(action).await?;
            Ok(ok(true))
        }
        Step::Media { action, repeat, .. } => {
            let key = match action.as_str() {
                "volume_up" => "AudioVolumeUp",
                "volume_down" => "AudioVolumeDown",
                "mute" => "AudioVolumeMute",
                "play_pause" => "MediaPlayPause",
                "next" => "MediaTrackNext",
                "previous" => "MediaTrackPrevious",
                "stop" => "MediaStop",
                other => anyhow::bail!("unknown media action {other}"),
            };
            for _ in 0..(*repeat).clamp(1, 50) {
                st.desktop.inject_combo(key).await?;
            }
            Ok(ok(true))
        }
        Step::Http { url, method, headers, body, expect_status, .. } => {
            let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?;
            let m = reqwest::Method::from_bytes(method.to_uppercase().as_bytes())?;
            let mut req = client.request(m, template(url, inputs));
            for (k, v) in headers {
                req = req.header(k, template(v, inputs));
            }
            if !body.is_empty() {
                req = req.body(template(body, inputs));
            }
            let resp = req.send().await?;
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            emit_line(run, "stdout", &format!("HTTP {status}"));
            if !text.is_empty() {
                emit_line(run, "stdout", &text.chars().take(4000).collect::<String>());
            }
            let good = match expect_status {
                Some(s) => status == *s,
                None => (200..300).contains(&status),
            };
            Ok(cond::StepResult { ok: good, exit: if good { 0 } else { status as i32 } })
        }
        Step::OpenApp { app, params, .. } => {
            let p: BTreeMap<String, String> = params.iter().map(|(k, v)| (k.clone(), template(v, inputs))).collect();
            let _ = run.tx.send(json!({ "t": "open_app", "app": app, "params": p }));
            run.row.lock().output.push_str(&format!("open {app}\n"));
            st.events.emit("open_app", json!({ "app": app, "params": p, "run": run.row.lock().id }));
            Ok(ok(true))
        }
        Step::Notify { title, message, on_pc, .. } => {
            let t = if title.is_empty() { run.row.lock().app_name.clone() } else { template(title, inputs) };
            let m = template(message, inputs);
            st.events.toast("info", &t, &m);
            emit_line(run, "info", &m);
            if *on_pc {
                st.desktop.notify_on_pc(&t, &m).await;
            }
            Ok(ok(true))
        }
        Step::RunAction { id, inputs: sub, .. } => {
            if depth >= 4 {
                anyhow::bail!("run_action nesting is limited to 4 levels");
            }
            let def = st.actions.get(id).ok_or_else(|| anyhow::anyhow!("no action app '{id}'"))?;
            let sub_inputs: BTreeMap<String, Value> = sub.iter().map(|(k, v)| (k.clone(), match v { Value::String(s) => Value::String(template(s, inputs)), o => o.clone() })).collect();
            emit_line(run, "info", &format!("▶ {}", def.name));
            let res = Box::pin(run_steps(st, run, &def, &fill_defaults(&def, sub_inputs), depth + 1)).await;
            Ok(ok(res))
        }
    }
}

async fn run_steps(st: &Shared, run: &Arc<Run>, def: &AppDef, inputs: &BTreeMap<String, Value>, depth: u32) -> bool {
    let mut results: Vec<cond::StepResult> = vec![];
    let mut all_ok = true;
    for (n, step) in def.steps.iter().enumerate() {
        if *run.cancel.borrow() {
            emit_line(run, "error", "cancelled");
            return false;
        }
        let c = step.common();
        if !c.when.trim().is_empty() {
            if let Ok(cd) = cond::parse(&c.when) {
                if !cond::eval(&cd, &results, inputs) {
                    results.push(cond::StepResult { ok: true, exit: 0 });
                    continue;
                }
            }
        }
        let label = if c.name.is_empty() { format!("{} {}", n + 1, step.kind()) } else { c.name.clone() };
        let _ = run.tx.send(json!({ "t": "step", "n": n + 1, "label": label, "depth": depth }));
        let r = match exec_step(st, run, step, inputs, depth).await {
            Ok(r) => r,
            Err(e) => {
                emit_line(run, "error", &format!("step {label}: {e}"));
                cond::StepResult { ok: false, exit: -1 }
            }
        };
        results.push(r);
        if !r.ok {
            if r.exit != 0 && matches!(step, Step::Command { .. }) {
                emit_line(run, "error", &format!("exit code {}", r.exit));
            }
            all_ok = false;
            if !c.continue_on_error {
                // Later steps with an `if` may still want to run (e.g. failure notifications).
                for (m, s2) in def.steps.iter().enumerate().skip(n + 1) {
                    let w = &s2.common().when;
                    if !w.trim().is_empty() {
                        if let Ok(cd) = cond::parse(w) {
                            if cond::eval(&cd, &results, inputs) {
                                let _ = exec_step(st, run, s2, inputs, depth).await.map_err(|e| emit_line(run, "error", &format!("step {}: {e}", m + 1)));
                            }
                        }
                    }
                }
                return false;
            }
        }
    }
    all_ok
}

fn fill_defaults(def: &AppDef, mut inputs: BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    for i in &def.inputs {
        if !inputs.contains_key(&i.id) && !i.default.is_null() {
            inputs.insert(i.id.clone(), i.default.clone());
        }
    }
    inputs
}

fn check_inputs(def: &AppDef, inputs: &BTreeMap<String, Value>) -> Result<(), String> {
    for i in &def.inputs {
        let v = inputs.get(&i.id);
        let empty = match v {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        };
        if i.required && empty {
            return Err(format!("{} is required", if i.label.is_empty() { &i.id } else { &i.label }));
        }
        if i.kind == "select" && !empty && !i.options.is_empty() {
            let s = v.and_then(|v| v.as_str()).unwrap_or("");
            if !i.options.iter().any(|o| o == s) {
                return Err(format!("{} must be one of {}", i.label, i.options.join(", ")));
            }
        }
        if i.kind == "number" && !empty {
            let n = match v {
                Some(Value::Number(_)) => true,
                Some(Value::String(s)) => s.parse::<f64>().is_ok(),
                _ => false,
            };
            if !n {
                return Err(format!("{} must be a number", i.label));
            }
        }
    }
    Ok(())
}

/// Start a run in the background and return its id.
pub fn start_run(st: &Shared, def: AppDef, inputs: BTreeMap<String, Value>, trigger: &str) -> Result<String, String> {
    check_inputs(&def, &inputs)?;
    let inputs = fill_defaults(&def, inputs);
    if def.concurrency == "single" && st.actions.runs.lock().values().any(|r| r.row.lock().app_id == def.id && r.row.lock().status == "running") {
        return Err(format!("{} is already running", def.name));
    }
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let (tx, _) = broadcast::channel(1024);
    let (cancel, _) = tokio::sync::watch::channel(false);
    let row = RunRow { id: id.clone(), app_id: def.id.clone(), app_name: def.name.clone(), started: now(), finished: None, status: "running".into(), trigger: trigger.into(), output: String::new() };
    st.db.run_insert(&row);
    let run = Arc::new(Run { row: Mutex::new(row), tx, cancel });
    st.actions.runs.lock().insert(id.clone(), run.clone());
    st.events.emit("run", json!({ "id": id, "app_id": def.id, "app_name": def.name, "status": "running", "output": def.output }));
    let st2 = st.clone();
    tokio::spawn(async move {
        let lock = if def.concurrency == "queue" {
            Some(st2.actions.locks.lock().entry(def.id.clone()).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))).clone())
        } else {
            None
        };
        let _guard = match &lock {
            Some(l) => Some(l.lock().await),
            None => None,
        };
        let started = Instant::now();
        let ok = run_steps(&st2, &run, &def, &inputs, 0).await;
        let status = if *run.cancel.borrow() { "cancelled" } else if ok { "ok" } else { "failed" };
        let output = {
            let mut r = run.row.lock();
            r.status = status.into();
            r.finished = Some(now());
            r.output.clone()
        };
        st2.db.run_finish(&run.row.lock().id, status, &output);
        let _ = run.tx.send(json!({ "t": "done", "status": status, "ms": started.elapsed().as_millis() as u64 }));
        st2.events.emit("run", json!({ "id": run.row.lock().id, "app_id": def.id, "app_name": def.name, "status": status, "output": def.output, "tail": output.lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n") }));
        tokio::time::sleep(Duration::from_secs(120)).await;
        st2.actions.runs.lock().remove(&run.row.lock().id);
    });
    Ok(id)
}

// ---------------- triggers ----------------

pub fn spawn_scheduler(st: Shared) {
    let st2 = st.clone();
    tokio::spawn(async move {
        let st = st2;
        let mut last: HashMap<String, chrono::DateTime<chrono::Utc>> = HashMap::new();
        loop {
            let nowt = chrono::Utc::now();
            for a in st.actions.list() {
                if a.schedule.trim().is_empty() || a.error.is_some() {
                    continue;
                }
                let Ok(sched) = parse_cron(&a.schedule) else { continue };
                let since = *last.entry(a.id.clone()).or_insert(nowt);
                // Schedules are evaluated in local time, like the rest of the PC.
                let since_local = since.with_timezone(&chrono::Local);
                if let Some(next) = sched.after(&since_local).next() {
                    if next <= nowt.with_timezone(&chrono::Local) {
                        last.insert(a.id.clone(), nowt);
                        if let Some(def) = st.actions.get(&a.id) {
                            let _ = start_run(&st, def, BTreeMap::new(), "schedule");
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
    // session events (logon/unlock/lock) and startup
    let st2 = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        fire_event(&st2, "startup");
        let mut rx = crate::desktop::session_events();
        loop {
            match rx.recv().await {
                Ok(ev) => fire_event(&st2, &ev),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

pub fn fire_event(st: &Shared, ev: &str) {
    for a in st.actions.list() {
        if let Some(def) = st.actions.get(&a.id) {
            if def.triggers.events.iter().any(|e| e == ev) {
                let _ = start_run(st, def, BTreeMap::new(), ev);
            }
        }
    }
}

// ---------------- HTTP ----------------

pub fn public_routes() -> Router<Shared> {
    Router::new().route("/hook/{id}/{token}", post(webhook).get(webhook_get))
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/apps", get(list).post(create))
        .route("/api/apps/templates", get(templates))
        .route("/api/apps/validate", post(validate))
        .route("/api/apps/{id}", get(get_app).put(update).delete(remove))
        .route("/api/apps/{id}/run", post(run_app))
        .route("/api/apps/{id}/webhook", post(webhook_rotate).delete(webhook_disable))
        .route("/api/runs", get(runs))
        .route("/api/runs/{id}", get(run_get).delete(run_cancel))
        .route("/api/runs/{id}/ws", get(run_ws))
}

async fn list(State(st): State<Shared>) -> Json<Value> {
    Json(json!({ "apps": st.actions.list(), "active": st.actions.active_runs() }))
}

async fn templates() -> Json<Value> {
    Json(json!(model::templates().into_iter().map(|(n, y)| json!({ "name": n, "yaml": y })).collect::<Vec<_>>()))
}

#[derive(Deserialize)]
struct YamlBody {
    yaml: String,
}

fn parse_yaml(y: &str, id: Option<&str>) -> ApiResult<AppDef> {
    let mut d: AppDef = serde_yaml::from_str(y).map_err(|e| bad(format!("YAML: {e}")))?;
    if let Some(id) = id {
        d.id = id.to_string();
    }
    d.validate().map_err(bad)?;
    Ok(d)
}

async fn validate(Json(b): Json<YamlBody>) -> Json<Value> {
    match parse_yaml(&b.yaml, None) {
        Ok(d) => {
            // Preview the next few scheduled runs (local time, as the scheduler uses).
            let next: Vec<i64> = if d.triggers.schedule.trim().is_empty() {
                vec![]
            } else {
                parse_cron(&d.triggers.schedule).map(|s| s.upcoming(chrono::Local).take(3).map(|t| t.timestamp()).collect()).unwrap_or_default()
            };
            Json(json!({ "ok": true, "app": d, "next": next }))
        }
        Err(e) => Json(json!({ "ok": false, "error": e.1 })),
    }
}

async fn get_app(State(st): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    st.actions.rescan(true);
    let (file, def, err) = {
        let a = st.actions.apps.lock();
        let l = a.get(&id).ok_or_else(|| not_found("no such app"))?;
        (l.file.clone(), l.def.clone(), l.error.clone())
    };
    let yaml = std::fs::read_to_string(&file).unwrap_or_default();
    let hook = st.db.get(&format!("hook_token:{id}"));
    Ok(Json(json!({ "app": def, "yaml": yaml, "error": err, "webhook_path": hook.map(|t| format!("/hook/{id}/{t}")), "runs": st.db.runs(Some(&id), 20) })))
}

fn needs_stepup(def: &AppDef) -> bool {
    def.steps.iter().any(|s| s.privileged()) || def.triggers.webhook
}

async fn create(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(b): Json<YamlBody>) -> ApiResult<Json<Value>> {
    let mut d = parse_yaml(&b.yaml, None)?;
    if needs_stepup(&d) && !ctx.stepped_up() {
        return Err(stepup());
    }
    let base = d.id.clone();
    let mut n = 2;
    while st.actions.apps.lock().contains_key(&d.id) {
        d.id = format!("{base}-{n}");
        n += 1;
    }
    st.actions.save(&d, Some(&b.yaml))?;
    st.db.audit(&ctx.ip, "app_create", &d.id);
    st.events.emit("apps", json!({}));
    Ok(Json(json!({ "ok": true, "id": d.id })))
}

async fn update(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path(id): Path<String>, Json(b): Json<YamlBody>) -> ApiResult<Json<Value>> {
    let d = parse_yaml(&b.yaml, Some(&id))?;
    if needs_stepup(&d) && !ctx.stepped_up() {
        return Err(stepup());
    }
    st.actions.save(&d, Some(&b.yaml))?;
    st.db.audit(&ctx.ip, "app_update", &id);
    st.events.emit("apps", json!({}));
    Ok(Json(json!({ "ok": true, "id": id })))
}

async fn remove(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    st.actions.delete(&id).map_err(|e| not_found(e.to_string()))?;
    st.db.del(&format!("hook_token:{id}"));
    st.db.audit(&ctx.ip, "app_delete", &id);
    st.events.emit("apps", json!({}));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
struct RunReq {
    #[serde(default)]
    inputs: BTreeMap<String, Value>,
}

async fn run_app(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path(id): Path<String>, body: Option<Json<RunReq>>) -> ApiResult<Json<Value>> {
    let def = st.actions.get(&id).ok_or_else(|| not_found("no such app (or it has errors)"))?;
    let inputs = body.map(|b| b.0.inputs).unwrap_or_default();
    let run = start_run(&st, def, inputs, "manual").map_err(bad)?;
    st.db.audit(&ctx.ip, "app_run", &id);
    Ok(Json(json!({ "ok": true, "run": run })))
}

#[derive(Deserialize)]
struct RunsQ {
    app: Option<String>,
}

async fn runs(State(st): State<Shared>, Query(q): Query<RunsQ>) -> Json<Value> {
    Json(json!(st.db.runs(q.app.as_deref(), 100)))
}

async fn run_get(State(st): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if let Some(r) = st.actions.runs.lock().get(&id) {
        return Ok(Json(json!(r.row.lock().clone())));
    }
    Ok(Json(json!(st.db.run_get(&id).ok_or_else(|| not_found("no such run"))?)))
}

async fn run_cancel(State(st): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let r = st.actions.runs.lock().get(&id).cloned().ok_or_else(|| not_found("run is not active"))?;
    let _ = r.cancel.send(true);
    Ok(Json(json!({ "ok": true })))
}

async fn run_ws(State(st): State<Shared>, Path(id): Path<String>, ws: WebSocketUpgrade) -> ApiResult<Response> {
    let active = st.actions.runs.lock().get(&id).cloned();
    let stored = if active.is_none() { st.db.run_get(&id) } else { None };
    if active.is_none() && stored.is_none() {
        return Err(not_found("no such run"));
    }
    Ok(ws.on_upgrade(move |mut sock| async move {
        match active {
            Some(run) => {
                let (snapshot, mut rx, status) = {
                    let r = run.row.lock();
                    (r.output.clone(), run.tx.subscribe(), r.status.clone())
                };
                let _ = sock.send(Message::Text(json!({ "t": "snapshot", "output": snapshot, "status": status }).to_string().into())).await;
                if status != "running" {
                    let _ = sock.send(Message::Text(json!({ "t": "done", "status": status }).to_string().into())).await;
                    return;
                }
                loop {
                    tokio::select! {
                        m = rx.recv() => match m {
                            Ok(v) => {
                                let done = v["t"] == "done";
                                if sock.send(Message::Text(v.to_string().into())).await.is_err() || done { break }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => break,
                        },
                        m = sock.recv() => if matches!(m, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) { break },
                    }
                }
            }
            None => {
                let r = stored.unwrap();
                let _ = sock.send(Message::Text(json!({ "t": "snapshot", "output": r.output, "status": r.status }).to_string().into())).await;
                let _ = sock.send(Message::Text(json!({ "t": "done", "status": r.status }).to_string().into())).await;
            }
        }
    }))
}

async fn webhook_rotate(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !ctx.stepped_up() {
        return Err(stepup());
    }
    let def = st.actions.get(&id).ok_or_else(|| not_found("no such app"))?;
    if !def.triggers.webhook {
        return Err(bad("enable triggers.webhook in the app first"));
    }
    let tok = crate::auth::random_token(24);
    st.db.set(&format!("hook_token:{id}"), &tok);
    st.db.audit(&ctx.ip, "webhook_rotate", &id);
    Ok(Json(json!({ "ok": true, "path": format!("/hook/{id}/{tok}") })))
}

async fn webhook_disable(State(st): State<Shared>, Path(id): Path<String>) -> Json<Value> {
    st.db.del(&format!("hook_token:{id}"));
    Json(json!({ "ok": true }))
}

fn hook_ok(st: &Shared, id: &str, token: &str) -> bool {
    let Some(expected) = st.db.get(&format!("hook_token:{id}")) else { return false };
    use sha2::{Digest, Sha256};
    // constant-time-ish compare on hashes
    let a = Sha256::digest(expected.as_bytes());
    let b = Sha256::digest(token.as_bytes());
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn webhook(State(st): State<Shared>, Path((id, token)): Path<(String, String)>, body: Option<Json<Value>>) -> Response {
    if !hook_ok(&st, &id, &token) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let Some(def) = st.actions.get(&id).filter(|d| d.triggers.webhook) else { return (StatusCode::NOT_FOUND, "not found").into_response() };
    let inputs: BTreeMap<String, Value> = body.and_then(|b| serde_json::from_value(b.0.get("inputs").cloned().unwrap_or(b.0)).ok()).unwrap_or_default();
    st.db.audit("webhook", "app_run", &id);
    match start_run(&st, def, inputs, "webhook") {
        Ok(run) => Json(json!({ "ok": true, "run": run })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

async fn webhook_get() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, "use POST").into_response()
}

#[allow(dead_code)]
fn _ra(_: RunAs) {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_checks_ids() {
        let y = "name: X\nsteps:\n  - type: wait\n    ms: 1\n";
        assert!(Actions::check_import("good-id", y).is_ok());
        for bad in ["../evil", "a/b", "", "Caps", "x.yaml"] {
            assert!(Actions::check_import(bad, y).is_err(), "{bad}");
        }
        assert!(Actions::check_import("ok", "steps: [").is_err());
    }
    #[test]
    fn templating_and_env() {
        let mut i = BTreeMap::new();
        i.insert("url".to_string(), json!("https://x"));
        i.insert("n".to_string(), json!(3));
        assert_eq!(template("get {{inputs.url}} {{ inputs.n }} {{inputs.none}}", &i), "get https://x 3 ");
        let env = input_env(&i);
        assert!(env.contains(&("LS_INPUT_URL".to_string(), "https://x".to_string())));
    }
    #[test]
    fn cron_forms() {
        assert!(parse_cron("30 3 * * *").is_ok());
        assert!(parse_cron("0 30 3 * * *").is_ok());
        assert!(parse_cron("whenever").is_err());
    }
}
