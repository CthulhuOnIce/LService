//! Task manager backend: processes, performance metrics, services, startup apps, sessions.
use crate::api::{bad, not_found, stepup, ApiResult};
use crate::auth::Ctx;
use crate::state::Shared;
use axum::{
    extract::{ws::Message, Path, Query, State, WebSocketUpgrade},
    response::Response,
    routing::{get, post},
    Extension, Json, Router,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use sysinfo::{Networks, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System, Users};

#[derive(Serialize, Clone, Default)]
pub struct Quick {
    pub os: String,
    pub uptime: u64,
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
}

#[derive(Serialize, Clone)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: Option<u32>,
    pub name: String,
    pub exe: String,
    pub cmd: String,
    pub user: String,
    pub cpu: f32,
    pub mem: u64,
    pub vmem: u64,
    pub read_bps: u64,
    pub write_bps: u64,
    pub status: String,
    pub start: u64,
}

#[derive(Serialize, Clone, Default)]
pub struct Perf {
    pub ts: i64,
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub cpu_name: String,
    pub cpu_freq: u64,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
    pub gpu: Vec<GpuInfo>,
    pub procs: usize,
    pub uptime: u64,
}

#[derive(Serialize, Clone, Default)]
pub struct GpuInfo {
    pub name: String,
    pub util: f32,
    pub mem_used: u64,
    pub mem_total: u64,
}

struct Inner {
    sys: System,
    nets: Networks,
    users: Users,
    last_net: Instant,
    perf: Perf,
    procs: Vec<ProcInfo>,
    last_full: Instant,
    gpu_at: Instant,
}

pub struct SysMon {
    inner: Arc<Mutex<Inner>>,
    perf_subs: Arc<AtomicUsize>,
    proc_subs: Arc<AtomicUsize>,
}

impl Default for SysMon {
    fn default() -> Self {
        Self::new()
    }
}

