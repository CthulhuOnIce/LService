//! BGRA → I420 (BT.709 limited range, what browsers assume for H.264 without VUI).

pub struct I420 {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

/// Convert a BGRA frame to I420. Width/height must be even (callers crop the last odd row/col).
pub fn bgra_to_i420(src: &[u8], stride: usize, width: usize, height: usize, out: &mut I420) {
    let (w, h) = (width & !1, height & !1);
    out.width = w;
    out.height = h;
    out.y.resize(w * h, 0);
    out.u.resize((w / 2) * (h / 2), 0);
    out.v.resize((w / 2) * (h / 2), 0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(8);
    // split by pairs of rows
    let pairs = h / 2;
    let per = pairs.div_ceil(threads).max(1);
    let ychunks = out.y.chunks_mut(per * 2 * w);
    let uchunks = out.u.chunks_mut(per * (w / 2));
    let vchunks = out.v.chunks_mut(per * (w / 2));
    std::thread::scope(|s| {
        for (ci, ((yc, uc), vc)) in ychunks.zip(uchunks).zip(vchunks).enumerate() {
            s.spawn(move || {
                let first_pair = ci * per;
                let npairs = uc.len() / (w / 2).max(1);
                for p in 0..npairs {
                    let row = (first_pair + p) * 2;
                    let r0 = &src[row * stride..row * stride + w * 4];
                    let r1 = &src[(row + 1) * stride..(row + 1) * stride + w * 4];
                    let y0 = &mut yc[p * 2 * w..p * 2 * w + w];
                    for x in 0..w {
                        y0[x] = luma(&r0[x * 4..]);
                    }
                    let y1 = &mut yc[(p * 2 + 1) * w..(p * 2 + 1) * w + w];
                    for x in 0..w {
                        y1[x] = luma(&r1[x * 4..]);
                    }
                    let urow = &mut uc[p * (w / 2)..(p + 1) * (w / 2)];
                    let vrow = &mut vc[p * (w / 2)..(p + 1) * (w / 2)];
                    for cx in 0..w / 2 {
                        let i = cx * 8;
                        let b = r0[i] as i32 + r0[i + 4] as i32 + r1[i] as i32 + r1[i + 4] as i32;
                        let g = r0[i + 1] as i32 + r0[i + 5] as i32 + r1[i + 1] as i32 + r1[i + 5] as i32;
                        let r = r0[i + 2] as i32 + r0[i + 6] as i32 + r1[i + 2] as i32 + r1[i + 6] as i32;
                        // BT.709: U = -0.1006R -0.3386G +0.4392B ; V = 0.4392R -0.3989G -0.0403B (scaled by 4 samples)
                        urow[cx] = (((-26 * r - 87 * g + 112 * b) / 4 + 128 * 256 + 128) >> 8).clamp(0, 255) as u8;
                        vrow[cx] = (((112 * r - 102 * g - 10 * b) / 4 + 128 * 256 + 128) >> 8).clamp(0, 255) as u8;
                    }
                }
            });
        }
    });
}

#[inline(always)]
fn luma(p: &[u8]) -> u8 {
    let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
    // BT.709 limited: Y = 16 + 0.1826R + 0.6142G + 0.0620B
    ((47 * r + 157 * g + 16 * b + 128) / 256 + 16) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn white_and_black() {
        let (w, h) = (4usize, 4usize);
        let white = vec![255u8; w * h * 4];
        let mut o = I420 { width: 0, height: 0, y: vec![], u: vec![], v: vec![] };
        bgra_to_i420(&white, w * 4, w, h, &mut o);
        assert!(o.y.iter().all(|v| (234..=236).contains(v)), "{:?}", o.y);
        assert!(o.u.iter().all(|v| (127..=129).contains(v)));
        let black = vec![0u8; w * h * 4];
        bgra_to_i420(&black, w * 4, w, h, &mut o);
        assert!(o.y.iter().all(|v| *v == 16));
    }
    #[test]
    fn odd_sizes_crop() {
        let (w, h) = (5usize, 3usize);
        let px = vec![10u8; w * h * 4];
        let mut o = I420 { width: 0, height: 0, y: vec![], u: vec![], v: vec![] };
        bgra_to_i420(&px, w * 4, w, h, &mut o);
        assert_eq!((o.width, o.height), (4, 2));
        assert_eq!(o.y.len(), 8);
    }
}
