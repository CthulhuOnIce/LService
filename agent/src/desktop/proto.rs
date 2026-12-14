//! Remote desktop wire protocol.
//!
//! Client → server: JSON text messages (`ClientMsg`).
//! Server → client: JSON text messages for control, binary messages for media. Every binary
//! message starts with a type byte; integers are little-endian.
//!
//! | type | layout |
//! |------|--------|
//! | 0x01 video   | codec u8, flags u8 (bit0 key), display u16, seq u32, width u32, height u32, ts_ms u32, payload |
//! | 0x02 cursor  | x i32, y i32 (display-local), visible u8 |
//! | 0x03 shape   | id u32, w u16, h u16, hot_x u16, hot_y u16, PNG |
//! | 0x04 audio   | codec u8 (1 opus, 2 pcm s16le), channels u8, rate u32, seq u32, payload |
//! | 0x05 thumb   | display u16, JPEG |
//! | 0x06 refine  | display u16, seq u32, image (WebP lossless) |
use serde::{Deserialize, Serialize};

pub const T_VIDEO: u8 = 1;
pub const T_CURSOR: u8 = 2;
pub const T_SHAPE: u8 = 3;
pub const T_AUDIO: u8 = 4;
pub const T_THUMB: u8 = 5;
pub const T_REFINE: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    H265,
    Av1,
    Jpeg,
}

impl Codec {
    pub fn id(self) -> u8 {
        match self {
            Codec::H264 => 1,
            Codec::Jpeg => 2,
            Codec::H265 => 3,
            Codec::Av1 => 4,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "t")]
pub enum ClientMsg {
    /// Absolute pointer move, display-local pixels of the current view.
    #[serde(rename = "m")]
    Move {
        x: f64,
        y: f64,
        /// Coordinates are global (virtual desktop) instead of relative to the viewed display.
        #[serde(default)]
        g: bool,
    },
    /// Relative pointer move (trackpad mode, pointer lock).
    #[serde(rename = "mr")]
    MoveRel { dx: f64, dy: f64 },
    /// Button: 0 left, 1 middle, 2 right, 3 back, 4 forward.
    #[serde(rename = "b")]
    Button { b: u8, d: bool },
    /// Wheel in notches (1.0 = one detent); positive dy scrolls down, positive dx right.
    #[serde(rename = "w")]
    Wheel { dx: f64, dy: f64 },
    #[serde(rename = "k")]
    Key { c: String, d: bool },
    #[serde(rename = "txt")]
    Text { s: String },
    #[serde(rename = "combo")]
    Combo { s: String },
    #[serde(rename = "sas")]
    Sas,
    #[serde(rename = "ack")]
    Ack { seq: u32 },
    /// Switch display; -1 = all displays stitched.
    #[serde(rename = "display")]
    Display { i: i32, #[serde(default)] center: bool },
    #[serde(rename = "quality")]
    Quality {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        codec: Option<String>,
        #[serde(default)]
        fps: Option<u32>,
        #[serde(default)]
        maxw: Option<u32>,
        #[serde(default)]
        maxh: Option<u32>,
    },
    /// Request a keyframe (decoder error, joined late).
    #[serde(rename = "kf")]
    KeyFrame,
    #[serde(rename = "thumbs")]
    Thumbs { on: bool },
    /// Set the remote clipboard.
    #[serde(rename = "clip")]
    Clip {
        #[serde(default)]
        text: Option<String>,
        /// base64 PNG
        #[serde(default)]
        image: Option<String>,
        #[serde(default)]
        files: Option<Vec<String>>,
    },
    #[serde(rename = "clipget")]
    ClipGet,
    #[serde(rename = "audio")]
    Audio { on: bool },
    #[serde(rename = "privacy")]
    Privacy { blank: bool, block: bool },
    /// Match the remote resolution of the current display to (w, h); w = 0 resets.
    #[serde(rename = "res")]
    Resolution { w: u32, h: u32 },
    #[serde(rename = "release")]
    ReleaseAll,
}

pub fn video_header(codec: Codec, key: bool, display: u16, seq: u32, w: u32, h: u32, ts: u32, cap: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(20 + cap);
    v.push(T_VIDEO);
    v.push(codec.id());
    v.push(key as u8);
    v.extend_from_slice(&display.to_le_bytes());
    v.extend_from_slice(&seq.to_le_bytes());
    v.extend_from_slice(&w.to_le_bytes());
    v.extend_from_slice(&h.to_le_bytes());
    v.extend_from_slice(&ts.to_le_bytes());
    v
}

pub fn cursor_pos(x: i32, y: i32, visible: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(10);
    v.push(T_CURSOR);
    v.extend_from_slice(&x.to_le_bytes());
    v.extend_from_slice(&y.to_le_bytes());
    v.push(visible as u8);
    v
}

pub fn cursor_shape(id: u32, w: u16, h: u16, hx: u16, hy: u16, png: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(13 + png.len());
    v.push(T_SHAPE);
    v.extend_from_slice(&id.to_le_bytes());
    v.extend_from_slice(&w.to_le_bytes());
    v.extend_from_slice(&h.to_le_bytes());
    v.extend_from_slice(&hx.to_le_bytes());
    v.extend_from_slice(&hy.to_le_bytes());
    v.extend_from_slice(png);
    v
}

pub fn audio(codec: u8, channels: u8, rate: u32, seq: u32, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(11 + data.len());
    v.push(T_AUDIO);
    v.push(codec);
    v.push(channels);
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&seq.to_le_bytes());
    v.extend_from_slice(data);
    v
}

pub fn thumb(display: u16, jpeg: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(3 + jpeg.len());
    v.push(T_THUMB);
    v.extend_from_slice(&display.to_le_bytes());
    v.extend_from_slice(jpeg);
    v
}

pub fn refine(display: u16, seq: u32, img: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(7 + img.len());
    v.push(T_REFINE);
    v.extend_from_slice(&display.to_le_bytes());
    v.extend_from_slice(&seq.to_le_bytes());
    v.extend_from_slice(img);
    v
}

/// Message from the engine to a viewer's socket.
#[derive(Debug, Clone)]
pub enum OutMsg {
    Bin(Vec<u8>),
    Text(String),
    /// The engine closed this viewer.
    Close(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_client() {
        let m: ClientMsg = serde_json::from_str(r#"{"t":"m","x":10.5,"y":20}"#).unwrap();
        assert!(matches!(m, ClientMsg::Move { .. }));
        let m: ClientMsg = serde_json::from_str(r#"{"t":"display","i":-1}"#).unwrap();
        assert!(matches!(m, ClientMsg::Display { i: -1, center: false }));
        let m: ClientMsg = serde_json::from_str(r#"{"t":"quality","preset":"crisp"}"#).unwrap();
        assert!(matches!(m, ClientMsg::Quality { .. }));
        let h = video_header(Codec::H264, true, 1, 7, 1920, 1080, 5, 0);
        assert_eq!(h.len(), 21);
        assert_eq!(h[0], T_VIDEO);
        assert_eq!(u32::from_le_bytes(h[5..9].try_into().unwrap()), 7);
    }
}