impl SysMon {
    pub fn new() -> Self {
        let sys = System::new_with_specifics(RefreshKind::new().with_cpu(sysinfo::CpuRefreshKind::everything()).with_memory(sysinfo::MemoryRefreshKind::everything()));
        Self {
            inner: Arc::new(Mutex::new(Inner {
                sys,
                nets: Networks::new_with_refreshed_list(),
                users: Users::new_with_refreshed_list(),
                last_net: Instant::now(),
                perf: Perf::default(),
                procs: vec![],
                last_full: Instant::now() - Duration::from_secs(60),
                gpu_at: Instant::now() - Duration::from_secs(60),
            })),
            perf_subs: Arc::new(AtomicUsize::new(0)),
            proc_subs: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn quick(&self) -> Quick {
        let mut i = self.inner.lock();
        i.sys.refresh_cpu_usage();
        i.sys.refresh_memory();
        Quick {
            os: System::long_os_version().unwrap_or_else(|| std::env::consts::OS.into()),
            uptime: System::uptime(),
            cpu: i.sys.global_cpu_usage(),
            mem_used: i.sys.used_memory(),
            mem_total: i.sys.total_memory(),
        }
    }

    pub fn spawn_sampler(&self) {
        let inner = self.inner.clone();
        let perf_subs = self.perf_subs.clone();
        let proc_subs = self.proc_subs.clone();
        std::thread::Builder::new()
            .name("sysmon".into())
            .spawn(move || loop {
                let want_perf = perf_subs.load(Ordering::Relaxed) > 0;
                let want_procs = proc_subs.load(Ordering::Relaxed) > 0;
                if want_perf || want_procs {
                    sample(&inner, want_procs || want_perf);
                }
                std::thread::sleep(Duration::from_millis(1000));
            })
            .ok();
    }

    pub fn perf(&self) -> Perf {
        self.inner.lock().perf.clone()
    }
    pub fn procs(&self) -> Vec<ProcInfo> {
        let needs = self.inner.lock().procs.is_empty();
        if needs {
            sample(&self.inner, true);
        }
        self.inner.lock().procs.clone()
    }
}

fn sample(inner: &Arc<Mutex<Inner>>, procs: bool) {
    let mut i = inner.lock();
    i.sys.refresh_cpu_all();
    i.sys.refresh_memory();
    let dt = i.last_net.elapsed().as_secs_f64().max(0.001);
    i.nets.refresh();
    i.last_net = Instant::now();
    let (rx, tx) = i.nets.iter().filter(|(n, _)| !n.starts_with("lo")).fold((0u64, 0u64), |(r, t), (_, d)| (r + d.received(), t + d.transmitted()));
    let mut dread = 0u64;
    let mut dwrite = 0u64;
    if procs {
        i.sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::everything().without_environ());
        if i.last_full.elapsed() > Duration::from_secs(30) {
            i.users.refresh_list();
            i.last_full = Instant::now();
        }
        let ncpu = i.sys.cpus().len().max(1) as f32;
        let mut list = Vec::with_capacity(i.sys.processes().len());
        for (pid, p) in i.sys.processes() {
            // On Linux, sysinfo lists threads as tasks too; skip them.
            if p.thread_kind().is_some() {
                continue;
            }
            let du = p.disk_usage();
            dread += du.read_bytes;
            dwrite += du.written_bytes;
            let user = p.user_id().and_then(|u| i.users.get_user_by_id(u)).map(|u| u.name().to_string()).unwrap_or_default();
            list.push(ProcInfo {
                pid: pid.as_u32(),
                ppid: p.parent().map(|x| x.as_u32()),
                name: p.name().to_string_lossy().to_string(),
                exe: p.exe().map(|e| e.to_string_lossy().to_string()).unwrap_or_default(),
                cmd: p.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" ").chars().take(500).collect(),
                user,
                cpu: p.cpu_usage() / ncpu,
                mem: p.memory(),
                vmem: p.virtual_memory(),
                read_bps: (du.read_bytes as f64 / dt) as u64,
                write_bps: (du.written_bytes as f64 / dt) as u64,
                status: format!("{:?}", p.status()),
                start: p.start_time(),
            });
        }
        i.procs = list;
    }
    let gpu = if i.gpu_at.elapsed() > Duration::from_secs(2) {
        i.gpu_at = Instant::now();
        drop(i);
        let g = gpu_info();
        i = inner.lock();
        Some(g)
    } else {
        None
    };
    let cpu_name = i.sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
    let freq = i.sys.cpus().first().map(|c| c.frequency()).unwrap_or(0);
    let prev_gpu = i.perf.gpu.clone();
    i.perf = Perf {
        ts: chrono::Utc::now().timestamp_millis(),
        cpu: i.sys.global_cpu_usage(),
        cores: i.sys.cpus().iter().map(|c| c.cpu_usage()).collect(),
        cpu_name,
        cpu_freq: freq,
        mem_used: i.sys.used_memory(),
        mem_total: i.sys.total_memory(),
        swap_used: i.sys.used_swap(),
        swap_total: i.sys.total_swap(),
        net_rx_bps: (rx as f64 / dt) as u64,
        net_tx_bps: (tx as f64 / dt) as u64,
        disk_read_bps: (dread as f64 / dt) as u64,
        disk_write_bps: (dwrite as f64 / dt) as u64,
        gpu: gpu.unwrap_or(prev_gpu),
        procs: i.procs.len(),
        uptime: System::uptime(),
    };
}

fn gpu_info() -> Vec<GpuInfo> {
    #[cfg(windows)]
    {
        let v = crate::platform::windows::gpu_info();
        if !v.is_empty() {
            return v;
        }
    }
    // NVIDIA on any OS
    let mut c = std::process::Command::new("nvidia-smi");
    c.args(["--query-gpu=name,utilization.gpu,memory.used,memory.total", "--format=csv,noheader,nounits"]);
    crate::platform::hide_console_std(&mut c);
    if let Ok(o) = c.output() {
        if o.status.success() {
            return String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| {
                    let f: Vec<&str> = l.split(',').map(|s| s.trim()).collect();
                    (f.len() == 4).then(|| GpuInfo {
                        name: f[0].into(),
                        util: f[1].parse().unwrap_or(0.0),
                        mem_used: f[2].parse::<u64>().unwrap_or(0) * 1024 * 1024,
                        mem_total: f[3].parse::<u64>().unwrap_or(0) * 1024 * 1024,
                    })
                })
                .collect();
        }
    }
    // AMD/Intel on Linux: busy percent from sysfs
    #[cfg(target_os = "linux")]
    {
        let mut v = vec![];
        if let Ok(rd) = std::fs::read_dir("/sys/class/drm") {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if !n.starts_with("card") || n.contains('-') {
                    continue;
                }
                let busy = std::fs::read_to_string(e.path().join("device/gpu_busy_percent")).ok().and_then(|s| s.trim().parse().ok());
                if let Some(util) = busy {
                    let rd = |f: &str| std::fs::read_to_string(e.path().join("device").join(f)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                    v.push(GpuInfo { name: n, util, mem_used: rd("mem_info_vram_used"), mem_total: rd("mem_info_vram_total") });
                }
            }
        }
        return v;
    }
    #[allow(unreachable_code)]
    vec![]
}

