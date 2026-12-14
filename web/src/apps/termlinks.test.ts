import { describe, expect, it } from 'vitest';
import { findPaths } from './termlinks';

describe('terminal path links', () => {
  it('finds unix and windows paths', () => {
    expect(findPaths('see /etc/hosts.').map((m) => m.path)).toEqual(['/etc/hosts']);
    expect(findPaths('C:\\Users\\me\\a.txt, D:/x/y').map((m) => m.path)).toEqual(['C:\\Users\\me\\a.txt', 'D:/x/y']);
    expect(findPaths('\\\\nas\\share\\f.txt').map((m) => m.path)).toEqual(['\\\\nas\\share\\f.txt']);
  });
  it('skips URLs and bare roots', () => {
    expect(findPaths('https://example.com/a/b')).toEqual([]);
    expect(findPaths('cd / and C:\\ only')).toEqual([]);
  });
  it('reads line numbers and keeps the span', () => {
    const [m] = findPaths('error at /src/main.rs:12:5: oops');
    expect(m.path).toBe('/src/main.rs');
    expect(m.line).toBe(12);
    expect('error at /src/main.rs:12:5: oops'.slice(m.start, m.end)).toBe('/src/main.rs:12:5');
  });
  it('handles quotes and assignments', () => {
    expect(findPaths(`PATH="/usr/bin" X=/opt/a (/tmp/b)`).map((m) => m.path)).toEqual(['/usr/bin', '/opt/a', '/tmp/b']);
  });
});
