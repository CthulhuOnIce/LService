// Remote desktop wire protocol (see agent/src/desktop/proto.rs).
export const T_VIDEO = 1,
  T_CURSOR = 2,
  T_SHAPE = 3,
  T_AUDIO = 4,
  T_THUMB = 5,
  T_REFINE = 6;

export const CODEC_NAMES: Record<number, string> = { 1: 'h264', 2: 'jpeg', 3: 'h265', 4: 'av1' };

export interface VideoMsg {
  codec: string;
  key: boolean;
  display: number;
  seq: number;
  width: number;
  height: number;
  ts: number;
  data: Uint8Array;
}

export interface DisplayInfo {
  index: number;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  primary: boolean;
  scale: number;
}

export function parseVideo(b: ArrayBuffer): VideoMsg {
  const v = new DataView(b);
  return {
    codec: CODEC_NAMES[v.getUint8(1)] ?? 'jpeg',
    key: (v.getUint8(2) & 1) === 1,
    display: v.getUint16(3, true),
    seq: v.getUint32(5, true),
    width: v.getUint32(9, true),
    height: v.getUint32(13, true),
    ts: v.getUint32(17, true),
    data: new Uint8Array(b, 21),
  };
}

export function parseCursor(b: ArrayBuffer) {
  const v = new DataView(b);
  return { x: v.getInt32(1, true), y: v.getInt32(5, true), visible: v.getUint8(9) === 1 };
}

export function parseShape(b: ArrayBuffer) {
  const v = new DataView(b);
  return { id: v.getUint32(1, true), w: v.getUint16(5, true), h: v.getUint16(7, true), hx: v.getUint16(9, true), hy: v.getUint16(11, true), png: new Uint8Array(b, 13) };
}

export function parseAudio(b: ArrayBuffer) {
  const v = new DataView(b);
  return { codec: v.getUint8(1), channels: v.getUint8(2), rate: v.getUint32(3, true), seq: v.getUint32(7, true), data: new Uint8Array(b, 11) };
}

export function parseThumb(b: ArrayBuffer) {
  return { display: new DataView(b).getUint16(1, true), data: new Uint8Array(b, 3) };
}

export function parseRefine(b: ArrayBuffer) {
  const v = new DataView(b);
  return { display: v.getUint16(1, true), seq: v.getUint32(3, true), data: new Uint8Array(b, 7) };
}

/** avc1.PPCCLL from the first SPS in an Annex B access unit. */
export function avcCodecString(data: Uint8Array): string | null {
  for (let i = 0; i + 4 < data.length; i++) {
    if (data[i] === 0 && data[i + 1] === 0 && (data[i + 2] === 1 || (data[i + 2] === 0 && data[i + 3] === 1))) {
      const h = data[i + 2] === 1 ? i + 3 : i + 4;
      if ((data[h] & 0x1f) === 7 && h + 3 < data.length) {
        const hex = (n: number) => n.toString(16).padStart(2, '0');
        return `avc1.${hex(data[h + 1])}${hex(data[h + 2])}${hex(data[h + 3])}`;
      }
    }
  }
  return null;
}

/** Virtual-desktop bounding box. */
export function bounds(ds: DisplayInfo[]) {
  if (!ds.length) return { x: 0, y: 0, width: 1, height: 1 };
  const x0 = Math.min(...ds.map((d) => d.x)),
    y0 = Math.min(...ds.map((d) => d.y));
  const x1 = Math.max(...ds.map((d) => d.x + d.width)),
    y1 = Math.max(...ds.map((d) => d.y + d.height));
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

/** The display containing a virtual-desktop point, or null. */
export function displayAt(ds: DisplayInfo[], x: number, y: number): DisplayInfo | null {
  return ds.find((d) => x >= d.x && y >= d.y && x < d.x + d.width && y < d.y + d.height) ?? null;
}

/** Neighbouring display in a direction (for prev/next and edge switching), ordered left→right, top→bottom. */
export function orderDisplays(ds: DisplayInfo[]): DisplayInfo[] {
  return [...ds].sort((a, b) => a.x - b.x || a.y - b.y);
}