/// Kill a process and all of its descendants.
pub fn kill_tree(root: u32) {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, p) in sys.processes() {
        if let Some(pp) = p.parent() {
            children.entry(pp.as_u32()).or_default().push(pid.as_u32());
        }
    }
    let mut order = vec![];
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        order.push(p);
        if let Some(c) = children.get(&p) {
            stack.extend(c);
        }
    }
    for pid in order.into_iter().rev() {
        if let Some(p) = sys.process(Pid::from_u32(pid)) {
            p.kill();
        }
    }
}

fn suspend(pid: u32, on: bool) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use nix::sys::signal::{kill, Signal};
        kill(nix::unistd::Pid::from_raw(pid as i32), if on { Signal::SIGSTOP } else { Signal::SIGCONT })?;
        return Ok(());
    }
    #[cfg(windows)]
    {
        return crate::platform::windows::suspend_process(pid, on);
    }
    #[allow(unreachable_code)]
    {
        let _ = (pid, on);
        anyhow::bail!("not supported")
    }
}

/// priority: idle | below | normal | above | high | realtime
fn set_priority(pid: u32, prio: &str) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        let nice = match prio {
            "idle" => 19,
            "below" => 10,
            "normal" => 0,
            "above" => -5,
            "high" => -10,
            "realtime" => -20,
            _ => anyhow::bail!("unknown priority"),
        };
        let r = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as _, nice) };
        if r != 0 {
            anyhow::bail!("{}", std::io::Error::last_os_error());
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        return crate::platform::windows::set_priority(pid, prio);
    }
    #[allow(unreachable_code)]
    {
        let _ = (pid, prio);
        anyhow::bail!("not supported")
    }
}

fn set_affinity(pid: u32, cpus: &[usize]) -> anyhow::Result<()> {
    if cpus.is_empty() {
        anyhow::bail!("select at least one CPU");
    }
    #[cfg(target_os = "linux")]
    {
        let mut set = nix::sched::CpuSet::new();
        for c in cpus {
            set.set(*c)?;
        }
        nix::sched::sched_setaffinity(nix::unistd::Pid::from_raw(pid as i32), &set)?;
        return Ok(());
    }
    #[cfg(windows)]
    {
        let mask = cpus.iter().fold(0usize, |m, c| m | (1usize << c));
        return crate::platform::windows::set_affinity(pid, mask);
    }
    #[allow(unreachable_code)]
    {
        let _ = (pid, cpus);
        anyhow::bail!("CPU affinity is not supported on this OS")
    }
}

// ---------------- services ----------------

#[derive(Serialize, Clone, Debug)]
pub struct ServiceInfo {
    pub name: String,
    pub display: String,
    pub description: String,
    /// running | stopped | starting | stopping | failed | other
    pub state: String,
    /// auto | manual | disabled | delayed | static | other
    pub start: String,
    pub pid: Option<u32>,
}

