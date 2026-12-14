import { describe, it, expect } from 'vitest';
import { keySeq, withMods } from './termkeys';

describe('terminal keys', () => {
  it('plain keys', () => {
    expect(keySeq('ArrowUp')).toBe('\x1b[A');
    expect(keySeq('Home')).toBe('\x1b[H');
    expect(keySeq('F1')).toBe('\x1bOP');
    expect(keySeq('F5')).toBe('\x1b[15~');
    expect(keySeq('F12')).toBe('\x1b[24~');
    expect(keySeq('PageDown')).toBe('\x1b[6~');
    expect(keySeq('Tab')).toBe('\t');
  });
  it('modified keys', () => {
    expect(keySeq('ArrowLeft', { ctrl: true })).toBe('\x1b[1;5D');
    expect(keySeq('ArrowRight', { alt: true })).toBe('\x1b[1;3C');
    expect(keySeq('F2', { shift: true })).toBe('\x1b[1;2Q');
    expect(keySeq('Delete', { ctrl: true, shift: true })).toBe('\x1b[3;6~');
    expect(keySeq('Tab', { shift: true })).toBe('\x1b[Z');
  });
  it('typed text', () => {
    expect(withMods('c', { ctrl: true })).toBe('\x03');
    expect(withMods('[', { ctrl: true })).toBe('\x1b');
    expect(withMods(' ', { ctrl: true })).toBe('\x00');
    expect(withMods('b', { alt: true })).toBe('\x1bb');
    expect(withMods('x', { shift: true })).toBe('X');
    expect(withMods('hello')).toBe('hello');
  });
});
