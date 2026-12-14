// App-wide reactive state: auth status, PC summary, routing, toasts, server events.
import { get, wsUrl } from './api';

export interface AuthStatus {
  claimed: boolean;
  authenticated: boolean;
  has_password: boolean;
  has_totp: boolean;
  passkeys: number;
  tailscale_login: string | null;
  owner_login: string | null;
  pc_name: string;
  accent: string;
  version: string;
}

export interface Caps {
  os: string;
  service_mode: boolean;
  desktop: boolean;
  desktop_sessions: boolean;
  bring_to_console: boolean;
  secure_attention: boolean;
  audio: boolean;
  blank_screen: boolean;
  block_input: boolean;
  match_resolution: boolean;
  clipboard_files: boolean;
  virtual_display: boolean;
  run_as_system: boolean;
  run_as_elevated: boolean;
  services: boolean;
  startup_apps: boolean;
  recycle_bin: boolean;
  webrtc: boolean;
  hw_encoders: string[];
}

export interface Summary {
  pc_name: string;
  accent: string;
  badge: string;
  open_desktop_on_launch: boolean;
  hostname: string;
  os: string;
  uptime: number;
  cpu: number;
  mem_used: number;
  mem_total: number;
  user: string | null;
  agent_uptime: number;
  version: string;
  viewers: number;
  terminals: number;
  caps: Caps;
  desktop_defaults: any;
}

export const app = $state({
  status: null as AuthStatus | null,
  summary: null as Summary | null,
  online: true,
  theme: (localStorage.getItem('ls.theme') as 'dark' | 'light' | 'system') ?? 'system',
});

// ---------- routing (hash based, works for installed PWAs and deep links) ----------
export interface Route {
  app: string;
  path: string[];
  query: URLSearchParams;
}

// Home-screen shortcuts of the installed app use plain paths (/desktop, /run/<id>); the
// server answers them with the app shell, and they become the equivalent hash route here.
(function pathToHash() {
  const p = location.pathname.replace(/^\/+|\/+$/g, '');
  if (!p || p.includes('.')) return;
  history.replaceState(history.state, '', '/' + location.search + '#/' + p);
})();

function parseHash(): Route {
  const h = location.hash.replace(/^#\/?/, '');
  const [p, q] = h.split('?');
  const parts = (p || '').split('/').filter(Boolean).map(decodeURIComponent);
  return { app: parts[0] ?? '', path: parts.slice(1), query: new URLSearchParams(q ?? '') };
}

export const route = $state<Route>(parseHash());

// Apps opened in this tab, most recent first, and where each was left, so switching back
// to an app returns to the same folder, file, session or page.
const VISITED = 'ls.visited';
export const visited = $state<{ order: string[]; last: Record<string, string> }>(
  (() => {
    try {
      const v = JSON.parse(sessionStorage.getItem(VISITED) ?? 'null');
      if (v && Array.isArray(v.order)) return v;
    } catch {
      /* ignore */
    }
    return { order: [], last: {} };
  })(),
);
function noteRoute() {
  if (!route.app || route.app === 'run') return;
  visited.last[route.app] = location.hash;
  visited.order = [route.app, ...visited.order.filter((a) => a !== route.app)].slice(0, 10);
  sessionStorage.setItem(VISITED, JSON.stringify(visited));
}
noteRoute();

window.addEventListener('hashchange', () => {
  let r = parseHash();
  // a bare link to another app (#/files) resumes where that app was left
  if (r.app && r.app !== route.app && !r.path.length && !r.query.size) {
    const h = visited.last[r.app];
    if (h && h !== location.hash) {
      history.replaceState(null, '', h);
      r = parseHash();
    }
  }
  route.app = r.app;
  route.path = r.path;
  route.query = r.query;
  noteRoute();
});

export function go(app: string, path: string[] = [], query?: Record<string, string | undefined>) {
  let h = '#/' + [app, ...path].filter((x) => x !== '').map(encodeURIComponent).join('/');
  if (query) {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(query)) if (v !== undefined && v !== '') q.set(k, v);
    const s = q.toString();
    if (s) h += '?' + s;
  }
  if (location.hash !== h) location.hash = h;
}

/** Replace the current route without adding history. */
export function replaceRoute(app: string, path: string[] = [], query?: Record<string, string | undefined>) {
  let h = '#/' + [app, ...path].filter((x) => x !== '').map(encodeURIComponent).join('/');
  if (query) {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(query)) if (v !== undefined && v !== '') q.set(k, v);
    const s = q.toString();
    if (s) h += '?' + s;
  }
  history.replaceState(null, '', h);
  const r = parseHash();
  route.app = r.app;
  route.path = r.path;
  route.query = r.query;
  noteRoute();
}

