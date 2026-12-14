<script lang="ts">
  import { onMount, onDestroy, tick } from 'svelte';
  import { Terminal } from '@xterm/xterm';
  import { FitAddon } from '@xterm/addon-fit';
  import { SearchAddon } from '@xterm/addon-search';
  import { WebLinksAddon } from '@xterm/addon-web-links';
  import { Unicode11Addon } from '@xterm/addon-unicode11';
  import '@xterm/xterm/css/xterm.css';
  import AppBar from '../components/AppBar.svelte';
  import { get, post, del, req, qs, wsUrl } from '../lib/api';
  import { app, toastError, isTouch, toast } from '../lib/state.svelte';
  import { pane } from '../lib/pane.svelte';
  import { findPaths } from './termlinks';
  import { remember, forget } from '../lib/recent.svelte';
  import { openMenu } from '../lib/menu.svelte';
  import { promptDialog } from '../lib/dialog.svelte';
  import { builtinApps } from '../lib/apps';
  import { Plus, X, Search, ClipboardPaste, Copy, ShieldAlert, ChevronDown, ZoomIn, ZoomOut, Keyboard, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, MoreVertical, Columns2, Rows2, Square, Check } from '@lucide/svelte';

  const P = pane();
  const { route, go, replaceRoute } = P;

  interface Info {
    id: string;
    profile: string;
    title: string;
    run_as: string;
    created: number;
    attached: number;
    exited: number | null;
  }
  interface Profile {
    id: string;
    name: string;
    command: string;
    icon: string;
  }
  interface Tab {
    info: Info;
    term: Terminal;
    fit: FitAddon;
    search: SearchAddon;
    ws: WebSocket | null;
    el: HTMLDivElement;
    exited: boolean;
    retry: number;
    closing: boolean;
  }

  const meta = builtinApps.find((a) => a.id === 'terminal')!;
  let tabs = $state<Tab[]>([]);
  let activeId = $state('');
  let profiles = $state<Profile[]>([]);
  let host: HTMLDivElement | undefined = $state();
  let searchOpen = $state(false);
  let searchText = $state('');
  let fontSize = $state(Number(localStorage.getItem('ls.term.font')) || (isTouch() ? 13 : 14));
  let ctrlSticky = $state(false);
  let altSticky = $state(false);
  let showKeys = $state(isTouch());
  const active = $derived(tabs.find((t) => t.info.id === activeId));
  /** Two terminals side by side (row) or stacked (column); shown while either is active. */
  let split = $state<{ a: string; b: string; dir: 'row' | 'column' } | null>(null);
  let copyOnSelect = $state(localStorage.getItem('ls.term.copysel') === '1');
  const inSplit = (id: string) => !!split && (split.a === id || split.b === id);

  const theme = {
    background: '#0b0d12',
    foreground: '#e3e6ee',
    cursor: '#e3e6ee',
    selectionBackground: '#3a4a7a',
    black: '#1b1e27', red: '#f2555a', green: '#3ccf8e', yellow: '#f2c14a', blue: '#5b8cfa', magenta: '#b07cf5', cyan: '#3ec5d9', white: '#d5d9e3',
    brightBlack: '#5a6070', brightRed: '#ff7a7e', brightGreen: '#6ee7ad', brightYellow: '#ffd76b', brightBlue: '#82a7ff', brightMagenta: '#c9a2ff', brightCyan: '#79e0ef', brightWhite: '#ffffff',
  };

  function makeTab(info: Info): Tab {
    const el = document.createElement('div');
    el.className = 'tpane';
    const term = new Terminal({
      fontFamily: "'Cascadia Mono', 'JetBrains Mono', 'SF Mono', Menlo, Consolas, 'DejaVu Sans Mono', monospace",
      fontSize,
      cursorBlink: true,
      allowProposedApi: true,
      scrollback: 10000,
      theme,
      macOptionIsMeta: true,
      rightClickSelectsWord: true,
    });
    const fit = new FitAddon();
    const search = new SearchAddon();
    term.loadAddon(fit);
    term.loadAddon(search);
    term.loadAddon(new WebLinksAddon());
    const u = new Unicode11Addon();
    term.loadAddon(u);
    term.unicode.activeVersion = '11';
    const tab: Tab = { info, term, fit, search, ws: null, el, exited: !!info.exited, retry: 0, closing: false };
    // file paths in the output open in Files or Editor (Ctrl/Cmd+click; a tap on phones)
    term.registerLinkProvider({
      provideLinks(y, cb) {
        const line = term.buffer.active.getLine(y - 1)?.translateToString(true) ?? '';
        const found = findPaths(line);
        cb(
          found.length
            ? found.map((m) => ({
                range: { start: { x: m.start + 1, y }, end: { x: m.end, y } },
                text: m.path,
                decorations: { underline: true, pointerCursor: true },
                activate: (e: MouseEvent) => {
                  if (e.ctrlKey || e.metaKey || isTouch()) openPath(m.path);
                },
              }))
            : undefined,
        );
      },
    });
    term.onSelectionChange(() => {
      if (copyOnSelect && term.hasSelection()) navigator.clipboard?.writeText(term.getSelection()).catch(() => {});
    });
    // in a split, the pane you type in is the active tab
    el.addEventListener('focusin', () => {
      if (activeId !== info.id && tabs.includes(tab)) {
        activeId = info.id;
        replaceRoute('terminal', [info.id]);
      }
    });
    term.onData((d) => {
      if (ctrlSticky && d.length === 1) {
        const c = d.toUpperCase().charCodeAt(0);
        if (c >= 64 && c <= 95) d = String.fromCharCode(c - 64);
        ctrlSticky = false;
      }
      if (altSticky) {
        d = '\x1b' + d;
        altSticky = false;
      }
      sendInput(tab, d);
    });
    term.onResize(({ cols, rows }) => tab.ws?.readyState === 1 && tab.ws.send(JSON.stringify({ t: 'resize', cols, rows })));
    term.onTitleChange((t) => {
      tab.info.title = t;
      tabs = [...tabs];
    });
    term.attachCustomKeyEventHandler((e) => {
      // Ctrl+Shift+C/V copy/paste, Ctrl+Shift+F search, Ctrl +/- zoom
      if (e.type !== 'keydown') return true;
      if (e.ctrlKey && e.shiftKey && e.code === 'KeyC') {
        copySel();
        return false;
      }
      if (e.ctrlKey && e.shiftKey && e.code === 'KeyV') {
        paste();
        return false;
      }
      if (e.ctrlKey && e.shiftKey && e.code === 'KeyF') {
        searchOpen = true;
        return false;
      }
      if (e.ctrlKey && (e.key === '=' || e.key === '+')) {
        zoom(1);
        return false;
      }
      if (e.ctrlKey && e.key === '-') {
        zoom(-1);
        return false;
      }
      return true;
    });
    return tab;
  }

  function sendInput(tab: Tab, d: string) {
    if (tab.ws?.readyState === 1) tab.ws.send(JSON.stringify({ t: 'input', d }));
  }

  function connect(tab: Tab) {
    const ws = new WebSocket(wsUrl(`/api/term/${encodeURIComponent(tab.info.id)}/ws`));
    ws.binaryType = 'arraybuffer';
    tab.ws = ws;
    let first = true;
    ws.onopen = () => {
      tab.retry = 0;
      ws.send(JSON.stringify({ t: 'resize', cols: tab.term.cols, rows: tab.term.rows }));
    };
    ws.onmessage = (m) => {
      if (typeof m.data === 'string') {
        const v = JSON.parse(m.data);
        if (v.t === 'exit') {
          tab.exited = true;
          tab.term.write(`\r\n\x1b[2m[process exited${v.code !== null && v.code !== undefined ? ` with code ${v.code}` : ''} — press Enter to close]\x1b[0m\r\n`);
          tabs = [...tabs];
        }
        return;
      }
      if (first) {
        // replayed scrollback: start clean
        tab.term.reset();
        first = false;
      }
      tab.term.write(new Uint8Array(m.data));
    };
    ws.onclose = () => {
      if (tab.ws !== ws || tab.closing || tab.exited) return;
      tab.ws = null;
      const delay = Math.min(8000, 500 * 2 ** tab.retry++);
      setTimeout(() => !tab.closing && connect(tab), delay);
    };
  }

  async function openPath(p: string) {
    try {
      const e = await get<{ kind: string; target_dir: boolean }>(`/api/fs/stat${qs({ path: p })}`);
      if (e.kind === 'dir' || e.target_dir) go('files', [], { path: p });
      else go('editor', [], { path: p });
    } catch (e) {
      toastError(e, `Can't open ${p}`);
    }
  }

  function visibleTabs(): Tab[] {
    if (split && inSplit(activeId)) return tabs.filter((t) => inSplit(t.info.id));
    return active ? [active] : [];
  }

  function mount(tab: Tab) {
    if (!host) return;
    const show = split && inSplit(tab.info.id) ? tabs.filter((t) => inSplit(t.info.id)) : [tab];
    for (const t of show) open(t);
    host.classList.toggle('split', show.length > 1);
    host.style.flexDirection = show.length > 1 ? split!.dir : '';
    for (const t of tabs) {
      t.el.style.display = show.includes(t) ? '' : 'none';
      t.el.style.order = split && t.info.id === split.b ? '1' : '0';
    }
    requestAnimationFrame(() => {
      for (const t of show) t.fit.fit();
      tab.term.focus();
    });
  }

  function open(tab: Tab) {
    if (!host) return;
    if (!tab.el.isConnected) {
      host.appendChild(tab.el);
      tab.term.open(tab.el);
      // GPU renderer on desktops; phones keep the DOM renderer, which is light at phone
      // sizes, lets the OS select text natively, and avoids mobile WebGL glitches.
      if (!matchMedia('(pointer: coarse)').matches) try {
        import('@xterm/addon-webgl').then(({ WebglAddon }) => {
          try {
            const w = new WebglAddon();
            w.onContextLoss(() => w.dispose());
            tab.term.loadAddon(w);
          } catch {
            /* canvas fallback */
          }
        });
      } catch {
        /* ignore */
      }
      tab.term.onKey(({ domEvent }) => {
        if (tab.exited && domEvent.key === 'Enter') closeTab(tab.info.id, true);
      });
    }
  }

  async function select(id: string) {
    activeId = id;
    await tick();
    const t = tabs.find((x) => x.info.id === id);
    if (t) {
      mount(t);
      remember('terminal', id, t.info.title || profiles.find((p) => p.id === t.info.profile)?.name || t.info.profile, 'Terminal session');
    }
    replaceRoute('terminal', [id]);
  }

  async function newTab(profile?: string, run_as = 'user', splitDir?: 'row' | 'column') {
    try {
      const size = active ? { cols: active.term.cols, rows: active.term.rows } : { cols: 100, rows: 30 };
      const info: Info = await post('/api/term', { profile, run_as, ...size, cwd: route.query.get('cwd') ?? undefined });
      const t = makeTab(info);
      tabs = [...tabs, t];
      connect(t);
      if (splitDir && activeId) split = { a: activeId, b: info.id, dir: splitDir };
      await select(info.id);
    } catch (e) {
      toastError(e, "Couldn't open a terminal");
    }
  }

  async function closeTab(id: string, already = false) {
    const t = tabs.find((x) => x.info.id === id);
    if (!t) return;
    t.closing = true;
    t.ws?.close();
    forget('terminal', id);
    if (inSplit(id)) split = null;
    if (!already || t.exited) await del(`/api/term/${encodeURIComponent(id)}`).catch(() => {});
    t.term.dispose();
    t.el.remove();
    const i = tabs.indexOf(t);
    tabs = tabs.filter((x) => x !== t);
    if (activeId === id) {
      const n = tabs[Math.max(0, i - 1)];
      if (n) select(n.info.id);
      else {
        activeId = '';
        replaceRoute('terminal');
      }
    }
  }

  function profileMenu(e: MouseEvent) {
    const items: any[] = profiles.map((p) => ({ label: p.name, hint: p.id === profiles[0]?.id ? 'default' : '', run: () => newTab(p.id) }));
    if (app.summary?.caps.run_as_elevated || app.summary?.caps.run_as_system) items.push({ sep: true });
    if (app.summary?.caps.run_as_elevated) items.push({ label: 'As administrator…', icon: ShieldAlert, run: () => newTab(undefined, 'elevated') });
    if (app.summary?.caps.run_as_system) items.push({ label: app.summary.caps.os === 'windows' ? 'As SYSTEM…' : 'As root…', icon: ShieldAlert, danger: true, run: () => newTab(undefined, 'system') });
    openMenu(e, items);
  }

  async function rename(t: Tab) {
    const name = await promptDialog('Rename tab', t.info.title || t.info.profile);
    if (name === null) return;
    t.info.title = name;
    tabs = [...tabs];
    req(`/api/term/${encodeURIComponent(t.info.id)}`, { method: 'PATCH', body: { title: name } }).catch(() => {});
  }

  async function copySel() {
    const s = active?.term.getSelection();
    if (!s) return;
    try {
      await navigator.clipboard.writeText(s);
      toast('ok', 'Copied', undefined, undefined, 1200);
    } catch (e) {
      toastError(e);
    }
  }
  async function paste() {
    try {
      const t = await navigator.clipboard.readText();
      if (active && t) active.term.paste(t);
    } catch (e) {
      toastError(e, "Couldn't read the clipboard");
    }
    active?.term.focus();
  }
  function zoom(d: number) {
    setFont(fontSize + d);
  }
  function setFont(n: number) {
    n = Math.min(28, Math.max(9, Math.round(n)));
    if (n === fontSize) return;
    fontSize = n;
    localStorage.setItem('ls.term.font', String(fontSize));
    for (const t of tabs) {
      t.term.options.fontSize = fontSize;
      if (t.el.style.display !== 'none') t.fit.fit();
    }
  }

  // pinch with two fingers to change the text size
  let pinch: { d: number; size: number } | null = null;
  const touchDist = (e: TouchEvent) => Math.hypot(e.touches[0].clientX - e.touches[1].clientX, e.touches[0].clientY - e.touches[1].clientY);
  function onTouchStart(e: TouchEvent) {
    pinch = e.touches.length === 2 ? { d: touchDist(e), size: fontSize } : null;
  }
  function onTouchMove(e: TouchEvent) {
    if (!pinch || e.touches.length !== 2) return;
    e.preventDefault();
    setFont(pinch.size * (touchDist(e) / pinch.d));
  }

  function unsplit() {
    split = null;
    if (active) mount(active);
  }
  function moreMenu(e: MouseEvent) {
    const items: any[] = [];
    if (split && inSplit(activeId)) items.push({ label: 'Close split view', icon: Square, run: unsplit });
    else if (active) {
      items.push({ label: 'Split right', icon: Columns2, run: () => newTab(active!.info.profile, active!.info.run_as, 'row') });
      items.push({ label: 'Split down', icon: Rows2, run: () => newTab(active!.info.profile, active!.info.run_as, 'column') });
    }
    items.push({ sep: true });
    items.push({
      label: 'Copy on select',
      icon: copyOnSelect ? Check : undefined,
      run: () => {
        copyOnSelect = !copyOnSelect;
        localStorage.setItem('ls.term.copysel', copyOnSelect ? '1' : '0');
      },
    });
    items.push({ label: 'Larger text', icon: ZoomIn, run: () => zoom(1) });
    items.push({ label: 'Smaller text', icon: ZoomOut, run: () => zoom(-1) });
    openMenu(e, items);
  }
  function doSearch(next = true) {
    if (!active || !searchText) return;
    const opts = { decorations: { matchOverviewRuler: '#f2c14a', activeMatchColorOverviewRuler: '#ff7a00', matchBackground: '#5a4a10', activeMatchBackground: '#a06000' } };
    if (next) active.search.findNext(searchText, opts);
    else active.search.findPrevious(searchText, opts);
  }

  function key(seq: string) {
    if (!active) return;
    sendInput(active, seq);
    active.term.focus();
  }
  const keys: [string, any, string][] = [
    ['Esc', null, '\x1b'],
    ['Tab', null, '\t'],
    ['', ArrowUp, '\x1b[A'],
    ['', ArrowDown, '\x1b[B'],
    ['', ArrowLeft, '\x1b[D'],
    ['', ArrowRight, '\x1b[C'],
    ['|', null, '|'],
    ['~', null, '~'],
    ['/', null, '/'],
    ['-', null, '-'],
    ['Home', null, '\x1b[H'],
    ['End', null, '\x1b[F'],
    ['PgUp', null, '\x1b[5~'],
    ['PgDn', null, '\x1b[6~'],
    ['^C', null, '\x03'],
    ['^D', null, '\x04'],
    ['^Z', null, '\x1a'],
    ['^L', null, '\x0c'],
  ];

  let ro: ResizeObserver;
  onMount(async () => {
    ro = new ResizeObserver(() => visibleTabs().forEach((t) => t.fit.fit()));
    ro.observe(host!);
    host!.addEventListener('touchstart', onTouchStart, { passive: true });
    host!.addEventListener('touchmove', onTouchMove, { passive: false });
    try {
      const [p, list]: [Profile[], Info[]] = await Promise.all([get('/api/term/profiles'), get('/api/term')]);
      profiles = p;
      for (const info of list) {
        const t = makeTab(info);
        tabs.push(t);
        connect(t);
      }
      tabs = [...tabs];
      const want = route.path[0];
      if (want && tabs.some((t) => t.info.id === want)) await select(want);
      else if (tabs.length && !route.query.get('new')) await select(tabs[tabs.length - 1].info.id);
      else await newTab(route.query.get('profile') ?? undefined);
    } catch (e) {
      toastError(e, "Couldn't load terminals");
    }
  });
  onDestroy(() => {
    ro?.disconnect();
    for (const t of tabs) {
      t.closing = true;
      t.ws?.close();
      t.term.dispose();
    }
  });
