//! Files and Editor backend.
//!
//! File operations run as the interactive user (thread impersonation on Windows, `setfsuid` on
//! Linux) unless the request asks for elevated mode, which requires a step-up.
use crate::api::{bad, not_found, stepup, ApiError, ApiResult};
use crate::auth::Ctx;
use crate::events::Events;
use crate::state::Shared;
use axum::{
    body::Body,
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use bytes::Bytes;
use futures::StreamExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

// ---------------- identity ----------------

/// Run `f` with the filesystem identity of the interactive user (or the service account when
/// `elevated`). Must be called on a blocking thread.
pub fn as_user<T>(elevated: bool, f: impl FnOnce() -> T) -> T {
    if elevated {
        return f();
    }
    #[cfg(windows)]
    {
        return crate::platform::windows::with_impersonation(f);
    }
    #[cfg(target_os = "linux")]
    {
        if nix::unistd::geteuid().is_root() {
            if let Some(u) = crate::platform::linux::graphical_user() {
                // setfsuid/setfsgid only affect this thread's filesystem permission checks.
                unsafe {
                    libc::setfsgid(u.gid);
                    libc::setfsuid(u.uid);
                }
                let r = f();
                unsafe {
                    libc::setfsuid(0);
                    libc::setfsgid(0);
                }
                return r;
            }
        }
    }
    #[allow(unreachable_code)]
    f()
}

async fn blocking<T: Send + 'static>(elevated: bool, f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(move || as_user(elevated, f))
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| {
            let msg = e.to_string();
            let code = match e.downcast_ref::<std::io::Error>().map(|e| e.kind()) {
                Some(std::io::ErrorKind::NotFound) => StatusCode::NOT_FOUND,
                Some(std::io::ErrorKind::PermissionDenied) => StatusCode::FORBIDDEN,
                _ => StatusCode::BAD_REQUEST,
            };
            ApiError(code, msg)
        })
}

#[derive(Deserialize, Default)]
struct Elev {
    #[serde(default)]
    elevated: bool,
}

fn check_elevated(ctx: &Ctx, e: bool) -> ApiResult<()> {
    if e && !ctx.stepped_up() {
        return Err(stepup());
    }
    Ok(())
}

// ---------------- entries ----------------

#[derive(Serialize, Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: String,
    /// dir | file | symlink | shortcut
    pub kind: String,
    pub size: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub hidden: bool,
    pub readonly: bool,
    pub ext: String,
    pub target: Option<String>,
    pub target_dir: bool,
}

fn ts(t: std::io::Result<SystemTime>) -> i64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn is_shortcut_ext(ext: &str) -> bool {
    matches!(ext, "lnk" | "url" | "desktop" | "webloc")
}

fn is_hidden(path: &Path, md: &std::fs::Metadata) -> bool {
    let dot = path.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return dot || md.file_attributes() & 0x2 != 0;
    }
    #[allow(unreachable_code)]
    {
        let _ = md;
        dot
    }
}

pub fn entry_for(path: &Path) -> std::io::Result<Entry> {
    let lmd = std::fs::symlink_metadata(path)?;
    let md = std::fs::metadata(path).unwrap_or_else(|_| lmd.clone());
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string_lossy().to_string());
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut kind = if md.is_dir() { "dir" } else { "file" }.to_string();
    let mut target = None;
    let mut target_dir = md.is_dir();
    if lmd.file_type().is_symlink() {
        kind = "symlink".into();
        target = std::fs::read_link(path).ok().map(|t| t.to_string_lossy().to_string());
    } else if md.is_file() && is_shortcut_ext(&ext) {
        if let Ok(r) = resolve_shortcut(path) {
            kind = "shortcut".into();
            target_dir = r.is_dir;
            target = Some(r.target);
        }
    }
    Ok(Entry {
        name,
        path: path.to_string_lossy().to_string(),
        kind,
        size: if md.is_file() { md.len() } else { 0 },
        mtime: ts(md.modified()),
        ctime: ts(md.created()),
        hidden: is_hidden(path, &lmd),
        readonly: md.permissions().readonly(),
        ext,
        target,
        target_dir,
    })
}

#[derive(Serialize, Debug)]
pub struct Resolved {
    pub target: String,
    pub args: String,
    pub workdir: String,
    pub is_dir: bool,
    pub is_url: bool,
}

/// Resolve .lnk (Windows shell links), .url / .webloc (internet shortcuts) and .desktop files.
pub fn resolve_shortcut(path: &Path) -> anyhow::Result<Resolved> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mk = |target: String, args: String, workdir: String| {
        let is_url = target.contains("://") && !target.starts_with("file://");
        let is_dir = !is_url && Path::new(&target).is_dir();
        Resolved { target, args, workdir, is_dir, is_url }
    };
    match ext.as_str() {
        "lnk" => {
            let l = lnk::ShellLink::open(path).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let mut target = l
                .link_info()
                .as_ref()
                .and_then(|i| i.local_base_path().clone())
                .or_else(|| {
                    l.relative_path().as_ref().map(|r| {
                        path.parent().unwrap_or(Path::new("")).join(r).to_string_lossy().to_string()
                    })
                })
                .unwrap_or_default();
            if target.is_empty() {
                anyhow::bail!("shortcut has no file system target");
            }
            target = expand_env(&target);
            let args = l.arguments().clone().unwrap_or_default();
            let wd = l.working_dir().clone().map(|w| expand_env(&w)).unwrap_or_default();
            Ok(mk(target, args, wd))
        }
        "url" => {
            let s = std::fs::read_to_string(path)?;
            let u = s.lines().find_map(|l| l.trim().strip_prefix("URL=")).ok_or_else(|| anyhow::anyhow!("no URL in shortcut"))?;
            let u = u.trim().to_string();
            if let Some(p) = u.strip_prefix("file:///") {
                return Ok(mk(percent_encoding::percent_decode_str(p).decode_utf8_lossy().to_string(), String::new(), String::new()));
            }
            Ok(mk(u, String::new(), String::new()))
        }
        "webloc" => {
            let s = std::fs::read_to_string(path)?;
            let u = s.split("<string>").nth(1).and_then(|r| r.split("</string>").next()).ok_or_else(|| anyhow::anyhow!("no URL"))?;
            Ok(mk(u.to_string(), String::new(), String::new()))
        }
        "desktop" => {
            let s = std::fs::read_to_string(path)?;
            let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(|v| v.trim().to_string());
            match get("Type").as_deref() {
                Some("Link") => Ok(mk(get("URL").unwrap_or_default(), String::new(), String::new())),
                _ => {
                    let exec = get("Exec").unwrap_or_default();
                    let exec: String = exec.split_whitespace().filter(|p| !p.starts_with('%')).collect::<Vec<_>>().join(" ");
                    let mut parts = exec.splitn(2, ' ');
                    let prog = parts.next().unwrap_or("").to_string();
                    Ok(Resolved { target: prog, args: parts.next().unwrap_or("").into(), workdir: get("Path").unwrap_or_default(), is_dir: false, is_url: false })
                }
            }
        }
        _ => anyhow::bail!("not a shortcut"),
    }
}

