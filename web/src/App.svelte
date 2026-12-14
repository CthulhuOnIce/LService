<script lang="ts">
  import { onMount, type Component } from 'svelte';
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
  import { House, Search } from '@lucide/svelte';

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
  <div class="shell" class:rail={showRail}>
    {#if showRail}
      <nav class="railbar">
        <button class="btn ghost icon" title="Home" aria-label="Home" onclick={() => go('')}><House size={20} /></button>
        <button class="btn ghost icon" title="Go to… (Ctrl+K)" aria-label="Go to" onclick={() => (ui.palette = true)}><Search size={19} /></button>
        <div class="sep"></div>
        {#each builtinApps.filter((a) => a.needs !== 'desktop' || app.summary?.caps.desktop !== false) as a (a.id)}
          <a class="ri" class:on={a.id === current?.id} href="#/{a.id}" title={a.name} aria-label={a.name} style="--c:{a.color}">
            <a.icon size={19} />
          </a>
        {/each}
      </nav>
    {/if}
    <main>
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
  </div>
  {#if !app.online}<div class="offline-bar">Reconnecting…</div>{/if}
{/if}

{#if stepUp}<StepUp done={stepUp} />{/if}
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
  .shell {
    height: 100%;
    display: flex;
  }
  main {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: flex;
    flex-direction: column;
  }
  main > :global(*) {
    flex: 1;
    min-height: 0;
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
