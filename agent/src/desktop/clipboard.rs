//! Clipboard sync: text, images (PNG) and file lists in both directions.
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub struct Clip {
    cb: Option<arboard::Clipboard>,
    last_hash: Vec<u8>,
}

impl Default for Clip {
    fn default() -> Self {
        Self::new()
    }
}

impl Clip {
    pub fn new() -> Self {
        Self { cb: arboard::Clipboard::new().map_err(|e| tracing::info!("clipboard unavailable: {e}")).ok(), last_hash: vec![] }
    }

    fn cb(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.cb.is_none() {
            self.cb = arboard::Clipboard::new().ok();
        }
        self.cb.as_mut()
    }

    /// Current clipboard as a protocol message, regardless of whether it changed.
    pub fn read(&mut self) -> Option<Value> {
        let cb = self.cb()?;
        if let Ok(files) = cb.get().file_list() {
            if !files.is_empty() {
                let list: Vec<Value> = files
                    .iter()
                    .map(|p| {
                        let md = std::fs::metadata(p).ok();
                        json!({ "path": p, "name": p.file_name().map(|n| n.to_string_lossy().to_string()), "size": md.as_ref().map(|m| m.len()), "dir": md.map(|m| m.is_dir()) })
                    })
                    .collect();
                return Some(json!({ "t": "clip", "files": list }));
            }
        }
        if let Ok(t) = cb.get_text() {
            if !t.is_empty() {
                return Some(json!({ "t": "clip", "text": t }));
            }
        }
        if let Ok(img) = cb.get_image() {
            if img.width * img.height <= 4096 * 4096 {
                let mut png = vec![];
                if image::RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())
                    .map(|i| image::DynamicImage::ImageRgba8(i).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png))
                    .is_some()
                {
                    return Some(json!({ "t": "clip", "image": B64.encode(&png) }));
                }
            }
        }
        None
    }

    /// Return a message only if the clipboard changed since the last call (or `set`).
    pub fn poll_changed(&mut self) -> Option<Value> {
        let v = self.read();
        // an empty clipboard has its own marker, so the first copy after it is a change
        let h = v.as_ref().map(|v| Sha256::digest(v.to_string().as_bytes()).to_vec()).unwrap_or_else(|| vec![0]);
        if h == self.last_hash {
            return None;
        }
        let first = self.last_hash.is_empty();
        self.last_hash = h;
        if first {
            return None; // don't push whatever was on the clipboard before we connected
        }
        v
    }

    pub fn set(&mut self, text: Option<String>, image_b64: Option<String>, files: Option<Vec<String>>) -> anyhow::Result<()> {
        let cb = self.cb().ok_or_else(|| anyhow::anyhow!("clipboard unavailable"))?;
        if let Some(f) = files.filter(|f| !f.is_empty()) {
            cb.set().file_list(&f)?;
        } else if let Some(t) = text {
            cb.set_text(t)?;
        } else if let Some(b) = image_b64 {
            let bytes = B64.decode(b)?;
            let img = image::load_from_memory(&bytes)?.into_rgba8();
            let (w, h) = img.dimensions();
            cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: img.into_raw().into() })?;
        }
        // remember what we set so it doesn't echo back to the client
        if let Some(v) = self.read() {
            self.last_hash = Sha256::digest(v.to_string().as_bytes()).to_vec();
        }
        Ok(())
    }
}