pub fn list_services() -> anyhow::Result<Vec<ServiceInfo>> {
    #[cfg(windows)]
    {
        return crate::platform::windows::list_services();
    }
    #[cfg(target_os = "linux")]
    {
        let units = std::process::Command::new("systemctl").args(["list-units", "--type=service", "--all", "--no-legend", "--plain", "--no-pager"]).output()?;
        let files = std::process::Command::new("systemctl").args(["list-unit-files", "--type=service", "--no-legend", "--plain", "--no-pager"]).output()?;
        let mut start: HashMap<String, String> = HashMap::new();
        for l in String::from_utf8_lossy(&files.stdout).lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() >= 2 {
                start.insert(f[0].to_string(), f[1].to_string());
            }
        }
        let mut out = vec![];
        let mut seen = std::collections::HashSet::new();
        for l in String::from_utf8_lossy(&units.stdout).lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 4 {
                continue;
            }
            let name = f[0].to_string();
            seen.insert(name.clone());
            let state = match (f[2], f[3]) {
                ("active", "running") => "running",
                ("active", _) => "running",
                ("activating", _) => "starting",
                ("deactivating", _) => "stopping",
                ("failed", _) => "failed",
                _ => "stopped",
            };
            out.push(ServiceInfo {
                display: name.trim_end_matches(".service").to_string(),
                description: f[4..].join(" "),
                state: state.into(),
                start: map_systemd_start(start.get(&name).map(|s| s.as_str()).unwrap_or("")),
                name,
                pid: None,
            });
        }
        for (name, s) in start {
            if seen.contains(&name) || name.ends_with("@.service") {
                continue;
            }
            out.push(ServiceInfo { display: name.trim_end_matches(".service").to_string(), description: String::new(), state: "stopped".into(), start: map_systemd_start(&s), name, pid: None });
        }
        out.sort_by_key(|a| a.display.to_lowercase());
        return Ok(out);
    }
    #[cfg(target_os = "macos")]
    {
        let o = std::process::Command::new("launchctl").arg("list").output()?;
        let mut out = vec![];
        for l in String::from_utf8_lossy(&o.stdout).lines().skip(1) {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 3 {
                continue;
            }
            let pid = f[0].parse().ok();
            out.push(ServiceInfo { name: f[2].into(), display: f[2].into(), description: String::new(), state: if pid.is_some() { "running".into() } else { "stopped".into() }, start: "other".into(), pid });
        }
        return Ok(out);
    }
    #[allow(unreachable_code)]
    Ok(vec![])
}

#[cfg(target_os = "linux")]
fn map_systemd_start(s: &str) -> String {
    match s {
        "enabled" | "enabled-runtime" | "alias" => "auto",
        "disabled" => "manual",
        "masked" | "masked-runtime" => "disabled",
        "static" | "indirect" | "generated" | "transient" => "static",
        _ => "other",
    }
    .into()
}

pub fn service_action(name: &str, action: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        return crate::platform::windows::service_action(name, action);
    }
    #[cfg(target_os = "linux")]
    {
        let args: Vec<&str> = match action {
            "start" | "stop" | "restart" => vec![action, name],
            "auto" => vec!["enable", name],
            "manual" => vec!["disable", name],
            "disabled" => vec!["mask", name],
            "unmask" => vec!["unmask", name],
            _ => anyhow::bail!("unknown action"),
        };
        if action == "auto" || action == "manual" {
            let _ = std::process::Command::new("systemctl").args(["unmask", name]).output();
        }
        let o = std::process::Command::new("systemctl").args(&args).output()?;
        if !o.status.success() {
            anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let a = match action {
            "start" => "start",
            "stop" => "stop",
            "restart" => "kickstart",
            _ => anyhow::bail!("not supported on macOS"),
        };
        let o = std::process::Command::new("launchctl").args([a, name]).output()?;
        if !o.status.success() {
            anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
        }
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        let _ = (name, action);
        anyhow::bail!("not supported")
    }
}

// ---------------- startup apps ----------------

#[derive(Serialize, Clone, Debug)]
pub struct StartupApp {
    pub id: String,
    pub name: String,
    pub command: String,
    pub location: String,
    pub enabled: bool,
}

pub fn list_startup() -> Vec<StartupApp> {
    #[cfg(windows)]
    {
        return crate::platform::windows::list_startup();
    }
    #[cfg(target_os = "linux")]
    {
        let mut out = vec![];
        let home = crate::platform::interactive_home().unwrap_or_default();
        let user_dir = home.join(".config/autostart");
        let mut seen = std::collections::HashSet::new();
        for (dir, loc) in [(user_dir.clone(), "user"), (std::path::PathBuf::from("/etc/xdg/autostart"), "system")] {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let fname = e.file_name().to_string_lossy().to_string();
                if !fname.ends_with(".desktop") || !seen.insert(fname.clone()) {
                    continue;
                }
                let s = std::fs::read_to_string(e.path()).unwrap_or_default();
                let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(|v| v.trim().to_string());
                let enabled = get("Hidden").as_deref() != Some("true") && get("X-GNOME-Autostart-enabled").as_deref() != Some("false");
                out.push(StartupApp { id: fname.clone(), name: get("Name").unwrap_or(fname), command: get("Exec").unwrap_or_default(), location: loc.into(), enabled });
            }
        }
        return out;
    }
    #[cfg(target_os = "macos")]
    {
        let mut out = vec![];
        let dir = dirs::home_dir().unwrap_or_default().join("Library/LaunchAgents");
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                out.push(StartupApp { id: n.clone(), name: n.trim_end_matches(".plist").into(), command: String::new(), location: "LaunchAgents".into(), enabled: true });
            }
        }
        return out;
    }
    #[allow(unreachable_code)]
    vec![]
}

