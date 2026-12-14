import { describe, expect, it } from 'vitest';
import { score } from './fuzzy';

describe('fuzzy score', () => {
  it('ranks prefix > word start > inside > subsequence', () => {
    const p = score('term', 'Terminal');
    const w = score('term', 'Open terminal');
    const i = score('erm', 'Terminal');
    const sub = score('tml', 'Terminal');
    expect(p).toBeGreaterThan(w);
    expect(w).toBeGreaterThan(i);
    expect(i).toBeGreaterThan(sub);
    expect(sub).toBeGreaterThan(0);
  });
  it('rejects non-matches', () => {
    expect(score('xyz', 'Terminal')).toBe(0);
    expect(score('lt', 'tl')).toBe(0);
  });
});
