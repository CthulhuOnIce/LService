<script lang="ts">
  // Command palette (Ctrl/⌘+K): jump to an app, a terminal session, a folder or file by path,
  // a settings page, or run one of your apps.
  import { onMount, tick } from 'svelte';
  import { get, qs } from '../lib/api';
  import { app, toastError } from '../lib/state.svelte';
  import { pane } from '../lib/pane.svelte';
  const { go } = pane();
  import { builtinApps } from '../lib/apps';
  import { runApp, type AppSummary } from '../lib/runner.svelte';
  import { recent, type RecentItem } from '../lib/recent.svelte';
  import { score } from '../lib/fuzzy';
  import AppIcon from './AppIcon.svelte';
  import { Search, SquareTerminal, Folder, FileText, Zap, Settings2, Clock, CornerDownLeft } from '@lucide/svelte';

  let { onclose }: { onclose: () => void } = $props();

  interface Item {
    id: string;
    label: string;
    hint?: string;
    group: string;
    icon?: any;
    color?: string;
    appIcon?: string;
    run: () => void | Promise<void>;
  }

  let q = $state('');
  let sel = $state(0);
  let input: HTMLInputElement | undefined = $state();
  let list: HTMLDivElement | undefined = $state();
  let actions = $state<AppSummary[]>([]);
  let terms = $state<{ id: string; title: string; profile: string }[]>([]);

  const SETTINGS: [string, string][] = [
    ['general', 'General'],
    ['security', 'Sign-in & security'],
    ['desktop', 'Remote desktop'],
    ['terminal', 'Terminal'],
    ['network', 'Network & Tailscale'],
    ['updates', 'Updates'],
    ['audit', 'Activity log'],
    ['about', 'About and backup'],
  ];

  onMount(() => {
    input?.focus();
    get<{ apps: AppSummary[] }>('/api/apps').then((r) => (actions = r.apps), () => {});
    get<any[]>('/api/term').then((r) => (terms = r.filter((t) => !t.exited)), () => {});
  });

  function looksLikePath(s: string) {
    return /^([A-Za-z]:[\\/]|\\\\|\/|~\/)/.test(s.trim());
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

  function recentItem(r: RecentItem): Item {
    const icon = r.kind === 'folder' ? Folder : r.kind === 'file' ? FileText : r.kind === 'terminal' ? SquareTerminal : Zap;
    return { id: 'r:' + r.kind + r.key, label: r.label, hint: r.hint, group: 'Recent', icon, run: () => r.open() };
  }

  const items = $derived.by((): Item[] => {
    const all: Item[] = [];
    const query = q.trim();
    if (looksLikePath(query)) {
      all.push({ id: 'path', label: `Open ${query}`, hint: 'in Files or Editor', group: 'Path', icon: Folder, run: () => openPath(query) });
      all.push({ id: 'path-term', label: `Terminal in ${query}`, group: 'Path', icon: SquareTerminal, run: () => go('terminal', [], { new: '1', cwd: query }) });
    }
    for (const a of builtinApps) {
      if (a.needs === 'desktop' && app.summary?.caps.desktop === false) continue;
      all.push({ id: 'app:' + a.id, label: a.name, hint: a.description, group: 'Apps', icon: a.icon, color: a.color, run: () => go(a.id) });
    }
    for (const t of terms) all.push({ id: 'term:' + t.id, label: t.title || t.profile, hint: 'Terminal session', group: 'Terminals', icon: SquareTerminal, run: () => go('terminal', [t.id]) });
    for (const a of actions) {
      if (a.error) continue;
      all.push({ id: 'act:' + a.id, label: a.name, hint: a.description || 'Run', group: 'Your apps', appIcon: a.icon, color: a.color, run: () => runApp(a) });
    }
    for (const [id, name] of SETTINGS) all.push({ id: 'set:' + id, label: `Settings: ${name}`, group: 'Settings', icon: Settings2, run: () => go('settings', [id]) });
    const rec = recent.items.map(recentItem);
    if (!query) return [...rec.slice(0, 6), ...all.filter((i) => i.group === 'Apps' || i.group === 'Terminals' || i.group === 'Your apps')];
    const scored = [...rec, ...all]
      .map((i) => ({ i, s: i.group === 'Path' ? 1e6 : Math.max(score(query, i.label), score(query, i.hint ?? '') * 0.5) }))
      .filter((x) => x.s > 0)
      .sort((a, b) => b.s - a.s);
    const seen = new Set<string>();
    return scored.map((x) => x.i).filter((i) => !seen.has(i.label + i.group) && seen.add(i.label + i.group)).slice(0, 40);
  });

  $effect(() => {
    q;
    sel = 0;
  });

  async function choose(i: Item | undefined) {
    if (!i) return;
    onclose();
    await i.run();
  }

  async function key(e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || (e.key === 'n' && e.ctrlKey)) sel = Math.min(items.length - 1, sel + 1);
    else if (e.key === 'ArrowUp' || (e.key === 'p' && e.ctrlKey)) sel = Math.max(0, sel - 1);
    else if (e.key === 'Enter') choose(items[sel]);
    else if (e.key === 'Escape') onclose();
    else return;
    e.preventDefault();
    await tick();
    list?.querySelector('.on')?.scrollIntoView({ block: 'nearest' });
  }
