//! Video encoders. H.264 via Media Foundation hardware MFTs on Windows (NVENC/QuickSync/AMF,
//! also HEVC and AV1 where the GPU has them) with OpenH264 as the software fallback on every OS;
//! JPEG for browsers without WebCodecs. Lossless WebP "refinement" frames make text sharp once
//! the screen stops changing.
pub mod yuv;
#[cfg(feature = "h264")]
pub mod h264;
pub mod jpeg;
#[cfg(windows)]
pub mod mf;

use super::capture::Frame;
use super::proto::Codec;

pub struct Encoded {
    pub data: Vec<u8>,
    pub key: bool,
}

pub trait VideoEncoder: Send {
    fn codec(&self) -> Codec;
    fn encode(&mut self, frame: &Frame, force_key: bool) -> anyhow::Result<Option<Encoded>>;
    fn set_bitrate(&mut self, bps: u32);
    fn name(&self) -> String;
}

/// Names of hardware encoders available on this machine (Windows Media Foundation).
pub fn hw_encoder_names() -> Vec<String> {
    #[cfg(windows)]
    {
        return mf::available();
    }
    #[allow(unreachable_code)]
    vec![]
}

pub struct EncoderParams {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub jpeg_quality: u8,
}

/// Create an encoder for the requested codec, falling back in order HW → software → JPEG.
pub fn create(codec: Codec, p: &EncoderParams) -> Box<dyn VideoEncoder> {
    #[cfg(windows)]
    {
        if matches!(codec, Codec::H264 | Codec::H265 | Codec::Av1) && std::env::var("LSERVICE_NO_HW").is_err() {
            match mf::MfEncoder::new(codec, p) {
                Ok(e) => return Box::new(e),
                Err(e) => tracing::info!("hardware {codec:?} encoder unavailable: {e}"),
            }
        }
    }
    #[cfg(feature = "h264")]
    {
        if matches!(codec, Codec::H264 | Codec::H265 | Codec::Av1) {
            match h264::OpenH264::new(p) {
                Ok(e) => return Box::new(e),
                Err(e) => tracing::warn!("OpenH264 unavailable: {e}"),
            }
        }
    }
    let _ = codec;
    Box::new(jpeg::JpegEncoder::new(p.jpeg_quality))
}

/// Codecs this build can produce, best first.
pub fn supported_codecs() -> Vec<Codec> {
    let mut v = vec![];
    #[cfg(windows)]
    {
        for n in mf::available() {
            match n.as_str() {
                "av1" => v.push(Codec::Av1),
                "h265" => v.push(Codec::H265),
                _ => {}
            }
        }
    }
    if cfg!(feature = "h264") || cfg!(windows) {
        v.push(Codec::H264);
    }
    v.push(Codec::Jpeg);
    v
}

/// Lossless WebP of the frame (BGRA → RGB).
pub fn refine_webp(f: &Frame) -> anyhow::Result<Vec<u8>> {
    let mut rgb = Vec::with_capacity(f.width as usize * f.height as usize * 3);
    for y in 0..f.height {
        for px in f.row(y).as_chunks::<4>().0 {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
    }
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out).encode(&rgb, f.width, f.height, image::ExtendedColorType::Rgb8)?;
    Ok(out)
}

/// Downscale BGRA with a box filter for integer-ish ratios and bilinear otherwise.
pub fn scale(f: &Frame, max_w: u32, max_h: u32) -> Option<Frame> {
    if max_w == 0 || max_h == 0 || (f.width <= max_w && f.height <= max_h) {
        return None;
    }
    let r = (max_w as f64 / f.width as f64).min(max_h as f64 / f.height as f64);
    let nw = ((f.width as f64 * r).round() as u32).max(2) & !1;
    let nh = ((f.height as f64 * r).round() as u32).max(2) & !1;
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    let sx = f.width as f64 / nw as f64;
    let sy = f.height as f64 / nh as f64;
    // area average over the source footprint (good for text)
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(8);
    let rows_per = (nh as usize).div_ceil(threads);
    std::thread::scope(|s| {
        for (ci, chunk) in out.chunks_mut(rows_per * nw as usize * 4).enumerate() {
            s.spawn(move || {
                for (ry, row) in chunk.chunks_mut(nw as usize * 4).enumerate() {
                    let y = ci * rows_per + ry;
                    let y0 = (y as f64 * sy) as u32;
                    let y1 = (((y + 1) as f64 * sy) as u32).clamp(y0 + 1, f.height);
                    for x in 0..nw as usize {
                        let x0 = (x as f64 * sx) as u32;
                        let x1 = (((x + 1) as f64 * sx) as u32).clamp(x0 + 1, f.width);
                        let mut acc = [0u32; 4];
                        let mut n = 0u32;
                        for yy in y0..y1 {
                            let src = f.row(yy);
                            for xx in x0..x1 {
                                let p = &src[xx as usize * 4..xx as usize * 4 + 4];
                                acc[0] += p[0] as u32;
                                acc[1] += p[1] as u32;
                                acc[2] += p[2] as u32;
                                acc[3] += p[3] as u32;
                                n += 1;
                            }
                        }
                        let o = &mut row[x * 4..x * 4 + 4];
                        for c in 0..4 {
                            o[c] = (acc[c] / n.max(1)) as u8;
                        }
                    }
                }
            });
        }
    });
    Some(Frame { width: nw, height: nh, stride: nw as usize * 4, data: out })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_and_refine() {
        let w = 64;
        let h = 32;
        let f = Frame { width: w, height: h, stride: w as usize * 4, data: vec![200u8; (w * h * 4) as usize] };
        let s = scale(&f, 32, 32).unwrap();
        assert_eq!((s.width, s.height), (32, 16));
        assert!(s.data.iter().all(|v| *v == 200));
        assert!(scale(&f, 100, 100).is_none());
        let webp = refine_webp(&f).unwrap();
        assert_eq!(&webp[..4], b"RIFF");
    }
}
