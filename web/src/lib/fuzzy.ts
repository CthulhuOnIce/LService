// Small fuzzy matcher for the command palette: every query character must appear in order.
// Higher scores for prefix, word-start and consecutive matches; 0 means no match.
export function score(query: string, text: string): number {
  const q = query.toLowerCase().trim();
  const t = text.toLowerCase();
  if (!q) return 1;
  if (!t) return 0;
  const at = t.indexOf(q);
  if (at === 0) return 1000 - t.length;
  if (at > 0) return (/[\s\-_/\\.:]/.test(t[at - 1]) ? 800 : 600) - at - t.length / 10;
  let s = 0;
  let ti = 0;
  let run = 0;
  for (const c of q) {
    if (c === ' ') continue;
    const i = t.indexOf(c, ti);
    if (i < 0) return 0;
    run = i === ti ? run + 1 : 0;
    s += 10 + run * 5 + (i === 0 || /[\s\-_/\\.:]/.test(t[i - 1]) ? 15 : 0) - Math.min(9, i - ti);
    ti = i + 1;
  }
  return Math.max(1, s);
}
