<script lang="ts">
  import { onMount, untrack, type Component } from 'svelte';
  import { ui } from './lib/state.svelte';
  import Palette from './components/Palette.svelte';
  import { app, route, go, replaceRoute, refreshStatus, refreshSummary, connectEvents, onEvent, toast, narrow } from './lib/state.svelte';
  import { onStepUp, onUnauthorized } from './lib/api';
  import { appById, builtinApps } from './lib/apps';
  import { runner, runApp } from './lib/runner.svelte';
  import { get } from './lib/api';
  import { menu } from './lib/menu.svelte';
  import Login from './components/Login.svelte';
  import Home from './components/Home.svelte';
  import StepUp from './components/StepUp.svelte';
  import Dialogs from './components/Dialogs.svelte';
  import Toasts from './components/Toasts.svelte';
  import Menu from './components/Menu.svelte';
  import RunForm from './components/RunForm.svelte';
  import RunPanel from './components/RunPanel.svelte';
  import UploadTray from './components/UploadTray.svelte';
  import SidePane from './components/SidePane.svelte';
  import Switcher from './components/Switcher.svelte';
  import { split, wide, paneWidth, sideVisible, openSplit, closeSplit, swapSplit, saveSplit, NO_SPLIT } from './lib/pane.svelte';
  import { openMenu } from './lib/menu.svelte';
  import { visited } from './lib/state.svelte';
  import { House, Search, Columns2, LayoutGrid, ArrowLeftRight, X } from '@lucide/svelte';

  let phase = $state<'loading' | 'login' | 'ready' | 'offline'>('loading');
  let stepUp = $state<null | ((ok: boolean) => void)>(null);
  const loaded = $state<Record<string, Component<any>>>({});
  let loadErr = $state('');

  onStepUp(() => new Promise<boolean>((resolve) => (stepUp = (ok) => {
    stepUp = null;
    resolve(ok);
  })));
  onUnauthorized(() => {
    if (phase === 'ready') {
      phase = 'login';
      refreshStatus().catch(() => {});
    }
  });

  async function boot() {
    try {
      const st = await refreshStatus();
      if (!st.authenticated) {
        phase = 'login';
        return;
      }
      await enter();
    } catch {
      phase = 'offline';
      setTimeout(boot, 3000);
    }
  }

  async function enter() {
    // shortcut to run one of your apps (#/run/<id>): run it over the home screen
    const runId = route.app === 'run' ? route.path[0] : null;
    if (runId) replaceRoute('');
    await refreshSummary();
    connectEvents();
    phase = 'ready';
    // installed app launched without a route: open the desktop if configured
    const standalone = matchMedia('(display-mode: standalone)').matches || (navigator as any).standalone;
    if (!route.app && !runId && standalone && app.summary?.open_desktop_on_launch && app.summary.caps.desktop && !sessionStorage.getItem('ls.launched')) go('desktop');
    sessionStorage.setItem('ls.launched', '1');
    if (runId) {
      try {
        const a = (await get('/api/apps')).apps.find((x: any) => x.id === runId);
        if (a) await runApp(a);
        else toast('error', "That app doesn't exist any more");
      } catch {
        /* toast shown by runApp */
      }
    }
  }

  // Ctrl/⌘+K opens the palette. In the terminal and the remote desktop Ctrl+K belongs to the
  // shell or the remote PC, so there it takes Ctrl/⌘+Shift+K.
  function paletteKey(e: KeyboardEvent) {
    if (e.key.toLowerCase() !== 'k' || !(e.ctrlKey || e.metaKey) || e.altKey || phase !== 'ready') return;
    const t = e.target as HTMLElement | null;
    const passthrough = route.app === 'desktop' || !!t?.closest?.('.xterm');
    if (passthrough && !e.shiftKey) return;
    e.preventDefault();
    e.stopPropagation();
    ui.palette = !ui.palette;
  }

  onMount(() => {
    window.addEventListener('keydown', paletteKey, true);
    boot();
    const offs = [
      onEvent('open_app', (d) => go(d.app, [], d.params ?? {})),
      onEvent('run', (d) => {
        if (d.status !== 'running' && d.output === 'toast') toast(d.status === 'ok' ? 'ok' : 'error', `${d.app_name}: ${d.status === 'ok' ? 'done' : d.status}`, d.tail || undefined);
      }),
      onEvent('restarting', () => toast('warn', 'The PC is restarting', 'LService reconnects when it is back.', undefined, 10000)),
    ];
    return () => {
      offs.forEach((f) => f());
      window.removeEventListener('keydown', paletteKey, true);
    };
  });

  const current = $derived(appById(route.app));
  $effect(() => {
    const a = current;
    if (a && !loaded[a.id]) {
      loadErr = '';
      a.load()
        .then((m) => (loaded[a.id] = m.default))
        .catch((e) => (loadErr = String(e)));
    }
  });
  $effect(() => {
    document.title = current ? `${current.name} · ${app.summary?.pc_name ?? ''}` : (app.summary?.pc_name ?? app.status?.pc_name ?? 'LService');
  });
  const showRail = $derived(!narrow.v && !!current && current.id !== 'desktop');
  const showSide = $derived(sideVisible());
  const avail = $derived(builtinApps.filter((a) => a.needs !== 'desktop' || app.summary?.caps.desktop !== false));

  // the main app moved to the one beside it: put the previous main app on the side instead
  let lastMain = route.app;
  $effect(() => {
    const now = route.app;
    untrack(() => collide(now));
  });
  function collide(now: string) {
    if (split.on && now && now === split.route.app) {
      if (lastMain && lastMain !== now && !NO_SPLIT.has(lastMain)) {
        const h = visited.last[lastMain] ?? '';
        const [p, q] = h.replace(/^#\/?/, '').split('?');
        split.route.app = lastMain;
        split.route.path = (p ?? '').split('/').filter(Boolean).map(decodeURIComponent).slice(1);
        split.route.query = new URLSearchParams(q ?? '');
        saveSplit();
      } else closeSplit();
    }
    lastMain = now;
  }

  function splitMenu(e: MouseEvent) {
    const choices = avail.filter((a) => !NO_SPLIT.has(a.id) && a.id !== route.app);
    const items: any[] = choices.map((a) => ({ label: showSide && a.id === split.route.app ? `${a.name} (beside)` : `${a.name} beside`, icon: a.icon, run: () => openSplit(a.id) }));
    if (showSide) {
      items.push({ divider: true });
      items.push({ label: 'Swap sides', icon: ArrowLeftRight, run: swapSplit });
      items.push({ label: 'Close side by side', icon: X, run: closeSplit });
    }
    openMenu(e, items);
  }

  // dragging the divider between the two panes
  let shellEl: HTMLDivElement | undefined = $state();
  function drag(e: PointerEvent) {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const main = shellEl!.querySelector('main')!.getBoundingClientRect();
    const total = main.width + (shellEl!.querySelector('.side') as HTMLElement).getBoundingClientRect().width;
    const move = (ev: PointerEvent) => {
      const min = Math.min(0.45, 340 / total);
      split.ratio = Math.min(1 - min, Math.max(min, (ev.clientX - main.left) / total));
    };
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      saveSplit();
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  }
  function dividerKey(e: KeyboardEvent) {
    const d = e.key === 'ArrowLeft' ? -0.05 : e.key === 'ArrowRight' ? 0.05 : 0;
    if (!d) return;
    e.preventDefault();
    split.ratio = Math.min(0.8, Math.max(0.2, split.ratio + d));
    saveSplit();
  }

  // phones: a bottom dock with recent apps and the switcher, hidden while the keyboard is up
  let switcher = $state(false);
  let kbUp = $state(false);
  onMount(() => {
    const vv = window.visualViewport;
    if (!vv) return;
    const f = () => (kbUp = window.innerHeight - vv.height > 140);
    vv.addEventListener('resize', f);
    return () => vv.removeEventListener('resize', f);
  });
  const showDock = $derived(narrow.v && !!current && current.id !== 'desktop' && !kbUp);
  const dockApps = $derived(
    visited.order
      .map((id) => appById(id))
      .filter((a): a is NonNullable<typeof a> => !!a && avail.includes(a))
      .slice(0, 4),
  );
</script>

{#if phase === 'loading'}
  <div class="center"><div class="spinner"></div></div>
{:else if phase === 'offline'}
  <div class="center col">
    <div class="spinner"></div>
    <div class="muted">Can't reach {app.status?.pc_name ?? 'the PC'}. Retrying…</div>
  </div>
{:else if phase === 'login'}
  <Login onauthed={() => enter()} />
{:else}
  <div class="frame">
  <div class="shell" class:rail={showRail} bind:this={shellEl}>
    {#if showRail}
      <nav class="railbar">
        <button class="btn ghost icon" title="Home" aria-label="Home" onclick={() => go('')}><House size={20} /></button>
        <button class="btn ghost icon" title="Go to… (Ctrl+K)" aria-label="Go to" onclick={() => (ui.palette = true)}><Search size={19} /></button>
        <div class="sep"></div>
        {#each avail as a (a.id)}
          {@const beside = showSide && a.id === split.route.app}
          <a
            class="ri"
            class:on={a.id === current?.id || beside}
            class:open={visited.order.includes(a.id)}
            href="#/{a.id}"
            title={beside ? `${a.name} (beside)` : a.name}
            aria-label={a.name}
            style="--c:{a.color}"
            onclick={(e) => beside && e.preventDefault()}
          >
            <a.icon size={19} />
          </a>
        {/each}
        <div class="grow"></div>
        {#if wide.v && current && !NO_SPLIT.has(current.id)}
          <button class="btn ghost icon" class:act={showSide} title="Side by side" aria-label="Side by side" onclick={splitMenu}><Columns2 size={19} /></button>
        {/if}
        <button class="btn ghost icon" title="Switch apps" aria-label="Switch apps" onclick={() => (switcher = true)}><LayoutGrid size={19} /></button>
      </nav>
    {/if}
    <main class="pane" class:withdock={showDock} bind:clientWidth={paneWidth.main} style:flex={showSide ? `${split.ratio} 1 0` : undefined}>
      {#if !route.app}
        <Home />
      {:else if current}
        {#if loaded[current.id]}
          {@const C = loaded[current.id]}
          {#key current.id}<C />{/key}
        {:else if loadErr}
          <div class="center col"><div class="muted">Couldn't load {current.name}.</div><div class="dim">{loadErr}</div></div>
        {:else}
          <div class="center"><div class="spinner"></div></div>
        {/if}
      {:else}
        <div class="center col">
          <div class="muted">There's no app called “{route.app}”.</div>
          <button class="btn" onclick={() => go('')}>Go home</button>
        </div>
      {/if}
    </main>
    {#if showSide}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
      <div class="divider" role="separator" aria-orientation="vertical" aria-label="Resize side by side" aria-valuenow={Math.round(split.ratio * 100)} aria-valuemin={20} aria-valuemax={80} tabindex="0" onpointerdown={drag} onkeydown={dividerKey} ondblclick={() => ((split.ratio = 0.5), saveSplit())}></div>
      <section class="pane side" aria-label="{appById(split.route.app)?.name ?? ''} (beside)" bind:clientWidth={paneWidth.side} style:flex="{1 - split.ratio} 1 0">
        <SidePane />
      </section>
    {/if}
  </div>
  {#if showDock}
    <nav class="dock" aria-label="Apps">
      <button class="dk" aria-label="Home" onclick={() => go('')}><House size={20} /><span>Home</span></button>
      {#each dockApps as a (a.id)}
        <a class="dk" class:on={a.id === current?.id} href="#/{a.id}" style="--c:{a.color}" aria-label={a.name}><a.icon size={20} /><span>{a.name}</span></a>
      {/each}
      <button class="dk" aria-label="Switch apps" onclick={() => (switcher = true)}><LayoutGrid size={20} /><span>Switch</span></button>
    </nav>
  {/if}
  </div>
  {#if !app.online}<div class="offline-bar">Reconnecting…</div>{/if}
{/if}

{#if stepUp}<StepUp done={stepUp} />{/if}
{#if switcher && phase === 'ready'}<Switcher onclose={() => (switcher = false)} />{/if}
{#if ui.palette && phase === 'ready'}<Palette onclose={() => (ui.palette = false)} />{/if}
{#if runner.form}<RunForm />{/if}
{#if runner.panel}<RunPanel id={runner.panel.id} name={runner.panel.name} />{/if}
{#if menu.open}<Menu items={menu.open.items} x={menu.open.x} y={menu.open.y} onclose={() => (menu.open = null)} />{/if}
<Dialogs />
<Toasts />
<UploadTray />

<style>
  .center {
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 20px;
    text-align: center;
  }
  .frame {
    height: 100%;
    display: flex;
    flex-direction: column;
  }
  .shell {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .pane {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: flex;
    flex-direction: column;
    /* apps lay themselves out by the width of their pane, not the window */
    container: pane / inline-size;
    /* off-canvas drawers inside an app stay inside its pane */
    overflow: hidden;
    position: relative;
  }
  .pane > :global(*) {
    flex: 1;
    min-height: 0;
  }
  main.withdock {
    /* the dock below handles the home-indicator area */
    --safe-bottom: 0px;
  }
  .divider {
    flex: none;
    width: 7px;
    margin: 0 -3px;
    z-index: 5;
    cursor: col-resize;
    touch-action: none;
    position: relative;
  }
  .divider::after {
    content: '';
    position: absolute;
    inset: 0 3px;
    background: var(--line);
    transition: background 0.12s;
  }
  .divider:hover::after,
  .divider:focus-visible::after {
    inset: 0 2px;
    background: var(--accent);
  }
  .divider:focus-visible {
    outline: none;
  }
  .dock {
    flex: none;
    display: flex;
    justify-content: space-around;
    gap: 2px;
    padding: 4px calc(6px + var(--safe-right)) calc(4px + var(--safe-bottom)) calc(6px + var(--safe-left));
    border-top: 1px solid var(--line);
    background: var(--bg-2);
  }
  .dk {
    flex: 1;
    max-width: 84px;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    padding: 5px 2px 3px;
    border-radius: 10px;
    background: none;
    border: 0;
    color: var(--fg-2);
    font: inherit;
    font-size: 10.5px;
    text-decoration: none;
    cursor: pointer;
  }
  .dk span {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .dk.on {
    color: var(--c);
    background: color-mix(in srgb, var(--c) 16%, transparent);
  }
  .grow {
    flex: 1;
  }
  .act {
    color: var(--accent);
  }
  .railbar {
    flex: none;
    width: 56px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: calc(8px + var(--safe-top)) 0 8px calc(var(--safe-left));
    border-right: 1px solid var(--line);
    background: var(--bg-2);
  }
  .sep {
    width: 24px;
    height: 1px;
    background: var(--line);
    margin: 4px 0;
  }
  .ri {
    width: 38px;
    height: 38px;
    border-radius: 10px;
    display: grid;
    place-items: center;
    color: var(--fg-2);
    transition: background 0.12s, color 0.12s;
  }
  .ri:hover {
    background: var(--bg-3);
    color: var(--fg);
  }
  .ri {
    position: relative;
  }
  .ri.open:not(.on)::after {
    content: '';
    position: absolute;
    left: -7px;
    top: 50%;
    width: 4px;
    height: 4px;
    margin-top: -2px;
    border-radius: 2px;
    background: var(--fg-2);
  }
  .ri.on {
    background: color-mix(in srgb, var(--c) 22%, transparent);
    color: var(--c);
  }
  .offline-bar {
    position: fixed;
    left: 50%;
    top: calc(8px + var(--safe-top));
    transform: translateX(-50%);
    z-index: 1500;
    padding: 6px 14px;
    border-radius: 16px;
    font-size: 13px;
    background: var(--warn);
    color: #111;
    box-shadow: var(--shadow);
  }
</style>