// ---------- theme ----------
export function applyTheme() {
  const t = app.theme === 'system' ? (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark') : app.theme;
  document.documentElement.dataset.theme = t;
}
export function setTheme(t: 'dark' | 'light' | 'system') {
  app.theme = t;
  localStorage.setItem('ls.theme', t);
  applyTheme();
}
matchMedia('(prefers-color-scheme: light)').addEventListener('change', applyTheme);

export function applyAccent(hex: string) {
  if (!/^#[0-9a-f]{6}$/i.test(hex)) return;
  const r = parseInt(hex.slice(1, 3), 16),
    g = parseInt(hex.slice(3, 5), 16),
    b = parseInt(hex.slice(5, 7), 16);
  const lum = (0.299 * r + 0.587 * g + 0.114 * b) / 255;
  document.documentElement.style.setProperty('--accent', hex);
  document.documentElement.style.setProperty('--accent-fg', lum > 0.62 ? '#111' : '#fff');
  document.querySelector('meta[name=theme-color]')?.setAttribute('content', hex);
}

// ---------- toasts ----------
export interface Toast {
  id: number;
  level: 'info' | 'ok' | 'warn' | 'error';
  title: string;
  body?: string;
  action?: { label: string; run: () => void };
}
export const toasts = $state<Toast[]>([]);
let toastId = 0;
export function toast(level: Toast['level'], title: string, body?: string, action?: Toast['action'], ms = 4500) {
  const t: Toast = { id: ++toastId, level, title, body, action };
  toasts.push(t);
  if (ms > 0) setTimeout(() => dismiss(t.id), ms);
  return t.id;
}
export function dismiss(id: number) {
  const i = toasts.findIndex((t) => t.id === id);
  if (i >= 0) toasts.splice(i, 1);
}
export function toastError(e: unknown, title = 'Something went wrong') {
  const msg = e instanceof Error ? e.message : String(e);
  if (msg === 'Cancelled') return;
  toast('error', title, msg);
}

// ---------- server events ----------
type Handler = (data: any) => void;
const handlers = new Map<string, Set<Handler>>();
export function onEvent(type: string, h: Handler): () => void {
  if (!handlers.has(type)) handlers.set(type, new Set());
  handlers.get(type)!.add(h);
  return () => handlers.get(type)?.delete(h);
}

let evSock: WebSocket | null = null;
let evRetry = 0;
export function connectEvents() {
  if (evSock) return;
  const s = new WebSocket(wsUrl('/api/events'));
  evSock = s;
  s.onopen = () => {
    evRetry = 0;
    app.online = true;
  };
  s.onmessage = (m) => {
    try {
      const ev = JSON.parse(m.data);
      if (ev.type === 'toast') {
        const lvl = ev.data.level === 'error' ? 'error' : ev.data.level === 'warn' ? 'warn' : ev.data.level === 'ok' ? 'ok' : 'info';
        toast(lvl, ev.data.title, ev.data.body);
      }
      handlers.get(ev.type)?.forEach((h) => h(ev.data));
    } catch {
      /* ignore */
    }
  };
  s.onclose = () => {
    evSock = null;
    app.online = false;
    const delay = Math.min(15000, 500 * 2 ** evRetry++);
    setTimeout(async () => {
      try {
        const st = await get<AuthStatus>('/api/auth/status');
        app.status = st;
        app.online = true;
        if (st.authenticated) connectEvents();
      } catch {
        connectEvents();
      }
    }, delay);
  };
}

export async function refreshStatus() {
  app.status = await get<AuthStatus>('/api/auth/status');
  applyAccent(app.status.accent);
  return app.status;
}

export async function refreshSummary() {
  app.summary = await get<Summary>('/api/system/summary');
  applyAccent(app.summary.accent);
  return app.summary;
}

// ---------- small helpers ----------
export const isTouch = () => matchMedia('(pointer: coarse)').matches;
export const isMac = () => /Mac|iPhone|iPad/.test(navigator.platform);
export const narrow = $state({ v: matchMedia('(max-width: 720px)').matches });
/** Shell-level UI state shared between components. */
export const ui = $state({ palette: false });
matchMedia('(max-width: 720px)').addEventListener('change', (e) => (narrow.v = e.matches));
