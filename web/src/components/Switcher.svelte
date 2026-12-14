<script lang="ts">
  import { onMount } from 'svelte';
  import { Columns2, SquareTerminal, Users, X } from '@lucide/svelte';
  import Modal from './Modal.svelte';
  import { app, route, go, visited } from '../lib/state.svelte';
  import { builtinApps, appById, type BuiltinApp } from '../lib/apps';
  import { wide, openSplit, NO_SPLIT, split, sideVisible } from '../lib/pane.svelte';
  import { get } from '../lib/api';
  import { splitPath } from '../lib/recent.svelte';

  let { onclose }: { onclose: () => void } = $props();

  interface Term {
    id: string;
    title?: string;
    profile: string;
    exited?: boolean;
  }
  let terms = $state<Term[]>([]);
  onMount(() => {
    get<Term[]>('/api/term').then((r) => (terms = r.filter((t) => !t.exited)), () => {});
  });

  const available = (a: BuiltinApp) => a.needs !== 'desktop' || app.summary?.caps.desktop !== false;
  // apps opened in this tab, with the one beside the main app (if any) right after it
  const openIds = $derived.by(() => {
    const ids = visited.order.filter((id) => id !== split.route.app || !sideVisible());
    if (sideVisible()) ids.splice(ids[0] === route.app ? 1 : 0, 0, split.route.app);
    return ids;
  });
  const open = $derived(openIds.map((id) => appById(id)).filter((a): a is BuiltinApp => !!a && available(a)));
  const others = $derived(builtinApps.filter((a) => available(a) && !openIds.includes(a.id)));

  /** A few words on where an app was left. */
  function where(id: string): string {
    const h = (visited.last[id] ?? '').replace(/^#\/?/, '');
    const [p, q] = h.split('?');
    const path = (p ?? '').split('/').filter(Boolean).map(decodeURIComponent).slice(1);
    const query = new URLSearchParams(q ?? '');
    switch (id) {
      case 'files':
        return query.get('path') ?? '';
      case 'editor': {
        const f = query.get('path');
        return f ? splitPath(f)[0] : '';
      }
      case 'terminal': {
        const t = terms.find((x) => x.id === path[0]);
        return t ? t.title || t.profile : terms.length ? `${terms.length} session${terms.length === 1 ? '' : 's'}` : '';
      }
      case 'desktop':
        return query.has('display') ? (query.get('display') === '-1' ? 'All displays' : `Display ${Number(query.get('display')) + 1}`) : '';
      case 'apps':
        return path[0] === 'edit' ? 'Editing an app' : path[0] === 'new' ? 'New app' : '';
      default:
        return path[0] ? path[0][0].toUpperCase() + path[0].slice(1) : '';
    }
  }

  function forget(id: string) {
    visited.order = visited.order.filter((a) => a !== id);
    delete visited.last[id];
    sessionStorage.setItem('ls.visited', JSON.stringify(visited));
  }

  const beside = (id: string) => sideVisible() && id === split.route.app;
  const canSplit = (id: string) => wide.v && !!route.app && !NO_SPLIT.has(route.app) && !NO_SPLIT.has(id) && id !== route.app && !beside(id);
  const besideName = $derived(appById(route.app)?.name ?? '');
  const pick = (f: () => void) => {
    onclose();
    f();
  };
</script>

<Modal title="Switch apps" {onclose} width={460}>
  <div class="sw">
    {#if open.length}
      <div class="list" role="list">
        {#each open as a (a.id)}
          {@const w = where(a.id)}
          <div class="item" role="listitem" class:on={a.id === route.app || beside(a.id)}>
            <button class="go" onclick={() => pick(() => go(a.id))}>
              <span class="ic" style="background:{a.color}"><a.icon size={17} /></span>
              <span class="txt">
                <span class="ellipsis">{a.name}</span>
                <span class="tiny dim ellipsis">{beside(a.id) ? 'Beside' + (w ? ' · ' + w : '') : w || a.description}</span>
              </span>
            </button>
            {#if canSplit(a.id)}
              <button class="btn ghost icon sm" title="Show beside {besideName}" aria-label="Show {a.name} beside {besideName}" onclick={() => pick(() => openSplit(a.id))}><Columns2 size={16} /></button>
            {/if}
            {#if a.id !== route.app && !beside(a.id)}
              <button class="btn ghost icon sm" title="Remove from this list" aria-label="Remove {a.name} from the list" onclick={() => forget(a.id)}><X size={15} /></button>
            {/if}
          </div>
        {/each}
      </div>
    {/if}

    {#if terms.length || app.summary?.viewers}
      <h3>Live on this PC</h3>
      <div class="list">
        {#each terms as t (t.id)}
          <div class="item">
            <button class="go" onclick={() => pick(() => go('terminal', [t.id]))}>
              <span class="ic term"><SquareTerminal size={16} /></span>
              <span class="txt"><span class="ellipsis">{t.title || t.profile}</span><span class="tiny dim">Terminal session</span></span>
            </button>
          </div>
        {/each}
        {#if app.summary?.viewers}
          <div class="item">
            <button class="go" onclick={() => pick(() => go('desktop'))}>
              <span class="ic desk"><Users size={16} /></span>
              <span class="txt"><span>Desktop</span><span class="tiny dim">{app.summary.viewers} viewing now</span></span>
            </button>
          </div>
        {/if}
      </div>
    {/if}

    {#if others.length}
      <h3>More apps</h3>
      <div class="more">
        {#each others as a (a.id)}
          <button class="mini" onclick={() => pick(() => go(a.id))}>
            <span class="ic" style="background:{a.color}"><a.icon size={17} /></span>
            <span class="tiny">{a.name}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
</Modal>

<style>
  .sw {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  h3 {
    margin: 12px 0 4px;
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--dim);
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 2px;
    border-radius: 10px;
    padding-right: 4px;
  }
  .item:hover {
    background: var(--bg-3);
  }
  .item.on {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .go {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px;
    background: none;
    border: 0;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .ic {
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: 9px;
    display: grid;
    place-items: center;
    color: #fff;
  }
  .ic.term {
    background: #2fb47c;
  }
  .ic.desk {
    background: #5b7cfa;
  }
  .txt {
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .more {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(76px, 1fr));
    gap: 4px;
  }
  .mini {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: 8px 4px;
    border-radius: 10px;
    background: none;
    border: 0;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }
  .mini:hover {
    background: var(--bg-3);
  }
</style>
