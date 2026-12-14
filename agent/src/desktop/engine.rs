//! The desktop engine runs wherever the screen can be captured: in-process on Linux/macOS or
//! when LService runs inside the user's session, or in the per-session helper on Windows.
//!
//! Structure:
//! - one capture *stream* per region (display or "all"), shared by every viewer watching it;
//! - one *viewer* thread per connection: encodes frames from its stream with its own codec,
//!   scaling and bitrate, with ack-based flow control and refinement frames;
//! - desktop-level threads for the cursor, display changes, thumbnails, clipboard and audio;
//! - one input thread that owns the injector and remembers pressed keys per viewer.
use super::capture::{self, virtual_bounds, CursorShape, CursorState, DisplayInfo, Frame, Target};
use super::encode::{self, EncoderParams, VideoEncoder};
use super::input::{self, Button, Injector};
use super::proto::{self, ClientMsg, Codec, OutMsg};
use super::{clipboard::Clip, display_mode, keymap, privacy};
use parking_lot::{Condvar, Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tmpsc;

/// Parameters a viewer connects with.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ViewerParams {
    /// Display index, -1 for all displays, or unset for the primary display.
    pub display: Option<i32>,
    pub preset: String,
    /// Preferred codec ("auto" or a codec name).
    pub codec: String,
    /// Codecs the browser can decode, comma separated.
    pub codecs: String,
    pub fps: u32,
    pub maxw: u32,
    pub maxh: u32,
    pub audio: bool,
    pub thumbs: bool,
    pub clipboard: String,
    /// Upper bound from the PC's settings (0 = none). Overwritten by the server, so a browser
    /// can't raise it; forwarded to the desktop helper as part of the params.
    pub max_fps: u32,
    /// Show the "remote session" indicator at the PC while this viewer is connected.
    pub indicator: bool,
}

struct Preset {
    fps: u32,
    bitrate_1080p: u32,
    refine: bool,
    maxw: u32,
    jpeg_q: u8,
    adaptive: bool,
}

fn preset(name: &str) -> Preset {
    match name {
        "crisp" => Preset { fps: 30, bitrate_1080p: 8_000_000, refine: true, maxw: 0, jpeg_q: 90, adaptive: false },
        "smooth" => Preset { fps: 60, bitrate_1080p: 12_000_000, refine: false, maxw: 0, jpeg_q: 75, adaptive: false },
        "low" => Preset { fps: 20, bitrate_1080p: 1_200_000, refine: false, maxw: 1280, jpeg_q: 45, adaptive: true },
        _ => Preset { fps: 60, bitrate_1080p: 8_000_000, refine: true, maxw: 0, jpeg_q: 80, adaptive: true },
    }
}

// ---------------- streams ----------------

struct StreamState {
    gen: u64,
    frame: Option<Arc<Frame>>,
    secure: bool,
    error: Option<String>,
}

struct Stream {
    region: RwLock<DisplayInfo>,
    state: Mutex<StreamState>,
    cv: Condvar,
    subscribers: AtomicUsize,
    fps: AtomicUsize,
    keyframe_hint: AtomicBool,
}

impl Stream {
    fn wait_newer(&self, gen: u64, timeout: Duration) -> Option<(u64, Arc<Frame>)> {
        let mut s = self.state.lock();
        if s.gen <= gen {
            self.cv.wait_for(&mut s, timeout);
        }
        if s.gen > gen {
            s.frame.clone().map(|f| (s.gen, f))
        } else {
            None
        }
    }
}

