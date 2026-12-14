// Panes. The main pane is the app in the address bar; on wide screens a second app can sit
// beside it (split view). Apps never touch the global route directly: they ask for their
// pane's route and navigation, so the same component works in either pane.
import { getContext, setContext } from 'svelte';
import { route as mainRoute, go as mainGo, replaceRoute as mainReplace, narrow, type Route } from './state.svelte';

type Nav = (app: string, path?: string[], query?: Record<string, string | undefined>) => void;

export interface Pane {
  route: Route;
  go: Nav;
  replaceRoute: Nav;
  /** True for the second pane of a split view. */
  side: boolean;
  /** The pane is phone-width: apps switch to their compact layout. */
  readonly narrow: boolean;
}

/** Pane widths in CSS pixels, measured by the shell while the split view shows. */
export const paneWidth = $state({ main: 0, side: 0 });
const NARROW = 720;

/** Apps that can't share the screen: the remote desktop takes it whole. */
export const NO_SPLIT = new Set(['desktop']);
const KEY = 'ls.split';

function toQuery(q?: Record<string, string | undefined>) {
  const out = new URLSearchParams();
  for (const [k, v] of Object.entries(q ?? {})) if (v !== undefined && v !== '') out.set(k, v);
  return out;
}

function loadSplit() {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (v && typeof v.app === 'string') return { on: !!v.on, ratio: Number(v.ratio) || 0.5, route: { app: v.app, path: v.path ?? [], query: new URLSearchParams(v.query ?? '') } };
  } catch {
    /* ignore */
  }
  return { on: false, ratio: 0.5, route: { app: 'terminal', path: [] as string[], query: new URLSearchParams() } };
}

/** The split view: whether it's on, what the side pane shows and how wide it is. */
export const split = $state<{ on: boolean; ratio: number; route: Route }>(loadSplit());

export function saveSplit() {
  localStorage.setItem(KEY, JSON.stringify({ on: split.on, ratio: split.ratio, app: split.route.app, path: split.route.path, query: split.route.query.toString() }));
}

function setSide(app: string, path: string[] = [], query?: Record<string, string | undefined>) {
  split.route.app = app;
  split.route.path = path;
  split.route.query = toQuery(query);
  saveSplit();
}

/** Whether the split view is showing right now (it needs room and an app in the main pane). */
export const splitShown = (wide: boolean) => wide && split.on && !!mainRoute.app && !NO_SPLIT.has(mainRoute.app) && split.route.app !== mainRoute.app;

export function openSplit(app: string) {
  split.on = true;
  setSide(app);
}
export function closeSplit() {
  split.on = false;
  saveSplit();
}
/** Swap the two panes. */
export function swapSplit() {
  const m = { app: mainRoute.app, path: [...mainRoute.path], query: mainRoute.query.toString() };
  const s = split.route;
  mainGo(s.app, s.path, Object.fromEntries(s.query));
  setSide(m.app, m.path, Object.fromEntries(new URLSearchParams(m.query)));
}

const WIDE = '(min-width: 1000px)';
/** Wide enough for two apps side by side. */
export const wide = $state({ v: matchMedia(WIDE).matches });
matchMedia(WIDE).addEventListener('change', (e) => (wide.v = e.matches));
/** Whether the split view is on screen. */
export const sideVisible = () => splitShown(wide.v);

/** Navigation from the main pane: an app already open beside it is shown there. */
const mainPane: Pane = {
  route: mainRoute,
  side: false,
  get narrow() {
    return narrow.v || (sideVisible() && paneWidth.main > 0 && paneWidth.main < NARROW);
  },
  go: (app, path = [], query) => {
    if (sideVisible() && app === split.route.app && app !== mainRoute.app) setSide(app, path, query);
    else mainGo(app, path, query);
  },
  replaceRoute: (app, path = [], query) => {
    if (sideVisible() && app === split.route.app && app !== mainRoute.app) setSide(app, path, query);
    else mainReplace(app, path, query);
  },
};

/** Navigation from the side pane: its own app stays there, the main pane's app goes there,
 *  going home closes the split, and any other app replaces the side pane's. */
const sidePane: Pane = {
  route: split.route,
  side: true,
  get narrow() {
    return paneWidth.side > 0 && paneWidth.side < NARROW;
  },
  go: (app, path = [], query) => {
    if (!app) closeSplit();
    else if (app === mainRoute.app || NO_SPLIT.has(app)) mainGo(app, path, query);
    else setSide(app, path, query);
  },
  replaceRoute: (app, path = [], query) => sidePane.go(app, path, query),
};

const CTX = Symbol('pane');

/** Called by the shell around the side pane. */
export function provideSidePane() {
  setContext(CTX, sidePane);
}

/** The pane this component lives in. Outside any pane it is the main one. */
export function pane(): Pane {
  return getContext<Pane | undefined>(CTX) ?? mainPane;
}