pub fn set_startup(id: &str, enabled: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        return crate::platform::windows::set_startup(id, enabled);
    }
    #[cfg(target_os = "linux")]
    {
        if id.contains('/') || id.contains("..") {
            anyhow::bail!("bad id");
        }
        let home = crate::platform::interactive_home().unwrap_or_default();
        let user = home.join(".config/autostart").join(id);
        let src = if user.exists() { user.clone() } else { std::path::PathBuf::from("/etc/xdg/autostart").join(id) };
        let s = std::fs::read_to_string(&src)?;
        let mut lines: Vec<String> = s.lines().filter(|l| !l.starts_with("Hidden=") && !l.starts_with("X-GNOME-Autostart-enabled=")).map(String::from).collect();
        if !enabled {
            let idx = lines.iter().position(|l| l.trim() == "[Desktop Entry]").map(|i| i + 1).unwrap_or(lines.len());
            lines.insert(idx, "Hidden=true".into());
        }
        std::fs::create_dir_all(user.parent().unwrap())?;
        crate::fs::as_user(false, || std::fs::write(&user, lines.join("\n") + "\n"))?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        let _ = (id, enabled);
        anyhow::bail!("not supported on this OS")
    }
}

// ---------------- user sessions ----------------

#[derive(Serialize, Clone, Debug)]
pub struct UserSession {
    pub id: String,
    pub user: String,
    pub state: String,
    /// console | rdp | ssh | tty | other
    pub kind: String,
    pub since: Option<i64>,
}

pub fn list_user_sessions() -> Vec<UserSession> {
    #[cfg(windows)]
    {
        return crate::platform::windows::wts_sessions()
            .into_iter()
            .filter(|s| !s.user.is_empty())
            .map(|s| UserSession { id: s.id.to_string(), user: s.user, state: s.state, kind: s.kind, since: None })
            .collect();
    }
    #[cfg(unix)]
    {
        let mut out = vec![];
        if let Ok(o) = std::process::Command::new("loginctl").args(["list-sessions", "--no-legend"]).output() {
            for l in String::from_utf8_lossy(&o.stdout).lines() {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() < 3 {
                    continue;
                }
                let id = f[0];
                let props = std::process::Command::new("loginctl")
                    .args(["show-session", id, "-p", "Type", "-p", "State", "-p", "Remote", "-p", "Timestamp"])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                    .unwrap_or_default();
                let get = |k: &str| props.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
                let kind = if get("Remote") == "yes" { "ssh".to_string() } else { match get("Type").as_str() { "x11" | "wayland" => "console".into(), "tty" => "tty".into(), t => t.to_string() } };
                out.push(UserSession { id: id.into(), user: f[2].into(), state: get("State"), kind, since: None });
            }
        }
        if out.is_empty() {
            if let Ok(o) = std::process::Command::new("who").output() {
                for (n, l) in String::from_utf8_lossy(&o.stdout).lines().enumerate() {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() >= 2 {
                        out.push(UserSession { id: n.to_string(), user: f[0].into(), state: "active".into(), kind: if f[1].starts_with("pts") { "ssh".into() } else { "console".into() }, since: None });
                    }
                }
            }
        }
        return out;
    }
    #[allow(unreachable_code)]
    vec![]
}

fn session_action(id: &str, action: &str, msg: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let sid: u32 = id.parse()?;
        return crate::platform::windows::session_action(sid, action, msg);
    }
    #[cfg(unix)]
    {
        match action {
            "logoff" => {
                let o = std::process::Command::new("loginctl").args(["terminate-session", id]).output()?;
                if !o.status.success() {
                    anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
                }
            }
            "lock" => {
                std::process::Command::new("loginctl").args(["lock-session", id]).output()?;
            }
            "message" => {
                let mut c = std::process::Command::new("notify-send");
                c.args(["LService", msg]);
                for (k, v) in crate::platform::linux_display_env() {
                    c.env(k, v);
                }
                c.output()?;
            }
            _ => anyhow::bail!("{action} is not supported on this OS"),
        }
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        let _ = (id, action, msg);
        anyhow::bail!("not supported")
    }
}