fn stream_thread(target: Target, st: Arc<Stream>, stop: Arc<AtomicBool>) {
    let mut cap = match capture::open(&target) {
        Ok(c) => c,
        Err(e) => {
            st.state.lock().error = Some(e.to_string());
            st.cv.notify_all();
            return;
        }
    };
    tracing::info!("capture stream started ({})", cap.name());
    let mut prev: Option<Arc<Frame>> = None;
    let mut errors = 0;
    while st.subscribers.load(Ordering::Relaxed) > 0 && !stop.load(Ordering::Relaxed) {
        let fps = st.fps.load(Ordering::Relaxed).clamp(1, 120);
        let t0 = Instant::now();
        let region = st.region.read().clone();
        match cap.capture(&region) {
            Ok(Some(f)) => {
                errors = 0;
                let changed = prev.as_ref().map(|p| !p.same_as(&f)).unwrap_or(true) || st.keyframe_hint.swap(false, Ordering::Relaxed);
                if changed {
                    let f = Arc::new(f);
                    prev = Some(f.clone());
                    let mut s = st.state.lock();
                    s.gen += 1;
                    s.frame = Some(f);
                    s.secure = cap.secure_desktop();
                    s.error = None;
                    st.cv.notify_all();
                }
            }
            Ok(None) => {}
            Err(e) => {
                errors += 1;
                if errors == 1 || errors % 100 == 0 {
                    tracing::warn!("capture error: {e}");
                }
                st.state.lock().error = Some(e.to_string());
                std::thread::sleep(Duration::from_millis(200));
                if errors > 10 {
                    // reopen the backend (display reconfigured, desktop switched, ...)
                    if let Ok(c) = capture::open(&target) {
                        cap = c;
                    }
                    errors = 0;
                }
            }
        }
        let frame_time = Duration::from_micros(1_000_000 / fps as u64);
        if let Some(rest) = frame_time.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    tracing::info!("capture stream stopped");
}

// ---------------- viewers ----------------

enum Ctl {
    Ack(u32),
    Display(i32, bool),
    Quality { preset: Option<String>, codec: Option<String>, fps: Option<u32>, maxw: Option<u32>, maxh: Option<u32> },
    KeyFrame,
    Close,
}

struct Viewer {
    out: tmpsc::Sender<OutMsg>,
    ctl: mpsc::Sender<Ctl>,
    region: RwLock<DisplayInfo>,
    display: AtomicI32,
    audio: AtomicBool,
    thumbs: AtomicBool,
    last_cursor: Mutex<(i32, i32, bool, u32)>,
    wheel: Mutex<(f64, f64)>,
    indicator: bool,
}

impl Viewer {
    fn send_text(&self, v: serde_json::Value) {
        let _ = self.out.try_send(OutMsg::Text(v.to_string()));
    }
}

pub struct Desktop {
    pub target: Target,
    displays: RwLock<Vec<DisplayInfo>>,
    streams: Mutex<HashMap<i32, Arc<Stream>>>,
    viewers: Mutex<HashMap<u64, Arc<Viewer>>>,
    next_vid: AtomicU64,
    input_tx: mpsc::Sender<InputCmd>,
    cursor: Mutex<(CursorState, Option<CursorShape>)>,
    clip: Mutex<Option<Clip>>,
    privacy: Mutex<Option<Box<dyn privacy::Privacy>>>,
    privacy_state: Mutex<(bool, bool)>,
    res_revert: Mutex<HashMap<usize, display_mode::Revert>>,
    audio_stop: Mutex<Option<Arc<AtomicBool>>>,
    stop: Arc<AtomicBool>,
    bg_started: AtomicBool,
    clipboard_mode: RwLock<String>,
    pub codecs: Vec<Codec>,
}

enum InputCmd {
    Msg(u64, ClientMsg, DisplayInfo),
    Release(u64),
    Combo(String, mpsc::Sender<anyhow::Result<()>>),
    Text(String, mpsc::Sender<anyhow::Result<()>>),
    MouseAbs(i32, i32, String, String, mpsc::Sender<anyhow::Result<()>>),
}

impl Desktop {
    pub fn new(target: Target) -> anyhow::Result<Arc<Self>> {
        let mut cap = capture::open(&target)?;
        let displays = cap.displays()?;
        drop(cap);
        let (input_tx, input_rx) = mpsc::channel();
        let d = Arc::new(Self {
            target: target.clone(),
            displays: RwLock::new(displays),
            streams: Mutex::new(HashMap::new()),
            viewers: Mutex::new(HashMap::new()),
            next_vid: AtomicU64::new(1),
            input_tx,
            cursor: Mutex::new((CursorState::default(), None)),
            clip: Mutex::new(None),
            privacy: Mutex::new(None),
            privacy_state: Mutex::new((false, false)),
            res_revert: Mutex::new(HashMap::new()),
            audio_stop: Mutex::new(None),
            stop: Arc::new(AtomicBool::new(false)),
            bg_started: AtomicBool::new(false),
            clipboard_mode: RwLock::new("auto".into()),
            codecs: encode::supported_codecs(),
        });
        let t = target.clone();
        let weak = Arc::downgrade(&d);
        std::thread::Builder::new().name("desktop-input".into()).spawn(move || input_thread(t, input_rx, weak))?;
        Ok(d)
    }

    pub fn displays(&self) -> Vec<DisplayInfo> {
        self.displays.read().clone()
    }

    pub fn viewer_count(&self) -> usize {
        self.viewers.lock().len()
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        for v in self.viewers.lock().values() {
            let _ = v.ctl.send(Ctl::Close);
        }
        self.restore_privacy();
        self.revert_resolutions();
    }

    fn region_for(&self, idx: i32) -> DisplayInfo {
        let d = self.displays.read();
        if idx < 0 {
            return virtual_bounds(&d);
        }
        d.get(idx as usize).cloned().or_else(|| d.iter().find(|x| x.primary).cloned()).or_else(|| d.first().cloned()).unwrap_or_else(|| virtual_bounds(&d))
    }

    fn primary_index(&self) -> i32 {
        self.displays.read().iter().position(|d| d.primary).unwrap_or(0) as i32
    }

    fn stream(&self, idx: i32) -> Arc<Stream> {
        let mut streams = self.streams.lock();
        if let Some(s) = streams.get(&idx) {
            if s.subscribers.load(Ordering::Relaxed) > 0 {
                s.subscribers.fetch_add(1, Ordering::Relaxed);
                return s.clone();
            }
        }
        let s = Arc::new(Stream {
            region: RwLock::new(self.region_for(idx)),
            state: Mutex::new(StreamState { gen: 0, frame: None, secure: false, error: None }),
            cv: Condvar::new(),
            subscribers: AtomicUsize::new(1),
            fps: AtomicUsize::new(30),
            keyframe_hint: AtomicBool::new(false),
        });
        streams.insert(idx, s.clone());
        let (t, s2, stop) = (self.target.clone(), s.clone(), self.stop.clone());
        let _ = std::thread::Builder::new().name(format!("capture-{idx}")).spawn(move || stream_thread(t, s2, stop));
        s
    }

    fn release_stream(&self, s: &Arc<Stream>) {
        s.subscribers.fetch_sub(1, Ordering::Relaxed);
    }

    /// Open a viewer; frames and messages are delivered on `out`.
    pub fn open_viewer(self: &Arc<Self>, params: ViewerParams, out: tmpsc::Sender<OutMsg>) -> u64 {
        let vid = self.next_vid.fetch_add(1, Ordering::Relaxed);
        let (ctl_tx, ctl_rx) = mpsc::channel();
        // a remembered display that has since been unplugged falls back to the primary one
        let count = self.displays.read().len() as i32;
        let display = params.display.filter(|&d| d == -1 || (0..count).contains(&d)).unwrap_or_else(|| self.primary_index());
        let v = Arc::new(Viewer {
            out,
            ctl: ctl_tx,
            region: RwLock::new(self.region_for(display)),
            display: AtomicI32::new(display),
            audio: AtomicBool::new(params.audio),
            thumbs: AtomicBool::new(params.thumbs),
            last_cursor: Mutex::new((i32::MIN, i32::MIN, false, 0)),
            wheel: Mutex::new((0.0, 0.0)),
            indicator: params.indicator,
        });
        if params.indicator {
            super::indicator::viewer_started();
        }
        if !params.clipboard.is_empty() {
            *self.clipboard_mode.write() = params.clipboard.clone();
        }
        self.viewers.lock().insert(vid, v.clone());
        self.ensure_background();
        if params.audio {
            self.update_audio();
        }
        let me = self.clone();
        let _ = std::thread::Builder::new().name(format!("viewer-{vid}")).spawn(move || me.viewer_thread(vid, v, params, ctl_rx));
        vid
    }

    pub fn close_viewer(self: &Arc<Self>, vid: u64) {
        if let Some(v) = self.viewers.lock().remove(&vid) {
            let _ = v.ctl.send(Ctl::Close);
            if v.indicator {
                super::indicator::viewer_stopped();
            }
        }
        let _ = self.input_tx.send(InputCmd::Release(vid));
        self.update_audio();
        if self.viewers.lock().is_empty() {
            self.restore_privacy();
            self.revert_resolutions();
        }
    }

    fn hello(&self, v: &Viewer, codec: Codec, fw: u32, fh: u32) {
        let r = v.region.read().clone();
        v.send_text(json!({
            "t": "switched",
            "display": v.display.load(Ordering::Relaxed),
            "x": r.x, "y": r.y, "w": r.width, "h": r.height,
            "fw": fw, "fh": fh,
            "codec": codec,
            "displays": self.displays(),
            "privacy": { "blank": self.privacy_state.lock().0, "block": self.privacy_state.lock().1 },
        }));
    }

    fn choose_codec(&self, params: &ViewerParams) -> Codec {
        let client: HashSet<String> = params.codecs.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect();
        let ok = |c: Codec| {
            let name = serde_json::to_value(c).unwrap().as_str().unwrap().to_string();
            (client.is_empty() && c == Codec::Jpeg) || client.contains(&name)
        };
        if !params.codec.is_empty() && params.codec != "auto" {
            if let Ok(c) = serde_json::from_value::<Codec>(json!(params.codec)) {
                if self.codecs.contains(&c) && ok(c) {
                    return c;
                }
            }
        }
        for c in &self.codecs {
            if ok(*c) {
                return *c;
            }
        }
        Codec::Jpeg
    }

    fn viewer_thread(self: Arc<Self>, vid: u64, v: Arc<Viewer>, mut params: ViewerParams, ctl: mpsc::Receiver<Ctl>) {
        let mut display = v.display.load(Ordering::Relaxed);
        let mut stream = self.stream(display);
        let mut p = preset(&params.preset);
        let cap = if params.max_fps > 0 { params.max_fps.min(120) } else { 120 };
        let mut fps = if params.fps > 0 { params.fps.min(p.fps.max(params.fps)) } else { p.fps }.min(cap);
        let mut codec = self.choose_codec(&params);
        let mut encoder: Option<Box<dyn VideoEncoder>> = None;
        let mut enc_dims = (0u32, 0u32);
        let mut bitrate = 0u32;
        let mut seq: u32 = 0;
        let mut gen = 0u64;
        let mut inflight: VecDeque<(u32, Instant)> = VecDeque::new();
        let mut rtts: VecDeque<f64> = VecDeque::new();
        let mut last_adapt = Instant::now();
        let mut force_key = true;
        let mut last_frame: Option<Arc<Frame>> = None;
        let mut last_change = Instant::now();
        let mut refined = true;
        let mut last_secure = false;
        let mut last_error_sent: Option<String> = None;
        let t0 = Instant::now();
        let mut stats = (0u32, 0usize, Instant::now(), 0f64);
        stream.fps.store(fps as usize, Ordering::Relaxed);
        stream.keyframe_hint.store(true, Ordering::Relaxed);
        self.hello(&v, codec, 0, 0);
        'outer: loop {
            // control messages
            loop {
                match ctl.try_recv() {
                    Ok(Ctl::Ack(s)) => {
                        while let Some((q, at)) = inflight.front() {
                            if *q <= s {
                                rtts.push_back(at.elapsed().as_secs_f64() * 1000.0);
                                if rtts.len() > 30 {
                                    rtts.pop_front();
                                }
                                inflight.pop_front();
                            } else {
                                break;
                            }
                        }
                    }
                    Ok(Ctl::Display(i, center)) => {
                        let i = if i >= self.displays.read().len() as i32 { self.primary_index() } else { i };
                        if i != display {
                            self.release_stream(&stream);
                            display = i;
                            v.display.store(i, Ordering::Relaxed);
                            stream = self.stream(display);
                            stream.fps.store(fps as usize, Ordering::Relaxed);
                            stream.keyframe_hint.store(true, Ordering::Relaxed);
                            *v.region.write() = self.region_for(display);
                            gen = 0;
                            force_key = true;
                            inflight.clear();
                            *v.last_cursor.lock() = (i32::MIN, i32::MIN, false, 0);
                            self.hello(&v, codec, enc_dims.0, enc_dims.1);
                        }
                        if center && display >= 0 {
                            let r = v.region.read().clone();
                            let (tx, _rx) = mpsc::channel();
                            let _ = self.input_tx.send(InputCmd::MouseAbs(r.x + r.width as i32 / 2, r.y + r.height as i32 / 2, String::new(), "move".into(), tx));
                        }
                    }
                    Ok(Ctl::Quality { preset: pr, codec: c, fps: f, maxw, maxh }) => {
                        if let Some(pr) = pr {
                            params.preset = pr;
                            p = preset(&params.preset);
                            fps = p.fps.min(cap);
                        }
                        if let Some(c) = c {
                            params.codec = c;
                        }
                        if let Some(f) = f.filter(|f| *f > 0) {
                            fps = f.min(cap);
                        }
                        if let Some(w) = maxw {
                            params.maxw = w;
                        }
                        if let Some(h) = maxh {
                            params.maxh = h;
                        }
                        stream.fps.store(fps as usize, Ordering::Relaxed);
                        let nc = self.choose_codec(&params);
                        if nc != codec {
                            codec = nc;
                        }
                        encoder = None;
                        force_key = true;
                        gen = 0;
                        stream.keyframe_hint.store(true, Ordering::Relaxed);
                        self.hello(&v, codec, enc_dims.0, enc_dims.1);
                    }
                    Ok(Ctl::KeyFrame) => {
                        force_key = true;
                        gen = 0;
                        inflight.clear();
                    }
                    Ok(Ctl::Close) | Err(mpsc::TryRecvError::Disconnected) => break 'outer,
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            if v.out.is_closed() || self.stop.load(Ordering::Relaxed) {
                break;
            }
            self.send_cursor(&v);
            // flow control: at most 3 frames in flight (more on fast links)
            let window = if rtts.iter().sum::<f64>() / (rtts.len().max(1) as f64) < 40.0 { 4 } else { 2 };
            if inflight.len() >= window {
                if inflight.front().map(|(_, t)| t.elapsed() > Duration::from_secs(5)).unwrap_or(false) {
                    // lost acks (e.g. client tab backgrounded): start over with a keyframe
                    inflight.clear();
                    force_key = true;
                    gen = 0;
                }
                std::thread::sleep(Duration::from_millis(3));
                continue;
            }
            let frame_interval = Duration::from_micros(1_000_000 / fps.max(1) as u64);
            let next = stream.wait_newer(gen, frame_interval.min(Duration::from_millis(16)));
            {
                let s = stream.state.lock();
                if s.secure != last_secure {
                    last_secure = s.secure;
                    v.send_text(json!({ "t": "secure", "on": s.secure }));
                }
                if s.error != last_error_sent {
                    last_error_sent = s.error.clone();
                    v.send_text(json!({ "t": "capture_error", "error": s.error }));
                }
            }
            // every 2 s, also while the screen is still (0 fps)
            if stats.2.elapsed() > Duration::from_secs(2) {
                let secs = stats.2.elapsed().as_secs_f64();
                let rtt = rtts.iter().sum::<f64>() / rtts.len().max(1) as f64;
                v.send_text(json!({ "t": "stats", "fps": (stats.0 as f64 / secs).round(), "kbps": (stats.1 as f64 * 8.0 / secs / 1000.0).round(), "enc_ms": (stats.3 / stats.0.max(1) as f64 * 10.0).round() / 10.0, "rtt": rtt.round(), "bitrate": bitrate / 1000, "codec": codec, "encoder": encoder.as_ref().map(|e| e.name()) }));
                stats = (0, 0, Instant::now(), 0.0);
            }
            let frame = match next {
                Some((g, f)) => {
                    gen = g;
                    last_change = Instant::now();
                    refined = false;
                    f
                }
                None => {
                    // idle: send a lossless refinement once the picture has been still for a moment
                    if p.refine && !refined && codec != Codec::Jpeg && last_change.elapsed() > Duration::from_millis(350) {
                        refined = true;
                        if let Some(f) = &last_frame {
                            let scaled = encode::scale(f, eff_maxw(&params, &p), params.maxh);
                            let src = scaled.as_ref().unwrap_or(f);
                            if let Ok(img) = encode::refine_webp(src) {
                                let _ = v.out.blocking_send(OutMsg::Bin(proto::refine(display as u16, seq, &img)));
                            }
                        }
                    }
                    continue;
                }
            };
            last_frame = Some(frame.clone());
            let scaled = encode::scale(&frame, eff_maxw(&params, &p), params.maxh);
            let f: &Frame = scaled.as_ref().unwrap_or(&frame);
            let (fw, fh) = (f.width & !1, f.height & !1);
            if encoder.is_none() || enc_dims != (fw, fh) {
                let px = (fw as u64 * fh as u64).max(1);
                bitrate = ((p.bitrate_1080p as u64 * px / (1920 * 1080)).clamp(600_000, 40_000_000)) as u32;
                let e = encode::create(codec, &EncoderParams { width: fw, height: fh, fps, bitrate, jpeg_quality: p.jpeg_q });
                if e.codec() != codec {
                    codec = e.codec();
                }
                tracing::info!("viewer {vid}: {}x{} {:?} via {} @ {} kbps", fw, fh, codec, e.name(), bitrate / 1000);
                encoder = Some(e);
                enc_dims = (fw, fh);
                force_key = true;
                self.hello(&v, codec, fw, fh);
            }
            let t_enc = Instant::now();
            let enc = match encoder.as_mut().unwrap().encode(f, force_key) {
                Ok(Some(e)) => e,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!("encode error: {e}; falling back to JPEG");
                    codec = Codec::Jpeg;
                    encoder = None;
                    continue;
                }
            };
            force_key = false;
            seq = seq.wrapping_add(1);
            let mut msg = proto::video_header(codec, enc.key, display as u16, seq, fw, fh, t0.elapsed().as_millis() as u32, enc.data.len());
            msg.extend_from_slice(&enc.data);
            stats.0 += 1;
            stats.1 += msg.len();
            stats.3 += t_enc.elapsed().as_secs_f64() * 1000.0;
            inflight.push_back((seq, Instant::now()));
            if v.out.blocking_send(OutMsg::Bin(msg)).is_err() {
                break;
            }
            // adaptive bitrate
            if p.adaptive && last_adapt.elapsed() > Duration::from_secs(3) && rtts.len() >= 10 {
                last_adapt = Instant::now();
                let rtt = rtts.iter().sum::<f64>() / rtts.len() as f64;
                let base = p.bitrate_1080p as f64 * (fw as f64 * fh as f64) / (1920.0 * 1080.0);
                let nb = if rtt > 180.0 { (bitrate as f64 * 0.7).max(400_000.0) } else if rtt < 60.0 { (bitrate as f64 * 1.15).min(base * 1.5) } else { bitrate as f64 };
                if (nb - bitrate as f64).abs() > bitrate as f64 * 0.1 {
                    bitrate = nb as u32;
                    if let Some(e) = encoder.as_mut() {
                        e.set_bitrate(bitrate);
                    }
                }
            }
        }
        self.release_stream(&stream);
        let _ = v.out.try_send(OutMsg::Close("closed".into()));
    }

    fn send_cursor(&self, v: &Viewer) {
        let (c, shape) = {
            let g = self.cursor.lock();
            (g.0.clone(), g.1.as_ref().map(|s| s.id))
        };
        let r = v.region.read().clone();
        let inside = c.x >= r.x && c.y >= r.y && c.x < r.x + r.width as i32 && c.y < r.y + r.height as i32;
        let (lx, ly) = (c.x - r.x, c.y - r.y);
        let mut last = v.last_cursor.lock();
        if let Some(id) = shape {
            if id != last.3 {
                last.3 = id;
                if let Some(s) = self.cursor.lock().1.clone() {
                    if let Some(png) = shape_png(&s) {
                        let _ = v.out.try_send(OutMsg::Bin(proto::cursor_shape(s.id, s.width as u16, s.height as u16, s.hot_x as u16, s.hot_y as u16, &png)));
                    }
                }
            }
        }
        if (lx, ly, inside) != (last.0, last.1, last.2) {
            *last = (lx, ly, inside, last.3);
            let _ = v.out.try_send(OutMsg::Bin(proto::cursor_pos(lx, ly, inside && c.visible)));
        }
    }

    /// Cursor polling, display-change detection, thumbnails, clipboard and privacy upkeep.
    fn ensure_background(self: &Arc<Self>) {
        if self.bg_started.swap(true, Ordering::Relaxed) {
            return;
        }
        let me = Arc::downgrade(self);
        let target = self.target.clone();
        let _ = std::thread::Builder::new().name("desktop-bg".into()).spawn(move || {
            let mut cap = match capture::open(&target) {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!("cursor/thumbnail capture unavailable: {e}");
                    return;
                }
            };
            let mut last_disp = Instant::now();
            let mut last_thumb = Instant::now() - Duration::from_secs(10);
            let mut last_clip = Instant::now();
            let mut last_priv = Instant::now();
            loop {
                let Some(d) = me.upgrade() else { break };
                if d.stop.load(Ordering::Relaxed) {
                    break;
                }
                if d.viewers.lock().is_empty() {
                    d.bg_started.store(false, Ordering::Relaxed);
                    break;
                }
                if let Some(c) = cap.cursor() {
                    let shape = if c.shape_id != d.cursor.lock().0.shape_id || d.cursor.lock().1.is_none() { cap.cursor_shape() } else { None };
                    let mut g = d.cursor.lock();
                    g.0 = c;
                    if shape.is_some() {
                        g.1 = shape;
                    }
                }
                if last_disp.elapsed() > Duration::from_secs(2) {
                    last_disp = Instant::now();
                    if let Ok(nd) = cap.displays() {
                        if nd != *d.displays.read() {
                            tracing::info!("display layout changed: {} display(s)", nd.len());
                            *d.displays.write() = nd.clone();
                            for (idx, s) in d.streams.lock().iter() {
                                *s.region.write() = d.region_for(*idx);
                            }
                            for v in d.viewers.lock().values() {
                                let i = v.display.load(Ordering::Relaxed);
                                *v.region.write() = d.region_for(i);
                                v.send_text(json!({ "t": "displays", "displays": nd }));
                                let _ = v.ctl.send(Ctl::KeyFrame);
                            }
                        }
                    }
                }
                let want_thumbs = d.viewers.lock().values().any(|v| v.thumbs.load(Ordering::Relaxed));
                if want_thumbs && last_thumb.elapsed() > Duration::from_millis(1500) {
                    last_thumb = Instant::now();
                    let disps = d.displays();
                    for di in &disps {
                        // reuse a live stream's frame when there is one
                        let live = d.streams.lock().get(&(di.index as i32)).filter(|s| s.subscribers.load(Ordering::Relaxed) > 0).and_then(|s| s.state.lock().frame.clone());
                        let frame = match live {
                            Some(f) => Some(f),
                            None => cap.capture(di).ok().flatten().map(Arc::new),
                        };
                        if let Some(f) = frame {
                            if let Ok(jpg) = encode::jpeg::thumbnail(&f, 320) {
                                let msg = proto::thumb(di.index as u16, &jpg);
                                for v in d.viewers.lock().values().filter(|v| v.thumbs.load(Ordering::Relaxed)) {
                                    let _ = v.out.try_send(OutMsg::Bin(msg.clone()));
                                }
                            }
                        }
                    }
                }
                if last_clip.elapsed() > Duration::from_millis(800) && d.clipboard_mode.read().as_str() == "auto" {
                    last_clip = Instant::now();
                    let msg = d.with_clip(|c| c.poll_changed());
                    if let Some(m) = msg.flatten() {
                        for v in d.viewers.lock().values() {
                            v.send_text(m.clone());
                        }
                    }
                }
                if last_priv.elapsed() > Duration::from_millis(500) {
                    last_priv = Instant::now();
                    if let Some(p) = d.privacy.lock().as_mut() {
                        p.tick();
                    }
                }
                drop(d);
                std::thread::sleep(Duration::from_millis(16));
            }
        });
    }

    fn with_clip<T>(&self, f: impl FnOnce(&mut Clip) -> T) -> Option<T> {
        let mut g = self.clip.lock();
        if g.is_none() {
            #[cfg(target_os = "linux")]
            {
                // arboard reads DISPLAY/XAUTHORITY from the environment
                if let Some(dsp) = &self.target.display {
                    std::env::set_var("DISPLAY", dsp);
                }
                if let Some(x) = &self.target.xauthority {
                    std::env::set_var("XAUTHORITY", x);
                }
            }
            *g = Some(Clip::new());
        }
        g.as_mut().map(f)
    }

    fn update_audio(self: &Arc<Self>) {
        let want = self.viewers.lock().values().any(|v| v.audio.load(Ordering::Relaxed));
        let mut a = self.audio_stop.lock();
        match (want, a.is_some()) {
            (true, false) => {
                let stop = Arc::new(AtomicBool::new(false));
                *a = Some(stop.clone());
                let me = Arc::downgrade(self);
                let _ = std::thread::Builder::new().name("desktop-audio".into()).spawn(move || {
                    let me2 = me.clone();
                    let res = super::audio::run(stop, move |msg| {
                        if let Some(d) = me2.upgrade() {
                            for v in d.viewers.lock().values().filter(|v| v.audio.load(Ordering::Relaxed)) {
                                let _ = v.out.try_send(OutMsg::Bin(msg.clone()));
                            }
                        }
                    });
                    if let Err(e) = res {
                        tracing::warn!("audio capture: {e}");
                        if let Some(d) = me.upgrade() {
                            for v in d.viewers.lock().values().filter(|v| v.audio.load(Ordering::Relaxed)) {
                                v.send_text(json!({ "t": "audio_error", "error": e.to_string() }));
                            }
                            *d.audio_stop.lock() = None;
                        }
                    }
                });
            }
            (false, true) => {
                if let Some(s) = a.take() {
                    s.store(true, Ordering::Relaxed);
                }
            }
            _ => {}
        }
    }

    fn restore_privacy(&self) {
        let mut p = self.privacy.lock();
        if let Some(pr) = p.as_mut() {
            let _ = pr.set(false, false);
        }
        *p = None;
        *self.privacy_state.lock() = (false, false);
    }

    fn revert_resolutions(&self) {
        for (_, r) in self.res_revert.lock().drain() {
            if let Err(e) = display_mode::revert(&self.target, r) {
                tracing::warn!("could not restore resolution: {e}");
            }
        }
    }

    /// Handle a message from a viewer's socket.
    pub fn client_msg(self: &Arc<Self>, vid: u64, text: &str) {
        let Ok(msg) = serde_json::from_str::<ClientMsg>(text) else { return };
        let Some(v) = self.viewers.lock().get(&vid).cloned() else { return };
        match msg {
            ClientMsg::Ack { seq } => {
                let _ = v.ctl.send(Ctl::Ack(seq));
            }
            ClientMsg::Display { i, center } => {
                let _ = v.ctl.send(Ctl::Display(i, center));
            }
            ClientMsg::Quality { preset, codec, fps, maxw, maxh } => {
                let _ = v.ctl.send(Ctl::Quality { preset, codec, fps, maxw, maxh });
            }
            ClientMsg::KeyFrame => {
                let _ = v.ctl.send(Ctl::KeyFrame);
            }
            ClientMsg::Thumbs { on } => v.thumbs.store(on, Ordering::Relaxed),
            ClientMsg::Audio { on } => {
                v.audio.store(on, Ordering::Relaxed);
                self.update_audio();
            }
            ClientMsg::Clip { text, image, files } => {
                let r = self.with_clip(|c| c.set(text, image, files));
                if let Some(Err(e)) = r {
                    v.send_text(json!({ "t": "error", "error": format!("clipboard: {e}") }));
                }
            }
            ClientMsg::ClipGet => {
                if let Some(Some(m)) = self.with_clip(|c| c.read()) {
                    v.send_text(m);
                } else {
                    v.send_text(json!({ "t": "clip", "empty": true }));
                }
            }
            ClientMsg::Privacy { blank, block } => {
                let mut p = self.privacy.lock();
                if p.is_none() && (blank || block) {
                    match privacy::open(&self.target) {
                        Ok(x) => *p = Some(x),
                        Err(e) => {
                            v.send_text(json!({ "t": "error", "error": format!("privacy: {e}") }));
                            return;
                        }
                    }
                }
                let r = p.as_mut().map(|x| x.set(blank, block)).unwrap_or(Ok(()));
                if let Err(e) = r {
                    v.send_text(json!({ "t": "error", "error": format!("privacy: {e}") }));
                } else {
                    *self.privacy_state.lock() = (blank, block);
                    for o in self.viewers.lock().values() {
                        o.send_text(json!({ "t": "privacy", "blank": blank, "block": block }));
                    }
                }
            }
            ClientMsg::Resolution { w, h } => {
                let idx = v.display.load(Ordering::Relaxed);
                if idx < 0 {
                    v.send_text(json!({ "t": "error", "error": "pick a single display to change its resolution" }));
                    return;
                }
                let region = v.region.read().clone();
                let res = if w == 0 {
                    match self.res_revert.lock().remove(&(idx as usize)) {
                        Some(r) => display_mode::revert(&self.target, r).map(|_| None),
                        None => Ok(None),
                    }
                } else {
                    display_mode::set(&self.target, &region, w, h).map(Some)
                };
                match res {
                    Ok(Some(revert)) => {
                        self.res_revert.lock().entry(idx as usize).or_insert(revert);
                        v.send_text(json!({ "t": "res", "ok": true }));
                    }
                    Ok(None) => v.send_text(json!({ "t": "res", "ok": true, "reset": true })),
                    Err(e) => v.send_text(json!({ "t": "error", "error": format!("resolution: {e}") })),
                }
            }
            other => {
                let region = v.region.read().clone();
                // fold wheel deltas into whole notches per viewer
                if let ClientMsg::Wheel { dx, dy } = &other {
                    let mut w = v.wheel.lock();
                    w.0 += dx;
                    w.1 += dy;
                }
                let _ = self.input_tx.send(InputCmd::Msg(vid, other, region));
            }
        }
    }

    pub async fn inject_combo(&self, combo: &str) -> anyhow::Result<()> {
        let (tx, rx) = mpsc::channel();
        self.input_tx.send(InputCmd::Combo(combo.into(), tx))?;
        tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(5))).await??
    }
    pub async fn inject_text(&self, text: &str) -> anyhow::Result<()> {
        let (tx, rx) = mpsc::channel();
        self.input_tx.send(InputCmd::Text(text.into(), tx))?;
        tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(30))).await??
    }
    /// Mouse step for action apps: coordinates relative to `display` (primary by default).
    pub async fn inject_mouse(&self, x: i32, y: i32, display: Option<usize>, button: &str, action: &str) -> anyhow::Result<()> {
        let r = self.region_for(display.map(|d| d as i32).unwrap_or_else(|| self.primary_index()));
        let (tx, rx) = mpsc::channel();
        self.input_tx.send(InputCmd::MouseAbs(r.x + x, r.y + y, button.into(), action.into(), tx))?;
        tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(5))).await??
    }
    pub fn wheel_take(&self, vid: u64, fine: bool) -> (i32, i32) {
        let Some(v) = self.viewers.lock().get(&vid).cloned() else { return (0, 0) };
        let mut w = v.wheel.lock();
        if fine {
            let (dx, dy) = ((w.0 * 120.0) as i32, (w.1 * 120.0) as i32);
            w.0 -= dx as f64 / 120.0;
            w.1 -= dy as f64 / 120.0;
            (dx, dy)
        } else {
            let (dx, dy) = (w.0.trunc() as i32, w.1.trunc() as i32);
            w.0 -= dx as f64;
            w.1 -= dy as f64;
            (dx, dy)
        }
    }
}