fn expand_env(s: &str) -> String {
    let re = regex::Regex::new(r"%([A-Za-z0-9_()]+)%").unwrap();
    re.replace_all(s, |c: &regex::Captures| std::env::var(&c[1]).unwrap_or_else(|_| c[0].to_string())).to_string()
}

/// Create a shortcut at `at` pointing to `target`: a .lnk on Windows, a symlink elsewhere.
pub fn create_shortcut(at: &Path, target: &Path) -> anyhow::Result<PathBuf> {
    #[cfg(windows)]
    {
        let mut p = at.to_path_buf();
        if p.extension().map(|e| e != "lnk").unwrap_or(true) {
            p.set_extension("lnk");
        }
        let l = mslnk::ShellLink::new(target)?;
        l.create_lnk(&p)?;
        return Ok(p);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, at)?;
        Ok(at.to_path_buf())
    }
}

fn list_dir(path: &Path, hidden: bool) -> anyhow::Result<Vec<Entry>> {
    let mut v = vec![];
    for e in std::fs::read_dir(path)? {
        let Ok(e) = e else { continue };
        match entry_for(&e.path()) {
            Ok(en) => {
                if hidden || !en.hidden {
                    v.push(en)
                }
            }
            Err(_) => continue,
        }
    }
    v.sort_by(|a, b| {
        let ad = a.kind == "dir" || (a.kind == "symlink" && a.target_dir);
        let bd = b.kind == "dir" || (b.kind == "symlink" && b.target_dir);
        bd.cmp(&ad).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(v)
}

/// Pick a free name like "file (1).txt" when `p` already exists.
pub fn unique_path(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 1..10000 {
        let c = p.with_file_name(format!("{stem} ({i}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    p.to_path_buf()
}

// ---------------- roots / known folders ----------------

fn known_folders() -> Vec<Value> {
    let home = crate::platform::interactive_home();
    let mut v = vec![];
    if let Some(h) = &home {
        v.push(json!({ "name": "Home", "path": h, "icon": "home" }));
        let pairs = [
            ("Desktop", "Desktop", "monitor"),
            ("Documents", "Documents", "file-text"),
            ("Downloads", "Downloads", "download"),
            ("Pictures", "Pictures", "image"),
            ("Music", "Music", "music"),
            ("Videos", if cfg!(target_os = "macos") { "Movies" } else { "Videos" }, "film"),
        ];
        for (name, dir, icon) in pairs {
            let p = h.join(dir);
            if p.is_dir() {
                v.push(json!({ "name": name, "path": p, "icon": icon }));
            }
        }
        #[cfg(windows)]
        {
            let od = h.join("OneDrive");
            if od.is_dir() {
                v.push(json!({ "name": "OneDrive", "path": od, "icon": "cloud" }));
            }
        }
    }
    v
}

fn drives() -> Vec<Value> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut v: Vec<Value> = disks
        .list()
        .iter()
        .filter(|d| {
            let m = d.mount_point().to_string_lossy();
            !(m.starts_with("/snap") || m.starts_with("/boot") || m.starts_with("/run") || m.starts_with("/sys") || m.starts_with("/proc") || m.starts_with("/dev"))
        })
        .map(|d| {
            json!({
                "name": if d.name().is_empty() { d.mount_point().to_string_lossy().to_string() } else { format!("{} ({})", d.name().to_string_lossy(), d.mount_point().display()) },
                "path": d.mount_point(),
                "total": d.total_space(),
                "free": d.available_space(),
                "removable": d.is_removable(),
                "fs": d.file_system().to_string_lossy(),
            })
        })
        .collect();
    v.dedup_by(|a, b| a["path"] == b["path"]);
    if v.is_empty() {
        v.push(json!({ "name": "/", "path": "/" }));
    }
    v
}

fn get_json_list(st: &Shared, key: &str) -> Vec<Value> {
    st.db.get(key).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn push_recent(st: &Shared, path: &str) {
    let mut r: Vec<Value> = get_json_list(st, "fs_recent");
    r.retain(|x| x["path"] != path);
    r.insert(0, json!({ "path": path, "ts": crate::db::now() }));
    r.truncate(20);
    st.db.set("fs_recent", &serde_json::to_string(&r).unwrap());
}

// ---------------- jobs ----------------

#[derive(Serialize, Clone)]
pub struct JobInfo {
    pub id: String,
    pub kind: String,
    pub sources: Vec<String>,
    pub dest: String,
    pub total: u64,
    pub done: u64,
    pub files_total: u64,
    pub files_done: u64,
    pub current: String,
    pub status: String,
    pub error: Option<String>,
    pub started: i64,
}

struct Job {
    info: Mutex<JobInfo>,
    cancel: AtomicBool,
}

pub struct FsJobs {
    jobs: Mutex<HashMap<String, Arc<Job>>>,
    events: Events,
}

impl FsJobs {
    pub fn new(events: Events) -> Self {
        Self { jobs: Mutex::new(HashMap::new()), events }
    }
    fn list(&self) -> Vec<JobInfo> {
        let mut v: Vec<_> = self.jobs.lock().values().map(|j| j.info.lock().clone()).collect();
        v.sort_by_key(|j| -j.started);
        v
    }
}

fn scan_size(paths: &[PathBuf]) -> (u64, u64) {
    let mut bytes = 0;
    let mut files = 0;
    for p in paths {
        for e in walkdir::WalkDir::new(p).follow_links(false).into_iter().flatten() {
            if e.file_type().is_file() {
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                files += 1;
            }
        }
    }
    (bytes, files)
}

fn run_copy_job(job: &Job, events: &Events, sources: &[PathBuf], dest: &Path, is_move: bool) -> anyhow::Result<()> {
    if is_move {
        // Fast path: rename within the same volume.
        let mut rest = vec![];
        for s in sources {
            let target = unique_path(&dest.join(s.file_name().unwrap_or_default()));
            if dest.starts_with(s) {
                anyhow::bail!("cannot move a folder into itself");
            }
            if std::fs::rename(s, &target).is_err() {
                rest.push(s.clone());
            }
        }
        if rest.is_empty() {
            return Ok(());
        }
        copy_tree(job, events, &rest, dest)?;
        for s in rest {
            if s.is_dir() {
                std::fs::remove_dir_all(&s)?;
            } else {
                std::fs::remove_file(&s)?;
            }
        }
        return Ok(());
    }
    copy_tree(job, events, sources, dest)
}

fn copy_tree(job: &Job, events: &Events, sources: &[PathBuf], dest: &Path) -> anyhow::Result<()> {
    let (total, files) = scan_size(sources);
    {
        let mut i = job.info.lock();
        i.total = total;
        i.files_total = files;
    }
    let mut last_emit = Instant::now();
    let mut buf = vec![0u8; 1024 * 1024];
    for s in sources {
        if dest.starts_with(s) {
            anyhow::bail!("cannot copy a folder into itself");
        }
        let top = unique_path(&dest.join(s.file_name().unwrap_or_default()));
        for e in walkdir::WalkDir::new(s).follow_links(false) {
            let e = e?;
            if job.cancel.load(Ordering::Relaxed) {
                anyhow::bail!("cancelled");
            }
            let rel = e.path().strip_prefix(s)?;
            let target = if rel.as_os_str().is_empty() { top.clone() } else { top.join(rel) };
            let ft = e.file_type();
            if ft.is_dir() {
                std::fs::create_dir_all(&target)?;
            } else if ft.is_symlink() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(std::fs::read_link(e.path())?, &target)?;
                #[cfg(windows)]
                std::fs::copy(e.path(), &target).map(|_| ())?;
            } else {
                job.info.lock().current = e.path().to_string_lossy().to_string();
                let mut src = std::fs::File::open(e.path())?;
                let mut dst = std::fs::File::create(&target)?;
                loop {
                    if job.cancel.load(Ordering::Relaxed) {
                        drop(dst);
                        let _ = std::fs::remove_file(&target);
                        anyhow::bail!("cancelled");
                    }
                    let n = src.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    dst.write_all(&buf[..n])?;
                    job.info.lock().done += n as u64;
                    if last_emit.elapsed().as_millis() > 250 {
                        events.emit("fs_job", &*job.info.lock());
                        last_emit = Instant::now();
                    }
                }
                if let Ok(md) = src.metadata() {
                    let _ = dst.set_modified(md.modified().unwrap_or_else(|_| SystemTime::now()));
                }
                job.info.lock().files_done += 1;
            }
        }
    }
    Ok(())
}

// ---------------- text files (editor) ----------------

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TextFile {
    pub path: String,
    pub text: String,
    /// utf-8 | utf-16le | utf-16be | latin1
    pub encoding: String,
    pub bom: bool,
    /// lf | crlf | mixed
    pub eol: String,
    pub etag: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub readonly: bool,
    /// Set when only part of a large file was read; such files open read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<TextPage>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct TextPage {
    /// Byte range of the file this text covers.
    pub offset: u64,
    pub len: u64,
    pub total: u64,
}

/// Files above this open read-only, one page at a time.
pub const EDITOR_MAX: u64 = 5 * 1024 * 1024;
pub const PAGE: u64 = 1024 * 1024;

pub fn etag_of(md: &std::fs::Metadata) -> String {
    format!("{:x}-{:x}", ts(md.modified()), md.len())
}

pub fn decode_text(bytes: &[u8]) -> anyhow::Result<(String, String, bool)> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Ok((String::from_utf8_lossy(&bytes[3..]).to_string(), "utf-8".into(), true));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (s, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return Ok((s.to_string(), "utf-16le".into(), true));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (s, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return Ok((s.to_string(), "utf-16be".into(), true));
    }
    // BOM-less UTF-16 heuristic: many NULs at odd/even positions
    if bytes.len() >= 4 {
        let sample = &bytes[..bytes.len().min(4096)];
        let odd_nuls = sample.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
        let even_nuls = sample.iter().step_by(2).filter(|b| **b == 0).count();
        let half = sample.len() / 2;
        if odd_nuls > half * 3 / 4 && even_nuls < half / 8 {
            let (s, _, _) = encoding_rs::UTF_16LE.decode(bytes);
            return Ok((s.to_string(), "utf-16le".into(), false));
        }
        if even_nuls > half * 3 / 4 && odd_nuls < half / 8 {
            let (s, _, _) = encoding_rs::UTF_16BE.decode(bytes);
            return Ok((s.to_string(), "utf-16be".into(), false));
        }
    }
    if bytes.iter().take(8192).any(|b| *b == 0) {
        anyhow::bail!("binary file");
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Ok((s.to_string(), "utf-8".into(), false)),
        Err(_) => {
            let (s, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            Ok((s.to_string(), "latin1".into(), false))
        }
    }
}

pub fn detect_eol(s: &str) -> String {
    let crlf = s.matches("\r\n").count();
    let lf = s.matches('\n').count() - crlf;
    match (crlf, lf) {
        (0, _) => "lf".into(),
        (_, 0) => "crlf".into(),
        _ => "mixed".into(),
    }
}

pub fn encode_text(text: &str, encoding: &str, bom: bool, eol: &str) -> anyhow::Result<Vec<u8>> {
    let normalized = text.replace("\r\n", "\n");
    let t = if eol == "crlf" { normalized.replace('\n', "\r\n") } else if eol == "lf" { normalized } else { text.to_string() };
    let mut out = vec![];
    match encoding {
        "utf-8" => {
            if bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(t.as_bytes());
        }
        "utf-16le" => {
            if bom {
                out.extend_from_slice(&[0xFF, 0xFE]);
            }
            for u in t.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        "utf-16be" => {
            if bom {
                out.extend_from_slice(&[0xFE, 0xFF]);
            }
            for u in t.encode_utf16() {
                out.extend_from_slice(&u.to_be_bytes());
            }
        }
        "latin1" => {
            let (b, _, unmappable) = encoding_rs::WINDOWS_1252.encode(&t);
            if unmappable {
                anyhow::bail!("text contains characters that cannot be saved as Latin-1; switch the encoding to UTF-8");
            }
            out.extend_from_slice(&b);
        }
        other => anyhow::bail!("unknown encoding {other}"),
    }
    Ok(out)
}

/// One page of a large text file, starting at or after `offset` and cut at line breaks where
/// possible (at character boundaries otherwise).
pub fn read_text_page(path: &Path, offset: u64) -> anyhow::Result<TextFile> {
    use std::io::{Read, Seek, SeekFrom};
    let md = std::fs::metadata(path)?;
    let total = md.len();
    let mut fh = std::fs::File::open(path)?;
    let mut head = vec![0u8; 4096.min(total as usize)];
    fh.read_exact(&mut head)?;
    let (_, encoding, bom) = decode_text(&head).map_err(|e| anyhow::anyhow!("{e}"))?;
    let unit: u64 = if encoding.starts_with("utf-16") { 2 } else { 1 };
    let skip = if bom { if unit == 2 { 2 } else { 3 } } else { 0 };
    let mut start = offset.max(skip).min(total);
    start -= (start - skip) % unit;
    // read from one character earlier, so a page that already starts a line keeps it
    let base = if start > skip { start - unit } else { start };
    fh.seek(SeekFrom::Start(base))?;
    let mut buf = Vec::with_capacity(PAGE as usize);
    (&mut fh).take(PAGE).read_to_end(&mut buf)?;
    let at_end = base + buf.len() as u64 >= total;
    // the byte offset of each newline, in code units of the encoding
    let newline = |b: &[u8], i: usize| match encoding.as_str() {
        "utf-16le" => i.is_multiple_of(2) && b.get(i) == Some(&b'\n') && b.get(i + 1) == Some(&0),
        "utf-16be" => !i.is_multiple_of(2) && b.get(i) == Some(&b'\n') && b[i - 1] == 0,
        _ => b[i] == b'\n',
    };
    let mut from = 0usize;
    if start > skip {
        // start on a fresh line
        if let Some(i) = (0..buf.len()).find(|&i| newline(&buf, i)) {
            from = i + 1 + if encoding == "utf-16le" { 1 } else { 0 };
        } else if unit == 1 {
            while from < buf.len() && (buf[from] & 0xC0) == 0x80 {
                from += 1;
            }
        }
    }
    let mut to = buf.len();
    if !at_end {
        if let Some(i) = (from..buf.len()).rev().find(|&i| newline(&buf, i)) {
            to = i + 1 + if encoding == "utf-16le" { 1 } else { 0 };
        } else if unit == 1 {
            while to > from && (buf[to - 1] & 0xC0) == 0x80 {
                to -= 1;
            }
            if to > from && buf[to - 1] >= 0xC0 {
                to -= 1;
            }
        } else {
            to -= (to - from) % 2;
        }
    }
    let chunk = &buf[from..to.max(from)];
    let text = match encoding.as_str() {
        "utf-16le" => encoding_rs::UTF_16LE.decode_without_bom_handling(chunk).0.into_owned(),
        "utf-16be" => encoding_rs::UTF_16BE.decode_without_bom_handling(chunk).0.into_owned(),
        "latin1" => encoding_rs::WINDOWS_1252.decode_without_bom_handling(chunk).0.into_owned(),
        _ => String::from_utf8_lossy(chunk).into_owned(),
    };
    let eol = detect_eol(&text);
    Ok(TextFile {
        path: path.to_string_lossy().to_string(),
        text,
        encoding,
        bom,
        eol,
        etag: etag_of(&md),
        size: total,
        readonly: true,
        page: Some(TextPage { offset: base + from as u64, len: chunk.len() as u64, total }),
    })
}

pub fn read_text(path: &Path) -> anyhow::Result<TextFile> {
    let md = std::fs::metadata(path)?;
    if md.len() > EDITOR_MAX {
        return read_text_page(path, 0);
    }
    let bytes = std::fs::read(path)?;
    let (text, encoding, bom) = decode_text(&bytes)?;
    let eol = detect_eol(&text);
    Ok(TextFile {
        path: path.to_string_lossy().to_string(),
        text,
        encoding,
        bom,
        eol,
        etag: etag_of(&md),
        size: md.len(),
        readonly: md.permissions().readonly(),
        page: None,
    })
}

/// Atomic save: write to a temp file in the same directory, then rename over the original.
pub fn write_text(f: &TextFile, expected_etag: Option<&str>) -> Result<String, (StatusCode, String)> {
    if f.page.is_some() {
        // only part of the file is loaded: saving it would cut the rest off
        return Err((StatusCode::BAD_REQUEST, "only part of this large file is open, so it can't be saved".into()));
    }
    let path = Path::new(&f.path);
    if let (Some(exp), Ok(md)) = (expected_etag, std::fs::metadata(path)) {
        if !exp.is_empty() && etag_of(&md) != exp {
            return Err((StatusCode::CONFLICT, "file changed on disk".into()));
        }
    }
    let bytes = encode_text(&f.text, &f.encoding, f.bom, &f.eol).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let dir = path.parent().ok_or((StatusCode::BAD_REQUEST, "bad path".to_string()))?;
    let tmp = dir.join(format!(".{}.lservice-tmp", path.file_name().unwrap_or_default().to_string_lossy()));
    let io = |e: std::io::Error| {
        let code = if e.kind() == std::io::ErrorKind::PermissionDenied { StatusCode::FORBIDDEN } else { StatusCode::BAD_REQUEST };
        (code, e.to_string())
    };
    {
        let mut fh = std::fs::File::create(&tmp).map_err(io)?;
        fh.write_all(&bytes).map_err(io)?;
        fh.sync_all().map_err(io)?;
    }
    // keep the original permissions
    if let Ok(md) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, md.permissions());
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    let md = std::fs::metadata(path).map_err(io)?;
    Ok(etag_of(&md))
}

// ---------------- HTTP ----------------

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/fs/roots", get(roots))
        .route("/api/fs/list", get(list))
        .route("/api/fs/stat", get(stat))
        .route("/api/fs/resolve", get(resolve))
        .route("/api/fs/shortcut", post(shortcut))
        .route("/api/fs/download", get(download))
        .route("/api/fs/raw", get(raw))
        .route("/api/fs/thumb", get(thumb))
        .route("/api/fs/upload", put(upload).get(upload_status))
        .route("/api/fs/mkdir", post(mkdir))
        .route("/api/fs/newfile", post(newfile))
        .route("/api/fs/rename", post(rename))
        .route("/api/fs/delete", post(remove))
        .route("/api/fs/copy", post(copy))
        .route("/api/fs/move", post(mv))
        .route("/api/fs/jobs", get(jobs))
        .route("/api/fs/jobs/{id}", delete(cancel_job))
        .route("/api/fs/search", get(search))
        .route("/api/fs/file", get(file_get).put(file_put))
        .route("/api/fs/open", post(open_on_pc))
        .route("/api/fs/favorites", get(favorites).put(set_favorites))
}

#[derive(Deserialize)]
struct PathQ {
    path: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    elevated: bool,
}

async fn roots(State(st): State<Shared>) -> Json<Value> {
    let (d, k) = tokio::task::spawn_blocking(|| (drives(), known_folders())).await.unwrap_or_default();
    Json(json!({
        "drives": d,
        "known": k,
        "favorites": get_json_list(&st, "fs_favorites"),
        "recent": get_json_list(&st, "fs_recent"),
        "home": crate::platform::interactive_home(),
        "sep": std::path::MAIN_SEPARATOR.to_string(),
    }))
}

async fn list(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Query(q): Query<PathQ>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, q.elevated)?;
    let p = PathBuf::from(&q.path);
    let p2 = p.clone();
    let entries = blocking(q.elevated, move || list_dir(&p2, q.hidden)).await?;
    push_recent(&st, &q.path);
    let parent = p.parent().map(|x| x.to_string_lossy().to_string());
    Ok(Json(json!({ "path": q.path, "parent": parent, "entries": entries })))
}

async fn stat(Extension(ctx): Extension<Ctx>, Query(q): Query<PathQ>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, q.elevated)?;
    let e = blocking(q.elevated, move || Ok(entry_for(Path::new(&q.path))?)).await?;
    Ok(Json(serde_json::to_value(e)?))
}

async fn resolve(Extension(ctx): Extension<Ctx>, Query(q): Query<PathQ>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, q.elevated)?;
    let r = blocking(q.elevated, move || {
        let p = Path::new(&q.path);
        if std::fs::symlink_metadata(p)?.file_type().is_symlink() {
            let t = std::fs::canonicalize(p)?;
            return Ok(Resolved { is_dir: t.is_dir(), target: t.to_string_lossy().to_string(), args: String::new(), workdir: String::new(), is_url: false });
        }
        resolve_shortcut(p)
    })
    .await?;
    Ok(Json(serde_json::to_value(r)?))
}

#[derive(Deserialize)]
struct ShortcutReq {
    at: String,
    target: String,
    #[serde(default)]
    elevated: bool,
}

async fn shortcut(Extension(ctx): Extension<Ctx>, Json(r): Json<ShortcutReq>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, r.elevated)?;
    let p = blocking(r.elevated, move || create_shortcut(Path::new(&r.at), Path::new(&r.target))).await?;
    Ok(Json(json!({ "ok": true, "path": p })))
}

