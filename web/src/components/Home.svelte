<script lang="ts">
  import { onMount } from 'svelte';
  import { app, go, refreshSummary, setTheme, onEvent, toastError, toast, ui } from '../lib/state.svelte';
  import { builtinApps } from '../lib/apps';
  import { get, post, put, fmtBytes, fmtDuration } from '../lib/api';
  import { runApp, type AppSummary } from '../lib/runner.svelte';
  import { openMenu } from '../lib/menu.svelte';
  import { confirmDialog } from '../lib/dialog.svelte';
  import AppIcon from './AppIcon.svelte';
  import { Power, Lock, Moon, RotateCcw, LogOut, Sun, SunMoon, Plus, MonitorOff, Wifi, WifiOff, Users, SquareTerminal, Search, Folder, FileText, Zap, PinOff } from '@lucide/svelte';
  import { recent, splitPath } from '../lib/recent.svelte';

  let actions = $state<AppSummary[]>([]);
  let active = $state<string[]>([]);

  async function loadApps() {
    try {
      const r = await get('/api/apps');
      actions = r.apps;
      active = (r.active ?? []).map((x: any) => x.app_id ?? x);
    } catch {
      /* not fatal */
    }
  }

  // folders pinned from Files (favorites marked for the home screen)
  interface Fav {
    name: string;
    path: string;
    home?: boolean;
  }
  let favs = $state<Fav[]>([]);
  const pinned = $derived(favs.filter((f) => f.home));
  const loadFavs = () => get<Fav[]>('/api/fs/favorites').then((v) => (favs = v), () => {});
  async function unpin(f: Fav) {
    const next = favs.map((x) => (x.path === f.path ? { ...x, home: false } : x));
    try {
      await put('/api/fs/favorites', next);
      favs = next;
    } catch (e) {
      toastError(e);
    }
  }

  onMount(() => {
    loadApps();
    loadFavs();
    const t = setInterval(() => refreshSummary().catch(() => {}), 5000);
    const offs = [onEvent('apps', loadApps), onEvent('run', loadApps), onEvent('desktop_viewers', () => refreshSummary().catch(() => {}))];
    return () => {
      clearInterval(t);
      offs.forEach((f) => f());
    };
  });

  const s = $derived(app.summary);
  const visible = $derived(builtinApps.filter((a) => a.needs !== 'desktop' || s?.caps.desktop !== false));
  const sorted = $derived([...actions].sort((a, b) => Number(b.pinned) - Number(a.pinned) || a.name.localeCompare(b.name)));

  async function power(action: string, label: string, ask = false) {
    if (ask && !(await confirmDialog(`${label}?`, `${s?.pc_name ?? 'This PC'} will ${label.toLowerCase()}. Open sessions will be closed.`, { ok: label, danger: true }))) return;
    try {
      await post(`/api/power/${action}`);
      toast('ok', `${label} requested`);
    } catch (e) {
      toastError(e, `${label} failed`);
    }
  }

  function powerMenu(e: MouseEvent) {
    openMenu(e, [
      { label: 'Lock', icon: Lock, run: () => power('lock', 'Lock') },
      { label: 'Turn off display', icon: MonitorOff, run: () => power('monitor_off', 'Display off') },
      { label: 'Sleep', icon: Moon, run: () => power('sleep', 'Sleep', true) },
      { sep: true },
      { label: 'Sign out user', icon: LogOut, run: () => power('logoff', 'Sign out', true) },
      { label: 'Restart', icon: RotateCcw, danger: true, run: () => power('restart', 'Restart', true) },
      { label: 'Shut down', icon: Power, danger: true, run: () => power('shutdown', 'Shut down', true) },
    ]);
  }

  async function logout() {
    await post('/api/auth/logout').catch(() => {});
    location.reload();
  }

  const memPct = $derived(s ? (s.mem_used / Math.max(1, s.mem_total)) * 100 : 0);
</script>

