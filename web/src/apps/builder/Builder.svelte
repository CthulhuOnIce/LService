<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import AppBar from '../../components/AppBar.svelte';
  import AppIcon from '../../components/AppIcon.svelte';
  import Modal from '../../components/Modal.svelte';
  import AppEditor from './AppEditor.svelte';
  import { get, post, del, fmtAgo } from '../../lib/api';
  import { toastError, onEvent } from '../../lib/state.svelte';
  import { pane } from '../../lib/pane.svelte';
  import { openMenu } from '../../lib/menu.svelte';
  import { confirmDialog } from '../../lib/dialog.svelte';
  import { runApp, runner, type AppSummary } from '../../lib/runner.svelte';
  import { builtinApps } from '../../lib/apps';
  import { Plus, Play, Pencil, MoreVertical, Trash2, Copy, Clock, Webhook, Pin, TriangleAlert, CircleCheck, X, FileCode, Zap } from '@lucide/svelte';

  const P = pane();
  const { route, go } = P;

  const meta = builtinApps.find((a) => a.id === 'apps')!;
  let apps = $state<AppSummary[] | null>(null);
  let active = $state<string[]>([]);
  let runs = $state<any[]>([]);
  let templates = $state<{ name: string; yaml: string }[]>([]);
  let picker = $state(false);

  const sub = $derived(route.path[0] ?? '');
  const editId = $derived(sub === 'edit' ? (route.path[1] ?? '') : '');
  const template = $derived(route.query.get('template') ?? '');

  async function load() {
    try {
      const r = await get<{ apps: AppSummary[]; active: string[] }>('/api/apps');
      apps = r.apps;
      active = r.active ?? [];
      runs = await get('/api/runs');
    } catch (e) {
      toastError(e);
      apps ??= [];
    }
  }

  async function newApp() {
    if (!templates.length) templates = await get('/api/apps/templates').catch(() => []);
    picker = true;
  }

  async function duplicate(a: AppSummary) {
    try {
      const d = await get(`/api/apps/${encodeURIComponent(a.id)}`);
      const yaml = String(d.yaml).replace(/^id:.*\n/m, '').replace(/^name:\s*(.*)$/m, (_m: string, n: string) => `name: ${n.replace(/^["']|["']$/g, '')} copy`);
      const r = await post<{ id: string }>('/api/apps', { yaml });
      go('apps', ['edit', r.id]);
    } catch (e) {
      toastError(e, 'Could not duplicate');
    }
  }

  async function remove(a: AppSummary) {
    if (!(await confirmDialog(`Delete “${a.name}”?`, undefined, { ok: 'Delete', danger: true }))) return;
    try {
      await del(`/api/apps/${encodeURIComponent(a.id)}`);
      load();
    } catch (e) {
      toastError(e);
    }
  }

  function more(e: MouseEvent, a: AppSummary) {
    e.stopPropagation();
    openMenu(e, [
      { label: 'Run', icon: Play, run: () => runApp(a) },
      { label: 'Edit', icon: Pencil, run: () => go('apps', ['edit', a.id]) },
      { label: 'Duplicate', icon: Copy, run: () => duplicate(a) },
      { label: 'Copy file path', icon: FileCode, run: () => navigator.clipboard?.writeText(a.file) },
      { sep: true },
      { label: 'Delete', icon: Trash2, danger: true, run: () => remove(a) },
    ]);
  }

  let off: (() => void)[] = [];
  onMount(() => {
    load();
    off.push(
      onEvent('apps', load),
      onEvent('run', () => get('/api/runs').then((r) => (runs = r), () => {})),
    );
  });
  onDestroy(() => off.forEach((f) => f()));
  $effect(() => {
    if (route.app === 'apps' && !sub) load();
  });
</script>

