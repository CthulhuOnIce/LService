//! Desktop audio: Linux PulseAudio/PipeWire monitor source, Windows WASAPI loopback (cpal).
//! Encoded to Opus (20 ms, 48 kHz stereo); PCM if built without Opus.
use super::proto;
use std::sync::atomic::AtomicBool;
#[cfg(any(target_os = "linux", windows))]
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
pub const FRAME: usize = 960; // 20 ms per channel

/// Packs interleaved stereo i16 samples into 20 ms protocol messages.
pub struct Packer {
    pending: Vec<i16>,
    seq: u32,
    #[cfg(feature = "opus")]
    enc: Option<audiopus::coder::Encoder>,
}

impl Default for Packer {
    fn default() -> Self {
        Self::new()
    }
}

impl Packer {
    pub fn new() -> Self {
        #[cfg(feature = "opus")]
        let enc = audiopus::coder::Encoder::new(audiopus::SampleRate::Hz48000, audiopus::Channels::Stereo, audiopus::Application::LowDelay)
            .map(|mut e| {
                let _ = e.set_bitrate(audiopus::Bitrate::BitsPerSecond(128_000));
                e
            })
            .ok();
        Self {
            pending: Vec::with_capacity(FRAME * CHANNELS * 4),
            seq: 0,
            #[cfg(feature = "opus")]
            enc,
        }
    }

    pub fn push(&mut self, samples: &[i16], mut out: impl FnMut(Vec<u8>)) {
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= FRAME * CHANNELS {
            let chunk: Vec<i16> = self.pending.drain(..FRAME * CHANNELS).collect();
            self.seq = self.seq.wrapping_add(1);
            #[cfg(feature = "opus")]
            if let Some(e) = &self.enc {
                let mut buf = [0u8; 4000];
                if let Ok(n) = e.encode(&chunk, &mut buf) {
                    out(proto::audio(1, CHANNELS as u8, RATE, self.seq, &buf[..n]));
                    continue;
                }
            }
            let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
            out(proto::audio(2, CHANNELS as u8, RATE, self.seq, &bytes));
        }
    }
}

/// Convert arbitrary f32 input (any rate/channels) to 48 kHz stereo i16.
pub struct Converter {
    in_rate: u32,
    in_ch: usize,
    pos: f64,
    last: [f32; 2],
}

impl Converter {
    pub fn new(in_rate: u32, in_ch: usize) -> Self {
        Self { in_rate, in_ch: in_ch.max(1), pos: 0.0, last: [0.0; 2] }
    }
    pub fn convert(&mut self, input: &[f32]) -> Vec<i16> {
        let frames = input.len() / self.in_ch;
        let stereo: Vec<[f32; 2]> = (0..frames)
            .map(|i| {
                let f = &input[i * self.in_ch..(i + 1) * self.in_ch];
                if self.in_ch == 1 {
                    [f[0], f[0]]
                } else {
                    [f[0], f[1]]
                }
            })
            .collect();
        let to_i16 = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16;
        if self.in_rate == RATE {
            return stereo.iter().flat_map(|s| [to_i16(s[0]), to_i16(s[1])]).collect();
        }
        // Linear resampling. `pos` is measured in input frames; index -1 is the last frame of
        // the previous chunk, so interpolation is continuous across chunk boundaries.
        let step = self.in_rate as f64 / RATE as f64;
        let mut out = vec![];
        loop {
            let i = self.pos.floor() as isize;
            if i + 1 >= frames as isize {
                break;
            }
            let t = (self.pos - i as f64) as f32;
            let a = if i < 0 { self.last } else { stereo[i as usize] };
            let b = stereo[(i + 1) as usize];
            out.push(to_i16(a[0] + (b[0] - a[0]) * t));
            out.push(to_i16(a[1] + (b[1] - a[1]) * t));
            self.pos += step;
        }
        self.pos -= frames as f64;
        if let Some(l) = stereo.last() {
            self.last = *l;
        }
        out
    }
}

/// Capture desktop audio until `stop` is set, sending protocol messages to `out`.
pub fn run(stop: Arc<AtomicBool>, out: impl Fn(Vec<u8>) + Send + 'static) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        return linux(stop, out);
    }
    #[cfg(windows)]
    {
        return wasapi(stop, out);
    }
    #[allow(unreachable_code)]
    {
        let _ = (stop, out);
        anyhow::bail!("desktop audio capture is not supported on this OS")
    }
}