/// Parse a single `bytes=a-b` range.
fn parse_range(h: &HeaderMap, len: u64) -> Option<(u64, u64)> {
    let r = h.get(header::RANGE)?.to_str().ok()?.strip_prefix("bytes=")?;
    let (a, b) = r.split_once('-')?;
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        (len.saturating_sub(n), len.saturating_sub(1))
    } else {
        let s: u64 = a.parse().ok()?;
        let e: u64 = if b.is_empty() { len.saturating_sub(1) } else { b.parse::<u64>().ok()?.min(len.saturating_sub(1)) };
        (s, e)
    };
    (start <= end && start < len).then_some((start, end))
}

fn content_disposition(name: &str, attachment: bool) -> String {
    let enc = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string();
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
    format!("{}; filename=\"{ascii}\"; filename*=UTF-8''{enc}", if attachment { "attachment" } else { "inline" })
}

async fn serve_file(path: PathBuf, headers: HeaderMap, elevated: bool, attachment: bool) -> ApiResult<Response> {
    let p2 = path.clone();
    let (file, len) = blocking(elevated, move || {
        let f = std::fs::File::open(&p2)?;
        let len = f.metadata()?.len();
        Ok((f, len))
    })
    .await?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "download".into());
    let mime = mime_guess::from_path(&path).first_or_octet_stream().to_string();
    let range = parse_range(&headers, len);
    let (start, end) = range.unwrap_or((0, len.saturating_sub(1)));
    let mut f = tokio::fs::File::from_std(file);
    use tokio::io::AsyncSeekExt;
    f.seek(SeekFrom::Start(start)).await.map_err(|e| bad(e.to_string()))?;
    let take = if len == 0 { 0 } else { end - start + 1 };
    use tokio::io::AsyncReadExt;
    let stream = tokio_util::io::ReaderStream::with_capacity(f.take(take), 256 * 1024);
    let mut resp = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, take)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_DISPOSITION, content_disposition(&name, attachment))
        .header(header::CACHE_CONTROL, "private, no-cache");
    if range.is_some() {
        resp = resp.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    Ok(resp.body(Body::from_stream(stream)).unwrap())
}