<div class="home">
  <header>
    <div class="grow">
      <h1 class="ellipsis">{s?.pc_name ?? app.status?.pc_name}</h1>
      <div class="sub dim ellipsis">
        <span class="dot" class:off={!app.online}></span>
        {#if s}{s.hostname} · {s.os}{s.user ? ` · ${s.user}` : ''}{/if}
      </div>
    </div>
    <button class="btn ghost icon" title="Go to… (Ctrl+K)" aria-label="Go to" onclick={() => (ui.palette = true)}><Search size={19} /></button>
    <button class="btn ghost icon" title="Theme" aria-label="Theme" onclick={() => setTheme(app.theme === 'dark' ? 'light' : app.theme === 'light' ? 'system' : 'dark')}>
      {#if app.theme === 'dark'}<Moon size={19} />{:else if app.theme === 'light'}<Sun size={19} />{:else}<SunMoon size={19} />{/if}
    </button>
    <button class="btn ghost icon" title="Power" aria-label="Power" onclick={powerMenu}><Power size={19} /></button>
    <button class="btn ghost icon" title="Sign out of LService" aria-label="Sign out" onclick={logout}><LogOut size={19} /></button>
  </header>

  {#if s}
    <section class="stats">
      <button class="stat card" onclick={() => go('tasks', ['performance'])}>
        <div class="lbl dim">CPU</div>
        <div class="val">{Math.round(s.cpu)}<small>%</small></div>
        <div class="meter"><i style="width:{Math.min(100, s.cpu)}%"></i></div>
      </button>
      <button class="stat card" onclick={() => go('tasks', ['performance'])}>
        <div class="lbl dim">Memory</div>
        <div class="val">{fmtBytes(s.mem_used)} <small>/ {fmtBytes(s.mem_total, 0)}</small></div>
        <div class="meter"><i style="width:{memPct}%"></i></div>
      </button>
      <div class="stat card">
        <div class="lbl dim">Up</div>
        <div class="val">{fmtDuration(s.uptime)}</div>
        <div class="tiny dim row">
          {#if s.viewers}<span class="row" style="gap:4px"><Users size={13} /> {s.viewers} viewing</span>{/if}
          {#if s.terminals}<span class="row" style="gap:4px"><SquareTerminal size={13} /> {s.terminals}</span>{/if}
          {#if !s.viewers && !s.terminals}<span>LService {s.version}</span>{/if}
        </div>
      </div>
    </section>
  {/if}

  <section>
    <div class="grid">
      {#each visible as a (a.id)}
        <a class="tile" href="#/{a.id}">
          <AppIcon color={a.color} comp={a.icon} size={58} />
          <span class="name">{a.name}</span>
        </a>
      {/each}
    </div>
  </section>

  {#if pinned.length}
    <section>
      <div class="sec-head row"><h2 class="grow">Pinned</h2></div>
      <div class="recent">
        {#each pinned as f (f.path)}
          <button
            class="rc card"
            title={f.path}
            onclick={() => go('files', [], { path: f.path })}
            oncontextmenu={(e) => {
              e.preventDefault();
              openMenu(e, [{ label: 'Unpin from Home', icon: PinOff, run: () => unpin(f) }]);
            }}
          >
            <span class="ri k-folder"><Folder size={16} /></span>
            <span class="rt">
              <span class="ellipsis">{f.name}</span>
              <span class="tiny dim ellipsis">{splitPath(f.path)[1]}</span>
            </span>
          </button>
        {/each}
      </div>
    </section>
  {/if}

  {#if recent.items.length}
    <section>
      <div class="sec-head row"><h2 class="grow">Recent</h2></div>
      <div class="recent">
        {#each recent.items.slice(0, 10) as r (r.kind + r.key)}
          {@const Icon = r.kind === 'folder' ? Folder : r.kind === 'file' ? FileText : r.kind === 'terminal' ? SquareTerminal : Zap}
          <button class="rc card" title={r.hint ? `${r.label} — ${r.hint}` : r.label} onclick={() => r.open()}>
            <span class="ri k-{r.kind}"><Icon size={16} /></span>
            <span class="rt">
              <span class="ellipsis">{r.label}</span>
              {#if r.hint}<span class="tiny dim ellipsis">{r.hint}</span>{/if}
            </span>
          </button>
        {/each}
      </div>
    </section>
  {/if}

  <section>
    <div class="sec-head row">
      <h2 class="grow">Your apps</h2>
      <button class="btn sm ghost" onclick={() => go('apps', ['new'])}><Plus size={16} /> New</button>
    </div>
    {#if sorted.length === 0}
      <button class="empty-card card" onclick={() => go('apps', ['new'])}>
        <Plus size={22} />
        <div>
          <b>Make your first app</b>
          <div class="dim">Buttons that run commands, press keys, control services or call webhooks.</div>
        </div>
      </button>
    {:else}
      <div class="grid">
        {#each sorted as a (a.id)}
          <button class="tile" class:err={!!a.error} title={a.error ?? a.description} onclick={() => runApp(a)} oncontextmenu={(e) => { e.preventDefault(); go('apps', [a.id]); }}>
            <AppIcon icon={a.icon} color={a.color} size={58} />
            {#if active.includes(a.id)}<span class="running"></span>{/if}
            <span class="name">{a.name}</span>
          </button>
        {/each}
      </div>
    {/if}
  </section>
</div>

<style>
  .home {
    height: 100%;
    overflow: auto;
    padding: calc(16px + var(--safe-top)) calc(18px + var(--safe-right)) calc(32px + var(--safe-bottom)) calc(18px + var(--safe-left));
    max-width: 980px;
    margin: 0 auto;
  }
  header {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-bottom: 18px;
  }
  h1 {
    margin: 0;
    font-size: 26px;
    letter-spacing: -0.3px;
  }
  .sub {
    font-size: 13px;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--ok);
    flex: none;
  }
  .dot.off {
    background: var(--danger);
  }
  .recent {
    display: flex;
    gap: 8px;
    overflow-x: auto;
    padding-bottom: 4px;
    margin-bottom: 22px;
    scrollbar-width: thin;
  }
  .rc {
    flex: none;
    display: flex;
    align-items: center;
    gap: 10px;
    width: 210px;
    padding: 9px 12px;
    text-align: left;
    cursor: pointer;
    font: inherit;
    color: inherit;
  }
  .rc:hover {
    border-color: color-mix(in srgb, var(--accent) 45%, var(--line));
  }
  .ri {
    flex: none;
    width: 30px;
    height: 30px;
    border-radius: 8px;
    display: grid;
    place-items: center;
    background: var(--bg-3);
    color: var(--dim);
  }
  .k-folder {
    color: #d99a2b;
  }
  .k-file {
    color: #8b5cf6;
  }
  .k-terminal {
    color: #2fae73;
  }
  .k-action {
    color: var(--accent);
  }
  .rt {
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .stats {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 10px;
    margin-bottom: 26px;
  }
  .stat {
    text-align: left;
    padding: 12px 14px;
    cursor: pointer;
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  div.stat {
    cursor: default;
  }
  .lbl {
    font-size: 12px;
  }
  .val {
    font-size: 20px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .val small {
    font-size: 12px;
    font-weight: 400;
    color: var(--fg-3);
  }
  .meter {
    height: 4px;
    border-radius: 2px;
    background: var(--bg-4);
    overflow: hidden;
  }
  .meter i {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.4s;
  }
  .tiny {
    font-size: 12px;
    gap: 10px;
    height: 4px;
    align-items: center;
    overflow: visible;
  }
  section {
    margin-bottom: 26px;
  }
  .sec-head {
    margin-bottom: 10px;
  }
  h2 {
    margin: 0;
    font-size: 15px;
    color: var(--fg-2);
    font-weight: 600;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(92px, 1fr));
    gap: 18px 8px;
  }
  .tile {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 8px 2px;
    border: 0;
    border-radius: 14px;
    background: none;
    color: var(--fg);
    text-decoration: none;
    cursor: pointer;
    transition: background 0.12s, transform 0.08s;
  }
  .tile:hover {
    background: var(--bg-3);
  }
  .tile:active {
    transform: scale(0.96);
  }
  .name {
    font-size: 13px;
    text-align: center;
    line-height: 1.25;
    max-width: 100%;
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }
  .tile.err {
    opacity: 0.6;
  }
  .running {
    position: absolute;
    top: 4px;
    right: calc(50% - 36px);
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: var(--ok);
    border: 2px solid var(--bg);
    animation: pulse 1.2s infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.4;
    }
  }
  .empty-card {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    padding: 16px;
    text-align: left;
    cursor: pointer;
    border-style: dashed;
    color: var(--fg);
  }
  .empty-card:hover {
    background: var(--bg-3);
  }
  @media (max-width: 520px) {
    .stats {
      grid-template-columns: 1fr 1fr;
    }
    .stats > :last-child {
      grid-column: span 2;
    }
    .grid {
      grid-template-columns: repeat(4, 1fr);
      gap: 14px 2px;
    }
  }
</style>
