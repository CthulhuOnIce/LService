import { describe, expect, it } from 'vitest';
import { caseMismatch, charToCode } from './keyboard';
describe('charToCode', () => {
  it('maps letters, digits and punctuation', () => {
    expect(charToCode('c')).toEqual({ code: 'KeyC', shift: false });
    expect(charToCode('C')).toEqual({ code: 'KeyC', shift: true });
    expect(charToCode('7')).toEqual({ code: 'Digit7', shift: false });
    expect(charToCode('/')).toEqual({ code: 'Slash', shift: false });
    expect(charToCode('é')).toBeNull();
  });
});

describe('caseMismatch', () => {
  const k = (key: string, code: string, shiftKey = false, ctrlKey = false) => ({ key, code, shiftKey, ctrlKey, altKey: false, metaKey: false });
  it('sends letters as text only when their case disagrees with Shift', () => {
    expect(caseMismatch(k('l', 'KeyL'))).toBe(false);
    expect(caseMismatch(k('L', 'KeyL', true))).toBe(false);
    expect(caseMismatch(k('L', 'KeyL'))).toBe(true); // Caps Lock on, or a synthetic event
    expect(caseMismatch(k('l', 'KeyL', true))).toBe(true); // Caps Lock + Shift
  });
  it('leaves shortcuts, other layouts and non-letters alone', () => {
    expect(caseMismatch(k('C', 'KeyC', false, true))).toBe(false);
    expect(caseMismatch(k('Z', 'KeyY'))).toBe(false); // QWERTZ
    expect(caseMismatch(k('A', 'KeyQ'))).toBe(false); // AZERTY
    expect(caseMismatch(k('!', 'Digit1'))).toBe(false);
    expect(caseMismatch(k('Enter', 'Enter'))).toBe(false);
  });
});