/// Writer that forwards zip output to an HTTP body stream.
struct ChanWriter(tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>, Vec<u8>);
impl Write for ChanWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.1.extend_from_slice(b);
        if self.1.len() >= 256 * 1024 {
            self.flush()?;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if !self.1.is_empty() {
            let chunk = Bytes::from(std::mem::take(&mut self.1));
            self.0.blocking_send(Ok(chunk)).map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "client gone"))?;
        }
        Ok(())
    }
}

fn zip_folder(dir: &Path, w: ChanWriter) -> anyhow::Result<()> {
    let mut z = crate::zipstream::ZipStream::new(w);
    let base = dir.parent().unwrap_or(dir);
    let mut buf = vec![0u8; 256 * 1024];
    for e in walkdir::WalkDir::new(dir).follow_links(false).into_iter().flatten() {
        let rel = e.path().strip_prefix(base)?.to_string_lossy().replace('\\', "/");
        let mtime = e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if e.file_type().is_dir() {
            z.add_dir(&rel, mtime)?;
        } else if e.file_type().is_file() {
            let Ok(mut f) = std::fs::File::open(e.path()) else { continue };
            // already-compressed formats are stored to save CPU
            let ext = e.path().extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            let deflate = !["zip", "7z", "rar", "gz", "xz", "zst", "jpg", "jpeg", "png", "mp4", "mkv", "mp3", "webp", "avif", "mov", "heic"].contains(&ext.as_str());
            let mut fw = z.start_file(&rel, mtime, deflate)?;
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                fw.write_all(&buf[..n])?;
            }
            fw.finish()?;
        }
    }
    let mut w = z.finish()?;
    w.flush()?;
    Ok(())
}

