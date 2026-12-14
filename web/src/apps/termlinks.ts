// Finds absolute file paths in a line of terminal output, so they can open in Files or Editor.

export interface PathMatch {
  /** 0-based start and end (exclusive) in the string. */
  start: number;
  end: number;
  path: string;
  /** Line number from a `path:12` or `path:12:5` suffix. */
  line?: number;
}

// Windows (C:\x or C:/x, \\server\share) and Unix (/x) paths. A Unix path must start the
// line or follow whitespace, a quote, '=' or '(' so URLs (https://…) don't match.
const RE = /(?:(?<![A-Za-z0-9])[A-Za-z]:[\\/]|\\\\[^\s\\/"'<>|]+\\)[^\s"'<>|*?]*|(?<=^|[\s"'(=])\/[^\s"'<>]*/g;
const TRAIL = /[.,;:)\]}'"]+$/;
const LINECOL = /:(\d+)(?::\d+)?$/;

export function findPaths(text: string): PathMatch[] {
  const out: PathMatch[] = [];
  for (const m of text.matchAll(RE)) {
    const raw = m[0].replace(TRAIL, '');
    let path = raw;
    let line: number | undefined;
    const lc = raw.match(LINECOL);
    if (lc) {
      line = Number(lc[1]);
      path = raw.slice(0, -lc[0].length);
    }
    if (path.length < 2 || path === '//' || /^[A-Za-z]:[\\/]?$/.test(path)) continue;
    out.push({ start: m.index!, end: m.index! + raw.length, path, line });
  }
  return out;
}
