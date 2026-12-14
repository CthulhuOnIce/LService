// WebRTC media transport for the remote desktop (server side: agent/src/desktop/rtc.rs).
//
// The WebSocket stays the control channel and carries the offer/answer. Video and audio then
// arrive on a pre-negotiated data channel that is ordered but partially reliable, so a late
// message is dropped instead of stalling everything behind it. Messages come in fragments:
// type 0x10, message id u32, index u16, count u16, payload.

export const T_FRAG = 0x10;
export const CHANNEL_ID = 0;
export const LIFETIME_MS = 600;

/** Reassembles fragmented messages from an ordered channel; an incomplete message is dropped
 *  as soon as a fragment of a later one arrives. */
export class Reassembler {
  private id = -1;
  private parts: Uint8Array[] = [];
  private count = 0;
  dropped = 0;

  constructor(private deliver: (b: ArrayBuffer) => void) {}

  push(b: ArrayBuffer) {
    const v = new DataView(b);
    if (b.byteLength < 9 || v.getUint8(0) !== T_FRAG) return;
    const id = v.getUint32(1, true);
    const idx = v.getUint16(5, true);
    const count = v.getUint16(7, true);
    if (id !== this.id) {
      if (this.parts.length) this.dropped++;
      this.id = id;
      this.parts = [];
      this.count = count;
      if (idx !== 0) {
        // the start of this message was lost
        this.dropped++;
        this.id = -1;
        return;
      }
    } else if (idx !== this.parts.length) {
      this.dropped++;
      this.parts = [];
      this.id = -1;
      return;
    }
    this.parts.push(new Uint8Array(b, 9));
    if (this.parts.length === this.count) {
      const total = this.parts.reduce((n, p) => n + p.length, 0);
      const out = new Uint8Array(total);
      let o = 0;
      for (const p of this.parts) {
        out.set(p, o);
        o += p.length;
      }
      this.parts = [];
      this.id = -1;
      this.deliver(out.buffer);
    }
  }
}

export interface RtcEvents {
  signal: (m: object) => void;
  message: (b: ArrayBuffer) => void;
}

export function rtcSupported(): boolean {
  return typeof RTCPeerConnection !== 'undefined';
}

/** Is the browser on a connection where the WebSocket tends to stall (mobile data)? */
export function lossyNetwork(): boolean {
  const c = (navigator as any).connection;
  if (!c) return false;
  return c.type === 'cellular' || ['slow-2g', '2g', '3g'].includes(c.effectiveType);
}

export class RtcMedia {
  private pc: RTCPeerConnection | null = null;
  private asm: Reassembler;
  up = false;

  constructor(private ev: RtcEvents) {
    this.asm = new Reassembler(ev.message);
  }

  get dropped() {
    return this.asm.dropped;
  }

  async start() {
    const pc = new RTCPeerConnection({ iceServers: [] });
    this.pc = pc;
    const dc = pc.createDataChannel('media', { negotiated: true, id: CHANNEL_ID, ordered: true, maxPacketLifeTime: LIFETIME_MS });
    dc.binaryType = 'arraybuffer';
    dc.onmessage = (e) => this.asm.push(e.data as ArrayBuffer);
    await pc.setLocalDescription(await pc.createOffer());
    // no STUN/TURN: gathering only lists local interfaces, so wait for it instead of trickling
    if (pc.iceGatheringState !== 'complete') {
      await new Promise<void>((res) => {
        const t = setTimeout(res, 2000);
        pc.addEventListener('icegatheringstatechange', () => {
          if (pc.iceGatheringState === 'complete') {
            clearTimeout(t);
            res();
          }
        });
      });
    }
    if (this.pc !== pc) return;
    this.ev.signal({ t: 'rtc_offer', sdp: pc.localDescription!.sdp });
  }

  async answer(sdp: string) {
    await this.pc?.setRemoteDescription({ type: 'answer', sdp });
  }

  close() {
    this.up = false;
    this.pc?.close();
    this.pc = null;
  }
}