async fn download(Extension(ctx): Extension<Ctx>, State(st): State<Shared>, Query(q): Query<PathQ>, headers: HeaderMap) -> ApiResult<Response> {
    check_elevated(&ctx, q.elevated)?;
    let path = PathBuf::from(&q.path);
    let is_dir = {
        let p = path.clone();
        blocking(q.elevated, move || Ok(std::fs::metadata(&p)?.is_dir())).await?
    };
    st.db.audit(&ctx.ip, "download", &q.path);
    if !is_dir {
        return serve_file(path, headers, q.elevated, true).await;
    }
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let name = format!("{}.zip", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "folder".into()));
    let elevated = q.elevated;
    tokio::task::spawn_blocking(move || {
        let tx2 = tx.clone();
        if let Err(e) = as_user(elevated, || zip_folder(&path, ChanWriter(tx, Vec::new()))) {
            let _ = tx2.blocking_send(Err(std::io::Error::other(e.to_string())));
        }
    });
    let stream = tokio_stream_from(rx);
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_DISPOSITION, content_disposition(&name, true))
        .body(Body::from_stream(stream))
        .unwrap())
}

fn tokio_stream_from(rx: tokio::sync::mpsc::Receiver<Result<Bytes, std::io::Error>>) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> {
    futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|v| (v, rx)) })
}

async fn raw(Extension(ctx): Extension<Ctx>, Query(q): Query<PathQ>, headers: HeaderMap) -> ApiResult<Response> {
    check_elevated(&ctx, q.elevated)?;
    serve_file(PathBuf::from(&q.path), headers, q.elevated, false).await
}

#[derive(Deserialize)]
struct ThumbQ {
    path: String,
    #[serde(default = "d_thumb")]
    size: u32,
    #[serde(default)]
    elevated: bool,
}
fn d_thumb() -> u32 {
    160
}

