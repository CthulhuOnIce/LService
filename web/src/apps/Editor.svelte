<script lang="ts">
  import { onMount, onDestroy, tick } from 'svelte';
  import AppBar from '../components/AppBar.svelte';
  import Modal from '../components/Modal.svelte';
  import { get, post, req, qs, fmtBytes, ApiError } from '../lib/api';
  import { toast, toastError, isTouch, app } from '../lib/state.svelte';
  import { pane } from '../lib/pane.svelte';
  import { openMenu } from '../lib/menu.svelte';
  import { confirmDialog, promptDialog } from '../lib/dialog.svelte';
  import { builtinApps } from '../lib/apps';
  import type { MenuItem } from '../components/Menu.svelte';
  import { comp, createState, findLanguage, themeExt, fontExt, indentExt, languageNames, languageByName, EditorView, EditorState, type Prefs } from './editor/cm';
  import { undo, redo, selectAll, indentLess, cursorCharLeft, cursorCharRight, cursorLineUp, cursorLineDown, cursorLineBoundaryBackward, cursorLineBoundaryForward, selectCharLeft, selectCharRight, selectLineUp, selectLineDown, selectLineBoundaryBackward, selectLineBoundaryForward } from '@codemirror/commands';
  import { openSearchPanel, closeSearchPanel, searchPanelOpen, gotoLine } from '@codemirror/search';
  import { Text } from '@codemirror/state';
  import { getDraft, putDraft, deleteDraft, debounced } from './editor/drafts';
  import { remember, splitPath } from '../lib/recent.svelte';
  import { Save, X, FolderOpen, FilePlus, Search, WrapText, MoreVertical, Undo2, Redo2, ShieldAlert, Circle, ZoomIn, ZoomOut, FileCode, TriangleAlert, ArrowRightToLine, RefreshCw, Hash, Lock, FolderTree, IndentDecrease, ArrowLeft, ArrowRight, ArrowUp, ArrowDown } from '@lucide/svelte';
  import FileTree from './editor/FileTree.svelte';

  const P = pane();
  const { route, go, replaceRoute } = P;

  interface Tab {
    id: number;
    path: string;
    name: string;
    elevated: boolean;
    encoding: string;
    bom: boolean;
    eol: string;
    etag: string;
    readonly: boolean;
    size: number;
    lang: string;
    dirty: boolean;
    loading: boolean;
    error: string;
    stale: boolean;
    /** Large files open one read-only page at a time. */
    page?: Page;
  }
  interface Page {
    offset: number;
    len: number;
    total: number;
  }
  interface TextFile {
    path: string;
    text: string;
    encoding: string;
    bom: boolean;
    eol: string;
    etag: string;
    size: number;
    readonly: boolean;
    page?: Page;
  }

  const meta = builtinApps.find((a) => a.id === 'editor')!;
  let tabs = $state<Tab[]>([]);
  let activeId = $state(0);
  const active = $derived(tabs.find((t) => t.id === activeId));
  let host: HTMLDivElement | undefined = $state();
  let view: EditorView | null = null;
  const states = new Map<number, EditorState>();
  const saved = new Map<number, Text>();
  let seq = 0;
  let cursor = $state({ line: 1, col: 1, sel: 0, lines: 1 });
  let conflict = $state<{ tab: Tab; disk: TextFile } | null>(null);
  let mergeHost: HTMLDivElement | undefined = $state();
  let mergeView: { destroy(): void } | null = null;
  let saving = $state(false);

  const isDark = () => document.documentElement.dataset.theme !== 'light';
  let prefs = $state<Prefs>({
    dark: isDark(),
    wrap: localStorage.getItem('ls.ed.wrap') === '1',
    fontSize: Number(localStorage.getItem('ls.ed.font')) || (isTouch() ? 13 : 14),
    tabSize: Number(localStorage.getItem('ls.ed.tab')) || 4,
  });

  function persistTabs() {
    localStorage.setItem('ls.ed.tabs', JSON.stringify(tabs.map((t) => ({ path: t.path, elevated: t.elevated }))));
    localStorage.setItem('ls.ed.active', active?.path ?? '');
  }

  // ---------- opening ----------
  // ---------- folder tree ----------
  const savedTree = (() => {
    try {
      return JSON.parse(localStorage.getItem('ls.ed.tree') ?? 'null');
    } catch {
      return null;
    }
  })();
  let tree = $state<{ open: boolean; root: string }>({ open: savedTree?.open ?? false, root: savedTree?.root ?? '' });
  $effect(() => localStorage.setItem('ls.ed.tree', JSON.stringify(tree)));
  const parentOf = (p: string) => p.replace(/[\\/][^\\/]*$/, '') || (p.startsWith('/') ? '/' : p);
  // with no folder chosen, the tree shows the active file's folder
  const treeRoot = $derived(tree.root || (active ? parentOf(active.path) : ''));
  // on a phone the tree is a drawer over the editor
  let treeDrawer = $state(false);
  const treeShown = $derived(!!treeRoot && (P.narrow ? treeDrawer : tree.open));
  function toggleTree() {
    if (P.narrow) treeDrawer = !treeDrawer;
    else tree.open = !tree.open;
  }
  async function openFolderDialog() {
    const p = await promptDialog('Show folder', treeRoot, { ok: 'Show', placeholder: 'Full path to a folder' });
    if (!p) return;
    tree.root = p.trim().replace(/^"(.*)"$/, '$1');
    if (P.narrow) treeDrawer = true;
    else tree.open = true;
  }

  async function openPath(path: string, elevated = false, activate = true) {
    const existing = tabs.find((t) => t.path === path);
    if (existing) {
      if (activate) activate_(existing.id);
      return;
    }
    const id = ++seq;
    const name = path.split(/[\\/]/).filter(Boolean).pop() ?? path;
    if (!elevated) remember('file', path, ...splitPath(path));
    tabs.push({ id, path, name, elevated, encoding: 'utf-8', bom: false, eol: 'lf', etag: '', readonly: false, size: 0, lang: '', dirty: false, loading: true, error: '', stale: false });
    if (activate) activate_(id);
    persistTabs();
    await load(id);
  }

  async function load(id: number, offset?: number) {
    const t = tabs.find((x) => x.id === id);
    if (!t) return;
    t.loading = true;
    t.error = '';
    try {
      const f = await get<TextFile>(`/api/fs/file${qs({ path: t.path, elevated: t.elevated ? 'true' : undefined, offset: offset === undefined ? undefined : String(Math.max(0, Math.round(offset))) })}`);
      applyFile(t, f);
      await restoreDraft(t, f);
    } catch (e) {
      t.error = e instanceof Error ? e.message : String(e);
      states.delete(id);
      if (id === activeId) mountState();
    } finally {
      t.loading = false;
    }
  }

  function applyFile(t: Tab, f: TextFile) {
    t.encoding = f.encoding;
    t.bom = f.bom;
    t.eol = f.eol === 'mixed' ? 'lf' : f.eol;
    t.etag = f.etag;
    t.readonly = f.readonly;
    t.size = f.size;
    t.page = f.page;
    t.dirty = false;
    t.stale = false;
    const text = f.text.replace(/\r\n?/g, '\n');
    const st = createState(text, prefs, f.readonly, (s, changed) => onChange(t.id, s, changed), () => (save(), true));
    states.set(t.id, st);
    saved.set(t.id, st.doc);
    if (t.id === activeId) mountState();
    detectLanguage(t);
  }

  // ---------- drafts (unsaved changes kept in the browser) ----------
  const saveDraft = debounced(700, (t: Tab) => {
    if (!tabs.some((x) => x.id === t.id)) return;
    const st = t.id === activeId && view ? view.state : states.get(t.id);
    if (!st || t.readonly) return;
    if (t.dirty) putDraft(t.path, t.elevated, { text: st.doc.toString(), etag: t.etag, at: Date.now() });
    else deleteDraft(t.path, t.elevated);
  });

  async function restoreDraft(t: Tab, f: TextFile) {
    if (f.readonly) return;
    const d = await getDraft(t.path, t.elevated);
    const st = states.get(t.id);
    if (!d || !st) return;
    if (d.text === st.doc.toString()) {
      deleteDraft(t.path, t.elevated);
      return;
    }
    const changes = { from: 0, to: st.doc.length, insert: d.text };
    if (t.id === activeId && view) view.dispatch({ changes });
    else states.set(t.id, st.update({ changes }).state);
    t.dirty = true;
    const discard = {
      label: 'Discard',
      run: async () => {
        await deleteDraft(t.path, t.elevated);
        load(t.id);
      },
    };
    if (d.etag !== f.etag) {
      // made against an older version: saving goes through the conflict view
      t.etag = d.etag;
      toast('warn', 'Restored your unsaved changes', `${t.name} has changed on the PC since. Saving shows the differences.`, discard, 8000);
    } else toast('info', 'Restored your unsaved changes', t.name, discard, 6000);
  }

  async function detectLanguage(t: Tab, name?: string) {
    const desc = name ? languageByName(name) : findLanguage(t.name);
    t.lang = desc?.name ?? 'Plain text';
    if (!desc) return setLang(t, []);
    try {
      const support = await desc.load();
      setLang(t, support);
    } catch {
      /* stays plain */
    }
  }

  function setLang(t: Tab, ext: any) {
    const st = states.get(t.id);
    if (!st) return;
    if (t.id === activeId && view) view.dispatch({ effects: comp.lang.reconfigure(ext) });
    else states.set(t.id, st.update({ effects: comp.lang.reconfigure(ext) }).state);
  }

  function onChange(id: number, s: EditorState, changed: boolean) {
    states.set(id, s);
    if (id === activeId) updateCursor(s);
    if (changed) {
      const t = tabs.find((x) => x.id === id);
      if (t) {
        t.dirty = !s.doc.eq(saved.get(id) ?? Text.empty);
        saveDraft(String(id), t);
      }
    }
  }

  function updateCursor(s: EditorState) {
    const r = s.selection.main;
    const line = s.doc.lineAt(r.head);
    cursor = { line: line.number, col: r.head - line.from + 1, sel: s.selection.ranges.reduce((n, x) => n + x.to - x.from, 0), lines: s.doc.lines };
  }

  function mountState() {
    if (!host) return;
    const st = states.get(activeId);
    if (!st) {
      view?.destroy();
      view = null;
      return;
    }
    if (!view) view = new EditorView({ state: st, parent: host });
    else view.setState(st);
    // prefs may have changed since this state was created
    view.dispatch({ effects: [comp.theme.reconfigure(themeExt(prefs.dark)), comp.wrap.reconfigure(prefs.wrap ? EditorView.lineWrapping : []), comp.font.reconfigure(fontExt(prefs.fontSize)), comp.indent.reconfigure(indentExt(prefs.tabSize))] });
    updateCursor(view.state);
    if (!isTouch()) view.focus();
  }

  async function activate_(id: number) {
    if (view && activeId) states.set(activeId, view.state);
    activeId = id;
    const t = tabs.find((x) => x.id === id);
    if (t) replaceRoute('editor', [], { path: t.path, elevated: t.elevated ? '1' : undefined });
    persistTabs();
    await tick();
    mountState();
    document.querySelector(`.etab[data-id="${id}"]`)?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }

  async function close(t: Tab) {
    if (t.dirty && !(await confirmDialog(`Close “${t.name}” without saving?`, 'Your changes will be lost.', { ok: 'Discard', danger: true }))) return;
    if (t.dirty) deleteDraft(t.path, t.elevated);
    const i = tabs.findIndex((x) => x.id === t.id);
    tabs.splice(i, 1);
    states.delete(t.id);
    saved.delete(t.id);
    if (t.id === activeId) {
      const next = tabs[Math.min(i, tabs.length - 1)];
      activeId = 0;
      if (next) activate_(next.id);
      else {
        view?.destroy();
        view = null;
        replaceRoute('editor');
      }
    }
    persistTabs();
  }

  // ---------- saving ----------
  async function save(t: Tab | undefined = active, force = false) {
    if (!t || saving) return;
    const st = t.id === activeId && view ? view.state : states.get(t.id);
    if (!st || t.readonly) return;
    saving = true;
    try {
      const r = await req<{ ok: boolean; etag: string }>('/api/fs/file', {
        method: 'PUT',
        body: { path: t.path, text: st.doc.toString(), encoding: t.encoding, bom: t.bom, eol: t.eol, etag: t.etag, force, elevated: t.elevated },
      });
      t.etag = r.etag;
      saved.set(t.id, st.doc);
      t.dirty = false;
      deleteDraft(t.path, t.elevated);
      t.stale = false;
      toast('ok', 'Saved', t.name, undefined, 1500);
    } catch (e) {
      if (e instanceof ApiError && e.status === 409 && e.data?.current) {
        conflict = { tab: t, disk: e.data.current };
      } else if (e instanceof ApiError && e.status === 403 && !t.elevated && !e.data?.stepup) {
        if (await confirmDialog('Permission denied', `You can’t write to ${t.path} as the signed-in user. Save it as administrator instead?`, { ok: 'Save as admin' })) {
          t.elevated = true;
          persistTabs();
          saving = false;
          return save(t, force);
        }
      } else toastError(e, 'Save failed');
    } finally {
      saving = false;
    }
  }

  async function saveAll() {
    for (const t of tabs.filter((x) => x.dirty)) await save(t);
  }

  async function saveAs() {
    const t = active;
    if (!t) return;
    const p = await promptDialog('Save as', t.path, { ok: 'Save' });
    if (!p || p === t.path) return;
    const st = view?.state ?? states.get(t.id);
    if (!st) return;
    try {
      await req('/api/fs/file', { method: 'PUT', body: { path: p, text: st.doc.toString(), encoding: t.encoding, bom: t.bom, eol: t.eol, etag: '', force: false, elevated: t.elevated } });
      deleteDraft(t.path, t.elevated);
      await openPath(p, t.elevated);
      toast('ok', 'Saved', p);
    } catch (e) {
      toastError(e, 'Save failed');
    }
  }

  // ---------- conflicts ----------
  $effect(() => {
    if (!conflict || !mergeHost) return;
    const c = conflict;
    let cancelled = false;
    import('@codemirror/merge').then(({ MergeView }) => {
      if (cancelled || !mergeHost) return;
      const mine = (c.tab.id === activeId && view ? view.state : states.get(c.tab.id))!.doc.toString();
      const ext = [EditorView.editable.of(false), EditorState.readOnly.of(true), themeExt(prefs.dark), fontExt(12), EditorView.lineWrapping];
      mergeView = new MergeView({ a: { doc: mine, extensions: ext }, b: { doc: c.disk.text.replace(/\r\n?/g, '\n'), extensions: ext }, parent: mergeHost, collapseUnchanged: { margin: 3, minSize: 6 } });
    });
    return () => {
      cancelled = true;
      mergeView?.destroy();
      mergeView = null;
    };
  });

  function keepMine() {
    const t = conflict!.tab;
    conflict = null;
    save(t, true);
  }
  function useDisk() {
    const { tab, disk } = conflict!;
    conflict = null;
    applyFile(tab, disk);
  }

  // When the window regains focus, notice files changed by something else.
  async function checkStale() {
    const t = active;
    if (!t || t.loading || t.error) return;
    try {
      const f = await get<TextFile>(`/api/fs/file${qs({ path: t.path, elevated: t.elevated ? 'true' : undefined })}`);
      if (f.etag === t.etag) return;
      if (!t.dirty) applyFile(t, f);
      else t.stale = true;
    } catch {
      /* deleted or unreadable; saving will report it */
    }
  }

  // ---------- prefs ----------
  function setPrefs(p: Partial<Prefs>) {
    Object.assign(prefs, p);
    localStorage.setItem('ls.ed.wrap', prefs.wrap ? '1' : '0');
    localStorage.setItem('ls.ed.font', String(prefs.fontSize));
    localStorage.setItem('ls.ed.tab', String(prefs.tabSize));
    if (view) view.dispatch({ effects: [comp.wrap.reconfigure(prefs.wrap ? EditorView.lineWrapping : []), comp.font.reconfigure(fontExt(prefs.fontSize)), comp.indent.reconfigure(indentExt(prefs.tabSize)), comp.theme.reconfigure(themeExt(prefs.dark))] });
  }

  const themeObs = new MutationObserver(() => setPrefs({ dark: isDark() }));

  // ---------- commands ----------
  const run = (f: (v: EditorView) => boolean) => () => {
    if (view) {
      f(view);
      view.focus();
    }
  };
  const toggleSearch = () => view && (searchPanelOpen(view.state) ? closeSearchPanel(view) : openSearchPanel(view));
  // touch key row: arrows move the cursor, or extend the selection while "Select" is on
  let selMode = $state(false);
  const moves = {
    left: [cursorCharLeft, selectCharLeft],
    right: [cursorCharRight, selectCharRight],
    up: [cursorLineUp, selectLineUp],
    down: [cursorLineDown, selectLineDown],
    home: [cursorLineBoundaryBackward, selectLineBoundaryBackward],
    end: [cursorLineBoundaryForward, selectLineBoundaryForward],
  } as const;
  const move = (k: keyof typeof moves) => run(moves[k][selMode ? 1 : 0]);
  function insert(s: string) {
    if (!view) return;
    view.dispatch(view.state.replaceSelection(s));
    view.focus();
  }

  async function openDialog() {
    const p = await promptDialog('Open file', active?.path.replace(/[^\\/]*$/, '') ?? '', { ok: 'Open', placeholder: 'Full path to a file' });
    if (p) openPath(p.trim().replace(/^"(.*)"$/, '$1'));
  }

  async function newFile() {
    const dir = active?.path.replace(/[^\\/]*$/, '') ?? '';
    const p = await promptDialog('New file', dir + 'untitled.txt', { ok: 'Create' });
    if (!p) return;
    try {
      await post('/api/fs/newfile', { path: p, elevated: active?.elevated ?? false });
      openPath(p, active?.elevated ?? false);
    } catch (e) {
      toastError(e);
    }
  }

  function langMenu(ev: MouseEvent) {
    const t = active;
    if (!t) return;
    const common = ['Plain text', 'JavaScript', 'TypeScript', 'JSON', 'HTML', 'CSS', 'Markdown', 'Python', 'Rust', 'Go', 'C', 'C++', 'C#', 'Java', 'PowerShell', 'Shell', 'SQL', 'YAML', 'TOML', 'XML'];
    openMenu(ev, [
      ...common.map((n) => ({ label: (t.lang === n ? '● ' : '　') + n, run: () => (n === 'Plain text' ? ((t.lang = n), setLang(t, [])) : detectLanguage(t, n)) })),
      { sep: true },
      {
        label: 'Other…',
        run: async () => {
          const n = await promptDialog('Language', t.lang, { body: 'Any of: ' + languageNames().join(', ') });
          if (n) detectLanguage(t, n);
        },
      },
    ]);
  }

  function encMenu(ev: MouseEvent) {
    const t = active;
    if (!t) return;
    const set = (encoding: string, bom: boolean) => () => {
      t.encoding = encoding;
      t.bom = bom;
      t.dirty = true;
    };
    openMenu(ev, [
      { label: 'Save with encoding', disabled: true },
      { label: 'UTF-8', run: set('utf-8', false) },
      { label: 'UTF-8 with BOM', run: set('utf-8', true) },
      { label: 'UTF-16 LE', run: set('utf-16le', true) },
      { label: 'UTF-16 BE', run: set('utf-16be', true) },
      { label: 'Latin-1 (Windows-1252)', run: set('latin1', false) },
      { sep: true },
      { label: 'Reopen from disk', icon: RefreshCw, run: () => reload(t) },
    ]);
  }

  async function reload(t: Tab) {
    if (t.dirty && !(await confirmDialog('Reload and discard your changes?', undefined, { ok: 'Reload', danger: true }))) return;
    await deleteDraft(t.path, t.elevated);
    load(t.id);
  }

  function moreMenu(ev: MouseEvent) {
    const t = active;
    const items: MenuItem[] = [
      { label: 'Open file…', icon: FolderOpen, run: openDialog },
      { label: 'Show folder…', icon: FolderTree, run: openFolderDialog },
      { label: 'New file…', icon: FilePlus, run: newFile },
      ...(t
        ? [
            { label: 'Save as…', icon: Save, run: saveAs },
            { label: 'Save all', icon: Save, run: saveAll, disabled: !tabs.some((x) => x.dirty) },
            { label: 'Reload from disk', icon: RefreshCw, run: () => reload(t) },
            { label: 'Show in Files', icon: FolderOpen, run: () => go('files', [], { path: t.path.replace(/[\\/][^\\/]*$/, '') || '/', elevated: t.elevated ? '1' : undefined }) },
            { sep: true },
            { label: 'Go to line…', icon: Hash, hint: 'Ctrl+G', run: run(gotoLine) },
            { label: 'Find / replace', icon: Search, hint: 'Ctrl+F', run: toggleSearch },
            { label: 'Select all', run: run(selectAll) },
          ]
        : []),
      { sep: true },
      { label: prefs.wrap ? 'Don’t wrap lines' : 'Wrap lines', icon: WrapText, run: () => setPrefs({ wrap: !prefs.wrap }) },
      { label: 'Bigger text', icon: ZoomIn, run: () => setPrefs({ fontSize: Math.min(28, prefs.fontSize + 1) }) },
      { label: 'Smaller text', icon: ZoomOut, run: () => setPrefs({ fontSize: Math.max(9, prefs.fontSize - 1) }) },
      { label: `Indent: ${prefs.tabSize} spaces`, icon: ArrowRightToLine, run: () => setPrefs({ tabSize: prefs.tabSize === 2 ? 4 : prefs.tabSize === 4 ? 8 : 2 }) },
    ];
    openMenu(ev, items);
  }

  function onKey(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && e.key.toLowerCase() === 's') {
      e.preventDefault();
      if (e.shiftKey) saveAs();
      else save();
    } else if (mod && e.key.toLowerCase() === 'o') {
      e.preventDefault();
      openDialog();
    } else if (e.altKey && (e.key === 'w' || e.key === 'W') && active) {
      e.preventDefault();
      close(active);
    } else if (e.ctrlKey && e.key === 'Tab' && tabs.length > 1) {
      e.preventDefault();
      const i = tabs.findIndex((t) => t.id === activeId);
      activate_(tabs[(i + (e.shiftKey ? -1 : 1) + tabs.length) % tabs.length].id);
    }
  }

  function beforeUnload(e: BeforeUnloadEvent) {
    if (tabs.some((t) => t.dirty)) e.preventDefault();
  }

  // Route → open file
  $effect(() => {
    if (route.app !== 'editor') return;
    const p = route.query.get('path');
    if (p && p !== active?.path) openPath(p, route.query.get('elevated') === '1');
  });

  onMount(async () => {
    themeObs.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    window.addEventListener('focus', checkStale);
    const saved: { path: string; elevated: boolean }[] = JSON.parse(localStorage.getItem('ls.ed.tabs') ?? '[]');
    const want = route.query.get('path') || localStorage.getItem('ls.ed.active') || '';
    for (const s of saved) if (s.path !== want) openPath(s.path, s.elevated, false);
    if (want && !tabs.some((t) => t.path === want)) openPath(want, route.query.get('elevated') === '1' || !!saved.find((s) => s.path === want)?.elevated);
    else if (tabs.length && !activeId) activate_(tabs[0].id);
  });

  onDestroy(() => {
    themeObs.disconnect();
    window.removeEventListener('focus', checkStale);
    view?.destroy();
  });

  const eolLabel = (e: string) => (e === 'crlf' ? 'CRLF' : 'LF');
  const encLabel = (t: Tab) => ({ 'utf-8': 'UTF-8', 'utf-16le': 'UTF-16 LE', 'utf-16be': 'UTF-16 BE', latin1: 'Latin-1' })[t.encoding] ?? t.encoding;