#[cfg(target_os = "linux")]
fn linux(stop: Arc<AtomicBool>, out: impl Fn(Vec<u8>) + Send + 'static) -> anyhow::Result<()> {
    use libpulse_binding::sample::{Format, Spec};
    use libpulse_binding::stream::Direction;
    use libpulse_simple_binding::Simple;
    // When LService runs as root, talk to the desktop user's sound server.
    if nix::unistd::geteuid().is_root() && std::env::var_os("PULSE_SERVER").is_none() {
        if let Some(u) = crate::platform::linux::graphical_user() {
            std::env::set_var("PULSE_SERVER", format!("unix:/run/user/{}/pulse/native", u.uid));
            let cookie = u.home.join(".config/pulse/cookie");
            if cookie.exists() {
                std::env::set_var("PULSE_COOKIE", cookie);
            }
        }
    }
    let spec = Spec { format: Format::S16le, channels: CHANNELS as u8, rate: RATE };
    let attr = libpulse_binding::def::BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: (FRAME * CHANNELS * 2) as u32 };
    let s = Simple::new(None, "LService", Direction::Record, Some("@DEFAULT_MONITOR@"), "Remote desktop audio", &spec, None, Some(&attr))
        .map_err(|e| anyhow::anyhow!("PulseAudio: {e}"))?;
    let mut packer = Packer::new();
    let mut buf = vec![0u8; FRAME * CHANNELS * 2];
    while !stop.load(Ordering::Relaxed) {
        s.read(&mut buf).map_err(|e| anyhow::anyhow!("PulseAudio read: {e}"))?;
        let samples: Vec<i16> = buf.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        packer.push(&samples, &out);
    }
    Ok(())
}

#[cfg(windows)]
fn wasapi(stop: Arc<AtomicBool>, out: impl Fn(Vec<u8>) + Send + 'static) -> anyhow::Result<()> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let dev = host.default_output_device().ok_or_else(|| anyhow::anyhow!("no audio output device"))?;
    let cfg = dev.default_output_config()?;
    let (rate, ch) = (cfg.sample_rate().0, cfg.channels() as usize);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<i16>>(64);
    let mut conv = Converter::new(rate, ch);
    let err = |e| tracing::warn!("audio stream error: {e}");
    // cpal opens a loopback capture when an input stream is built on an output device (WASAPI).
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => dev.build_input_stream(&cfg.into(), move |d: &[f32], _| {
            let _ = tx.try_send(conv.convert(d));
        }, err, None)?,
        cpal::SampleFormat::I16 => {
            let mut conv = Converter::new(rate, ch);
            dev.build_input_stream(&cfg.into(), move |d: &[i16], _| {
                let f: Vec<f32> = d.iter().map(|s| *s as f32 / 32768.0).collect();
                let _ = tx.try_send(conv.convert(&f));
            }, err, None)?
        }
        f => anyhow::bail!("unsupported sample format {f:?}"),
    };
    stream.play()?;
    let mut packer = Packer::new();
    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(s) => packer.push(&s, &out),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // WASAPI loopback delivers nothing while the PC is silent; keep the clock going.
                packer.push(&vec![0i16; FRAME * CHANNELS * 10], &out);
            }
            Err(_) => break,
        }
    }
    drop(stream);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packs_20ms_frames() {
        let mut p = Packer::new();
        let mut n = 0;
        p.push(&vec![0i16; FRAME * CHANNELS * 2 + 10], |m| {
            assert_eq!(m[0], proto::T_AUDIO);
            n += 1;
        });
        assert_eq!(n, 2);
    }
    #[test]
    fn resamples_44k() {
        let mut c = Converter::new(44_100, 2);
        let out = c.convert(&vec![0.5f32; 44_100 * 2 / 10]); // 100 ms
        let frames = out.len() / 2;
        assert!((4790..=4810).contains(&frames), "{frames}");
        let mut c = Converter::new(48_000, 1);
        assert_eq!(c.convert(&[0.0, 1.0]).len(), 4);
    }
}
