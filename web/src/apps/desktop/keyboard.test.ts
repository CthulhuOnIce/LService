import { describe, expect, it } from 'vitest';
import { charToCode } from './keyboard';
describe('charToCode', () => {
  it('maps letters, digits and punctuation', () => {
    expect(charToCode('c')).toEqual({ code: 'KeyC', shift: false });
    expect(charToCode('C')).toEqual({ code: 'KeyC', shift: true });
    expect(charToCode('7')).toEqual({ code: 'Digit7', shift: false });
    expect(charToCode('/')).toEqual({ code: 'Slash', shift: false });
    expect(charToCode('é')).toBeNull();
  });
});
