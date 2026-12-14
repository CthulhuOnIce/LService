<script lang="ts">
  import { remember, splitPath } from '../../lib/recent.svelte';
  import { onMount, onDestroy, tick } from 'svelte';
  import AppBar from '../../components/AppBar.svelte';
  import { icons } from '../../lib/icons';
  import Preview from './Preview.svelte';
  import { get, post, put, del, qs, fmtBytes, fmtTime } from '../../lib/api';
  import { toast, toastError, onEvent, isTouch } from '../../lib/state.svelte';
  import { pane } from '../../lib/pane.svelte';
  import { openMenu } from '../../lib/menu.svelte';
  import { confirmDialog, promptDialog } from '../../lib/dialog.svelte';
  import { uploadFile, filesFromDrop, joinPath } from '../../lib/upload.svelte';
  import { builtinApps } from '../../lib/apps';
  import type { MenuItem } from '../../components/Menu.svelte';
  import { type Entry, iconFor, iconColor, crumbs, join, baseName, isText, isImage, isVideo, isAudio, isPdf, thumbable } from './fileutil';

  const P = pane();
  const { route, go, replaceRoute } = P;
  import {
    ArrowLeft, ArrowRight, ArrowUp, RefreshCw, Search, LayoutGrid, List, Eye, EyeOff, ShieldAlert, FolderPlus, FilePlus, Upload, FolderUp,
    MoreVertical, Star, Pin, StarOff, Copy, Scissors, ClipboardPaste, Trash2, Pencil, Download, ExternalLink, Link, SquareTerminal, FileCode,
    HardDrive, Clock, X, Menu as MenuIcon, ArrowDownNarrowWide, ArrowUpNarrowWide, CheckSquare, Square, Info, Ban, FolderOpen,
  } from '@lucide/svelte';

  interface Drive { name: string; path: string; total: number; free: number; removable: boolean; fs: string }
  interface Known { name: string; path: string; icon: string }
  interface Fav { name: string; path: string; /** also shown on the home screen */ home?: boolean }
  interface Roots { drives: Drive[]; known: Known[]; favorites: Fav[]; recent: { path: string; ts: number }[]; home: string; sep: string }
  interface Job { id: string; kind: string; sources: string[]; dest: string; total: number; done: number; files_total: number; files_done: number; current: string; status: string; error: string | null }
  type SortKey = 'name' | 'size' | 'mtime' | 'type';

  const meta = builtinApps.find((a) => a.id === 'files')!;
  let roots = $state<Roots | null>(null);
  let path = $state('');
  let entries = $state<Entry[]>([]);
  let loading = $state(false);
  let error = $state('');
  let view = $state<'list' | 'grid'>((localStorage.getItem('ls.files.view') as any) ?? 'list');
  let sortKey = $state<SortKey>((localStorage.getItem('ls.files.sort') as SortKey) ?? 'name');
  let sortAsc = $state(localStorage.getItem('ls.files.asc') !== '0');
  let showHidden = $state(localStorage.getItem('ls.files.hidden') === '1');
  let elevated = $state(route.query.get('elevated') === '1');
  let selected = $state<Set<string>>(new Set());
  let anchor = -1;
  let selectMode = $state(false);
  let filter = $state('');
  let searchOpen = $state(false);
  let searchQ = $state('');
  let searchContent = $state(false);
  let searching = $state(false);
  let results = $state<Entry[] | null>(null);
  let truncated = $state(false);
  let clip = $state<{ mode: 'copy' | 'cut'; paths: string[] } | null>(null);
  let jobs = $state<Job[]>([]);
  let preview = $state<Entry | null>(null);
  let drawer = $state(false);
  let dragOver = $state(false);
  let editPath = $state(false);
  let pathInput = $state('');
  let listEl: HTMLDivElement | undefined = $state();
  let fileInput: HTMLInputElement | undefined = $state();
  let folderInput: HTMLInputElement | undefined = $state();
  let loadSeq = 0;

  const sep = $derived(roots?.sep ?? (path.includes('\\') ? '\\' : '/'));
  const isFav = $derived(!!roots?.favorites.some((f) => f.path === path));
  const shown = $derived.by(() => {
    const base = results ?? entries;
    const f = filter.trim().toLowerCase();
    const list = f ? base.filter((e) => e.name.toLowerCase().includes(f)) : base.slice();
    const dirFirst = (e: Entry) => (e.kind === 'dir' || ((e.kind === 'symlink' || e.kind === 'shortcut') && e.target_dir) ? 0 : 1);
    const m = sortAsc ? 1 : -1;
    list.sort((a, b) => {
      const d = dirFirst(a) - dirFirst(b);
      if (d) return d;
      let c = 0;
      if (sortKey === 'size') c = a.size - b.size;
      else if (sortKey === 'mtime') c = a.mtime - b.mtime;
      else if (sortKey === 'type') c = a.ext.localeCompare(b.ext);
      return (c || a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })) * m;
    });
    return list;
  });
  const selEntries = $derived(shown.filter((e) => selected.has(e.path)));

  $effect(() => localStorage.setItem('ls.files.view', view));
  $effect(() => {
    localStorage.setItem('ls.files.sort', sortKey);
    localStorage.setItem('ls.files.asc', sortAsc ? '1' : '0');
  });
  $effect(() => localStorage.setItem('ls.files.hidden', showHidden ? '1' : '0'));

  // The route is the source of truth for the current folder, so browser back/forward work.
  $effect(() => {
    if (route.app !== 'files') return;
    const p = route.query.get('path');
    const el = route.query.get('elevated') === '1';
    if (el !== elevated) elevated = el;
    if (p && (p !== path || !entries.length)) load(p);
    else if (!p && roots) replaceRoute('files', [], { path: roots.home, elevated: elevated ? '1' : undefined });
  });

  function nav(p: string) {
    drawer = false;
    results = null;
    filter = '';
    go('files', [], { path: p, elevated: elevated ? '1' : undefined });
  }

  async function load(p: string, keepSel = false) {
    const seq = ++loadSeq;
    loading = true;
    error = '';
    try {
      const r = await get<{ path: string; parent: string | null; entries: Entry[] }>(`/api/fs/list${qs({ path: p, hidden: showHidden ? 'true' : undefined, elevated: elevated ? 'true' : undefined })}`);
      if (seq !== loadSeq) return;
      path = r.path;
      entries = r.entries;
      if (!keepSel && !elevated) remember('folder', r.path, ...splitPath(r.path));
      if (!keepSel) {
        selected = new Set();
        anchor = -1;
        listEl?.scrollTo(0, 0);
      } else selected = new Set([...selected].filter((s) => r.entries.some((e) => e.path === s)));
    } catch (e) {
      if (seq !== loadSeq) return;
      path = p;
      entries = [];
      error = e instanceof Error ? e.message : String(e);
    } finally {
      if (seq === loadSeq) loading = false;
    }
  }

  const reload = () => path && load(path, true);

  async function loadRoots() {
    try {
      roots = await get<Roots>('/api/fs/roots');
    } catch (e) {
      toastError(e);
    }
  }

  function up() {
    const c = crumbs(path);
    if (c.length > 1) nav(c[c.length - 2].path);
  }

  function setElevated(v: boolean) {
    elevated = v;
    go('files', [], { path, elevated: v ? '1' : undefined });
    if (path) load(path);
  }

  // ---------- opening ----------
  const isDirLike = (e: Entry) => e.kind === 'dir' || (e.kind === 'symlink' && e.target_dir);
  const dlUrl = (p: string) => `/api/fs/download${qs({ path: p, elevated: elevated ? 'true' : undefined })}`;

  async function open(e: Entry) {
    if (isDirLike(e)) return nav(e.path);
    if (e.kind === 'shortcut') {
      try {
        const r = await get<{ target: string; args: string; workdir: string; is_dir: boolean; is_url: boolean }>(`/api/fs/resolve${qs({ path: e.path, elevated: elevated ? 'true' : undefined })}`);
        if (r.is_url) return void window.open(r.target, '_blank', 'noopener');
        if (r.is_dir) return nav(r.target);
        const ext = (r.target.split('.').pop() ?? '').toLowerCase();
        return openFile({ ...e, path: r.target, name: baseName(r.target), ext, kind: 'file' });
      } catch (err) {
        return toastError(err, 'Could not follow the shortcut');
      }
    }
    openFile(e);
  }

  function openFile(e: Entry) {
    if (isImage(e.ext) || isVideo(e.ext) || isAudio(e.ext) || isPdf(e.ext)) preview = e;
    else if (isText(e.ext) || e.size === 0) editFile(e);
    else
      openMenu({ x: innerWidth / 2 - 100, y: innerHeight / 3 }, [
        { label: `Open “${e.name}”`, disabled: true },
        { sep: true },
        { label: 'Open on the PC', icon: ExternalLink, run: () => openOnPc(e) },
        { label: 'Open in Editor', icon: FileCode, run: () => editFile(e) },
        { label: 'Download', icon: Download, run: () => download(e) },
      ]);
  }

  const editFile = (e: Entry) => go('editor', [], { path: e.path, elevated: elevated ? '1' : undefined });

  function download(e: Entry) {
    const a = document.createElement('a');
    a.href = dlUrl(e.path);
    a.download = isDirLike(e) ? e.name + '.zip' : e.name;
    document.body.appendChild(a);
    a.click();
    a.remove();
  }

  function downloadSel() {
    // Browsers throttle many simultaneous downloads; stagger them.
    selEntries.forEach((e, i) => setTimeout(() => download(e), i * 350));
  }

  async function openOnPc(e: Entry) {
    try {
      await post('/api/fs/open', { path: e.path });
      toast('ok', 'Opened on the PC', e.name);
    } catch (err) {
      toastError(err);
    }
  }

  // ---------- selection ----------
  function clickEntry(ev: MouseEvent, e: Entry, i: number) {
    if (ev.shiftKey && anchor >= 0) {
      const [a, b] = [Math.min(anchor, i), Math.max(anchor, i)];
      const s = new Set(ev.ctrlKey || ev.metaKey ? selected : []);
      shown.slice(a, b + 1).forEach((x) => s.add(x.path));
      selected = s;
      return;
    }
    if (ev.ctrlKey || ev.metaKey || selectMode) {
      toggle(e, i);
      return;
    }
    if (isTouch() || ev.detail >= 2) {
      open(e);
      return;
    }
    selected = new Set([e.path]);
    anchor = i;
  }

  function toggle(e: Entry, i: number) {
    const s = new Set(selected);
    if (s.has(e.path)) s.delete(e.path);
    else s.add(e.path);
    selected = s;
    anchor = i;
    if (!s.size) selectMode = false;
  }

  let lpTimer: ReturnType<typeof setTimeout> | undefined;
  let lpFired = false;
  function touchStart(e: Entry, i: number) {
    lpFired = false;
    clearTimeout(lpTimer);
    lpTimer = setTimeout(() => {
      lpFired = true;
      navigator.vibrate?.(12);
      if (!selectMode) {
        selectMode = true;
        selected = new Set([e.path]);
        anchor = i;
      } else toggle(e, i);
    }, 480);
  }
  const touchEnd = () => clearTimeout(lpTimer);

  function selectAll() {
    selected = new Set(shown.map((e) => e.path));
  }
  function clearSel() {
    selected = new Set();
    selectMode = false;
  }

  // ---------- operations ----------
  async function newFolder() {
    const name = await promptDialog('New folder', 'New folder', { ok: 'Create' });
    if (!name) return;
    try {
      await post('/api/fs/mkdir', { path: join(path, name, sep), elevated });
      await reload();
      selected = new Set([join(path, name, sep)]);
    } catch (e) {
      toastError(e);
    }
  }

  async function newFile() {
    const name = await promptDialog('New file', 'untitled.txt', { ok: 'Create' });
    if (!name) return;
    try {
      const p = join(path, name, sep);
      await post('/api/fs/newfile', { path: p, elevated });
      await reload();
      selected = new Set([p]);
    } catch (e) {
      toastError(e);
    }
  }

  async function rename(e: Entry) {
    const name = await promptDialog('Rename', e.name, { ok: 'Rename' });
    if (!name || name === e.name) return;
    const dir = e.path.slice(0, e.path.length - e.name.length);
    try {
      await post('/api/fs/rename', { from: e.path, to: dir + name, elevated });
      await reload();
      selected = new Set([dir + name]);
    } catch (err) {
      toastError(err, 'Rename failed');
    }
  }

  async function remove(list: Entry[], permanent = false) {
    if (!list.length) return;
    const what = list.length === 1 ? `“${list[0].name}”` : `${list.length} items`;
    const ok = await confirmDialog(
      permanent ? `Delete ${what} permanently?` : `Move ${what} to the ${sep === '\\' ? 'Recycle Bin' : 'Trash'}?`,
      permanent ? 'This can’t be undone.' : 'You can restore it from there on the PC.',
      { ok: permanent ? 'Delete permanently' : 'Delete', danger: true },
    );
    if (!ok) return;
    try {
      const r = await post<{ ok: boolean; errors: { path: string; error: string }[] }>('/api/fs/delete', { paths: list.map((e) => e.path), permanent, elevated });
      if (r.errors?.length) toast('error', `${r.errors.length} item(s) could not be deleted`, r.errors.map((x) => `${baseName(x.path)}: ${x.error}`).join('\n'));
      clearSel();
      reload();
    } catch (err) {
      toastError(err, 'Delete failed');
    }
  }

  function setClip(mode: 'copy' | 'cut', list: Entry[]) {
    if (!list.length) return;
    clip = { mode, paths: list.map((e) => e.path) };
    toast('info', `${list.length} item${list.length > 1 ? 's' : ''} ${mode === 'cut' ? 'cut' : 'copied'}`, 'Open the destination folder and paste.');
  }

  async function paste(dest = path) {
    if (!clip) return;
    try {
      const r = await post<{ job: string }>(clip.mode === 'cut' ? '/api/fs/move' : '/api/fs/copy', { paths: clip.paths, dest, elevated });
      if (!jobs.some((j) => j.id === r.job)) jobs = [{ id: r.job, kind: clip.mode === 'cut' ? 'move' : 'copy', sources: clip.paths, dest, total: 0, done: 0, files_total: 0, files_done: 0, current: '', status: 'running', error: null }, ...jobs];
      if (clip.mode === 'cut') clip = null;
    } catch (e) {
      toastError(e, 'Paste failed');
    }
  }

  async function makeShortcut(e: Entry) {
    try {
      const r = await post<{ path: string }>('/api/fs/shortcut', { at: path, target: e.path, elevated });
      await reload();
      selected = new Set([r.path]);
    } catch (err) {
      toastError(err, 'Could not create the shortcut');
    }
  }

  async function copyText(t: string) {
    try {
      await navigator.clipboard.writeText(t);
      toast('ok', 'Copied', t);
    } catch {
      await promptDialog('Copy', t, { ok: 'Done' });
    }
  }

  async function toggleFav(p = path, name = baseName(p) || p) {
    if (!roots) return;
    const has = roots.favorites.some((f) => f.path === p);
    const favs = has ? roots.favorites.filter((f) => f.path !== p) : [...roots.favorites, { name, path: p }];
    try {
      await put('/api/fs/favorites', favs);
      roots.favorites = favs;
    } catch (e) {
      toastError(e);
    }
  }

  const onHome = (p: string) => !!roots?.favorites.some((f) => f.path === p && f.home);
  /** Pin a folder to the home screen (it becomes a favorite too), or unpin it. */
  async function toggleHome(p = path, name = baseName(p) || p) {
    if (!roots) return;
    const pin = !onHome(p);
    const favs = roots.favorites.some((f) => f.path === p) ? roots.favorites.map((f) => (f.path === p ? { ...f, home: pin } : f)) : [...roots.favorites, { name, path: p, home: true }];
    try {
      await put('/api/fs/favorites', favs);
      roots.favorites = favs;
      toast('ok', pin ? `${name} is on the home screen` : `${name} removed from the home screen`);
    } catch (e) {
      toastError(e);
    }
  }

  async function renameFav(f: Fav) {
    if (!roots) return;
    const name = await promptDialog('Rename favorite', f.name);
    if (!name) return;
    const favs = roots.favorites.map((x) => (x.path === f.path ? { ...x, name } : x));
    await put('/api/fs/favorites', favs);
    roots.favorites = favs;
  }

  async function info(e: Entry) {
    const lines = [
      `Location: ${e.path}`,
      `Type: ${e.kind}${e.ext ? ` (.${e.ext})` : ''}`,
      !isDirLike(e) ? `Size: ${fmtBytes(e.size)} (${e.size.toLocaleString()} bytes)` : '',
      `Modified: ${fmtTime(e.mtime)}`,
      e.ctime ? `Created: ${fmtTime(e.ctime)}` : '',
      e.target ? `Target: ${e.target}` : '',
      e.readonly ? 'Read-only' : '',
      e.hidden ? 'Hidden' : '',
    ].filter(Boolean);
    await confirmDialog(e.name, lines.join('\n'), { ok: 'Close' });
  }

  function termHere(dir = path) {
    go('terminal', [], { new: '1', cwd: dir });
  }

  // ---------- menus ----------
  function entryMenu(ev: MouseEvent, e: Entry, i: number) {
    ev.preventDefault();
    ev.stopPropagation();
    if (!selected.has(e.path)) {
      selected = new Set([e.path]);
      anchor = i;
    }
    const sel = selEntries.length ? selEntries : [e];
    const multi = sel.length > 1;
    const items: MenuItem[] = multi
      ? [
          { label: `${sel.length} selected`, disabled: true },
          { sep: true },
          { label: 'Download', icon: Download, run: downloadSel },
          { label: 'Copy', icon: Copy, hint: 'Ctrl+C', run: () => setClip('copy', sel) },
          { label: 'Cut', icon: Scissors, hint: 'Ctrl+X', run: () => setClip('cut', sel) },
          { label: 'Copy paths', icon: Copy, run: () => copyText(sel.map((x) => x.path).join('\n')) },
          { sep: true },
          { label: 'Delete', icon: Trash2, hint: 'Del', danger: true, run: () => remove(sel) },
          { label: 'Delete permanently', icon: Trash2, hint: 'Shift+Del', danger: true, run: () => remove(sel, true) },
        ]
      : [
          { label: 'Open', icon: FolderOpen, hint: 'Enter', run: () => open(e) },
          ...(!isDirLike(e) ? [{ label: 'Open in Editor', icon: FileCode, run: () => editFile(e) }] : []),
          { label: 'Open on the PC', icon: ExternalLink, run: () => openOnPc(e) },
          ...(isDirLike(e)
            ? [
                { label: 'Open terminal here', icon: SquareTerminal, run: () => termHere(e.path) },
                { label: roots?.favorites.some((f) => f.path === e.path) ? 'Remove from favorites' : 'Add to favorites', icon: Star, run: () => toggleFav(e.path, e.name) },
                { label: onHome(e.path) ? 'Unpin from Home' : 'Pin to Home', icon: Pin, run: () => toggleHome(e.path, e.name) },
              ]
            : []),
          { label: isDirLike(e) ? 'Download as ZIP' : 'Download', icon: Download, run: () => download(e) },
          { sep: true },
          { label: 'Copy', icon: Copy, hint: 'Ctrl+C', run: () => setClip('copy', [e]) },
          { label: 'Cut', icon: Scissors, hint: 'Ctrl+X', run: () => setClip('cut', [e]) },
          ...(clip && isDirLike(e) ? [{ label: 'Paste into folder', icon: ClipboardPaste, run: () => paste(e.path) }] : []),
          { label: 'Copy path', icon: Copy, run: () => copyText(e.path) },
          { label: 'Create shortcut', icon: Link, run: () => makeShortcut(e) },
          { label: 'Rename', icon: Pencil, hint: 'F2', run: () => rename(e) },
          { label: 'Properties', icon: Info, run: () => info(e) },
          { sep: true },
          { label: 'Delete', icon: Trash2, hint: 'Del', danger: true, run: () => remove([e]) },
          { label: 'Delete permanently', icon: Trash2, danger: true, run: () => remove([e], true) },
        ];
    openMenu(ev, items);
  }

  function bgMenu(ev: MouseEvent) {
    if (results) return;
    ev.preventDefault();
    clearSel();
    openMenu(ev, [
      { label: 'New folder', icon: FolderPlus, run: newFolder },
      { label: 'New file', icon: FilePlus, run: newFile },
      { label: 'Upload files', icon: Upload, run: () => fileInput?.click() },
      { label: 'Upload folder', icon: FolderUp, run: () => folderInput?.click() },
      ...(clip ? [{ label: `Paste ${clip.paths.length} item${clip.paths.length > 1 ? 's' : ''}`, icon: ClipboardPaste, hint: 'Ctrl+V', run: () => paste() }] : []),
      { sep: true },
      { label: 'Open terminal here', icon: SquareTerminal, run: () => termHere() },
      { label: isFav ? 'Remove from favorites' : 'Add to favorites', icon: Star, run: () => toggleFav() },
      { label: onHome(path) ? 'Unpin from Home' : 'Pin to Home', icon: Pin, run: () => toggleHome() },
      { label: 'Copy path', icon: Copy, run: () => copyText(path) },
      { label: 'Refresh', icon: RefreshCw, hint: 'F5', run: reload },
    ]);
  }

  function moreMenu(ev: MouseEvent) {
    openMenu(ev, [
      { label: 'New folder', icon: FolderPlus, run: newFolder },
      { label: 'New file', icon: FilePlus, run: newFile },
      { label: 'Upload files', icon: Upload, run: () => fileInput?.click() },
      { label: 'Upload folder', icon: FolderUp, run: () => folderInput?.click() },
      ...(clip ? [{ label: `Paste ${clip.paths.length} item${clip.paths.length > 1 ? 's' : ''}`, icon: ClipboardPaste, run: () => paste() }] : []),
      { sep: true },
      { label: showHidden ? 'Hide hidden files' : 'Show hidden files', icon: showHidden ? EyeOff : Eye, run: () => ((showHidden = !showHidden), reload()) },
      { label: elevated ? 'Leave admin mode' : 'Admin mode (as SYSTEM/root)', icon: ShieldAlert, danger: !elevated, run: () => setElevated(!elevated) },
      { label: isFav ? 'Remove from favorites' : 'Add to favorites', icon: Star, run: () => toggleFav() },
      { label: 'Open terminal here', icon: SquareTerminal, run: () => termHere() },
      { label: 'Select', icon: CheckSquare, run: () => (selectMode = true) },
    ]);
  }

  function sortMenu(ev: MouseEvent) {
    const s = (k: SortKey, label: string): MenuItem => ({ label: (sortKey === k ? '● ' : '　') + label, run: () => (sortKey === k ? (sortAsc = !sortAsc) : ((sortKey = k), (sortAsc = k === 'name' || k === 'type'))) });
    openMenu(ev, [s('name', 'Name'), s('mtime', 'Date modified'), s('size', 'Size'), s('type', 'Type'), { sep: true }, { label: sortAsc ? 'Descending' : 'Ascending', icon: sortAsc ? ArrowUpNarrowWide : ArrowDownNarrowWide, run: () => (sortAsc = !sortAsc) }]);
  }

  // ---------- search ----------
  async function runSearch() {
    if (!searchQ.trim()) return;
    searching = true;
    try {
      const r = await get<{ results: Entry[]; truncated: boolean }>(`/api/fs/search${qs({ path, q: searchQ, content: searchContent ? 'true' : undefined, hidden: showHidden ? 'true' : undefined, elevated: elevated ? 'true' : undefined })}`);
      results = r.results;
      truncated = r.truncated;
      clearSel();
    } catch (e) {
      toastError(e, 'Search failed');
    } finally {
      searching = false;
    }
  }
  function closeSearch() {
    searchOpen = false;
    results = null;
    searchQ = '';
  }

  // ---------- upload ----------
  async function uploadList(list: { file: File; rel: string }[]) {
    if (!list.length) return;
    const dest = path;
    const names = new Set(entries.map((e) => e.name.toLowerCase()));
    const clash = list.filter((x) => !x.rel.includes('/') && names.has(x.file.name.toLowerCase()));
    let overwrite = false;
    if (clash.length) overwrite = await confirmDialog(`Replace ${clash.length} existing file${clash.length > 1 ? 's' : ''}?`, 'Choose Keep both to upload them with a new name.', { ok: 'Replace' });
    let failed = 0;
    // Three at a time keeps the pipe busy without starving the UI.
    const queue = list.slice();
    async function worker() {
      while (queue.length) {
        const x = queue.shift()!;
        try {
          await uploadFile(x.file, joinPath(dest, x.rel.split('/').join(sep)), { overwrite, elevated });
        } catch {
          failed++;
        }
      }
    }
    await Promise.all([worker(), worker(), worker()]);
    if (failed) toast('error', `${failed} upload${failed > 1 ? 's' : ''} failed`);
    if (dest === path) reload();
  }

  function pickFiles(ev: Event) {
    const input = ev.currentTarget as HTMLInputElement;
    const list = [...(input.files ?? [])].map((f) => ({ file: f, rel: (f as any).webkitRelativePath || f.name }));
    input.value = '';
    uploadList(list);
  }

  async function onDrop(ev: DragEvent) {
    ev.preventDefault();
    dragOver = false;
    if (!ev.dataTransfer || results) return;
    uploadList(await filesFromDrop(ev.dataTransfer));
  }

  // ---------- keyboard ----------
  function onKey(ev: KeyboardEvent) {
    const t = ev.target as HTMLElement;
    if (t.closest('input, textarea, [contenteditable]') || preview) return;
    const mod = ev.ctrlKey || ev.metaKey;
    const cur = anchor >= 0 ? shown[anchor] : undefined;
    const k = ev.key;
    if (k === 'Enter' && selEntries.length === 1) open(selEntries[0]);
    else if (k === 'Backspace' || (ev.altKey && k === 'ArrowUp')) up();
    else if (ev.altKey && k === 'ArrowLeft') history.back();
    else if (ev.altKey && k === 'ArrowRight') history.forward();
    else if (k === 'Delete') remove(selEntries, ev.shiftKey);
    else if (k === 'F2' && selEntries.length === 1) rename(selEntries[0]);
    else if (k === 'F5') reload();
    else if (mod && k.toLowerCase() === 'a') selectAll();
    else if (mod && k.toLowerCase() === 'c') setClip('copy', selEntries);
    else if (mod && k.toLowerCase() === 'x') setClip('cut', selEntries);
    else if (mod && k.toLowerCase() === 'v') paste();
    else if (mod && k.toLowerCase() === 'f') ((searchOpen = true), tick().then(() => document.querySelector<HTMLInputElement>('.fsearch input')?.focus()));
    else if (mod && k.toLowerCase() === 'l') startEditPath();
    else if (k === 'Escape') clearSel();
    else if (k === 'ArrowDown' || k === 'ArrowUp' || (view === 'grid' && (k === 'ArrowLeft' || k === 'ArrowRight'))) {
      const cols = view === 'grid' && listEl ? Math.max(1, Math.floor(listEl.clientWidth / 128)) : 1;
      const d = k === 'ArrowDown' ? cols : k === 'ArrowUp' ? -cols : k === 'ArrowRight' ? 1 : -1;
      const i = Math.max(0, Math.min(shown.length - 1, (cur ? anchor : -1) + d));
      if (!shown[i]) return;
      if (ev.shiftKey && cur) selected = new Set([...selected, shown[i].path]);
      else selected = new Set([shown[i].path]);
      anchor = i;
      listEl?.querySelector(`[data-i="${i}"]`)?.scrollIntoView({ block: 'nearest' });
    } else if (k.length === 1 && !mod && !ev.altKey) {
      // type-ahead: jump to the next entry starting with that letter
      const start = anchor + 1;
      const order = [...shown.slice(start), ...shown.slice(0, start)];
      const hit = order.find((e) => e.name.toLowerCase().startsWith(k.toLowerCase()));
      if (hit) {
        anchor = shown.indexOf(hit);
        selected = new Set([hit.path]);
        listEl?.querySelector(`[data-i="${anchor}"]`)?.scrollIntoView({ block: 'nearest' });
      }
    } else return;
    ev.preventDefault();
  }

  async function startEditPath() {
    pathInput = path;
    editPath = true;
    await tick();
    const el = document.querySelector<HTMLInputElement>('.pathedit');
    el?.focus();
    el?.select();
  }
  function commitPath() {
    editPath = false;
    const p = pathInput.trim().replace(/^"(.*)"$/, '$1');
    if (p && p !== path) nav(p);
  }

  // ---------- jobs ----------
  async function cancelJob(id: string) {
    try {
      await del(`/api/fs/jobs/${id}`);
    } catch (e) {
      toastError(e);
    }
  }
  const pct = (j: Job) => (j.total ? Math.round((j.done / j.total) * 100) : 0);

  // ---------- lifecycle ----------
  const offs: (() => void)[] = [];
  onMount(async () => {
    offs.push(
      onEvent('fs_changed', (d: { dir?: string }) => {
        if (d?.dir && path && d.dir.replace(/[\\/]+$/, '') === path.replace(/[\\/]+$/, '') && !results) reload();
      }),
      onEvent('fs_job', (j: Job) => {
        const i = jobs.findIndex((x) => x.id === j.id);
        if (i >= 0) jobs[i] = j;
        else jobs = [j, ...jobs];
        if (j.status === 'done') setTimeout(() => (jobs = jobs.filter((x) => x.id !== j.id)), 3000);
        if (j.status === 'error') toast('error', `${j.kind === 'move' ? 'Move' : 'Copy'} failed`, j.error ?? '');
      }),
    );
    get<Job[]>('/api/fs/jobs').then((j) => (jobs = j.filter((x) => x.status === 'running')), () => {});
    await loadRoots();
  });
  onDestroy(() => offs.forEach((f) => f()));

  const fmtDate = (t: number) => {
    const d = new Date(t < 1e12 ? t * 1000 : t);
    const now = new Date();
    return d.toDateString() === now.toDateString() ? d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : d.toLocaleDateString([], { year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric', month: 'short', day: 'numeric' });
  };
  const usedPct = (d: Drive) => (d.total ? Math.round(((d.total - d.free) / d.total) * 100) : 0);
  const crumbList = $derived(crumbs(path));
  let crumbsEl: HTMLDivElement | undefined = $state();
  $effect(() => {
    crumbList;
    tick().then(() => crumbsEl?.scrollTo({ left: crumbsEl.scrollWidth }));
  });
</script>

<svelte:window onkeydown={onKey} />

<input bind:this={fileInput} type="file" multiple hidden onchange={pickFiles} />
<input bind:this={folderInput} type="file" multiple hidden onchange={pickFiles} {...{ webkitdirectory: true }} />

<div class="files">
  <AppBar title={meta.name} icon={meta.icon} color={meta.color}>
    {#if elevated}<span class="badge danger" title="Files are read and written as SYSTEM/root"><ShieldAlert size={13} /> Admin</span>{/if}
    <button class="btn ghost icon" title="Search (Ctrl+F)" aria-label="Search" class:on={searchOpen} onclick={() => (searchOpen ? closeSearch() : ((searchOpen = true), tick().then(() => document.querySelector<HTMLInputElement>('.fsearch input')?.focus())))}><Search size={18} /></button>
    <button class="btn ghost icon" title={view === 'list' ? 'Grid view' : 'List view'} aria-label="Toggle view" onclick={() => (view = view === 'list' ? 'grid' : 'list')}>{#if view === 'list'}<LayoutGrid size={18} />{:else}<List size={18} />{/if}</button>
    <button class="btn ghost icon" title="More" aria-label="More" onclick={moreMenu}><MoreVertical size={18} /></button>
  </AppBar>

  <div class="body">
    {#if drawer && P.narrow}<button class="scrim" aria-label="Close sidebar" onclick={() => (drawer = false)}></button>{/if}
    <aside class:open={drawer} class:narrow={P.narrow}>
      {#if roots}
        <div class="sec">Places</div>
        {#each roots.known as k (k.path)}
          {@const KI = icons[k.icon] ?? FolderOpen}
          <button class="place" class:cur={k.path === path} onclick={() => nav(k.path)}><KI size={16} /><span class="ellipsis">{k.name}</span></button>
        {/each}
        {#if roots.favorites.length}
          <div class="sec">Favorites</div>
          {#each roots.favorites as f (f.path)}
            <button
              class="place"
              class:cur={f.path === path}
              title={f.path}
              onclick={() => nav(f.path)}
              oncontextmenu={(e) => {
                e.preventDefault();
                openMenu(e, [
                  { label: 'Rename', icon: Pencil, run: () => renameFav(f) },
                  { label: 'Remove from favorites', icon: StarOff, run: () => toggleFav(f.path) },
                ]);
              }}><Star size={16} class="fav" /><span class="ellipsis">{f.name}</span></button
            >
          {/each}
        {/if}
        <div class="sec">Drives</div>
        {#each roots.drives as d (d.path)}
          <button class="place drive" class:cur={d.path === path} title="{d.fs} · {fmtBytes(d.free)} free of {fmtBytes(d.total)}" onclick={() => nav(d.path)}>
            <HardDrive size={16} />
            <span class="dcol">
              <span class="ellipsis">{d.name || d.path}</span>
              {#if d.total}<span class="meter"><span style="width:{usedPct(d)}%" class:hot={usedPct(d) > 90}></span></span><span class="dim small">{fmtBytes(d.free)} free</span>{/if}
            </span>
          </button>
        {/each}
        {#if roots.recent.length}
          <div class="sec">Recent</div>
          {#each roots.recent.slice(0, 8) as r (r.path)}
            <button class="place" title={r.path} onclick={() => nav(r.path)}><Clock size={15} /><span class="ellipsis">{baseName(r.path) || r.path}</span></button>
          {/each}
        {/if}
      {:else}
        <div class="pad"><span class="spinner"></span></div>
      {/if}
    </aside>

    <section class="main">
      <div class="tools">
        {#if P.narrow}<button class="btn ghost icon" aria-label="Places" onclick={() => (drawer = !drawer)}><MenuIcon size={18} /></button>{/if}
        <button class="btn ghost icon" aria-label="Back" title="Back (Alt+←)" onclick={() => history.back()}><ArrowLeft size={18} /></button>
        {#if !P.narrow}<button class="btn ghost icon" aria-label="Forward" title="Forward (Alt+→)" onclick={() => history.forward()}><ArrowRight size={18} /></button>{/if}
        <button class="btn ghost icon" aria-label="Up" title="Up (Backspace)" disabled={crumbList.length < 2} onclick={up}><ArrowUp size={18} /></button>
        {#if editPath}
          <input class="input pathedit" bind:value={pathInput} onblur={commitPath} onkeydown={(e) => (e.key === 'Enter' ? commitPath() : e.key === 'Escape' ? (editPath = false) : null)} spellcheck="false" autocapitalize="off" />
        {:else}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="crumbs" bind:this={crumbsEl} title="Click empty space to type a path" onclick={(e) => e.target === e.currentTarget && startEditPath()}>
            {#each crumbList as c, i (c.path)}
              {#if i > 0 && !(i === 1 && c.path.startsWith('/') && crumbList[0].name === '/')}<span class="slash">›</span>{/if}
              <button class="crumb" class:last={i === crumbList.length - 1} onclick={() => nav(c.path)}>{c.name}</button>
            {/each}
          </div>
        {/if}
        <button class="btn ghost icon" aria-label={isFav ? 'Remove from favorites' : 'Add to favorites'} title={isFav ? 'Remove from favorites' : 'Add to favorites'} onclick={() => toggleFav()}>
          <Star size={17} fill={isFav ? 'currentColor' : 'none'} class={isFav ? 'fav' : ''} />
        </button>
        <button class="btn ghost icon" aria-label="Refresh" title="Refresh (F5)" onclick={reload}><RefreshCw size={17} class={loading ? 'spin' : ''} /></button>
      </div>

      {#if searchOpen}
        <form class="fsearch row" onsubmit={(e) => (e.preventDefault(), runSearch())}>
          <Search size={16} class="dim" />
          <input class="grow" bind:value={searchQ} placeholder="Search in {baseName(path) || path} (wildcards * ? allowed)" onkeydown={(e) => e.key === 'Escape' && closeSearch()} />
          <label class="row small"><input type="checkbox" bind:checked={searchContent} /> contents</label>
          <button class="btn sm" disabled={searching}>{#if searching}<span class="spinner sm"></span>{/if} Search</button>
          <button type="button" class="btn ghost icon sm" aria-label="Close search" onclick={closeSearch}><X size={16} /></button>
        </form>
      {/if}

      <div class="subtools">
        {#if selected.size}
          <button class="btn ghost sm icon" aria-label="Clear selection" onclick={clearSel}><X size={16} /></button>
          <b>{selected.size} selected</b>
          <span class="grow"></span>
          {#if selEntries.length === 1}<button class="btn ghost sm" onclick={() => rename(selEntries[0])}><Pencil size={15} /> <span class="lbl">Rename</span></button>{/if}
          <button class="btn ghost sm" onclick={downloadSel}><Download size={15} /> <span class="lbl">Download</span></button>
          <button class="btn ghost sm" onclick={() => setClip('copy', selEntries)}><Copy size={15} /> <span class="lbl">Copy</span></button>
          <button class="btn ghost sm" onclick={() => setClip('cut', selEntries)}><Scissors size={15} /> <span class="lbl">Cut</span></button>
          <button class="btn ghost sm danger" onclick={() => remove(selEntries)}><Trash2 size={15} /> <span class="lbl">Delete</span></button>
          <button class="btn ghost sm icon" aria-label="Select all" title="Select all" onclick={selectAll}><CheckSquare size={15} /></button>
        {:else}
          {#if results}
            <span class="dim small">{results.length} result{results.length === 1 ? '' : 's'}{truncated ? ' (stopped early, refine your search)' : ''}</span>
          {:else}
            <input class="input sm filter" placeholder="Filter" bind:value={filter} />
            <span class="dim small count">{shown.length} item{shown.length === 1 ? '' : 's'}</span>
          {/if}
          <span class="grow"></span>
          {#if clip}
            <button class="btn sm" onclick={() => paste()} title="Paste here (Ctrl+V)"><ClipboardPaste size={15} /> Paste {clip.paths.length}</button>
            <button class="btn ghost icon sm" aria-label="Clear clipboard" onclick={() => (clip = null)}><X size={14} /></button>
          {/if}
          <button class="btn ghost sm" onclick={sortMenu} title="Sort">{#if sortAsc}<ArrowUpNarrowWide size={15} />{:else}<ArrowDownNarrowWide size={15} />{/if} <span class="lbl">{{ name: 'Name', size: 'Size', mtime: 'Date', type: 'Type' }[sortKey]}</span></button>
          {#if !P.narrow}
            <button class="btn ghost sm" onclick={newFolder}><FolderPlus size={15} /> New folder</button>
            <button class="btn ghost sm" onclick={() => fileInput?.click()}><Upload size={15} /> Upload</button>
          {/if}
        {/if}
      </div>

      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="list v-{view}"
        class:drag={dragOver}
        bind:this={listEl}
        oncontextmenu={bgMenu}
        onclick={(e) => e.target === e.currentTarget && clearSel()}
        onkeydown={() => {}}
        ondragover={(e) => {
          if (e.dataTransfer?.types.includes('Files')) {
            e.preventDefault();
            dragOver = true;
          }
        }}
        ondragleave={(e) => e.target === e.currentTarget && (dragOver = false)}
        ondrop={onDrop}
      >
        {#if error}
          <div class="empty">
            <Ban size={36} />
            <p>{error}</p>
            {#if !elevated && /denied|permission/i.test(error)}<button class="btn" onclick={() => setElevated(true)}><ShieldAlert size={16} /> Open as admin</button>{/if}
          </div>
        {:else if loading && !entries.length}
          <div class="empty"><span class="spinner"></span></div>
        {:else if !shown.length}
          <div class="empty">
            <FolderOpen size={36} />
            <p>{results ? 'Nothing found.' : filter ? 'No matches.' : 'This folder is empty.'}</p>
            {#if !results && !filter}<p class="dim small">Drop files here to upload.</p>{/if}
          </div>
        {:else}
          {#if view === 'list' && !P.narrow}
            <div class="head">
              <button class="grow" onclick={() => (sortKey === 'name' ? (sortAsc = !sortAsc) : ((sortKey = 'name'), (sortAsc = true)))}>Name</button>
              <button class="c-date" onclick={() => (sortKey === 'mtime' ? (sortAsc = !sortAsc) : ((sortKey = 'mtime'), (sortAsc = false)))}>Modified</button>
              <button class="c-type" onclick={() => (sortKey === 'type' ? (sortAsc = !sortAsc) : ((sortKey = 'type'), (sortAsc = true)))}>Type</button>
              <button class="c-size r" onclick={() => (sortKey === 'size' ? (sortAsc = !sortAsc) : ((sortKey = 'size'), (sortAsc = false)))}>Size</button>
            </div>
          {/if}
          {#each shown as e, i (e.path)}
            {@const Icon = iconFor(e)}
            <button
              class="item"
              class:sel={selected.has(e.path)}
              class:cut={clip?.mode === 'cut' && clip.paths.includes(e.path)}
              class:hid={e.hidden}
              data-i={i}
              title={results ? e.path : e.name}
              draggable="false"
              onclick={(ev) => {
                if (lpFired) return void (lpFired = false);
                clickEntry(ev, e, i);
              }}
              ondblclick={() => !isTouch() && open(e)}
              oncontextmenu={(ev) => entryMenu(ev, e, i)}
              ontouchstart={() => touchStart(e, i)}
              ontouchend={touchEnd}
              ontouchmove={touchEnd}
            >
              {#if selectMode}
                <span class="chk">{#if selected.has(e.path)}<CheckSquare size={18} />{:else}<Square size={18} />{/if}</span>
              {/if}
              <span class="ic" style="color:{iconColor(e)}">
                {#if view === 'grid' && thumbable(e.ext) && e.size < 64 * 1024 * 1024}
                  <img loading="lazy" alt="" src="/api/fs/thumb{qs({ path: e.path, size: 192, elevated: elevated ? 'true' : undefined })}" onerror={(ev) => ((ev.currentTarget as HTMLImageElement).style.display = 'none')} />
                {/if}
                <Icon size={view === 'grid' ? 40 : 20} strokeWidth={1.6} />
                {#if e.kind === 'shortcut' || e.kind === 'symlink'}<span class="lnk"><Link size={10} /></span>{/if}
              </span>
              <span class="nm">
                <span class="ellipsis">{e.name}</span>
                {#if view === 'list' && (P.narrow || results)}
                  <span class="dim small ellipsis">{results ? e.path : `${fmtDate(e.mtime)}${isDirLike(e) ? '' : ' · ' + fmtBytes(e.size)}`}</span>
                {/if}
              </span>
              {#if view === 'list' && !P.narrow && !results}
                <span class="dim small c-date">{fmtDate(e.mtime)}</span>
                <span class="dim small ellipsis c-type">{isDirLike(e) ? 'Folder' : e.kind === 'shortcut' ? 'Shortcut' : e.ext ? e.ext.toUpperCase() : 'File'}</span>
                <span class="dim small r c-size">{isDirLike(e) ? '' : fmtBytes(e.size)}</span>
              {/if}
              {#if isTouch() && !selectMode && view === 'list'}
                <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
                <span class="more" role="button" tabindex="-1" aria-label="Actions" onclick={(ev) => (ev.stopPropagation(), entryMenu(ev, e, i))}><MoreVertical size={18} /></span>
              {/if}
            </button>
          {/each}
        {/if}
        {#if dragOver}<div class="dropzone"><Upload size={32} /> Drop to upload to {baseName(path) || path}</div>{/if}
      </div>

      {#if jobs.length}
        <div class="jobs">
          {#each jobs as j (j.id)}
            <div class="job">
              <div class="row">
                <span class="grow ellipsis small">
                  <b>{j.kind === 'move' ? 'Moving' : 'Copying'}</b>
                  {j.files_total ? `${j.files_done}/${j.files_total} files` : ''} → {baseName(j.dest)}
                  {#if j.current}<span class="dim"> · {baseName(j.current)}</span>{/if}
                  {#if j.status !== 'running'}<span class="dim"> · {j.status}</span>{/if}
                </span>
                <span class="small dim">{j.total ? `${fmtBytes(j.done)} / ${fmtBytes(j.total)}` : ''}</span>
                {#if j.status === 'running'}<button class="btn ghost icon sm" aria-label="Cancel" onclick={() => cancelJob(j.id)}><X size={14} /></button>{:else}<button class="btn ghost icon sm" aria-label="Dismiss" onclick={() => (jobs = jobs.filter((x) => x.id !== j.id))}><X size={14} /></button>{/if}
              </div>
              <div class="bar"><span style="width:{j.status === 'done' ? 100 : pct(j)}%" class:err={j.status === 'error'}></span></div>
            </div>
          {/each}
        </div>
      {/if}

      {#if P.narrow && !selected.size && !results}
        <button class="fab" aria-label="Upload or create" onclick={(e) => openMenu({ x: innerWidth - 220, y: innerHeight - 260 }, [
          { label: 'Upload files', icon: Upload, run: () => fileInput?.click() },
          { label: 'Upload folder', icon: FolderUp, run: () => folderInput?.click() },
          { label: 'New folder', icon: FolderPlus, run: newFolder },
          { label: 'New file', icon: FilePlus, run: newFile },
        ])}><Upload size={22} /></button>
      {/if}
    </section>
  </div>
</div>

{#if preview}
  <Preview entry={preview} siblings={shown} {elevated} onclose={() => (preview = null)} onopenpc={openOnPc} />
{/if}

<style>
  .files {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    position: relative;
  }
  aside {
    width: 232px;
    flex: none;
    overflow-y: auto;
    border-right: 1px solid var(--line);
    background: var(--bg-2);
    padding: 8px 8px calc(12px + var(--safe-bottom));
  }
  aside.narrow {
    position: absolute;
    z-index: 30;
    top: 0;
    bottom: 0;
    left: 0;
    width: min(290px, 84vw);
    transform: translateX(-105%);
    transition: transform 0.2s ease;
    box-shadow: var(--shadow);
  }
  aside.narrow.open {
    transform: none;
  }
  .scrim {
    position: absolute;
    inset: 0;
    z-index: 29;
    background: rgba(0, 0, 0, 0.35);
    border: 0;
  }
  .sec {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--fg-3);
    padding: 12px 8px 4px;
    font-weight: 600;
  }
  .place {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    min-height: 36px;
    padding: 4px 8px;
    border: 0;
    border-radius: 8px;
    background: none;
    color: var(--fg-2);
    text-align: left;
    cursor: pointer;
    font: inherit;
    font-size: 13.5px;
  }

  .place:hover {
    background: var(--bg-3);
  }
  .place.cur {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    color: var(--fg);
  }
  .place :global(.fav) {
    color: #e7b43e;
  }
  .dcol {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
    flex: 1;
  }
  .drive {
    padding: 6px 8px;
  }
  .meter {
    height: 4px;
    border-radius: 2px;
    background: var(--bg-4, var(--line));
    overflow: hidden;
  }
  .meter span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .meter span.hot {
    background: var(--danger);
  }
  .main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    position: relative;
  }
  .tools {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 6px 8px;
    border-bottom: 1px solid var(--line);
  }
  .crumbs {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    overflow-x: auto;
    scrollbar-width: none;
    height: 34px;
    padding: 0 6px;
    margin: 0 4px;
    border-radius: 8px;
    background: var(--bg-3);
    cursor: text;
  }
  .crumbs::-webkit-scrollbar {
    display: none;
  }
  .crumb {
    flex: none;
    border: 0;
    background: none;
    color: var(--fg-2);
    padding: 4px 6px;
    border-radius: 6px;
    cursor: pointer;
    font: inherit;
    font-size: 13.5px;
    white-space: nowrap;
  }
  .crumb:hover {
    background: var(--bg-4, var(--line));
    color: var(--fg);
  }
  .crumb.last {
    color: var(--fg);
    font-weight: 600;
  }
  .slash {
    flex: none;
    color: var(--fg-3);
  }
  .pathedit {
    flex: 1;
    margin: 0 4px;
    height: 34px;
    font-family: var(--mono);
    font-size: 13px;
  }
  .fsearch {
    gap: 8px;
    padding: 6px 12px;
    border-bottom: 1px solid var(--line);
    background: var(--bg-2);
  }
  .fsearch input:not([type]) {
    border: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    outline: none;
    min-width: 0;
    height: 32px;
  }
  .subtools {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 4px 8px;
    min-height: 42px;
    border-bottom: 1px solid var(--line);
  }
  .filter {
    width: 160px;
  }
  .count {
    margin-left: 6px;
  }
  .list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    position: relative;
    padding: 4px 6px calc(90px + var(--safe-bottom));
    outline: none;
  }
  .list.drag {
    background: color-mix(in srgb, var(--accent) 6%, transparent);
  }
  .head,
  .list.v-list .item {
    display: flex;
    gap: 12px;
    align-items: center;
  }
  .c-date {
    flex: none;
    width: 130px;
  }
  .c-type {
    flex: none;
    width: 80px;
  }
  .c-size {
    flex: none;
    width: 80px;
  }
  .head {
    position: sticky;
    top: -4px;
    z-index: 2;
    background: var(--bg);
    padding: 6px 10px;
    border-bottom: 1px solid var(--line);
    margin-bottom: 2px;
  }
  .head button {
    border: 0;
    background: none;
    color: var(--fg-3);
    font: inherit;
    font-size: 12px;
    text-align: left;
    cursor: pointer;
    padding: 0;
  }
  .r {
    text-align: right !important;
  }
  .item {
    position: relative;
    width: 100%;
    border: 0;
    border-radius: 8px;
    background: none;
    color: var(--fg);
    font: inherit;
    text-align: left;
    cursor: default;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
  .list.v-list .item {
    padding: 0 10px;
    min-height: 38px;
  }
  .list.v-list .nm {
    flex: 1;
  }
  .list.v-list .more,
  .list.v-list .chk {
    margin: 0 -6px;
  }
  .item:hover {
    background: var(--bg-3);
  }
  .item.sel {
    background: color-mix(in srgb, var(--accent) 20%, transparent);
  }
  .item.cut,
  .item.hid {
    opacity: 0.55;
  }
  .nm {
    display: flex;
    flex-direction: column;
    min-width: 0;
    gap: 1px;
    font-size: 14px;
  }
  .ic {
    position: relative;
    display: grid;
    place-items: center;
  }
  .lnk {
    position: absolute;
    right: -4px;
    bottom: -3px;
    background: var(--bg);
    border-radius: 3px;
    color: var(--fg-2);
    line-height: 0;
    padding: 1px;
  }
  .more,
  .chk {
    display: grid;
    place-items: center;
    width: 32px;
    height: 36px;
    color: var(--fg-3);
  }
  .list.v-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(112px, 1fr));
    gap: 6px;
    align-content: start;
    padding-top: 8px;
  }
  .list.v-grid .item {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: 10px 6px 8px;
  }
  .list.v-grid .ic {
    width: 84px;
    height: 72px;
  }
  .list.v-grid .ic img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    border-radius: 6px;
    z-index: 1;
    background: var(--bg-3);
  }
  .list.v-grid .nm {
    width: 100%;
    text-align: center;
    font-size: 12.5px;
  }
  .list.v-grid .nm .ellipsis {
    white-space: normal;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    word-break: break-word;
  }
  .list.v-grid .chk {
    position: absolute;
    top: 2px;
    left: 2px;
    z-index: 2;
    height: 28px;
  }
  .empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: 60px 20px;
    color: var(--fg-3);
    text-align: center;
    grid-column: 1 / -1;
  }
  .dropzone {
    position: absolute;
    inset: 10px;
    border: 2px dashed var(--accent);
    border-radius: 14px;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    color: var(--accent);
    font-weight: 600;
    pointer-events: none;
    background: color-mix(in srgb, var(--bg) 70%, transparent);
  }
  .jobs {
    border-top: 1px solid var(--line);
    padding: 6px 12px calc(6px + var(--safe-bottom));
    background: var(--bg-2);
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-height: 30%;
    overflow-y: auto;
  }
  .bar {
    height: 4px;
    border-radius: 2px;
    background: var(--bg-3);
    overflow: hidden;
    margin-top: 3px;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.3s;
  }
  .bar span.err {
    background: var(--danger);
  }
  .fab {
    position: absolute;
    right: calc(18px + var(--safe-right));
    bottom: calc(18px + var(--safe-bottom));
    width: 56px;
    height: 56px;
    border-radius: 18px;
    border: 0;
    background: var(--accent);
    color: #fff;
    display: grid;
    place-items: center;
    box-shadow: var(--shadow);
    cursor: pointer;
    z-index: 5;
  }
  .on {
    color: var(--accent);
  }
  .danger {
    color: var(--danger);
  }
  .badge.danger {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  :global(.spin) {
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @container pane (max-width: 720px) {
    .list.v-list .item {
      min-height: 56px;
    }
    .lbl {
      display: none;
    }
    .filter {
      width: 120px;
    }
  }
</style>