// ---------------- HTTP ----------------

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/proc", get(procs))
        .route("/api/proc/stream", get(proc_stream))
        .route("/api/proc/{pid}/{action}", post(proc_action))
        .route("/api/perf", get(perf))
        .route("/api/perf/stream", get(perf_stream))
        .route("/api/services", get(services))
        .route("/api/services/deps", get(service_deps_api))
        .route("/api/services/{name}/{action}", post(svc_action))
        .route("/api/startup", get(startup))
        .route("/api/startup/{id}", post(startup_set))
        .route("/api/sessions", get(sessions))
        .route("/api/sessions/{id}/{action}", post(sess_action))
}

async fn procs(State(st): State<Shared>) -> Json<Value> {
    let s = st.clone();
    let v = tokio::task::spawn_blocking(move || s.sysmon.procs()).await.unwrap_or_default();
    Json(json!(v))
}

struct SubGuard(Arc<AtomicUsize>);
impl Drop for SubGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn proc_stream(State(st): State<Shared>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |mut sock| async move {
        st.sysmon.proc_subs.fetch_add(1, Ordering::Relaxed);
        let _g = SubGuard(st.sysmon.proc_subs.clone());
        let mut t = tokio::time::interval(Duration::from_millis(2000));
        loop {
            tokio::select! {
                _ = t.tick() => {
                    let s = st.clone();
                    let (procs, perf) = tokio::task::spawn_blocking(move || (s.sysmon.procs(), s.sysmon.perf())).await.unwrap_or_default();
                    let msg = json!({ "procs": procs, "cpu": perf.cpu, "mem_used": perf.mem_used, "mem_total": perf.mem_total }).to_string();
                    if sock.send(Message::Text(msg.into())).await.is_err() { break }
                }
                m = sock.recv() => if matches!(m, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) { break },
            }
        }
    })
}

#[derive(Deserialize, Default)]
struct ProcActionBody {
    priority: Option<String>,
    cpus: Option<Vec<usize>>,
}

async fn proc_action(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path((pid, action)): Path<(u32, String)>, body: Option<Json<ProcActionBody>>) -> ApiResult<Json<Value>> {
    let body = body.map(|b| b.0).unwrap_or_default();
    if pid == std::process::id() {
        return Err(bad("that is LService itself"));
    }
    let a = action.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        match a.as_str() {
            "kill" => {
                let mut sys = System::new();
                sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
                let p = sys.process(Pid::from_u32(pid)).ok_or_else(|| anyhow::anyhow!("no such process"))?;
                if !p.kill() {
                    anyhow::bail!("could not end process (access denied?)");
                }
                Ok(())
            }
            "kill_tree" => {
                kill_tree(pid);
                Ok(())
            }
            "suspend" => suspend(pid, true),
            "resume" => suspend(pid, false),
            "priority" => set_priority(pid, body.priority.as_deref().unwrap_or("normal")),
            "affinity" => set_affinity(pid, &body.cpus.unwrap_or_default()),
            "open_location" => {
                let mut sys = System::new();
                sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
                let exe = sys.process(Pid::from_u32(pid)).and_then(|p| p.exe().map(|e| e.to_path_buf())).ok_or_else(|| anyhow::anyhow!("unknown location"))?;
                crate::platform::launch_visible(&exe.parent().unwrap_or(&exe).to_string_lossy(), &[])
            }
            _ => anyhow::bail!("unknown action"),
        }
    })
    .await
    .map_err(|e| bad(e.to_string()))?
    .map_err(|e| bad(e.to_string()))?;
    st.db.audit(&ctx.ip, "process", &format!("{action} {pid}"));
    Ok(Json(json!({ "ok": true })))
}

async fn perf(State(st): State<Shared>) -> Json<Value> {
    Json(json!(st.sysmon.perf()))
}

async fn perf_stream(State(st): State<Shared>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |mut sock| async move {
        st.sysmon.perf_subs.fetch_add(1, Ordering::Relaxed);
        let _g = SubGuard(st.sysmon.perf_subs.clone());
        let mut t = tokio::time::interval(Duration::from_millis(1000));
        loop {
            tokio::select! {
                _ = t.tick() => {
                    let msg = serde_json::to_string(&st.sysmon.perf()).unwrap();
                    if sock.send(Message::Text(msg.into())).await.is_err() { break }
                }
                m = sock.recv() => if matches!(m, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) { break },
            }
        }
    })
}

