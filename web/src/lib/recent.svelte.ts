// Recently used files, folders, terminal sessions and apps, kept in this browser.
import { go } from './state.svelte';

export type RecentKind = 'file' | 'folder' | 'terminal' | 'action';

interface Entry {
  kind: RecentKind;
  key: string;
  label: string;
  hint?: string;
  at: number;
}

export interface RecentItem extends Entry {
  open: () => void;
}

const KEY = 'ls.recent';
const MAX = 30;

function load(): Entry[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? '[]');
    return Array.isArray(v) ? v : [];
  } catch {
    return [];
  }
}

const state = $state<{ entries: Entry[] }>({ entries: load() });

function opener(e: Entry): () => void {
  switch (e.kind) {
    case 'file':
      return () => go('editor', [], { path: e.key });
    case 'folder':
      return () => go('files', [], { path: e.key });
    case 'terminal':
      return () => go('terminal', [e.key]);
    case 'action':
      return async () => {
        const { runApp } = await import('./runner.svelte');
        const { get } = await import('./api');
        const a = (await get<{ apps: any[] }>('/api/apps')).apps.find((x) => x.id === e.key);
        if (a) runApp(a);
        else forget(e.kind, e.key);
      };
  }
}

export const recent = {
  get items(): RecentItem[] {
    return state.entries.map((e) => ({ ...e, open: opener(e) }));
  },
};

export function remember(kind: RecentKind, key: string, label: string, hint?: string) {
  if (!key) return;
  const rest = state.entries.filter((e) => !(e.kind === kind && e.key === key));
  state.entries = [{ kind, key, label, hint, at: Date.now() }, ...rest].slice(0, MAX);
  try {
    localStorage.setItem(KEY, JSON.stringify(state.entries));
  } catch {
    /* storage full */
  }
}

export function forget(kind: RecentKind, key: string) {
  state.entries = state.entries.filter((e) => !(e.kind === kind && e.key === key));
  localStorage.setItem(KEY, JSON.stringify(state.entries));
}

/** File/folder name and parent folder for a path, for labels. */
export function splitPath(p: string): [string, string] {
  const t = p.replace(/[\\/]+$/, '');
  const i = Math.max(t.lastIndexOf('/'), t.lastIndexOf('\\'));
  return i < 0 ? [t || p, ''] : [t.slice(i + 1) || t, t.slice(0, i) || t.slice(0, i + 1) || '/'];
}