{#if sub === 'edit' || sub === 'new'}
  {#key editId + template + sub}
    <AppEditor id={editId} {template} />
  {/key}
{:else}
  <div class="b">
    <AppBar title={meta.name} icon={meta.icon} color={meta.color}>
      <button class="btn primary sm" onclick={newApp}><Plus size={16} /> New app</button>
    </AppBar>
    <div class="scroll">
      <div class="col">
        <p class="intro dim">Your own apps: buttons that run commands, macros, and web requests on this PC. They show up on the home screen, can run on a schedule, and can be triggered by a webhook.</p>
        {#if !apps}
          <div class="empty"><span class="spinner"></span></div>
        {:else if !apps.length}
          <div class="empty card">
            <Zap size={36} />
            <h2>No apps yet</h2>
            <p class="dim">Start from a template: restart a service, a game-mode macro, a nightly backup…</p>
            <button class="btn primary" onclick={newApp}><Plus size={16} /> New app</button>
          </div>
        {:else}
          <div class="grid">
            {#each apps as a (a.id)}
              <div class="app card" role="button" tabindex="0" onclick={() => go('apps', ['edit', a.id])} onkeydown={(e) => e.key === 'Enter' && go('apps', ['edit', a.id])}>
                <AppIcon icon={a.icon} color={a.color} size={44} />
                <div class="info">
                  <b class="ellipsis">{a.name}</b>
                  {#if a.error}
                    <span class="bad small ellipsis" title={a.error}><TriangleAlert size={12} /> {a.error}</span>
                  {:else}
                    <span class="dim small ellipsis">{a.description || a.id}</span>
                  {/if}
                  <span class="tags">
                    {#if active.includes(a.id)}<span class="badge"><span class="spinner xs"></span> running</span>{/if}
                    {#if a.pinned}<span class="badge"><Pin size={11} /> pinned</span>{/if}
                    {#if a.schedule}<span class="badge" title={a.schedule}><Clock size={11} /> scheduled</span>{/if}
                    {#if a.webhook}<span class="badge"><Webhook size={11} /> webhook</span>{/if}
                  </span>
                </div>
                <div class="acts">
                  <button class="btn icon play" aria-label="Run {a.name}" disabled={!!a.error} onclick={(e) => (e.stopPropagation(), runApp(a))}><Play size={18} /></button>
                  <button class="btn ghost icon sm" aria-label="More for {a.name}" onclick={(e) => more(e, a)}><MoreVertical size={16} /></button>
                </div>
              </div>
            {/each}
          </div>
        {/if}

        {#if runs.length}
          <h3>Recent runs</h3>
          <div class="card runs">
            {#each runs.slice(0, 15) as r (r.id)}
              <button class="run" onclick={() => (runner.panel = { id: r.id, name: r.app_name })}>
                {#if r.status === 'ok'}<CircleCheck size={16} class="ok" />{:else if r.status === 'running'}<span class="spinner sm"></span>{:else}<X size={16} class="badi" />{/if}
                <b class="ellipsis">{r.app_name}</b>
                <span class="grow"></span>
                <span class="dim small">{r.trigger}</span>
                <span class="dim small when">{fmtAgo(r.started)}</span>
              </button>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  </div>
{/if}

{#if picker}
  <Modal title="New app" width={620} onclose={() => (picker = false)}>
    <div class="tpls">
      <button class="tpl" onclick={() => ((picker = false), go('apps', ['new']))}>
        <AppIcon icon="lucide:plus" color="#64748b" size={36} />
        <span><b>Blank</b><span class="dim small">Start from scratch</span></span>
      </button>
      {#each templates as t (t.name)}
        {@const icon = /^icon:\s*(.+)$/m.exec(t.yaml)?.[1]?.trim() ?? 'lucide:zap'}
        {@const color = /^color:\s*"?([^"\n]+)"?$/m.exec(t.yaml)?.[1] ?? '#4f7cff'}
        <button class="tpl" onclick={() => ((picker = false), go('apps', ['new'], { template: t.name }))}>
          <AppIcon {icon} {color} size={36} />
          <span><b>{t.name}</b></span>
        </button>
      {/each}
    </div>
  </Modal>
{/if}

<style>
  .b {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    overflow-y: auto;
  }
  .col {
    max-width: 1000px;
    margin: 0 auto;
    padding: 16px 16px calc(30px + var(--safe-bottom));
  }
  .intro {
    margin: 0 0 16px;
    max-width: 640px;
  }
  .empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 40px 20px;
    text-align: center;
    color: var(--fg-3);
  }
  .empty h2 {
    margin: 0;
    color: var(--fg);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
    gap: 10px;
  }
  .app {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px;
    cursor: pointer;
    min-width: 0;
  }
  .app:hover {
    border-color: color-mix(in srgb, var(--accent) 50%, var(--line));
  }
  .info {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .tags {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
    margin-top: 2px;
  }
  .tags .badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    font-size: 11px;
  }
  .bad {
    color: var(--danger);
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .acts {
    display: flex;
    align-items: center;
    gap: 2px;
  }
  .play {
    border-radius: 50%;
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
    border-color: transparent;
  }
  h3 {
    font-size: 15px;
    margin: 28px 0 10px;
  }
  .runs {
    padding: 6px;
  }
  .run {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    border: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    padding: 8px;
    border-radius: 8px;
    cursor: pointer;
    text-align: left;
    min-width: 0;
  }
  .run:hover {
    background: var(--bg-3);
  }
  .run :global(.ok) {
    color: #2fb47c;
    flex: none;
  }
  .run :global(.badi) {
    color: var(--danger);
    flex: none;
  }
  .when {
    min-width: 70px;
    text-align: right;
  }
  .tpls {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
    gap: 8px;
  }
  .tpl {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--bg-2);
    color: var(--fg);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .tpl:hover {
    border-color: var(--accent);
  }
  .tpl span {
    display: flex;
    flex-direction: column;
  }
</style>
