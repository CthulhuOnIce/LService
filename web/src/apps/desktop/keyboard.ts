// Keyboard for the remote desktop: physical keys are sent as key codes (so shortcuts and
// the remote keyboard layout work); text from soft keyboards / IMEs is sent as text.
// A hidden textarea is the focus target for both, which also makes mobile keyboards open.

const MODS = new Set(['ControlLeft', 'ControlRight', 'ShiftLeft', 'ShiftRight', 'AltLeft', 'AltRight', 'MetaLeft', 'MetaRight']);

export function charToCode(ch: string): { code: string; shift: boolean } | null {
  if (/^[a-z]$/.test(ch)) return { code: 'Key' + ch.toUpperCase(), shift: false };
  if (/^[A-Z]$/.test(ch)) return { code: 'Key' + ch, shift: true };
  if (/^[0-9]$/.test(ch)) return { code: 'Digit' + ch, shift: false };
  const m: Record<string, [string, boolean]> = {
    ' ': ['Space', false], '\n': ['Enter', false], '\t': ['Tab', false], '-': ['Minus', false], '=': ['Equal', false],
    '[': ['BracketLeft', false], ']': ['BracketRight', false], '\\': ['Backslash', false], ';': ['Semicolon', false],
    "'": ['Quote', false], ',': ['Comma', false], '.': ['Period', false], '/': ['Slash', false], '`': ['Backquote', false],
  };
  const r = m[ch];
  return r ? { code: r[0], shift: r[1] } : null;
}

/** A letter whose case disagrees with Shift (local Caps Lock, or a synthetic event): the key
 *  code alone would type the wrong case on the PC, so it goes as text instead. Only when the
 *  code is the letter's own key, so other layouts (QWERTZ, AZERTY) keep sending key codes. */
export function caseMismatch(e: Pick<KeyboardEvent, 'key' | 'code' | 'shiftKey' | 'ctrlKey' | 'altKey' | 'metaKey'>): boolean {
  if (e.ctrlKey || e.altKey || e.metaKey || !/^[a-z]$/i.test(e.key)) return false;
  const c = charToCode(e.key);
  return !!c && c.code === e.code && c.shift !== e.shiftKey;
}

export interface KeyboardHost {
  send(msg: any): void;
  /** Local shortcut handler: true = handled locally (not sent), 'native' = let the browser
   *  handle it (e.g. paste) without sending, false = send to the PC. */
  shortcut(e: KeyboardEvent): boolean | 'native';
  /** Sticky modifiers from the extra-keys bar (consumed by the next key). */
  takeSticky(): string[];
  stickyActive(): boolean;
}

export class KeyboardController {
  private down = new Set<string>();
  private composing = false;

  constructor(
    private sink: HTMLTextAreaElement,
    private host: KeyboardHost,
  ) {
    sink.addEventListener('keydown', this.keydown);
    sink.addEventListener('keyup', this.keyup);
    sink.addEventListener('beforeinput', this.beforeinput as any);
    sink.addEventListener('input', this.input);
    sink.addEventListener('compositionstart', () => (this.composing = true));
    sink.addEventListener('compositionend', this.compositionend);
    sink.addEventListener('blur', () => this.releaseAll());
    this.reset();
  }

  dispose() {
    this.sink.removeEventListener('keydown', this.keydown);
    this.sink.removeEventListener('keyup', this.keyup);
    this.sink.removeEventListener('beforeinput', this.beforeinput as any);
    this.sink.removeEventListener('input', this.input);
    this.sink.removeEventListener('compositionend', this.compositionend);
    this.releaseAll();
  }

  /** Keep a sentinel character so Backspace on an "empty" field still produces events. */
  private reset() {
    this.sink.value = '​​';
    this.sink.setSelectionRange(2, 2);
  }

  releaseAll() {
    for (const c of this.down) this.host.send({ t: 'k', c, d: false });
    this.down.clear();
  }

  /** Send one key (with sticky modifiers if any). */
  tap(code: string, extraMods: string[] = []) {
    const mods = [...this.host.takeSticky(), ...extraMods];
    if (mods.length) this.host.send({ t: 'combo', s: [...mods, code].join('+') });
    else {
      this.host.send({ t: 'k', c: code, d: true });
      this.host.send({ t: 'k', c: code, d: false });
    }
  }

  private sendText(s: string) {
    if (!s) return;
    if (this.host.stickyActive() && s.length === 1) {
      const c = charToCode(s);
      if (c) return this.tap(c.code, c.shift ? ['ShiftLeft'] : []);
    }
    this.host.send({ t: 'txt', s });
  }

  private keydown = (e: KeyboardEvent) => {
    if (e.isComposing || this.composing || e.key === 'Process' || e.keyCode === 229) return;
    const sc = this.host.shortcut(e);
    if (sc === 'native') return;
    if (sc) {
      e.preventDefault();
      return;
    }
    // soft keyboards report no code (or "Unidentified"): handled by beforeinput
    if (!e.code || e.key === 'Unidentified') return;
    e.preventDefault();
    if (this.host.stickyActive() && !MODS.has(e.code)) {
      this.tap(e.code);
      return;
    }
    if (e.repeat && MODS.has(e.code)) return;
    if (caseMismatch(e)) {
      this.host.send({ t: 'txt', s: e.key });
      return;
    }
    this.down.add(e.code);
    this.host.send({ t: 'k', c: e.code, d: true });
  };

  private keyup = (e: KeyboardEvent) => {
    if (!e.code || !this.down.has(e.code)) return;
    e.preventDefault();
    this.down.delete(e.code);
    this.host.send({ t: 'k', c: e.code, d: false });
    // the OS may swallow keyups of other keys while Meta is held (macOS)
    if (e.code.startsWith('Meta')) this.releaseAll();
  };

  private beforeinput = (e: InputEvent) => {
    if (this.composing) return;
    switch (e.inputType) {
      case 'insertText':
      case 'insertReplacementText':
        e.preventDefault();
        this.sendText(e.data ?? '');
        break;
      case 'insertLineBreak':
      case 'insertParagraph':
        e.preventDefault();
        this.tap('Enter');
        break;
      case 'deleteContentBackward':
        e.preventDefault();
        this.tap('Backspace');
        break;
      case 'deleteContentForward':
        e.preventDefault();
        this.tap('Delete');
        break;
      case 'deleteWordBackward':
        e.preventDefault();
        this.tap('Backspace', ['ControlLeft']);
        break;
      case 'insertFromPaste':
        // handled by the paste listener in the viewer
        e.preventDefault();
        break;
    }
  };

  private input = () => {
    if (!this.composing) this.reset();
  };

  private compositionend = (e: CompositionEvent) => {
    this.composing = false;
    this.sendText(e.data);
    this.reset();
  };
}
