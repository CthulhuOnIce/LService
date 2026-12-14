import { describe, expect, it } from 'vitest';
import { avcCodecString, displayAt, parseCursor, parseVideo, bounds, orderDisplays } from './proto';

describe('desktop proto', () => {
  it('parses a video header', () => {
    const b = new ArrayBuffer(25);
    const v = new DataView(b);
    v.setUint8(0, 1);
    v.setUint8(1, 1);
    v.setUint8(2, 1);
    v.setUint16(3, 2, true);
    v.setUint32(5, 77, true);
    v.setUint32(9, 1920, true);
    v.setUint32(13, 1080, true);
    v.setUint32(17, 5, true);
    const m = parseVideo(b);
    expect(m).toMatchObject({ codec: 'h264', key: true, display: 2, seq: 77, width: 1920, height: 1080, ts: 5 });
    expect(m.data.length).toBe(4);
  });
  it('parses cursor', () => {
    const b = new ArrayBuffer(10);
    const v = new DataView(b);
    v.setInt32(1, -5, true);
    v.setInt32(5, 30, true);
    v.setUint8(9, 1);
    expect(parseCursor(b)).toEqual({ x: -5, y: 30, visible: true });
  });
  it('builds avc codec strings from SPS', () => {
    const d = new Uint8Array([0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 0xaa, 0, 0, 1, 0x68]);
    expect(avcCodecString(d)).toBe('avc1.42c01f');
    expect(avcCodecString(new Uint8Array([0, 0, 1, 0x65, 1, 2, 3]))).toBeNull();
  });
  it('finds displays', () => {
    const ds = [
      { index: 0, name: 'a', x: 0, y: 0, width: 1920, height: 1080, primary: true, scale: 1 },
      { index: 1, name: 'b', x: -1280, y: 100, width: 1280, height: 1024, primary: false, scale: 1 },
    ];
    expect(displayAt(ds, -10, 500)?.index).toBe(1);
    expect(displayAt(ds, -10, 50)).toBeNull();
    expect(bounds(ds)).toEqual({ x: -1280, y: 0, width: 3200, height: 1124 });
    expect(orderDisplays(ds).map((d) => d.index)).toEqual([1, 0]);
  });
});