static THUMBS: once_cell::sync::Lazy<Mutex<lru_lite::Lru>> = once_cell::sync::Lazy::new(|| Mutex::new(lru_lite::Lru::new(300)));

mod lru_lite {
    use bytes::Bytes;
    use std::collections::VecDeque;
    pub struct Lru {
        cap: usize,
        items: VecDeque<(String, Bytes)>,
    }
    impl Lru {
        pub fn new(cap: usize) -> Self {
            Self { cap, items: VecDeque::new() }
        }
        pub fn get(&mut self, k: &str) -> Option<Bytes> {
            let i = self.items.iter().position(|(x, _)| x == k)?;
            let v = self.items.remove(i)?;
            let b = v.1.clone();
            self.items.push_front(v);
            Some(b)
        }
        pub fn put(&mut self, k: String, v: Bytes) {
            self.items.push_front((k, v));
            self.items.truncate(self.cap);
        }
    }
}

pub fn make_thumb(path: &Path, size: u32) -> anyhow::Result<Vec<u8>> {
    let md = std::fs::metadata(path)?;
    if md.len() > 64 * 1024 * 1024 {
        anyhow::bail!("too large");
    }
    let img = image::ImageReader::open(path)?.with_guessed_format()?.decode()?;
    let t = img.thumbnail(size, size);
    let mut out = vec![];
    t.into_rgb8().write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)?;
    Ok(out)
}

async fn thumb(Extension(ctx): Extension<Ctx>, Query(q): Query<ThumbQ>) -> ApiResult<Response> {
    check_elevated(&ctx, q.elevated)?;
    let size = q.size.clamp(32, 1024);
    let path = PathBuf::from(&q.path);
    let p2 = path.clone();
    let md = blocking(q.elevated, move || Ok(std::fs::metadata(&p2)?)).await?;
    let key = format!("{}|{}|{}", q.path, etag_of(&md), size);
    if let Some(b) = THUMBS.lock().get(&key) {
        return Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=3600")], b).into_response());
    }
    let data = blocking(q.elevated, move || make_thumb(&path, size)).await.map_err(|_| not_found("no thumbnail"))?;
    let b = Bytes::from(data);
    THUMBS.lock().put(key, b.clone());
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=3600")], b).into_response())
}

#[derive(Deserialize)]
struct UploadQ {
    path: String,
    offset: u64,
    total: u64,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    elevated: bool,
}

fn partial_path(p: &Path) -> PathBuf {
    p.with_file_name(format!(".{}.lspart", p.file_name().unwrap_or_default().to_string_lossy()))
}

/// Chunked, resumable upload: PUT each chunk with its offset; GET returns bytes already stored.
async fn upload(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Query(q): Query<UploadQ>, body: Body) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, q.elevated)?;
    let final_path = PathBuf::from(&q.path);
    let part = partial_path(&final_path);
    let mut data = Vec::new();
    let mut s = body.into_data_stream();
    while let Some(c) = s.next().await {
        let c = c.map_err(|e| bad(e.to_string()))?;
        data.extend_from_slice(&c);
        if data.len() > 64 * 1024 * 1024 {
            return Err(bad("chunk too large (max 64 MB)"));
        }
    }
    let (offset, total, overwrite, elevated) = (q.offset, q.total, q.overwrite, q.elevated);
    let fp = final_path.clone();
    let res = blocking(elevated, move || {
        if let Some(d) = fp.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut f = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&part)?;
        let cur = f.metadata()?.len();
        if offset > cur {
            anyhow::bail!("offset {offset} beyond stored {cur}");
        }
        f.set_len(offset)?;
        f.seek(SeekFrom::Start(offset))?;
        f.write_all(&data)?;
        let now = offset + data.len() as u64;
        if now >= total {
            drop(f);
            let dest = if overwrite { fp.clone() } else { unique_path(&fp) };
            if overwrite && dest.exists() {
                std::fs::remove_file(&dest)?;
            }
            std::fs::rename(&part, &dest)?;
            return Ok(json!({ "done": true, "path": dest, "received": now }));
        }
        Ok(json!({ "done": false, "received": now }))
    })
    .await?;
    if res["done"] == true {
        st.db.audit(&ctx.ip, "upload", res["path"].as_str().unwrap_or(""));
        st.events.emit("fs_changed", json!({ "dir": final_path.parent() }));
    }
    Ok(Json(res))
}

async fn upload_status(Extension(ctx): Extension<Ctx>, Query(q): Query<PathQ>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, q.elevated)?;
    let n = blocking(q.elevated, move || Ok(std::fs::metadata(partial_path(Path::new(&q.path))).map(|m| m.len()).unwrap_or(0))).await?;
    Ok(Json(json!({ "received": n })))
}

#[derive(Deserialize)]
struct PathBody {
    path: String,
    #[serde(default)]
    elevated: bool,
}

async fn mkdir(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<PathBody>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, r.elevated)?;
    let p = PathBuf::from(&r.path);
    let p2 = p.clone();
    blocking(r.elevated, move || Ok(std::fs::create_dir_all(&p2)?)).await?;
    st.db.audit(&ctx.ip, "mkdir", &r.path);
    st.events.emit("fs_changed", json!({ "dir": p.parent() }));
    Ok(Json(json!({ "ok": true })))
}

