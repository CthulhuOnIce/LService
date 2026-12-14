//! Software H.264 via Cisco OpenH264 (compiled from source; BSD-2 licensed).
//! Uses the screen-content real-time profile, which favours sharp text.
use super::yuv::{bgra_to_i420, I420};
use super::{Encoded, EncoderParams, VideoEncoder};
use crate::desktop::capture::Frame;
use crate::desktop::proto::Codec;
use openh264::encoder::{Encoder, EncoderConfig, RateControlMode, UsageType};
use openh264::formats::YUVSource;
use openh264::OpenH264API;

pub struct OpenH264 {
    enc: Encoder,
    buf: I420,
    fps: u32,
    bitrate: u32,
    dims: (u32, u32),
    pending_bitrate: Option<u32>,
}

impl YUVSource for I420 {
    fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    fn strides(&self) -> (usize, usize, usize) {
        (self.width, self.width / 2, self.width / 2)
    }
    fn y(&self) -> &[u8] {
        &self.y
    }
    fn u(&self) -> &[u8] {
        &self.u
    }
    fn v(&self) -> &[u8] {
        &self.v
    }
}

fn make(fps: u32, bitrate: u32) -> anyhow::Result<Encoder> {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(4) as u16;
    let cfg = EncoderConfig::new()
        .set_bitrate_bps(bitrate)
        .max_frame_rate(fps as f32)
        .enable_skip_frame(false)
        .usage_type(UsageType::ScreenContentRealTime)
        .rate_control_mode(RateControlMode::Bitrate)
        .set_multiple_thread_idc(threads);
    Ok(Encoder::with_api_config(OpenH264API::from_source(), cfg)?)
}

impl OpenH264 {
    pub fn new(p: &EncoderParams) -> anyhow::Result<Self> {
        Ok(Self {
            enc: make(p.fps, p.bitrate)?,
            buf: I420 { width: 0, height: 0, y: vec![], u: vec![], v: vec![] },
            fps: p.fps,
            bitrate: p.bitrate,
            dims: (0, 0),
            pending_bitrate: None,
        })
    }
}

impl VideoEncoder for OpenH264 {
    fn codec(&self) -> Codec {
        Codec::H264
    }
    fn encode(&mut self, f: &Frame, force_key: bool) -> anyhow::Result<Option<Encoded>> {
        if f.width < 16 || f.height < 16 {
            return Ok(None);
        }
        let mut force = force_key;
        if let Some(b) = self.pending_bitrate.take() {
            // OpenH264 can't retarget the bitrate in place through this API; recreate (IDR).
            self.enc = make(self.fps, b)?;
            self.bitrate = b;
            force = true;
        }
        if (f.width, f.height) != self.dims {
            self.dims = (f.width, f.height);
            force = true;
        }
        bgra_to_i420(&f.data, f.stride, f.width as usize, f.height as usize, &mut self.buf);
        if force {
            self.enc.force_intra_frame();
        }
        let bs = self.enc.encode(&self.buf)?;
        let key = matches!(bs.frame_type(), openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I);
        let data = bs.to_vec();
        if data.is_empty() {
            return Ok(None);
        }
        Ok(Some(Encoded { data, key }))
    }
    fn set_bitrate(&mut self, bps: u32) {
        if (bps as i64 - self.bitrate as i64).unsigned_abs() > self.bitrate as u64 / 10 {
            self.pending_bitrate = Some(bps);
        }
    }
    fn name(&self) -> String {
        "openh264".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodes_keyframe_annexb() {
        let (w, h) = (320u32, 240u32);
        let mut data = vec![0u8; (w * h * 4) as usize];
        for (i, px) in data.chunks_mut(4).enumerate() {
            px[0] = (i % 255) as u8;
            px[1] = 100;
            px[2] = 50;
            px[3] = 255;
        }
        let f = Frame { width: w, height: h, stride: (w * 4) as usize, data };
        let mut e = OpenH264::new(&EncoderParams { width: w, height: h, fps: 30, bitrate: 2_000_000, jpeg_quality: 80 }).unwrap();
        let out = e.encode(&f, true).unwrap().unwrap();
        assert!(out.key);
        assert_eq!(&out.data[..4], &[0, 0, 0, 1], "Annex B start code");
        let out2 = e.encode(&f, false).unwrap();
        if let Some(o) = out2 {
            assert!(!o.key);
        }
    }
}