</script>

<div class="backdrop" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && onclose()}>
  <div class="palette card" role="dialog" aria-modal="true" aria-label="Command palette">
    <div class="field">
      <Search size={18} />
      <input bind:this={input} bind:value={q} onkeydown={key} placeholder="Apps, sessions, paths, settings…" aria-label="Search" autocomplete="off" spellcheck="false" />
      <kbd>Esc</kbd>
    </div>
    <div class="list" bind:this={list} role="listbox">
      {#each items as it, i (it.id)}
        {#if i === 0 || items[i - 1].group !== it.group}<div class="group">{it.group === 'Recent' ? 'Recent' : it.group}</div>{/if}
        <button class="item" class:on={i === sel} role="option" aria-selected={i === sel} onpointermove={() => (sel = i)} onclick={() => choose(it)}>
          <span class="ic" style={it.color ? `--c:${it.color}` : ''}>
            {#if it.appIcon}<AppIcon icon={it.appIcon} color={it.color} size={18} />{:else if it.group === 'Recent'}<Clock size={16} />{:else if it.icon}<it.icon size={17} />{/if}
          </span>
          <span class="lbl ellipsis">{it.label}</span>
          {#if it.hint}<span class="hint ellipsis">{it.hint}</span>{/if}
          {#if i === sel}<CornerDownLeft size={14} class="enter" />{/if}
        </button>
      {:else}
        <div class="none">Nothing matches “{q}”.</div>
      {/each}
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    background: rgba(8, 10, 16, 0.42);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding: max(10vh, 16px) 12px 12px;
  }
  .palette {
    width: min(620px, 100%);
    max-height: min(70vh, 560px);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    padding: 0;
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.35);
  }
  .field {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 14px;
    border-bottom: 1px solid var(--line);
    color: var(--dim);
  }
  .field input {
    flex: 1;
    min-width: 0;
    height: 52px;
    border: 0;
    outline: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    font-size: 16px;
  }
  @media (max-width: 720px) {
    kbd {
      display: none;
    }
  }
  kbd {
    font: 11px/1 var(--mono, monospace);
    padding: 4px 6px;
    border: 1px solid var(--line);
    border-radius: 5px;
  }
  .list {
    overflow-y: auto;
    padding: 6px;
  }
  .group {
    padding: 10px 10px 4px;
    font-size: 11.5px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--dim);
  }
  .item {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 9px 10px;
    border: 0;
    border-radius: 8px;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .item.on {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .ic {
    flex: none;
    width: 26px;
    height: 26px;
    display: grid;
    place-items: center;
    border-radius: 7px;
    color: var(--c, var(--dim));
  }
  .lbl {
    flex: none;
    max-width: 60%;
    font-weight: 500;
  }
  .hint {
    flex: 1;
    min-width: 0;
    color: var(--dim);
    font-size: 13px;
  }
  .item :global(.enter) {
    flex: none;
    margin-left: auto;
    color: var(--dim);
  }
  .none {
    padding: 22px;
    text-align: center;
    color: var(--dim);
  }
</style>