</script>

<svelte:window onkeydown={onKey} onbeforeunload={beforeUnload} />

<div class="editor">
  <AppBar title={active ? active.name : meta.name} icon={meta.icon} color={meta.color}>
    {#if active?.elevated}<span class="badge danger row" title="Saving as SYSTEM/root"><ShieldAlert size={13} /> Admin</span>{/if}
    {#if active}
      {#if !P.narrow}
        <button class="btn ghost icon" aria-label="Undo" title="Undo (Ctrl+Z)" onclick={run(undo)}><Undo2 size={18} /></button>
        <button class="btn ghost icon" aria-label="Redo" title="Redo (Ctrl+Y)" onclick={run(redo)}><Redo2 size={18} /></button>
      {/if}
      <button class="btn ghost icon" aria-label="Find" title="Find (Ctrl+F)" onclick={toggleSearch}><Search size={18} /></button>
      <button class="btn {active.dirty ? 'primary' : 'ghost'} sm" disabled={!active.dirty || saving || active.readonly} title="Save (Ctrl+S)" onclick={() => save()}>
        {#if saving}<span class="spinner sm"></span>{:else}<Save size={16} />{/if}
        <span class="lbl">Save</span>
      </button>
    {/if}
    {#if treeRoot}
      <button class="btn ghost icon" class:on={treeShown} aria-label="Folder" title="Folder" aria-pressed={treeShown} onclick={toggleTree}><FolderTree size={18} /></button>
    {/if}
    <button class="btn ghost icon" aria-label="More" title="More" onclick={moreMenu}><MoreVertical size={18} /></button>
  </AppBar>

  <div class="ebody">
  {#if treeShown}
    {#if P.narrow}<button class="scrim" aria-label="Close folder" onclick={() => (treeDrawer = false)}></button>{/if}
    <div class="treewrap" class:drawer={P.narrow}>
      <FileTree
        root={treeRoot}
        active={active?.path}
        elevated={active?.elevated}
        onopen={(p) => {
          openPath(p, active?.elevated ?? false);
          treeDrawer = false;
        }}
        onroot={(p) => (tree.root = p)}
        onclose={() => (P.narrow ? (treeDrawer = false) : (tree.open = false))}
      />
    </div>
  {/if}
  <div class="ecol">

  {#if tabs.length}
    <div class="tabs" role="tablist">
      {#each tabs as t (t.id)}
        <div class="etab" class:on={t.id === activeId} data-id={t.id} title={t.path} role="tab" aria-selected={t.id === activeId} tabindex="0" onclick={() => activate_(t.id)} onkeydown={(e) => e.key === 'Enter' && activate_(t.id)} onauxclick={(e) => e.button === 1 && close(t)}>
          <FileCode size={14} />
          <span class="ellipsis">{t.name}</span>
          {#if t.readonly}<Lock size={12} />{/if}
          <button class="x" aria-label="Close {t.name}" onclick={(e) => (e.stopPropagation(), close(t))}>
            {#if t.dirty}<Circle size={9} fill="currentColor" class="dot" />{/if}<X size={14} class="xi" />
          </button>
        </div>
      {/each}
    </div>
  {/if}

  {#if active?.stale}
    <div class="banner row">
      <TriangleAlert size={16} /> <span class="grow">This file changed on disk while you were editing.</span>
      <button class="btn sm" onclick={() => reload(active!)}>Reload</button>
      <button class="btn sm ghost" onclick={() => active && (active.stale = false)}>Keep mine</button>
    </div>
  {/if}

  <div class="cm-host" bind:this={host} class:hidden={!active || !!active.error || active.loading}></div>

  {#if !tabs.length}
    <div class="empty">
      <FileCode size={44} />
      <h2>Code editor</h2>
      <p class="dim">Open a file from Files, or by its path.</p>
      <div class="row">
        <button class="btn primary" onclick={openDialog}><FolderOpen size={16} /> Open file</button>
        <button class="btn" onclick={newFile}><FilePlus size={16} /> New file</button>
        <button class="btn" onclick={() => go('files')}><FolderOpen size={16} /> Browse</button>
      </div>
    </div>
  {:else if active?.loading}
    <div class="empty"><span class="spinner"></span></div>
  {:else if active?.error}
    <div class="empty">
      <TriangleAlert size={40} />
      <p>{active.error}</p>
      <div class="row">
        <button class="btn" onclick={() => active && load(active.id)}>Retry</button>
        {#if !active.elevated && /denied|permission/i.test(active.error)}<button class="btn" onclick={() => active && ((active.elevated = true), load(active.id))}><ShieldAlert size={16} /> Open as admin</button>{/if}
        <a class="btn" href="/api/fs/download{qs({ path: active.path, elevated: active.elevated ? 'true' : undefined })}" download>Download</a>
      </div>
    </div>
  {/if}

  {#if active?.page && !active.error}
    {@const pg = active.page}
    {@const id = active.id}
    <div class="pagebar" role="toolbar" aria-label="Large file pages">
      <span class="grow small">
        Large file, read-only · showing {fmtBytes(pg.offset)}–{fmtBytes(pg.offset + pg.len)} of {fmtBytes(pg.total)}
      </span>
      <button class="btn sm ghost" disabled={pg.offset === 0 || active.loading} onclick={() => load(id, 0)}>Start</button>
      <button class="btn sm ghost" disabled={pg.offset === 0 || active.loading} onclick={() => load(id, pg.offset - (pg.len || 1024 * 1024))}>Previous</button>
      <button class="btn sm ghost" disabled={pg.offset + pg.len >= pg.total || active.loading} onclick={() => load(id, pg.offset + pg.len)}>Next</button>
      <button class="btn sm ghost" disabled={pg.offset + pg.len >= pg.total || active.loading} onclick={() => load(id, pg.total - 1024 * 1024)}>End</button>
    </div>
  {/if}
  {#if active && !active.loading && !active.error}
    {#if isTouch()}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="keys" role="toolbar" aria-label="Editing keys" tabindex="-1" onpointerdown={(e) => e.preventDefault()}>
        <button onclick={() => insert('\t'.replace('\t', ' '.repeat(prefs.tabSize)))}>Tab</button>
        <button aria-label="Outdent" onclick={run(indentLess)}><IndentDecrease size={16} /></button>
        <button aria-label="Find" onclick={toggleSearch}><Search size={16} /></button>
        <button aria-label="Undo" onclick={run(undo)}><Undo2 size={16} /></button>
        <button aria-label="Redo" onclick={run(redo)}><Redo2 size={16} /></button>
        <button class:on={selMode} aria-pressed={selMode} onclick={() => (selMode = !selMode)}>Select</button>
        <button aria-label="Left" onclick={move('left')}><ArrowLeft size={16} /></button>
        <button aria-label="Up" onclick={move('up')}><ArrowUp size={16} /></button>
        <button aria-label="Down" onclick={move('down')}><ArrowDown size={16} /></button>
        <button aria-label="Right" onclick={move('right')}><ArrowRight size={16} /></button>
        <button onclick={move('home')}>Home</button>
        <button onclick={move('end')}>End</button>
        {#each ['{', '}', '(', ')', '[', ']', '<', '>', ';', ':', '"', "'", '=', '/', '\\', '|', '&', '$', '#', '-', '_', '*'] as k}
          <button onclick={() => insert(k)}>{k}</button>
        {/each}
      </div>
    {/if}
    <footer class="status">
      <button onclick={run(gotoLine)} title="Go to line">Ln {cursor.line}, Col {cursor.col}{cursor.sel ? ` (${cursor.sel} sel)` : ''}</button>
      <span class="grow"></span>
      {#if !P.narrow}<span class="dim">{cursor.lines} lines · {fmtBytes(active.size)}</span>{/if}
      <button onclick={() => setPrefs({ tabSize: prefs.tabSize === 2 ? 4 : prefs.tabSize === 4 ? 8 : 2 })} title="Indent size">Spaces: {prefs.tabSize}</button>
      <button onclick={encMenu} title="Encoding">{encLabel(active)}{active.bom && active.encoding === 'utf-8' ? ' BOM' : ''}</button>
      <button onclick={() => active && ((active.eol = active.eol === 'crlf' ? 'lf' : 'crlf'), (active.dirty = true))} title="Line endings (click to switch)">{eolLabel(active.eol)}</button>
      <button onclick={langMenu} title="Language">{active.lang}</button>
    </footer>
  {/if}
  </div>
  </div>
</div>

{#if conflict}
  <Modal title="File changed on disk" width={980} onclose={() => (conflict = null)}>
    <p class="dim small">Someone else saved “{conflict.tab.name}” after you opened it. Left: your version. Right: the version on disk.</p>
    <div class="merge" bind:this={mergeHost}></div>
    {#snippet footer()}
      <button class="btn" onclick={() => (conflict = null)}>Cancel</button>
      <button class="btn" onclick={useDisk}>Use the disk version</button>
      <button class="btn primary" onclick={keepMine}>Overwrite with mine</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .editor {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .ebody {
    flex: 1;
    min-height: 0;
    display: flex;
    position: relative;
  }
  .ecol {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .treewrap {
    display: flex;
    min-height: 0;
  }
  .treewrap.drawer {
    position: absolute;
    z-index: 30;
    top: 0;
    bottom: 0;
    left: 0;
    width: min(300px, 84%);
    box-shadow: var(--shadow);
  }
  .treewrap.drawer :global(.tree) {
    width: 100%;
  }
  .scrim {
    position: absolute;
    inset: 0;
    z-index: 29;
    border: 0;
    background: rgba(0, 0, 0, 0.35);
  }
  :global(.bar) .btn.on {
    color: var(--accent);
  }
  .tabs {
    flex: none;
    display: flex;
    overflow-x: auto;
    scrollbar-width: thin;
    background: var(--bg-2);
    border-bottom: 1px solid var(--line);
  }
  .etab {
    flex: none;
    display: flex;
    align-items: center;
    gap: 7px;
    max-width: 220px;
    height: 38px;
    padding: 0 4px 0 12px;
    border-right: 1px solid var(--line);
    color: var(--fg-3);
    font-size: 13px;
    cursor: pointer;
    user-select: none;
  }
  .etab.on {
    background: var(--bg);
    color: var(--fg);
    box-shadow: inset 0 2px 0 var(--accent);
  }
  .x {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border: 0;
    border-radius: 6px;
    background: none;
    color: inherit;
    cursor: pointer;
  }
  .x:hover {
    background: var(--bg-3);
  }
  .x :global(.dot) {
    grid-area: 1 / 1;
  }
  .x :global(.xi) {
    grid-area: 1 / 1;
  }
  .x:has(:global(.dot)) :global(.xi) {
    opacity: 0;
  }
  .x:hover :global(.xi) {
    opacity: 1 !important;
  }
  .x:hover :global(.dot) {
    opacity: 0;
  }
  .banner {
    gap: 8px;
    padding: 6px 12px;
    background: color-mix(in srgb, var(--warn, #e7a33e) 18%, var(--bg-2));
    font-size: 13px;
  }
  .cm-host {
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }
  .cm-host.hidden {
    display: none;
  }
  .cm-host :global(.cm-editor) {
    height: 100%;
  }
  .cm-host :global(.cm-editor.cm-focused) {
    outline: none;
  }
  .cm-host :global(.cm-panels) {
    font-size: 14px;
  }
  .empty {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    padding: 24px;
    color: var(--fg-3);
    text-align: center;
  }
  .empty h2 {
    margin: 0;
    color: var(--fg);
  }
  .empty .row {
    gap: 8px;
    flex-wrap: wrap;
    justify-content: center;
  }
  .keys {
    flex: none;
    display: flex;
    gap: 4px;
    overflow-x: auto;
    padding: 5px 6px;
    background: var(--bg-2);
    border-top: 1px solid var(--line);
    scrollbar-width: none;
  }
  .keys button {
    flex: none;
    min-width: 38px;
    height: 36px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--bg-3);
    color: var(--fg);
    font-family: var(--mono);
    font-size: 15px;
    display: grid;
    place-items: center;
    padding: 0 8px;
  }
  .keys button.on {
    background: var(--accent);
    color: var(--accent-fg);
    border-color: var(--accent);
  }
  .pagebar {
    flex: none;
    display: flex;
    align-items: center;
    gap: 4px;
    flex-wrap: wrap;
    padding: 4px 10px;
    border-top: 1px solid var(--line);
    background: color-mix(in srgb, var(--warn) 10%, var(--bg-2));
  }
  .status {
    flex: none;
    display: flex;
    align-items: center;
    gap: 2px;
    height: calc(28px + var(--safe-bottom));
    padding: 0 8px var(--safe-bottom);
    background: var(--bg-2);
    border-top: 1px solid var(--line);
    font-size: 12px;
    overflow-x: auto;
    white-space: nowrap;
  }
  .status button {
    border: 0;
    background: none;
    color: var(--fg-2);
    font: inherit;
    padding: 3px 7px;
    border-radius: 5px;
    cursor: pointer;
  }
  .status button:hover {
    background: var(--bg-3);
  }
  .status .dim {
    padding: 0 6px;
  }
  .merge {
    height: min(62vh, 640px);
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: 8px;
  }
  .badge.row {
    gap: 4px;
  }
  @container pane (max-width: 720px) {
    .lbl {
      display: none;
    }
  }
</style>
