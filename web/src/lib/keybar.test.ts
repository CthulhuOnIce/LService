import { describe, it, expect } from 'vitest';
import { parseChars } from './keybar.svelte';

describe('key bar characters', () => {
  it('parses characters and Ctrl combos', () => {
    expect(parseChars('| ~  ^c ^[ ->')).toEqual([
      { label: '|', text: '|' },
      { label: '~', text: '~' },
      { label: '^C', ctrl: 'C' },
      { label: '^[', ctrl: '[' },
      { label: '->', text: '->' },
    ]);
    expect(parseChars('  ')).toEqual([]);
  });
});
