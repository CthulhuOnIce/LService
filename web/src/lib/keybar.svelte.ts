// Which keys the extra-keys bar shows, per app and per device (phones and tablets differ).
import type { Component } from 'svelte';
import { ArrowUp, ArrowDown, ArrowLeft, ArrowRight } from '@lucide/svelte';

/** Every named key the bar can show, as [KeyboardEvent.code, label]. */
export const KEYS: [string, string | Component<any>][] = [
  ['Escape', 'Esc'],
  ['Tab', 'Tab'],
  ['ArrowLeft', ArrowLeft],
  ['ArrowUp', ArrowUp],
  ['ArrowDown', ArrowDown],
  ['ArrowRight', ArrowRight],
  ['Home', 'Home'],
  ['End', 'End'],
  ['PageUp', 'PgUp'],
  ['PageDown', 'PgDn'],
  ['Delete', 'Del'],
  ['Insert', 'Ins'],
  ['Backspace', 'Bksp'],
  ['Enter', 'Enter'],
  ['PrintScreen', 'PrtSc'],
];
export const KEY_NAMES: Record<string, string> = { ArrowLeft: '←', ArrowUp: '↑', ArrowDown: '↓', ArrowRight: '→' };

export type BarApp = 'desktop' | 'terminal';
export interface BarLayout {
  keys: string[];
  /** Space-separated characters and Ctrl combos (^C). */
  chars: string;
}

export const DEFAULT_LAYOUT: Record<BarApp, BarLayout> = {
  desktop: { keys: ['Escape', 'Tab', 'ArrowLeft', 'ArrowUp', 'ArrowDown', 'ArrowRight', 'Home', 'End', 'PageUp', 'PageDown', 'Delete', 'Insert', 'PrintScreen'], chars: '' },
  terminal: { keys: ['Escape', 'Tab', 'ArrowLeft', 'ArrowUp', 'ArrowDown', 'ArrowRight', 'Home', 'End', 'PageUp', 'PageDown', 'Delete'], chars: '| ~ / - ^C ^D ^Z ^L' },
};

const KEY = 'ls.keybar';
function load(): Record<BarApp, BarLayout> {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (v) return { desktop: { ...DEFAULT_LAYOUT.desktop, ...v.desktop }, terminal: { ...DEFAULT_LAYOUT.terminal, ...v.terminal } };
  } catch {
    /* ignore */
  }
  return structuredClone(DEFAULT_LAYOUT);
}

export const keybar = $state(load());

export function saveKeybar() {
  localStorage.setItem(KEY, JSON.stringify(keybar));
}
export function resetKeybar(app: BarApp) {
  keybar[app] = structuredClone(DEFAULT_LAYOUT[app]);
  saveKeybar();
}

/** The bar's named keys in their usual order. */
export const barKeys = (app: BarApp) => KEYS.filter(([code]) => keybar[app].keys.includes(code));

export interface Char {
  label: string;
  /** Text to type, or a letter (A-Z or one of @[\]^_) to press with Ctrl. */
  text?: string;
  ctrl?: string;
}

/** Parse the characters field: tokens separated by spaces; ^X is Ctrl+X. */
export function parseChars(s: string): Char[] {
  const out: Char[] = [];
  for (const t of s.split(/\s+/).filter(Boolean).slice(0, 40)) {
    const m = /^\^([A-Za-z@[\\\]^_])$/.exec(t);
    if (m) out.push({ label: '^' + m[1].toUpperCase(), ctrl: m[1].toUpperCase() });
    else out.push({ label: t, text: t });
  }
  return out;
}
