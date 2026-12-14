// Decodes video messages (WebCodecs for H.264/H.265/AV1, ImageBitmap for JPEG) and draws
// them onto a canvas. Frames are acknowledged once drawn, which paces the server.
import { avcCodecString, type VideoMsg } from './proto';

export interface RendererEvents {
  ack: (seq: number) => void;
  needKeyframe: () => void;
  resize: (w: number, h: number) => void;
  drawn: () => void;
}

export async function decodableCodecs(): Promise<string[]> {
  const out: string[] = [];
  if (typeof VideoDecoder !== 'undefined') {
    const tests: [string, string][] = [
      ['av1', 'av01.0.08M.08'],
      ['h265', 'hev1.1.6.L120.90'],
      ['h264', 'avc1.42E01F'],
    ];
    for (const [name, codec] of tests) {
      try {
        const r = await VideoDecoder.isConfigSupported({ codec, optimizeForLatency: true });
        if (r.supported) out.push(name);
      } catch {
        /* unsupported */
      }
    }
  }
  out.push('jpeg');
  return out;
}

/** a < b for u32 sequence numbers that wrap around. */
export function seqBefore(a: number, b: number): boolean {
  return ((a - b) | 0) < 0;
}

export class Renderer {
  private ctx: CanvasRenderingContext2D;
  private dec: VideoDecoder | null = null;
  private decCodec = '';
  private decDims = '';
  private waitingKey = true;
  private jpegChain: Promise<void> = Promise.resolve();
  private lastSeq = 0;
  /** Highest sequence number received; -1 until the first frame of a connection. */
  private lastRecv = -1;
  private keyAskedAt = 0;
  private pendingFrames = 0;
  width = 0;
  height = 0;

  constructor(
    private canvas: HTMLCanvasElement,
    private ev: RendererEvents,
  ) {
    this.ctx = canvas.getContext('2d', { alpha: false, desynchronized: true })!;
  }

  private size(w: number, h: number) {
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    if (w !== this.width || h !== this.height) {
      this.width = w;
      this.height = h;
      this.ev.resize(w, h);
    }
  }

  private codecString(m: VideoMsg): string | null {
    if (m.codec === 'h264') return avcCodecString(m.data) ?? 'avc1.42E01F';
    if (m.codec === 'h265') return 'hev1.1.6.L120.90';
    if (m.codec === 'av1') return 'av01.0.08M.08';
    return null;
  }

  push(m: VideoMsg) {
    // Over WebRTC frames can be lost (the channel gives up on late ones) and, while switching
    // transports, arrive twice or late; the server numbers frames consecutively.
    if (this.lastRecv >= 0 && seqBefore(m.seq, this.lastRecv + 1)) {
      this.ev.ack(m.seq);
      return;
    }
    const gap = this.lastRecv >= 0 && m.seq !== ((this.lastRecv + 1) >>> 0);
    this.lastRecv = m.seq;
    if (gap && !m.key && m.codec !== 'jpeg') this.waitingKey = true;
    if (m.codec === 'jpeg') {
      this.closeDecoder();
      const blob = new Blob([m.data as BlobPart], { type: 'image/jpeg' });
      this.jpegChain = this.jpegChain.then(async () => {
        try {
          const bmp = await createImageBitmap(blob);
          this.size(bmp.width, bmp.height);
          this.ctx.drawImage(bmp, 0, 0);
          bmp.close();
          this.lastSeq = m.seq;
          this.ev.drawn();
        } catch {
          /* corrupt frame */
        }
        this.ev.ack(m.seq);
      });
      return;
    }
    const dims = `${m.width}x${m.height}`;
    if (m.key) {
      const cs = this.codecString(m);
      if (!this.dec || this.dec.state === 'closed' || cs !== this.decCodec || dims !== this.decDims) this.configure(cs!, m.width, m.height);
      this.waitingKey = false;
    }
    if (!this.dec || this.waitingKey || this.dec.state !== 'configured') {
      // can't decode deltas without a keyframe; ack so the server isn't stalled
      if (this.waitingKey && performance.now() - this.keyAskedAt > 500) {
        this.keyAskedAt = performance.now();
        this.ev.needKeyframe();
      }
      this.ev.ack(m.seq);
      return;
    }
    try {
      this.pendingFrames++;
      this.dec.decode(new EncodedVideoChunk({ type: m.key ? 'key' : 'delta', timestamp: m.seq, data: m.data }));
    } catch (e) {
      this.pendingFrames--;
      this.fail(e);
      this.ev.ack(m.seq);
    }
  }

  private configure(codec: string, w: number, h: number) {
    this.closeDecoder();
    this.decCodec = codec;
    this.decDims = `${w}x${h}`;
    this.dec = new VideoDecoder({
      output: (f) => {
        this.pendingFrames = Math.max(0, this.pendingFrames - 1);
        this.size(f.displayWidth, f.displayHeight);
        // skip drawing stale frames when several are queued
        if (this.pendingFrames < 2) this.ctx.drawImage(f, 0, 0);
        const seq = f.timestamp;
        f.close();
        this.lastSeq = seq;
        this.ev.ack(seq);
        this.ev.drawn();
      },
      error: (e) => this.fail(e),
    });
    this.dec.configure({
      codec,
      codedWidth: w,
      codedHeight: h,
      optimizeForLatency: true,
      hardwareAcceleration: 'no-preference',
      colorSpace: { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false },
    } as VideoDecoderConfig);
  }

  private fail(e: unknown) {
    console.warn('video decoder error', e);
    this.closeDecoder();
    this.waitingKey = true;
    this.ev.needKeyframe();
  }

  private closeDecoder() {
    if (this.dec && this.dec.state !== 'closed') {
      try {
        this.dec.close();
      } catch {
        /* closed */
      }
    }
    this.dec = null;
    this.pendingFrames = 0;
  }

  /** Lossless still frame drawn over the last video frame. */
  async refine(seq: number, data: Uint8Array) {
    try {
      const bmp = await createImageBitmap(new Blob([data as BlobPart], { type: 'image/webp' }));
      if (seq >= this.lastSeq && bmp.width === this.canvas.width && bmp.height === this.canvas.height) this.ctx.drawImage(bmp, 0, 0);
      bmp.close();
    } catch {
      /* ignore */
    }
  }

  /** Call when a new connection starts (sequence numbers restart). */
  reset() {
    this.closeDecoder();
    this.waitingKey = true;
    this.lastRecv = -1;
  }

  dispose() {
    this.closeDecoder();
  }
}
