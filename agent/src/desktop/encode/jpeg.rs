//! JPEG frames for browsers without WebCodecs (and as a last-resort fallback).
use super::{Encoded, VideoEncoder};
use crate::desktop::capture::Frame;
use crate::desktop::proto::Codec;

pub struct JpegEncoder {
    quality: u8,
    rgb: Vec<u8>,
}

impl JpegEncoder {
    pub fn new(quality: u8) -> Self {
        Self { quality: quality.clamp(20, 95), rgb: vec![] }
    }
}

impl VideoEncoder for JpegEncoder {
    fn codec(&self) -> Codec {
        Codec::Jpeg
    }
    fn encode(&mut self, f: &Frame, _force_key: bool) -> anyhow::Result<Option<Encoded>> {
        self.rgb.clear();
        self.rgb.reserve(f.width as usize * f.height as usize * 3);
        for y in 0..f.height {
            for px in f.row(y).as_chunks::<4>().0 {
                self.rgb.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        let mut out = Vec::with_capacity(self.rgb.len() / 8);
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, self.quality);
        enc.encode(&self.rgb, f.width, f.height, image::ExtendedColorType::Rgb8)?;
        Ok(Some(Encoded { data: out, key: true }))
    }
    fn set_bitrate(&mut self, bps: u32) {
        // map bitrate to a quality between 35 and 85
        self.quality = (35 + (bps / 200_000).min(50)) as u8;
    }
    fn name(&self) -> String {
        "jpeg".into()
    }
}

/// Small JPEG thumbnail (used for the monitor layout map).
pub fn thumbnail(f: &Frame, width: u32) -> anyhow::Result<Vec<u8>> {
    let scaled = super::scale(f, width, width * 2);
    let f = scaled.as_ref().unwrap_or(f);
    let mut e = JpegEncoder::new(60);
    Ok(e.encode(f, true)?.map(|e| e.data).unwrap_or_default())
}
