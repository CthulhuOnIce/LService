//! Per-PC app icon: accent-coloured tile with a monitor glyph and a 1–2 character badge, so
//! several installed LService PWAs are easy to tell apart.
use image::{Rgba, RgbaImage};

const FONT: &[(char, [u8; 7])] = &[
    ('A', [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    ('B', [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110]),
    ('C', [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110]),
    ('D', [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110]),
    ('E', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111]),
    ('F', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000]),
    ('G', [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111]),
    ('H', [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    ('I', [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    ('J', [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100]),
    ('K', [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001]),
    ('L', [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111]),
    ('M', [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001]),
    ('N', [0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001]),
    ('O', [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('P', [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000]),
    ('Q', [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101]),
    ('R', [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001]),
    ('S', [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110]),
    ('T', [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100]),
    ('U', [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('V', [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100]),
    ('W', [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010]),
    ('X', [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001]),
    ('Y', [0b10001, 0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100]),
    ('Z', [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111]),
    ('0', [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110]),
    ('1', [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    ('2', [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111]),
    ('3', [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110]),
    ('4', [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010]),
    ('5', [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110]),
    ('6', [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110]),
    ('7', [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000]),
    ('8', [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110]),
    ('9', [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100]),
];

pub fn parse_hex(c: &str) -> [u8; 3] {
    let h = c.trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("80"), 16).unwrap_or(0x80);
    if h.len() == 3 {
        let q = |i: usize| u8::from_str_radix(&h[i..i + 1].repeat(2), 16).unwrap_or(0x80);
        return [q(0), q(1), q(2)];
    }
    [p(0), p(2), p(4)]
}

fn shade(c: [u8; 3], f: f32) -> [u8; 3] {
    c.map(|v| if f >= 0.0 { (v as f32 + (255.0 - v as f32) * f) as u8 } else { (v as f32 * (1.0 + f)) as u8 })
}

/// Render the icon. `maskable` draws edge-to-edge background with content in the safe zone.
pub fn render_png(size: u32, accent: &str, badge: &str, maskable: bool) -> Vec<u8> {
    let base = parse_hex(accent);
    let top = shade(base, 0.18);
    let bottom = shade(base, -0.22);
    let s = size as f32;
    let mut img = RgbaImage::new(size, size);
    let radius = if maskable { 0.0 } else { s * 0.22 };
    // supersampled coverage for anti-aliased rounded corners
    for y in 0..size {
        let t = y as f32 / s;
        let col = [0, 1, 2].map(|i| (top[i] as f32 * (1.0 - t) + bottom[i] as f32 * t) as u8);
        for x in 0..size {
            let cov = if radius > 0.0 { rounded_cov(x as f32, y as f32, s, s, radius) } else { 1.0 };
            img.put_pixel(x, y, Rgba([col[0], col[1], col[2], (cov * 255.0) as u8]));
        }
    }
    // content box: safe zone for maskable icons is the central 80% circle → use 60%
    let scale = if maskable { 0.62 } else { 0.78 };
    let cs = s * scale;
    let ox = (s - cs) / 2.0;
    let oy = (s - cs) / 2.0;
    let white = [255u8, 255, 255];
    // monitor: screen outline
    let sx0 = ox + cs * 0.06;
    let sx1 = ox + cs * 0.94;
    let sy0 = oy + cs * 0.10;
    let sy1 = oy + cs * 0.72;
    let stroke = (cs * 0.06).max(1.5);
    let r = cs * 0.08;
    fill_round_rect(&mut img, sx0, sy0, sx1, sy1, r, white, 1.0);
    fill_round_rect(&mut img, sx0 + stroke, sy0 + stroke, sx1 - stroke, sy1 - stroke, (r - stroke).max(0.0), base, 1.0);
    // stand
    fill_round_rect(&mut img, ox + cs * 0.44, sy1, ox + cs * 0.56, oy + cs * 0.84, 0.0, white, 1.0);
    fill_round_rect(&mut img, ox + cs * 0.28, oy + cs * 0.82, ox + cs * 0.72, oy + cs * 0.90, cs * 0.04, white, 1.0);
    // badge text in the screen
    let chars: Vec<[u8; 7]> = badge
        .to_uppercase()
        .chars()
        .take(2)
        .filter_map(|c| FONT.iter().find(|(f, _)| *f == c).map(|(_, g)| *g))
        .collect();
    if !chars.is_empty() {
        let inner_w = (sx1 - sx0) - stroke * 4.0;
        let inner_h = (sy1 - sy0) - stroke * 4.0;
        let n = chars.len() as f32;
        let cols = n * 5.0 + (n - 1.0) * 1.0;
        let px = (inner_w / cols).min(inner_h / 7.0) * 0.85;
        let tw = cols * px;
        let th = 7.0 * px;
        let tx = (sx0 + sx1) / 2.0 - tw / 2.0;
        let ty = (sy0 + sy1) / 2.0 - th / 2.0;
        for (i, g) in chars.iter().enumerate() {
            let cx = tx + i as f32 * 6.0 * px;
            for (row, bits) in g.iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        let x0 = cx + col as f32 * px;
                        let y0 = ty + row as f32 * px;
                        fill_round_rect(&mut img, x0, y0, x0 + px, y0 + px, 0.0, white, 1.0);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn rounded_cov(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let mut c = 0.0;
    for sy in 0..4 {
        for sx in 0..4 {
            let px = x + (sx as f32 + 0.5) / 4.0;
            let py = y + (sy as f32 + 0.5) / 4.0;
            let cx = px.min(w - r).max(r);
            let cy = py.min(h - r).max(r);
            if (px - cx).powi(2) + (py - cy).powi(2) <= r * r {
                c += 1.0;
            }
        }
    }
    c / 16.0
}

fn fill_round_rect(img: &mut RgbaImage, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, col: [u8; 3], alpha: f32) {
    let (w, h) = img.dimensions();
    let xs = x0.floor().max(0.0) as u32;
    let ys = y0.floor().max(0.0) as u32;
    let xe = (x1.ceil() as u32).min(w);
    let ye = (y1.ceil() as u32).min(h);
    for y in ys..ye {
        for x in xs..xe {
            // coverage via 4x4 supersampling
            let mut c = 0.0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) / 4.0;
                    let py = y as f32 + (sy as f32 + 0.5) / 4.0;
                    if px < x0 || px > x1 || py < y0 || py > y1 {
                        continue;
                    }
                    if r > 0.0 {
                        let cx = px.min(x1 - r).max(x0 + r);
                        let cy = py.min(y1 - r).max(y0 + r);
                        if (px - cx).powi(2) + (py - cy).powi(2) > r * r {
                            continue;
                        }
                    }
                    c += 1.0;
                }
            }
            let a = c / 16.0 * alpha;
            if a <= 0.0 {
                continue;
            }
            let p = img.get_pixel_mut(x, y);
            for i in 0..3 {
                p[i] = (p[i] as f32 * (1.0 - a) + col[i] as f32 * a) as u8;
            }
        }
    }
}

pub fn render_svg(accent: &str, badge: &str) -> String {
    let base = parse_hex(accent);
    let top = shade(base, 0.18);
    let bottom = shade(base, -0.22);
    let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let badge = badge.replace(['<', '>', '&', '"'], "");
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{t}"/><stop offset="1" stop-color="{b}"/></linearGradient></defs><rect width="100" height="100" rx="22" fill="url(#g)"/><rect x="15.7" y="18.8" width="68.6" height="48.4" rx="6" fill="none" stroke="#fff" stroke-width="4.7"/><rect x="45.3" y="67" width="9.4" height="10" fill="#fff"/><rect x="32" y="75" width="36" height="6.3" rx="3" fill="#fff"/><text x="50" y="50.5" text-anchor="middle" dominant-baseline="middle" font-family="system-ui,Segoe UI,sans-serif" font-weight="800" font-size="24" fill="#fff">{badge}</text></svg>"##,
        t = hex(top),
        b = hex(bottom)
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders() {
        let p = super::render_png(192, "#5b7cfa", "WS", false);
        assert!(p.starts_with(&[0x89, b'P', b'N', b'G']));
        let p = super::render_png(512, "#e5a00d", "M", true);
        assert!(p.len() > 1000);
        assert_eq!(super::parse_hex("#fff"), [255, 255, 255]);
    }
}