async fn services() -> ApiResult<Json<Value>> {
    let v = tokio::task::spawn_blocking(list_services).await.map_err(|e| bad(e.to_string()))?.map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!(v)))
}

#[derive(Deserialize)]
struct DepsQ {
    name: String,
}

async fn service_deps_api(Query(q): Query<DepsQ>) -> ApiResult<Json<Value>> {
    let (on, by) = tokio::task::spawn_blocking(move || service_deps(&q.name)).await.map_err(|e| bad(e.to_string()))?.map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "depends_on": on, "required_by": by })))
}

/// What a service needs, and what needs it.
pub fn service_deps(name: &str) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    #[cfg(windows)]
    {
        return crate::platform::windows::service_deps(name);
    }
    #[cfg(target_os = "linux")]
    {
        let out = std::process::Command::new("systemctl")
            .args(["show", name, "--no-pager", "-p", "Requires", "-p", "Wants", "-p", "BindsTo", "-p", "RequiredBy", "-p", "WantedBy", "-p", "BoundBy"])
            .output()?;
        if !out.status.success() {
            anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        return Ok(parse_systemd_deps(&String::from_utf8_lossy(&out.stdout)));
    }
    #[allow(unreachable_code)]
    {
        let _ = name;
        Ok((vec![], vec![]))
    }
}

/// Parses `systemctl show -p Requires -p Wants … -p WantedBy` output.
fn parse_systemd_deps(s: &str) -> (Vec<String>, Vec<String>) {
    let (mut on, mut by) = (Vec::new(), Vec::new());
    for l in s.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        let dst = match k {
            "Requires" | "Wants" | "BindsTo" => &mut on,
            "RequiredBy" | "WantedBy" | "BoundBy" => &mut by,
            _ => continue,
        };
        for u in v.split_whitespace() {
            if !dst.iter().any(|x: &String| x == u) {
                dst.push(u.to_string());
            }
        }
    }
    on.sort();
    by.sort();
    (on, by)
}

async fn svc_action(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path((name, action)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    if matches!(action.as_str(), "disabled" | "auto" | "manual") && !ctx.stepped_up() {
        return Err(stepup());
    }
    let (n, a) = (name.clone(), action.clone());
    tokio::task::spawn_blocking(move || service_action(&n, &a)).await.map_err(|e| bad(e.to_string()))?.map_err(|e| bad(e.to_string()))?;
    st.db.audit(&ctx.ip, "service", &format!("{action} {name}"));
    Ok(Json(json!({ "ok": true })))
}

async fn startup() -> Json<Value> {
    Json(json!(tokio::task::spawn_blocking(list_startup).await.unwrap_or_default()))
}

#[derive(Deserialize)]
struct StartupSet {
    enabled: bool,
}

async fn startup_set(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path(id): Path<String>, Json(r): Json<StartupSet>) -> ApiResult<Json<Value>> {
    let i = id.clone();
    tokio::task::spawn_blocking(move || set_startup(&i, r.enabled)).await.map_err(|e| bad(e.to_string()))?.map_err(|e| bad(e.to_string()))?;
    st.db.audit(&ctx.ip, "startup", &format!("{id} enabled={}", r.enabled));
    Ok(Json(json!({ "ok": true })))
}

async fn sessions() -> Json<Value> {
    Json(json!(tokio::task::spawn_blocking(list_user_sessions).await.unwrap_or_default()))
}

#[derive(Deserialize, Default)]
struct SessMsg {
    #[serde(default)]
    message: String,
}

async fn sess_action(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path((id, action)): Path<(String, String)>, Query(q): Query<SessMsg>) -> ApiResult<Json<Value>> {
    if action == "logoff" && !ctx.stepped_up() {
        return Err(stepup());
    }
    let msg = q.message;
    let (i, a) = (id.clone(), action.clone());
    tokio::task::spawn_blocking(move || session_action(&i, &a, &msg)).await.map_err(|e| bad(e.to_string()))?.map_err(|e| not_found(e.to_string()))?;
    st.db.audit(&ctx.ip, "session", &format!("{action} {id}"));
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_deps() {
        let (on, by) = parse_systemd_deps("Requires=sysinit.target system.slice\nWants=network-online.target sysinit.target\nBindsTo=\nRequiredBy=\nWantedBy=multi-user.target\nBoundBy=\n");
        assert_eq!(on, ["network-online.target", "sysinit.target", "system.slice"]);
        assert_eq!(by, ["multi-user.target"]);
    }
}
