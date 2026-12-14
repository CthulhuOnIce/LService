// What a terminal expects for a key pressed with modifiers (xterm conventions), for the
// extra-keys bar on touch screens.

export interface Mods {
  ctrl?: boolean;
  alt?: boolean;
  shift?: boolean;
}

const CSI = '\x1b[';
const LETTER: Record<string, string> = { ArrowUp: 'A', ArrowDown: 'B', ArrowRight: 'C', ArrowLeft: 'D', Home: 'H', End: 'F', F1: 'P', F2: 'Q', F3: 'R', F4: 'S' };
const TILDE: Record<string, number> = { Insert: 2, Delete: 3, PageUp: 5, PageDown: 6, F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24 };

/** xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl. */
const param = (m: Mods) => 1 + (m.shift ? 1 : 0) + (m.alt ? 2 : 0) + (m.ctrl ? 4 : 0);

/** The bytes for a named key (KeyboardEvent.code style) with modifiers. */
export function keySeq(code: string, m: Mods = {}): string {
  const p = param(m);
  if (code in LETTER) {
    const l = LETTER[code];
    if (p > 1) return `${CSI}1;${p}${l}`;
    return code.startsWith('F') ? `\x1bO${l}` : `${CSI}${l}`;
  }
  if (code in TILDE) return p > 1 ? `${CSI}${TILDE[code]};${p}~` : `${CSI}${TILDE[code]}~`;
  if (code === 'Tab') return m.shift ? `${CSI}Z` : m.alt ? '\x1b\t' : '\t';
  if (code === 'Escape') return m.alt ? '\x1b\x1b' : '\x1b';
  if (code === 'Enter') return m.alt ? '\x1b\r' : '\r';
  if (code === 'Backspace') return (m.alt ? '\x1b' : '') + (m.ctrl ? '\x08' : '\x7f');
  return '';
}

/** Typed text with sticky modifiers applied: Ctrl turns a letter or one of @[\]^_ into its
 *  control character, Alt prefixes ESC, Shift upper-cases. */
export function withMods(text: string, m: Mods = {}): string {
  if (text.length !== 1) return (m.alt ? '\x1b' : '') + text;
  let d = m.shift ? text.toUpperCase() : text;
  if (m.ctrl) {
    if (d === ' ' || d === '2' || d === '@') d = '\x00';
    else {
      const c = d.toUpperCase().charCodeAt(0);
      if (c >= 64 && c <= 95) d = String.fromCharCode(c - 64);
      else if (d === '?') d = '\x7f';
    }
  }
  return (m.alt ? '\x1b' : '') + d;
}