</script>

<div class="termapp">
  <AppBar title="Terminal" icon={meta.icon} color={meta.color}>
    <button class="btn ghost icon" title="Search (Ctrl+Shift+F)" aria-label="Search" onclick={() => (searchOpen = !searchOpen)}><Search size={18} /></button>
    <button class="btn ghost icon" title="Copy selection" aria-label="Copy" onclick={copySel}><Copy size={18} /></button>
    <button class="btn ghost icon" title="Paste" aria-label="Paste" onclick={paste}><ClipboardPaste size={18} /></button>
    <button class="btn ghost icon hide-narrow" title="Smaller text" aria-label="Smaller text" onclick={() => zoom(-1)}><ZoomOut size={18} /></button>
    <button class="btn ghost icon hide-narrow" title="Larger text" aria-label="Larger text" onclick={() => zoom(1)}><ZoomIn size={18} /></button>
    <button class="btn ghost icon" title="Extra keys" aria-label="Extra keys" class:on={showKeys} onclick={() => (showKeys = !showKeys)}><Keyboard size={18} /></button>
    <button class="btn ghost icon" title="More" aria-label="More terminal options" onclick={moreMenu}><MoreVertical size={18} /></button>
  </AppBar>
  <div class="tabs" role="tablist">
    {#each tabs as t (t.info.id)}
      <div class="tab" class:on={t.info.id === activeId} class:paired={inSplit(t.info.id) && t.info.id !== activeId && inSplit(activeId)} class:dead={t.exited} role="tab" tabindex="0" aria-selected={t.info.id === activeId} onclick={() => select(t.info.id)} ondblclick={() => rename(t)} onkeydown={(e) => e.key === 'Enter' && select(t.info.id)}>
        {#if t.info.run_as !== 'user'}<ShieldAlert size={13} color="var(--warn)" />{/if}
        <span class="ellipsis">{t.info.title || profiles.find((p) => p.id === t.info.profile)?.name || t.info.profile}</span>
        <button class="x" aria-label="Close tab" onclick={(e) => { e.stopPropagation(); closeTab(t.info.id); }}><X size={13} /></button>
      </div>
    {/each}
    <div class="newbtn">
      <button class="btn ghost sm icon" aria-label="New terminal" title="New terminal" onclick={() => newTab()}><Plus size={16} /></button>
      <button class="btn ghost sm icon" aria-label="Choose shell" title="Choose shell" onclick={profileMenu}><ChevronDown size={15} /></button>
    </div>
  </div>
  {#if searchOpen}
    <form class="search row" onsubmit={(e) => { e.preventDefault(); doSearch(true); }}>
      <input class="input" placeholder="Find in terminal" bind:value={searchText} oninput={() => doSearch(true)} />
      <button type="button" class="btn sm" onclick={() => doSearch(false)}>Prev</button>
      <button class="btn sm">Next</button>
      <button type="button" class="btn ghost icon sm" aria-label="Close search" onclick={() => { searchOpen = false; active?.search.clearDecorations(); active?.term.focus(); }}><X size={15} /></button>
    </form>
  {/if}
  <div class="host" bind:this={host}>
    {#if !tabs.length}
      <div class="empty">
        <div>No terminals open.</div>
        <button class="btn primary" onclick={() => newTab()}><Plus size={16} /> New terminal</button>
      </div>
    {/if}
  </div>
  {#if showKeys}
    <div class="keys">
      <button class="k" class:on={ctrlSticky} onpointerdown={(e) => e.preventDefault()} onclick={() => { ctrlSticky = !ctrlSticky; active?.term.focus(); }}>Ctrl</button>
      <button class="k" class:on={altSticky} onpointerdown={(e) => e.preventDefault()} onclick={() => { altSticky = !altSticky; active?.term.focus(); }}>Alt</button>
      {#each keys as [label, Icon, seq]}
        <button class="k" onpointerdown={(e) => e.preventDefault()} onclick={() => key(seq)} aria-label={label || seq}>{#if Icon}<Icon size={16} />{:else}{label}{/if}</button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .termapp {
    height: 100%;
    display: flex;
    flex-direction: column;
    background: #0b0d12;
  }
  .tabs {
    flex: none;
    display: flex;
    align-items: stretch;
    gap: 2px;
    height: 36px;
    padding: 0 6px;
    overflow-x: auto;
    background: var(--bg-2);
    border-bottom: 1px solid var(--line);
    scrollbar-width: none;
  }
  .tab {
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 220px;
    padding: 0 6px 0 12px;
    margin-top: 4px;
    border-radius: 8px 8px 0 0;
    font-size: 13px;
    color: var(--fg-2);
    cursor: pointer;
    user-select: none;
  }
  .tab:hover {
    background: var(--bg-3);
  }
  .tab.on {
    background: #0b0d12;
    color: #e3e6ee;
  }
  .tab.paired {
    box-shadow: inset 0 -2px 0 color-mix(in srgb, var(--accent) 50%, transparent);
  }
    .tab.dead span {
    text-decoration: line-through;
    opacity: 0.6;
  }
  .x {
    width: 20px;
    height: 20px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 5px;
    background: none;
    cursor: pointer;
    color: inherit;
    opacity: 0.6;
  }
  .x:hover {
    opacity: 1;
    background: rgba(255, 255, 255, 0.1);
  }
  .newbtn {
    display: flex;
    align-items: center;
    margin-left: 4px;
  }
  .search {
    flex: none;
    padding: 6px 8px;
    background: var(--bg-2);
    border-bottom: 1px solid var(--line);
  }
  .search .input {
    height: 32px;
  }
  .host {
    position: relative;
    flex: 1;
    min-height: 0;
    padding: 6px 0 0 8px;
  }
  .host :global(.tpane) {
    position: absolute;
    inset: 6px 0 0 8px;
  }
  .host:global(.split) {
    display: flex;
    gap: 0;
    padding: 0;
  }
  .host:global(.split) :global(.tpane) {
    position: relative;
    inset: auto;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
    padding: 6px 0 0 8px;
  }
  .host:global(.split) :global(.tpane[style*='order: 1']) {
    border-left: 1px solid #262b38;
  }
  .host:global(.split[style*='column']) :global(.tpane[style*='order: 1']) {
    border-left: 0;
    border-top: 1px solid #262b38;
  }
  .host:global(.split) :global(.tpane:focus-within) {
    box-shadow: inset 0 2px 0 var(--accent);
  }
  .host :global(.xterm) {
    height: 100%;
  }
  .host :global(.xterm-viewport) {
    background: transparent !important;
  }
  .empty {
    height: 100%;
    color: #9aa1b2;
  }
  .keys {
    flex: none;
    display: flex;
    gap: 5px;
    padding: 6px 8px calc(6px + var(--safe-bottom));
    overflow-x: auto;
    background: var(--bg-2);
    border-top: 1px solid var(--line);
    scrollbar-width: none;
  }
  .k {
    flex: none;
    min-width: 40px;
    height: 36px;
    padding: 0 9px;
    display: grid;
    place-items: center;
    border: 1px solid var(--line-2);
    border-bottom-width: 2px;
    border-radius: 8px;
    background: var(--bg-3);
    font: 500 13px var(--mono);
    cursor: pointer;
  }
  .k.on {
    background: var(--accent);
    color: var(--accent-fg);
    border-color: var(--accent);
  }
  .btn.on {
    color: var(--accent);
  }
  @container pane (max-width: 560px) {
    .hide-narrow {
      display: none;
    }
  }
</style>
