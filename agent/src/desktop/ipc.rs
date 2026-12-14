//! Service ⇄ desktop-helper protocol.
//!
//! The service cannot capture a user's desktop when it runs outside that user's session
//! (Windows services live in session 0; a root daemon on Linux does not own the user's X
//! server, clipboard or sound server). It starts `lservice desktop-helper --pipe <base>` inside
//! the session (as the user / with a session-retargeted token) and talks to it over two
//! one-way byte streams: `<base>.down` (service → helper) and `<base>.up` (helper → service).
//! Windows uses named pipes, Unix uses Unix sockets. Two streams avoid synchronous Windows pipe
//! handles serialising a pending read against writes.
//!
//! Frame: `len u32 | tag u8 | vid u64 | payload` (len counts tag + vid + payload).
use std::io::{Read, Write};

pub const OPEN: u8 = 1; // json ViewerParams
pub const CLIENT: u8 = 2; // client message text
pub const CLOSE: u8 = 3;
pub const OUT_BIN: u8 = 4;
pub const OUT_TEXT: u8 = 5;
pub const OUT_CLOSE: u8 = 6;
pub const REQ: u8 = 7; // json Req, vid = request id
pub const REPLY: u8 = 8; // json Reply, vid = request id
pub const HELLO: u8 = 9; // json Hello
pub const SHUTDOWN: u8 = 10;

pub const MAX_FRAME: usize = 64 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub tag: u8,
    pub vid: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Req {
    Combo { s: String },
    Text { s: String },
    Mouse { x: i32, y: i32, display: Option<usize>, button: String, action: String },
    Displays,
    Ping,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Hello {
    pub pid: u32,
    pub displays: Vec<super::capture::DisplayInfo>,
    pub codecs: Vec<super::proto::Codec>,
    pub version: String,
}

pub fn encode(tag: u8, vid: u64, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(13 + data.len());
    v.extend_from_slice(&((9 + data.len()) as u32).to_le_bytes());
    v.push(tag);
    v.extend_from_slice(&vid.to_le_bytes());
    v.extend_from_slice(data);
    v
}

fn parse_head(head: &[u8; 13]) -> anyhow::Result<(usize, u8, u64)> {
    let len = u32::from_le_bytes(head[0..4].try_into().unwrap()) as usize;
    if !(9..=MAX_FRAME).contains(&len) {
        anyhow::bail!("bad frame length {len}");
    }
    Ok((len - 9, head[4], u64::from_le_bytes(head[5..13].try_into().unwrap())))
}

pub fn read_frame(r: &mut impl Read) -> anyhow::Result<Frame> {
    let mut head = [0u8; 13];
    r.read_exact(&mut head)?;
    let (n, tag, vid) = parse_head(&head)?;
    let mut data = vec![0u8; n];
    r.read_exact(&mut data)?;
    Ok(Frame { tag, vid, data })
}

pub fn write_frame(w: &mut impl Write, tag: u8, vid: u64, data: &[u8]) -> std::io::Result<()> {
    w.write_all(&encode(tag, vid, data))?;
    w.flush()
}

pub async fn read_frame_async(r: &mut (impl tokio::io::AsyncRead + Unpin)) -> anyhow::Result<Frame> {
    use tokio::io::AsyncReadExt;
    let mut head = [0u8; 13];
    r.read_exact(&mut head).await?;
    let (n, tag, vid) = parse_head(&head)?;
    let mut data = vec![0u8; n];
    r.read_exact(&mut data).await?;
    Ok(Frame { tag, vid, data })
}

pub async fn write_frame_async(w: &mut (impl tokio::io::AsyncWrite + Unpin), tag: u8, vid: u64, data: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    w.write_all(&encode(tag, vid, data)).await?;
    w.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let mut buf = vec![];
        write_frame(&mut buf, OUT_BIN, 42, &[1, 2, 3]).unwrap();
        write_frame(&mut buf, CLOSE, 7, &[]).unwrap();
        let mut r = &buf[..];
        assert_eq!(read_frame(&mut r).unwrap(), Frame { tag: OUT_BIN, vid: 42, data: vec![1, 2, 3] });
        assert_eq!(read_frame(&mut r).unwrap(), Frame { tag: CLOSE, vid: 7, data: vec![] });
        assert!(read_frame(&mut r).is_err());
    }
    #[test]
    fn rejects_bad_len() {
        let mut b = encode(1, 1, &[]);
        b[0..4].copy_from_slice(&(u32::MAX).to_le_bytes());
        assert!(read_frame(&mut &b[..]).is_err());
    }
    #[tokio::test]
    async fn async_roundtrip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        write_frame_async(&mut a, REQ, 9, br#"{"op":"ping"}"#).await.unwrap();
        let f = read_frame_async(&mut b).await.unwrap();
        assert_eq!(f.tag, REQ);
        let r: Req = serde_json::from_slice(&f.data).unwrap();
        assert!(matches!(r, Req::Ping));
    }
}
