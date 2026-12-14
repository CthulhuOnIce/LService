// Plays the PC's audio: Opus via WebCodecs AudioDecoder, or raw PCM s16le.
export class AudioPlayer {
  private ac: AudioContext;
  private dec: AudioDecoder | null = null;
  private next = 0;
  private gain: GainNode;
  muted = false;

  constructor() {
    this.ac = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
    this.gain = this.ac.createGain();
    this.gain.connect(this.ac.destination);
  }

  static opusSupported(): boolean {
    return typeof AudioDecoder !== 'undefined';
  }

  resume() {
    return this.ac.resume();
  }

  setVolume(v: number) {
    this.gain.gain.value = v;
  }

  private play(channels: Float32Array[], rate: number) {
    const n = channels[0].length;
    const buf = this.ac.createBuffer(channels.length, n, rate);
    channels.forEach((c, i) => buf.copyToChannel(c as Float32Array<ArrayBuffer>, i));
    const src = this.ac.createBufferSource();
    src.buffer = buf;
    src.connect(this.gain);
    const now = this.ac.currentTime;
    // keep ~60 ms of buffer; resync when we fall behind or drift too far ahead
    if (this.next < now + 0.02 || this.next > now + 0.4) this.next = now + 0.06;
    src.start(this.next);
    this.next += n / rate;
  }

  push(codec: number, chans: number, rate: number, seq: number, data: Uint8Array) {
    if (this.ac.state === 'suspended') return;
    if (codec === 2) {
      const s = new Int16Array(data.buffer, data.byteOffset, data.byteLength >> 1);
      const frames = s.length / chans;
      const out = Array.from({ length: chans }, () => new Float32Array(frames));
      for (let i = 0; i < frames; i++) for (let c = 0; c < chans; c++) out[c][i] = s[i * chans + c] / 32768;
      this.play(out, rate);
      return;
    }
    if (!this.dec) {
      this.dec = new AudioDecoder({
        output: (d) => {
          const out: Float32Array[] = [];
          for (let c = 0; c < d.numberOfChannels; c++) {
            const a = new Float32Array(d.numberOfFrames);
            d.copyTo(a, { planeIndex: c, format: 'f32-planar' });
            out.push(a);
          }
          this.play(out, d.sampleRate);
          d.close();
        },
        error: () => {
          this.dec = null;
        },
      });
      this.dec.configure({ codec: 'opus', sampleRate: rate, numberOfChannels: chans });
    }
    this.dec.decode(new EncodedAudioChunk({ type: 'key', timestamp: seq * 20000, data }));
  }

  close() {
    try {
      this.dec?.close();
    } catch {
      /* closed */
    }
    this.ac.close();
  }
}
