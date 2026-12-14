import { describe, expect, it } from 'vitest';
import { crumbs, join, baseName } from './fileutil';
describe('file paths', () => {
  it('builds POSIX breadcrumbs', () => {
    expect(crumbs('/home/me/src')).toEqual([
      { name: '/', path: '/' },
      { name: 'home', path: '/home' },
      { name: 'me', path: '/home/me' },
      { name: 'src', path: '/home/me/src' },
    ]);
  });
  it('builds Windows breadcrumbs', () => {
    expect(crumbs('C:\\Users\\me')).toEqual([
      { name: 'C:', path: 'C:\\' },
      { name: 'Users', path: 'C:\\Users' },
      { name: 'me', path: 'C:\\Users\\me' },
    ]);
  });
  it('joins and splits', () => {
    expect(join('C:\\', 'x', '\\')).toBe('C:\\x');
    expect(join('/a', 'b', '/')).toBe('/a/b');
    expect(baseName('C:\\a\\b.txt')).toBe('b.txt');
  });
});
