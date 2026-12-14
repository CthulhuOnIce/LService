//! Optional WebRTC transport for the remote desktop's media.
//!
//! The WebSocket stays the control channel and carries the signalling: the browser sends an
//! offer (`{"t":"rtc_offer","sdp":…}`) over the already authenticated socket and gets the
//! answer back the same way, so the DTLS fingerprints are bound to the logged-in session.
//! Once the data channel is open, video and audio messages go over it instead of the socket.
//!
//! The channel is ordered but partially reliable (`maxPacketLifeTime`): a message that can't
//! be delivered in time is abandoned instead of holding up everything behind it, which is what
//! makes it better than TCP on lossy links such as mobile data. A lost video frame shows up as
//! a sequence gap on the client, which then asks for a keyframe.
//!
//! Messages are split into fragments so that no SCTP message is large; every fragment starts
//! with [`T_FRAG`], a message id (u32), the fragment index (u16) and the fragment count (u16).

/// Channel id both sides use for the pre-negotiated media channel.
pub const CHANNEL_ID: u16 = 0;
/// Fragment message type (outside the range used by `proto`).
pub const T_FRAG: u8 = 0x10;
/// Payload bytes per fragment.
pub const FRAG: usize = 16 * 1024;
/// How long (ms) a message may be retransmitted before it is abandoned.
pub const LIFETIME_MS: u16 = 600;

/// Splits one media message into fragments.
pub fn fragments(id: u32, msg: &[u8]) -> Vec<Vec<u8>> {
    let count = msg.len().div_ceil(FRAG).max(1);
    assert!(count <= u16::MAX as usize, "message too large");
    (0..count)
        .map(|i| {
            let part = &msg[i * FRAG..((i + 1) * FRAG).min(msg.len())];
            let mut f = Vec::with_capacity(9 + part.len());
            f.push(T_FRAG);
            f.extend_from_slice(&id.to_le_bytes());
            f.extend_from_slice(&(i as u16).to_le_bytes());
            f.extend_from_slice(&(count as u16).to_le_bytes());
            f.extend_from_slice(part);
            f
        })
        .collect()
}

/// Is this address on a Tailscale network (CGNAT range or the Tailscale ULA)?
pub fn is_tailnet(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (o[1] & 0xc0) == 64
        }
        std::net::IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// Connection events reported to the viewer loop.
pub enum Event {
    /// The media channel is open.
    Up,
    /// The connection failed or closed.
    Down(String),
}

#[cfg(feature = "webrtc")]
pub use imp::*;

#[cfg(feature = "webrtc")]
mod imp {
    use super::*;
    use bytes::Bytes;
    use std::sync::Arc;
    use tokio::sync::mpsc;
    use webrtc::api::setting_engine::SettingEngine;
    use webrtc::api::APIBuilder;
    use webrtc::data_channel::data_channel_init::RTCDataChannelInit;
    use webrtc::data_channel::RTCDataChannel;
    use webrtc::peer_connection::configuration::RTCConfiguration;
    use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
    use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
    use webrtc::peer_connection::RTCPeerConnection;

    /// Stop queueing more media when this much is still waiting to be sent.
    const MAX_BUFFERED: usize = 2 * 1024 * 1024;

    pub struct Rtc {
        pc: Arc<RTCPeerConnection>,
        dc: Arc<RTCDataChannel>,
        next_id: u32,
        pub up: bool,
    }

    impl Rtc {
        /// Answers the browser's offer. `tailnet_only` restricts our candidates to Tailscale and
        /// loopback addresses (used when LService itself only listens on loopback).
        pub async fn answer(offer: String, tailnet_only: bool, events: mpsc::Sender<Event>) -> anyhow::Result<(Rtc, String)> {
            let mut s = SettingEngine::default();
            s.set_include_loopback_candidate(true);
            if tailnet_only {
                s.set_ip_filter(Box::new(|ip| ip.is_loopback() || is_tailnet(ip)));
            }
            let api = APIBuilder::new().with_setting_engine(s).build();
            let pc = Arc::new(api.new_peer_connection(RTCConfiguration::default()).await?);
            let dc = pc
                .create_data_channel(
                    "media",
                    Some(RTCDataChannelInit { ordered: Some(true), max_packet_life_time: Some(LIFETIME_MS), negotiated: Some(CHANNEL_ID), ..Default::default() }),
                )
                .await?;
            {
                let ev = events.clone();
                dc.on_open(Box::new(move || {
                    let ev = ev.clone();
                    Box::pin(async move {
                        let _ = ev.send(Event::Up).await;
                    })
                }));
                let ev = events.clone();
                dc.on_close(Box::new(move || {
                    let ev = ev.clone();
                    Box::pin(async move {
                        let _ = ev.send(Event::Down("channel closed".into())).await;
                    })
                }));
                let ev = events.clone();
                pc.on_peer_connection_state_change(Box::new(move |st| {
                    let ev = ev.clone();
                    Box::pin(async move {
                        if matches!(st, RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed | RTCPeerConnectionState::Disconnected) {
                            let _ = ev.send(Event::Down(format!("connection {st}"))).await;
                        }
                    })
                }));
            }
            pc.set_remote_description(RTCSessionDescription::offer(offer)?).await?;
            let answer = pc.create_answer(None).await?;
            let mut gathered = pc.gathering_complete_promise().await;
            pc.set_local_description(answer).await?;
            // no STUN/TURN servers: gathering only enumerates local interfaces and is quick
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), gathered.recv()).await;
            let sdp = pc.local_description().await.ok_or_else(|| anyhow::anyhow!("no local description"))?.sdp;
            Ok((Rtc { pc, dc, next_id: 0, up: false }, sdp))
        }

        /// Sends one media message. Returns false if it was dropped because the channel is
        /// backed up (the client sees the gap and asks for a keyframe).
        pub async fn send(&mut self, msg: &[u8]) -> anyhow::Result<bool> {
            if self.dc.buffered_amount().await > MAX_BUFFERED {
                self.next_id = self.next_id.wrapping_add(1);
                return Ok(false);
            }
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            for f in fragments(id, msg) {
                self.dc.send(&Bytes::from(f)).await?;
            }
            Ok(true)
        }

        pub async fn close(self) {
            let _ = self.dc.close().await;
            let _ = self.pc.close().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmenting() {
        let msg: Vec<u8> = (0..(FRAG * 2 + 5)).map(|i| i as u8).collect();
        let f = fragments(7, &msg);
        assert_eq!(f.len(), 3);
        assert_eq!(f[2].len(), 9 + 5);
        let mut back = Vec::new();
        for (i, p) in f.iter().enumerate() {
            assert_eq!(p[0], T_FRAG);
            assert_eq!(u32::from_le_bytes(p[1..5].try_into().unwrap()), 7);
            assert_eq!(u16::from_le_bytes(p[5..7].try_into().unwrap()) as usize, i);
            assert_eq!(u16::from_le_bytes(p[7..9].try_into().unwrap()), 3);
            back.extend_from_slice(&p[9..]);
        }
        assert_eq!(back, msg);
        assert_eq!(fragments(1, &[]).len(), 1);
    }

    #[test]
    fn tailnet_ranges() {
        assert!(is_tailnet("100.64.0.1".parse().unwrap()));
        assert!(is_tailnet("100.127.255.254".parse().unwrap()));
        assert!(!is_tailnet("100.128.0.1".parse().unwrap()));
        assert!(!is_tailnet("192.168.1.2".parse().unwrap()));
        assert!(is_tailnet("fd7a:115c:a1e0::1".parse().unwrap()));
        assert!(!is_tailnet("fe80::1".parse().unwrap()));
    }
}