async fn newfile(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<PathBody>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, r.elevated)?;
    let p = PathBuf::from(&r.path);
    let p2 = p.clone();
    blocking(r.elevated, move || {
        std::fs::OpenOptions::new().create_new(true).write(true).open(&p2)?;
        Ok(())
    })
    .await?;
    st.db.audit(&ctx.ip, "new_file", &r.path);
    st.events.emit("fs_changed", json!({ "dir": p.parent() }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RenameReq {
    from: String,
    to: String,
    #[serde(default)]
    elevated: bool,
}

async fn rename(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<RenameReq>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, r.elevated)?;
    let (from, to) = (r.from.clone(), r.to.clone());
    blocking(r.elevated, move || {
        if Path::new(&to).exists() && !from.eq_ignore_ascii_case(&to) {
            anyhow::bail!("{} already exists", to);
        }
        Ok(std::fs::rename(&from, &to)?)
    })
    .await?;
    st.db.audit(&ctx.ip, "rename", &format!("{} -> {}", r.from, r.to));
    st.events.emit("fs_changed", json!({ "dir": Path::new(&r.to).parent() }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct DeleteReq {
    paths: Vec<String>,
    #[serde(default)]
    permanent: bool,
    #[serde(default)]
    elevated: bool,
}

async fn remove(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<DeleteReq>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, r.elevated)?;
    let paths = r.paths.clone();
    let permanent = r.permanent;
    let errors = blocking(r.elevated, move || {
        let mut errors = vec![];
        for p in &paths {
            let res: anyhow::Result<()> = if permanent {
                let md = std::fs::symlink_metadata(p)?;
                if md.is_dir() {
                    std::fs::remove_dir_all(p).map_err(Into::into)
                } else {
                    std::fs::remove_file(p).map_err(Into::into)
                }
            } else {
                trash::delete(p).map_err(|e| anyhow::anyhow!("could not move to trash: {e}"))
            };
            if let Err(e) = res {
                errors.push(json!({ "path": p, "error": e.to_string() }));
            }
        }
        Ok(errors)
    })
    .await?;
    st.db.audit(&ctx.ip, if r.permanent { "delete_permanent" } else { "delete" }, &r.paths.join(", "));
    if let Some(first) = r.paths.first() {
        st.events.emit("fs_changed", json!({ "dir": Path::new(first).parent() }));
    }
    Ok(Json(json!({ "ok": errors.is_empty(), "errors": errors })))
}

#[derive(Deserialize)]
struct CopyReq {
    paths: Vec<String>,
    dest: String,
    #[serde(default)]
    elevated: bool,
}

async fn start_job(st: Shared, ctx: Ctx, r: CopyReq, is_move: bool) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, r.elevated)?;
    st.db.audit(&ctx.ip, if is_move { "move" } else { "copy" }, &format!("{} -> {}", r.paths.join(", "), r.dest));
    let id = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
    let job = Arc::new(Job {
        info: Mutex::new(JobInfo {
            id: id.clone(),
            kind: if is_move { "move" } else { "copy" }.into(),
            sources: r.paths.clone(),
            dest: r.dest.clone(),
            total: 0,
            done: 0,
            files_total: 0,
            files_done: 0,
            current: String::new(),
            status: "running".into(),
            error: None,
            started: crate::db::now(),
        }),
        cancel: AtomicBool::new(false),
    });
    st.fs_jobs.jobs.lock().insert(id.clone(), job.clone());
    st.db.audit(&ctx.ip, if is_move { "move" } else { "copy" }, &format!("{} -> {}", r.paths.join(", "), r.dest));
    let events = st.fs_jobs.events.clone();
    let elevated = r.elevated;
    let st2 = st.clone();
    tokio::task::spawn_blocking(move || {
        let sources: Vec<PathBuf> = r.paths.iter().map(PathBuf::from).collect();
        let res = as_user(elevated, || run_copy_job(&job, &events, &sources, Path::new(&r.dest), is_move));
        {
            let mut i = job.info.lock();
            match res {
                Ok(()) => i.status = "done".into(),
                Err(e) => {
                    i.status = if e.to_string() == "cancelled" { "cancelled".into() } else { "error".into() };
                    i.error = Some(e.to_string());
                }
            }
            i.current.clear();
        }
        events.emit("fs_job", &*job.info.lock());
        events.emit("fs_changed", json!({ "dir": r.dest }));
        // forget finished jobs after a while
        let id = job.info.lock().id.clone();
        std::thread::sleep(std::time::Duration::from_secs(600));
        st2.fs_jobs.jobs.lock().remove(&id);
    });
    Ok(Json(json!({ "ok": true, "job": id })))
}

async fn copy(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<CopyReq>) -> ApiResult<Json<Value>> {
    start_job(st, ctx, r, false).await
}
async fn mv(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<CopyReq>) -> ApiResult<Json<Value>> {
    start_job(st, ctx, r, true).await
}

async fn jobs(State(st): State<Shared>) -> Json<Value> {
    Json(json!(st.fs_jobs.list()))
}

async fn cancel_job(State(st): State<Shared>, axum::extract::Path(id): axum::extract::Path<String>) -> ApiResult<Json<Value>> {
    let j = st.fs_jobs.jobs.lock().get(&id).cloned().ok_or_else(|| not_found("no such job"))?;
    j.cancel.store(true, Ordering::Relaxed);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct SearchQ {
    path: String,
    q: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    content: bool,
    #[serde(default)]
    elevated: bool,
}

async fn search(Extension(ctx): Extension<Ctx>, Query(q): Query<SearchQ>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, q.elevated)?;
    if q.q.trim().is_empty() {
        return Err(bad("empty query"));
    }
    let elevated = q.elevated;
    let res = blocking(elevated, move || {
        let needle = q.q.to_lowercase();
        let glob = needle.contains('*') || needle.contains('?');
        let re = if glob {
            let pat = regex::escape(&needle).replace(r"\*", ".*").replace(r"\?", ".");
            Some(regex::Regex::new(&format!("^{pat}$"))?)
        } else {
            None
        };
        let started = Instant::now();
        let mut out = vec![];
        let mut truncated = false;
        let walker = walkdir::WalkDir::new(&q.path).follow_links(false).into_iter().filter_entry(|e| {
            q.hidden || e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.')
        });
        for e in walker.flatten() {
            if started.elapsed().as_secs() > 15 || out.len() >= 500 {
                truncated = true;
                break;
            }
            let name = e.file_name().to_string_lossy().to_lowercase();
            let mut hit = match &re {
                Some(r) => r.is_match(&name),
                None => name.contains(&needle),
            };
            if !hit && q.content && e.file_type().is_file() && e.metadata().map(|m| m.len() < 2 * 1024 * 1024).unwrap_or(false) {
                if let Ok(s) = std::fs::read_to_string(e.path()) {
                    hit = s.to_lowercase().contains(&needle);
                }
            }
            if hit && e.depth() > 0 {
                if let Ok(en) = entry_for(e.path()) {
                    out.push(en);
                }
            }
        }
        Ok(json!({ "results": out, "truncated": truncated }))
    })
    .await?;
    Ok(Json(res))
}

#[derive(Deserialize)]
struct FileQ {
    path: String,
    #[serde(default)]
    elevated: bool,
    /// For large files: the byte offset of the page to read.
    offset: Option<u64>,
}

async fn file_get(Extension(ctx): Extension<Ctx>, Query(q): Query<FileQ>) -> ApiResult<Json<Value>> {
    check_elevated(&ctx, q.elevated)?;
    let f = blocking(q.elevated, move || match q.offset {
        Some(o) if std::fs::metadata(&q.path).map(|m| m.len() > EDITOR_MAX).unwrap_or(false) => read_text_page(Path::new(&q.path), o),
        _ => read_text(Path::new(&q.path)),
    })
    .await?;
    Ok(Json(serde_json::to_value(f)?))
}

#[derive(Deserialize)]
struct SaveReq {
    #[serde(flatten)]
    file: TextFile,
    #[serde(default)]
    force: bool,
    #[serde(default)]
    elevated: bool,
}

async fn file_put(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<SaveReq>) -> ApiResult<Response> {
    check_elevated(&ctx, r.elevated)?;
    let path = r.file.path.clone();
    let elevated = r.elevated;
    let res = tokio::task::spawn_blocking(move || {
        as_user(elevated, || {
            let exp = if r.force { None } else { Some(r.file.etag.clone()) };
            match write_text(&r.file, exp.as_deref()) {
                Ok(etag) => Ok(etag),
                Err((StatusCode::CONFLICT, m)) => Err((StatusCode::CONFLICT, m, read_text(Path::new(&r.file.path)).ok())),
                Err((c, m)) => Err((c, m, None)),
            }
        })
    })
    .await
    .map_err(|e| bad(e.to_string()))?;
    match res {
        Ok(etag) => {
            st.db.audit(&ctx.ip, "file_save", &path);
            Ok(Json(json!({ "ok": true, "etag": etag })).into_response())
        }
        Err((code, msg, current)) => Ok((code, Json(json!({ "error": msg, "current": current }))).into_response()),
    }
}

async fn open_on_pc(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<PathBody>) -> ApiResult<Json<Value>> {
    let p = r.path.clone();
    tokio::task::spawn_blocking(move || {
        let path = Path::new(&p);
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if is_shortcut_ext(&ext) && !cfg!(windows) {
            if let Ok(r) = resolve_shortcut(path) {
                let args: Vec<String> = r.args.split_whitespace().map(String::from).collect();
                return crate::platform::launch_visible(&r.target, &args);
            }
        }
        crate::platform::launch_visible(&p, &[])
    })
    .await
    .map_err(|e| bad(e.to_string()))?
    .map_err(|e| bad(e.to_string()))?;
    st.db.audit(&ctx.ip, "open_on_pc", &r.path);
    Ok(Json(json!({ "ok": true })))
}

async fn favorites(State(st): State<Shared>) -> Json<Value> {
    Json(json!(get_json_list(&st, "fs_favorites")))
}

async fn set_favorites(State(st): State<Shared>, Json(v): Json<Vec<Value>>) -> Json<Value> {
    st.db.set("fs_favorites", &serde_json::to_string(&v).unwrap());
    Json(json!({ "ok": true }))
}

#[allow(dead_code)]
fn _unused(_: Elev) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_roundtrip() {
        for (enc, bom) in [("utf-8", false), ("utf-8", true), ("utf-16le", true), ("utf-16be", true), ("utf-16le", false)] {
            let text = "héllo\r\nwörld\r\n";
            let bytes = encode_text(text, enc, bom, "crlf").unwrap();
            let (t, e, b) = decode_text(&bytes).unwrap();
            assert_eq!(t, text, "{enc} {bom}");
            assert_eq!(e, enc);
            assert_eq!(b, bom);
            assert_eq!(detect_eol(&t), "crlf");
        }
        assert!(decode_text(&[0u8, 1, 2, 0, 0, 5, 0, 0, 9, 0, 0]).is_err());
        assert_eq!(decode_text(&[0x63, 0xE9]).unwrap().1, "latin1");
    }

    #[test]
    fn eol_conversion() {
        let b = encode_text("a\nb\r\nc", "utf-8", false, "lf").unwrap();
        assert_eq!(b, b"a\nb\nc");
        let b = encode_text("a\nb", "utf-8", false, "crlf").unwrap();
        assert_eq!(b, b"a\r\nb");
    }

    #[test]
    fn large_files_are_paged_by_line() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("big.log");
        let line = "0123456789 abcdefghij ünïcødé\n";
        let n = (EDITOR_MAX as usize / line.len()) + 50_000;
        std::fs::write(&p, line.repeat(n)).unwrap();
        let total = std::fs::metadata(&p).unwrap().len();
        let first = read_text(&p).unwrap();
        let pg = first.page.clone().unwrap();
        assert!(first.readonly);
        assert_eq!(pg.offset, 0);
        assert!(pg.len <= PAGE && pg.len > PAGE - line.len() as u64);
        assert!(first.text.ends_with('\n') && first.text.starts_with("0123"));
        // the next page starts where this one ended, on a line start
        let next = read_text_page(&p, pg.offset + pg.len).unwrap();
        assert_eq!(next.page.as_ref().unwrap().offset, pg.len);
        assert!(next.text.starts_with("0123"));
        // an offset in the middle of a line moves to the next line
        let mid = read_text_page(&p, 5).unwrap();
        assert_eq!(mid.page.unwrap().offset, line.len() as u64);
        // the last page reaches the end
        let last = read_text_page(&p, total - 10).unwrap();
        let lp = last.page.unwrap();
        assert_eq!(lp.offset + lp.len, total);
        // a page can't be saved over the whole file
        assert_eq!(write_text(&first, None).unwrap_err().0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn atomic_save_with_conflict() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.txt");
        std::fs::write(&p, "one").unwrap();
        let f = read_text(&p).unwrap();
        let mut f2 = f.clone();
        f2.text = "two".into();
        let new_etag = write_text(&f2, Some(&f.etag)).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        // stale etag → conflict
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&p, "three!").unwrap();
        let err = write_text(&f2, Some(&new_etag)).unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
    }

    #[test]
    fn shortcuts_url_and_desktop() {
        let d = tempfile::tempdir().unwrap();
        let u = d.path().join("site.url");
        std::fs::write(&u, "[InternetShortcut]\r\nURL=https://example.com/\r\n").unwrap();
        let r = resolve_shortcut(&u).unwrap();
        assert!(r.is_url);
        assert_eq!(r.target, "https://example.com/");
        let de = d.path().join("app.desktop");
        std::fs::write(&de, "[Desktop Entry]\nType=Application\nExec=/usr/bin/foo --bar %U\n").unwrap();
        let r = resolve_shortcut(&de).unwrap();
        assert_eq!(r.target, "/usr/bin/foo");
        assert_eq!(r.args, "--bar");
        let e = entry_for(&u).unwrap();
        assert_eq!(e.kind, "shortcut");
    }

    #[cfg(windows)]
    #[test]
    fn lnk_roundtrip() {
        // mslnk writes Windows shell links on any OS; lnk parses them back.
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("target.txt");
        std::fs::write(&target, "x").unwrap();
        let link = d.path().join("t.lnk");
        mslnk::ShellLink::new(&target).unwrap().create_lnk(&link).unwrap();
        let r = resolve_shortcut(&link).unwrap();
        assert!(r.target.ends_with("target.txt"), "{}", r.target);
    }

    #[test]
    fn range_parsing() {
        let mut h = HeaderMap::new();
        h.insert(header::RANGE, "bytes=10-19".parse().unwrap());
        assert_eq!(parse_range(&h, 100), Some((10, 19)));
        h.insert(header::RANGE, "bytes=-10".parse().unwrap());
        assert_eq!(parse_range(&h, 100), Some((90, 99)));
        h.insert(header::RANGE, "bytes=200-".parse().unwrap());
        assert_eq!(parse_range(&h, 100), None);
    }

    #[test]
    fn unique_names() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.txt");
        std::fs::write(&p, "").unwrap();
        assert_eq!(unique_path(&p).file_name().unwrap(), "a (1).txt");
    }
}