fn eff_maxw(params: &ViewerParams, p: &Preset) -> u32 {
    match (params.maxw, p.maxw) {
        (0, m) => m,
        (c, 0) => c,
        (c, m) => c.min(m),
    }
}

fn shape_png(s: &CursorShape) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(s.width, s.height, s.rgba.clone())?;
    let mut out = vec![];
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

fn input_thread(target: Target, rx: mpsc::Receiver<InputCmd>, desk: std::sync::Weak<Desktop>) {
    let mut inj: Option<Box<dyn Injector>> = None;
    let mut pressed: HashMap<u64, (HashSet<String>, HashSet<u8>)> = HashMap::new();
    let get = |inj: &mut Option<Box<dyn Injector>>| -> anyhow::Result<()> {
        if inj.is_none() {
            *inj = Some(input::open(&target)?);
        }
        Ok(())
    };
    while let Ok(cmd) = rx.recv() {
        if let Err(e) = get(&mut inj) {
            tracing::warn!("input unavailable: {e}");
            match cmd {
                InputCmd::Combo(_, tx) | InputCmd::Text(_, tx) | InputCmd::MouseAbs(_, _, _, _, tx) => {
                    let _ = tx.send(Err(anyhow::anyhow!("input unavailable: {e}")));
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let i = inj.as_mut().unwrap();
        let res: anyhow::Result<()> = (|| {
            match cmd {
                InputCmd::Msg(vid, m, r) => {
                    let st = pressed.entry(vid).or_default();
                    match m {
                        ClientMsg::Move { x, y, g } => {
                            if g {
                                i.move_abs(x.round() as i32, y.round() as i32)?
                            } else {
                                i.move_abs(r.x + x.round() as i32, r.y + y.round() as i32)?
                            }
                        }
                        ClientMsg::MoveRel { dx, dy } => i.move_rel(dx.round() as i32, dy.round() as i32)?,
                        ClientMsg::Button { b, d } => {
                            if let Some(btn) = Button::from_index(b) {
                                if d {
                                    st.1.insert(b);
                                } else {
                                    st.1.remove(&b);
                                }
                                i.button(btn, d)?;
                            }
                        }
                        ClientMsg::Wheel { .. } => {
                            if let Some(d) = desk.upgrade() {
                                let fine = i.supports_fine_wheel();
                                let (dx, dy) = d.wheel_take(vid, fine);
                                if dx != 0 || dy != 0 {
                                    if fine {
                                        i.wheel_fine(dx, dy)?;
                                    } else {
                                        i.wheel(dx, dy)?;
                                    }
                                }
                            }
                        }
                        ClientMsg::Key { c, d } => {
                            if keymap::lookup(&c).is_some() {
                                if d {
                                    st.0.insert(c.clone());
                                } else {
                                    st.0.remove(&c);
                                }
                                i.key(&c, d)?;
                            }
                        }
                        ClientMsg::Text { s } => i.text(&s)?,
                        ClientMsg::Combo { s } => combo(i.as_mut(), &s)?,
                        ClientMsg::Sas => {
                            // Windows handles SAS in the service; elsewhere send the key combo.
                            combo(i.as_mut(), "Ctrl+Alt+Delete")?;
                        }
                        ClientMsg::ReleaseAll => release(i.as_mut(), st),
                        _ => {}
                    }
                }
                InputCmd::Release(vid) => {
                    if let Some(mut st) = pressed.remove(&vid) {
                        release(i.as_mut(), &mut st);
                    }
                }
                InputCmd::Combo(s, tx) => {
                    let _ = tx.send(combo(i.as_mut(), &s));
                }
                InputCmd::Text(s, tx) => {
                    let _ = tx.send(i.text(&s));
                }
                InputCmd::MouseAbs(x, y, button, action, tx) => {
                    let r = (|| {
                        i.move_abs(x, y)?;
                        let b = match button.as_str() {
                            "right" => Button::Right,
                            "middle" => Button::Middle,
                            _ => Button::Left,
                        };
                        match action.as_str() {
                            "move" | "" => {}
                            "down" => i.button(b, true)?,
                            "up" => i.button(b, false)?,
                            "double" => {
                                for _ in 0..2 {
                                    i.button(b, true)?;
                                    i.button(b, false)?;
                                }
                            }
                            _ => {
                                i.button(b, true)?;
                                i.button(b, false)?;
                            }
                        }
                        Ok(())
                    })();
                    let _ = tx.send(r);
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            tracing::debug!("input error: {e}");
            // the backend may need reopening (desktop switch, X server restart)
            inj = None;
        }
    }
}

fn combo(i: &mut dyn Injector, s: &str) -> anyhow::Result<()> {
    let keys = keymap::parse_combo(s).map_err(|e| anyhow::anyhow!(e))?;
    for k in &keys {
        i.key(k, true)?;
        std::thread::sleep(Duration::from_millis(8));
    }
    for k in keys.iter().rev() {
        i.key(k, false)?;
    }
    Ok(())
}

fn release(i: &mut dyn Injector, st: &mut (HashSet<String>, HashSet<u8>)) {
    for k in st.0.drain() {
        let _ = i.key(&k, false);
    }
    for b in st.1.drain() {
        if let Some(btn) = Button::from_index(b) {
            let _ = i.button(btn, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_viewer_produces_video_and_cursor() {
        std::env::set_var("LSERVICE_FAKE_DESKTOP", "1");
        let d = Desktop::new(Target::default()).unwrap();
        assert_eq!(d.displays().len(), 2);
        let (tx, mut rx) = tmpsc::channel(64);
        let vid = d.open_viewer(ViewerParams { codecs: "h264,jpeg".into(), preset: "smooth".into(), ..Default::default() }, tx);
        let deadline = Instant::now() + Duration::from_secs(10);
        let (mut video, mut switched) = (0, false);
        while Instant::now() < deadline && (video < 3 || !switched) {
            match rx.try_recv() {
                Ok(OutMsg::Bin(b)) if b[0] == proto::T_VIDEO => {
                    video += 1;
                    let seq = u32::from_le_bytes(b[5..9].try_into().unwrap());
                    d.client_msg(vid, &format!(r#"{{"t":"ack","seq":{seq}}}"#));
                }
                Ok(OutMsg::Text(t)) if t.contains("switched") => switched = true,
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        assert!(switched, "no hello");
        assert!(video >= 3, "only {video} frames");
        // switch to display 2 and get a frame with its size
        d.client_msg(vid, r#"{"t":"display","i":1}"#);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = false;
        while Instant::now() < deadline && !got {
            if let Ok(OutMsg::Bin(b)) = rx.try_recv() {
                if b[0] == proto::T_VIDEO && u16::from_le_bytes([b[3], b[4]]) == 1 {
                    assert_eq!(u32::from_le_bytes(b[9..13].try_into().unwrap()), 800);
                    got = true;
                }
                if b[0] == proto::T_VIDEO {
                    let seq = u32::from_le_bytes(b[5..9].try_into().unwrap());
                    d.client_msg(vid, &format!(r#"{{"t":"ack","seq":{seq}}}"#));
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(got, "no frame from display 2");
        d.close_viewer(vid);
        d.shutdown();
    }
}
