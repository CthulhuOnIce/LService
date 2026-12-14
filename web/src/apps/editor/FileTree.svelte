<script lang="ts">
  // Folder tree beside the editor. Folders load when expanded; files open in a tab.
  import { ChevronRight, ChevronDown, ArrowUp, RefreshCw, X, Eye, EyeOff } from '@lucide/svelte';
  import { get, qs } from '../../lib/api';
  import { iconFor, iconColor, type Entry } from '../files/fileutil';

  let {
    root,
    active = '',
    elevated = false,
    onopen,
    onroot,
    onclose,
  }: { root: string; active?: string; elevated?: boolean; onopen: (path: string) => void; onroot: (path: string) => void; onclose: () => void } = $props();

  interface Node {
    entries: Entry[];
    parent: string | null;
    loading: boolean;
    error: string;
  }
  let nodes = $state<Record<string, Node>>({});
  let open = $state<Record<string, boolean>>({});
  let hidden = $state(localStorage.getItem('ls.ed.tree.hidden') === '1');

  async function load(path: string) {
    nodes[path] = { entries: nodes[path]?.entries ?? [], parent: nodes[path]?.parent ?? null, loading: true, error: '' };
    try {
      const r = await get<{ path: string; parent: string | null; entries: Entry[] }>(`/api/fs/list${qs({ path, hidden: hidden ? 'true' : undefined, elevated: elevated ? 'true' : undefined })}`);
      const dirs = r.entries.filter((e) => e.kind === 'dir' || e.target_dir).sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
      const files = r.entries.filter((e) => !(e.kind === 'dir' || e.target_dir)).sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
      nodes[path] = { entries: [...dirs, ...files], parent: r.parent, loading: false, error: '' };
    } catch (e) {
      nodes[path] = { entries: [], parent: null, loading: false, error: e instanceof Error ? e.message : String(e) };
    }
  }

  $effect(() => {
    if (root && !nodes[root]) load(root);
  });

  function toggle(e: Entry) {
    const p = e.target_dir && e.target ? e.target : e.path;
    open[e.path] = !open[e.path];
    if (open[e.path] && !nodes[p]) load(p);
  }
  const dirPath = (e: Entry) => (e.target_dir && e.target ? e.target : e.path);
  const isDir = (e: Entry) => e.kind === 'dir' || e.target_dir;

  /** Visible rows, depth-first through the expanded folders. */
  const rows = $derived.by(() => {
    const out: { e: Entry; depth: number }[] = [];
    const walk = (p: string, depth: number) => {
      for (const e of nodes[p]?.entries ?? []) {
        out.push({ e, depth });
        if (isDir(e) && open[e.path] && depth < 24) walk(dirPath(e), depth + 1);
      }
    };
    walk(root, 0);
    return out;
  });

  function refresh() {
    const opened = rows.filter((r) => isDir(r.e) && open[r.e.path]).map((r) => dirPath(r.e));
    nodes = {};
    load(root);
    opened.forEach(load);
  }
  function toggleHidden() {
    hidden = !hidden;
    localStorage.setItem('ls.ed.tree.hidden', hidden ? '1' : '0');
    refresh();
  }
  const rootName = $derived(root.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || root);
  const node = $derived(nodes[root]);
</script>

<aside class="tree" aria-label="Folder">
  <header>
    <button class="btn ghost icon sm" title="Parent folder" aria-label="Parent folder" disabled={!node?.parent} onclick={() => node?.parent && onroot(node.parent)}><ArrowUp size={15} /></button>
    <span class="name ellipsis" title={root}>{rootName}</span>
    <button class="btn ghost icon sm" title={hidden ? 'Hide hidden files' : 'Show hidden files'} aria-label="Hidden files" onclick={toggleHidden}>
      {#if hidden}<EyeOff size={15} />{:else}<Eye size={15} />{/if}
    </button>
    <button class="btn ghost icon sm" title="Refresh" aria-label="Refresh folder" onclick={refresh}><RefreshCw size={14} /></button>
    <button class="btn ghost icon sm" title="Hide folder" aria-label="Hide folder" onclick={onclose}><X size={15} /></button>
  </header>
  <div class="rows" role="tree">
    {#if node?.error}
      <div class="dim small pad">{node.error}</div>
    {:else if node?.loading && !rows.length}
      <div class="pad"><span class="spinner sm"></span></div>
    {/if}
    {#each rows as { e, depth } (e.path)}
      {@const Icon = isDir(e) ? (open[e.path] ? ChevronDown : ChevronRight) : iconFor(e)}
      <button
        class="row"
        class:on={e.path === active}
        role="treeitem"
        aria-selected={e.path === active}
        aria-expanded={isDir(e) ? !!open[e.path] : undefined}
        style="padding-left:{8 + depth * 14}px"
        title={e.path}
        onclick={() => (isDir(e) ? toggle(e) : onopen(e.path))}
        ondblclick={() => isDir(e) && onroot(dirPath(e))}
      >
        <span class="ic" style={isDir(e) ? '' : `color:${iconColor(e)}`}><Icon size={14} /></span>
        <span class="ellipsis" class:dim={e.hidden}>{e.name}</span>
        {#if isDir(e) && open[e.path] && nodes[dirPath(e)]?.loading}<span class="spinner xs"></span>{/if}
      </button>
    {/each}
  </div>
</aside>

<style>
  .tree {
    width: 240px;
    flex: none;
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--line);
    background: var(--bg-2);
  }
  header {
    flex: none;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 4px 4px 4px 4px;
    border-bottom: 1px solid var(--line);
  }
  .name {
    flex: 1;
    min-width: 0;
    font-weight: 600;
    font-size: 12.5px;
    padding: 0 4px;
  }
  .rows {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 4px 0 calc(8px + var(--safe-bottom));
  }
  .row {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding-right: 8px;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    font-size: 13px;
    text-align: left;
    cursor: pointer;
  }
  .row:hover {
    background: var(--bg-3);
  }
  .row.on {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
  }
  .ic {
    flex: none;
    display: grid;
    place-items: center;
    width: 16px;
    color: var(--fg-2);
  }
  .pad {
    padding: 10px 12px;
  }
  .spinner.xs {
    width: 10px;
    height: 10px;
  }
</style>
