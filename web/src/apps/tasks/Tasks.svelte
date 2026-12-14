<script lang="ts">
  import { onDestroy } from 'svelte';
  import AppBar from '../../components/AppBar.svelte';
  import Modal from '../../components/Modal.svelte';
  import Chart from './Chart.svelte';
  import { get, post, req, qs, wsUrl, fmtBytes, fmtDuration, fmtTime } from '../../lib/api';
  import { toast, toastError, isTouch } from '../../lib/state.svelte';
  import { pane } from '../../lib/pane.svelte';
  import { openMenu } from '../../lib/menu.svelte';
  import { confirmDialog, promptDialog } from '../../lib/dialog.svelte';
  import { builtinApps } from '../../lib/apps';
  import type { MenuItem } from '../../components/Menu.svelte';
  import { Search, X, Skull, Pause, Play, Gauge, Cpu, FolderOpen, Copy, Info, ListTree, RefreshCw, Square, RotateCw, Power, LogOut, Lock, MessageSquare, MoreVertical, ChevronRight, ChevronDown, ArrowUp, ArrowDown } from '@lucide/svelte';

  const P = pane();
  const { route, replaceRoute } = P;

  interface Proc { pid: number; ppid: number | null; name: string; exe: string; cmd: string; user: string; cpu: number; mem: number; vmem: number; read_bps: number; write_bps: number; status: string; start: number }
  interface Gpu { name: string; util: number; mem_used: number; mem_total: number }
  interface Perf { ts: number; cpu: number; cores: number[]; cpu_name: string; cpu_freq: number; mem_used: number; mem_total: number; swap_used: number; swap_total: number; net_rx_bps: number; net_tx_bps: number; disk_read_bps: number; disk_write_bps: number; gpu: Gpu[]; procs: number; uptime: number }
  interface Svc { name: string; display: string; description: string; state: string; start: string; pid: number | null }
  interface Startup { id: string; name: string; command: string; location: string; enabled: boolean }
  interface Sess { id: string; user: string; state: string; kind: string; since: number | null }

  const meta = builtinApps.find((a) => a.id === 'tasks')!;
  const TABS = [
    { id: 'processes', name: 'Processes' },
    { id: 'performance', name: 'Performance' },
    { id: 'services', name: 'Services' },
    { id: 'startup', name: 'Startup' },
    { id: 'users', name: 'Users' },
  ] as const;
  type TabId = (typeof TABS)[number]['id'];
  let tab = $state<TabId>((route.path[0] as TabId) || 'processes');
  $effect(() => {
    const p = route.path[0] as TabId;
    if (route.app === 'tasks' && p && p !== tab && TABS.some((t) => t.id === p)) tab = p;
  });
  function setTab(t: TabId) {
    tab = t;
    replaceRoute('tasks', [t]);
  }

  // ---------- processes ----------
  let procs = $state<Proc[]>([]);
  let sysCpu = $state(0);
  let sysMem = $state({ used: 0, total: 1 });
  let filter = $state('');
  let sortKey = $state<'name' | 'pid' | 'cpu' | 'mem' | 'io' | 'user'>('cpu');
  let sortAsc = $state(false);
  let tree = $state(localStorage.getItem('ls.tasks.tree') === '1');
  let expanded = $state<Set<number>>(new Set());
  let selPid = $state<number | null>(null);
  let paused = $state(false);
  let details = $state<Proc | null>(null);
  let procWs: WebSocket | null = null;
  let autoExpanded = false;

  function openProcWs() {
    procWs?.close();
    const ws = new WebSocket(wsUrl('/api/proc/stream'));
    procWs = ws;
    ws.onmessage = (e) => {
      if (paused) return;
      const d = JSON.parse(e.data);
      procs = d.procs;
      sysCpu = d.cpu;
      sysMem = { used: d.mem_used, total: d.mem_total };
    };
    ws.onclose = () => {
      if (procWs === ws) setTimeout(() => procWs === ws && tab === 'processes' && openProcWs(), 2000);
    };
  }

  const ioOf = (p: Proc) => p.read_bps + p.write_bps;
  function cmp(a: Proc, b: Proc) {
    const m = sortAsc ? 1 : -1;
    switch (sortKey) {
      case 'name':
        return a.name.localeCompare(b.name) * m;
      case 'user':
        return a.user.localeCompare(b.user) * m;
      case 'pid':
        return (a.pid - b.pid) * m;
      case 'mem':
        return (a.mem - b.mem) * m;
      case 'io':
        return (ioOf(a) - ioOf(b)) * m;
      default:
        return (a.cpu - b.cpu || a.mem - b.mem) * m;
    }
  }

  interface Row { p: Proc; depth: number; kids: number; aggCpu: number; aggMem: number }
  const rows = $derived.by((): Row[] => {
    const f = filter.trim().toLowerCase();
    if (f || !tree) {
      const list = f ? procs.filter((p) => p.name.toLowerCase().includes(f) || String(p.pid) === f || p.cmd.toLowerCase().includes(f) || p.user.toLowerCase().includes(f)) : procs.slice();
      return list.sort(cmp).map((p) => ({ p, depth: 0, kids: 0, aggCpu: p.cpu, aggMem: p.mem }));
    }
    const byPid = new Map(procs.map((p) => [p.pid, p]));
    const children = new Map<number, Proc[]>();
    const roots: Proc[] = [];
    for (const p of procs) {
      if (p.ppid != null && byPid.has(p.ppid) && p.ppid !== p.pid) {
        const a = children.get(p.ppid) ?? [];
        a.push(p);
        children.set(p.ppid, a);
      } else roots.push(p);
    }
    const agg = new Map<number, { cpu: number; mem: number }>();
    const sum = (p: Proc, seen = new Set<number>()): { cpu: number; mem: number } => {
      if (agg.has(p.pid)) return agg.get(p.pid)!;
      seen.add(p.pid);
      let cpu = p.cpu,
        mem = p.mem;
      for (const c of children.get(p.pid) ?? []) {
        if (seen.has(c.pid)) continue;
        const s = sum(c, seen);
        cpu += s.cpu;
        mem += s.mem;
      }
      const r = { cpu, mem };
      agg.set(p.pid, r);
      return r;
    };
    const cmpAgg = (a: Proc, b: Proc) => {
      if (sortKey === 'cpu') return (sum(a).cpu - sum(b).cpu) * (sortAsc ? 1 : -1);
      if (sortKey === 'mem') return (sum(a).mem - sum(b).mem) * (sortAsc ? 1 : -1);
      return cmp(a, b);
    };
    const out: Row[] = [];
    const walk = (p: Proc, depth: number) => {
      const kids = children.get(p.pid) ?? [];
      const s = sum(p);
      out.push({ p, depth, kids: kids.length, aggCpu: s.cpu, aggMem: s.mem });
      if (expanded.has(p.pid) && depth < 40) for (const c of kids.slice().sort(cmpAgg)) walk(c, depth + 1);
    };
    if (!autoExpanded && roots.length && roots.length <= 3) {
      // A single init process (Linux/macOS) would hide everything; open the top level once.
      autoExpanded = true;
      queueMicrotask(() => (expanded = new Set([...expanded, ...roots.map((r) => r.pid)])));
    }
    roots.sort(cmpAgg).forEach((r) => walk(r, 0));
    return out;
  });

  function sortBy(k: typeof sortKey) {
    if (sortKey === k) sortAsc = !sortAsc;
    else {
      sortKey = k;
      sortAsc = k === 'name' || k === 'user' || k === 'pid';
    }
  }
  function toggleExp(pid: number) {
    const s = new Set(expanded);
    if (s.has(pid)) s.delete(pid);
    else s.add(pid);
    expanded = s;
  }

  async function procAct(p: Proc, action: string, body?: any) {
    try {
      await req(`/api/proc/${p.pid}/${action}`, { method: 'POST', body: body ?? {} });
      if (action === 'kill' || action === 'kill_tree') {
        procs = procs.filter((x) => x.pid !== p.pid);
        toast('ok', `Ended ${p.name}`);
      }
    } catch (e) {
      toastError(e, `Could not ${action.replace('_', ' ')} ${p.name}`);
    }
  }

  async function endTask(p: Proc, treeKill = false) {
    if (!(await confirmDialog(`End ${treeKill ? 'process tree of ' : ''}“${p.name}” (${p.pid})?`, 'Unsaved data in that program will be lost.', { ok: 'End task', danger: true }))) return;
    procAct(p, treeKill ? 'kill_tree' : 'kill');
  }

  let affinity = $state<{ p: Proc; cpus: boolean[] } | null>(null);

  function procMenu(e: MouseEvent, p: Proc) {
    e.preventDefault();
    selPid = p.pid;
    const prio = (v: string, l: string): MenuItem => ({ label: l, run: () => procAct(p, 'priority', { priority: v }) });
    const items: MenuItem[] = [
      { label: `${p.name} · ${p.pid}`, disabled: true },
      { sep: true },
      { label: 'End task', icon: X, danger: true, hint: 'Del', run: () => endTask(p) },
      { label: 'End process tree', icon: Skull, danger: true, run: () => endTask(p, true) },
      { label: 'Suspend', icon: Pause, run: () => procAct(p, 'suspend') },
      { label: 'Resume', icon: Play, run: () => procAct(p, 'resume') },
      { sep: true },
      { label: 'Priority', disabled: true, icon: Gauge },
      prio('realtime', '　Realtime'),
      prio('high', '　High'),
      prio('above', '　Above normal'),
      prio('normal', '　Normal'),
      prio('below', '　Below normal'),
      prio('idle', '　Low'),
      { label: 'Set affinity…', icon: Cpu, run: () => (affinity = { p, cpus: Array.from({ length: perf?.cores.length || navigator.hardwareConcurrency || 4 }, () => true) }) },
      { sep: true },
      { label: 'Open file location', icon: FolderOpen, run: () => procAct(p, 'open_location') },
      { label: 'Copy command line', icon: Copy, run: () => navigator.clipboard?.writeText(p.cmd || p.exe).then(() => toast('ok', 'Copied')) },
      { label: 'Details', icon: Info, run: () => (details = p) },
    ];
    openMenu(e, items);
  }

  async function saveAffinity() {
    if (!affinity) return;
    const cpus = affinity.cpus.map((v, i) => (v ? i : -1)).filter((i) => i >= 0);
    if (!cpus.length) return toast('error', 'Pick at least one CPU');
    await procAct(affinity.p, 'affinity', { cpus });
    affinity = null;
  }

  function procKey(e: KeyboardEvent) {
    if (tab !== 'processes' || (e.target as HTMLElement).closest('input, textarea')) return;
    const p = procs.find((x) => x.pid === selPid);
    if (e.key === 'Delete' && p) endTask(p);
  }

  // ---------- performance ----------
  const N = 60;
  let perf = $state<Perf | null>(null);
  let hist = $state({ cpu: [] as number[], mem: [] as number[], rx: [] as number[], tx: [] as number[], dr: [] as number[], dw: [] as number[], cores: [] as number[][], gpu: [] as number[][] });
  let perfSel = $state<'cpu' | 'mem' | 'net' | 'disk' | `gpu${number}`>('cpu');
  let perfWs: WebSocket | null = null;
  const push = (a: number[], v: number) => {
    a.push(v);
    if (a.length > N) a.shift();
  };
  function openPerfWs() {
    perfWs?.close();
    const ws = new WebSocket(wsUrl('/api/perf/stream'));
    perfWs = ws;
    ws.onmessage = (e) => {
      const p: Perf = JSON.parse(e.data);
      perf = p;
      const h = hist;
      push(h.cpu, p.cpu);
      push(h.mem, p.mem_used);
      push(h.rx, p.net_rx_bps);
      push(h.tx, p.net_tx_bps);
      push(h.dr, p.disk_read_bps);
      push(h.dw, p.disk_write_bps);
      p.cores.forEach((c, i) => push((h.cores[i] ??= []), c));
      p.gpu.forEach((g, i) => push((h.gpu[i] ??= []), g.util));
      hist = { ...h };
    };
    ws.onclose = () => {
      if (perfWs === ws) setTimeout(() => perfWs === ws && openPerfWs(), 2000);
    };
  }
  const pct = (v: number) => `${v.toFixed(0)}%`;
  const rate = (v: number) => `${fmtBytes(v)}/s`;

  // ---------- services ----------
  let services = $state<Svc[] | null>(null);
  let svcFilter = $state('');
  let svcOnlyRunning = $state(false);
  let svcLoading = $state(false);
  const svcShown = $derived(
    (services ?? []).filter((s) => {
      const f = svcFilter.toLowerCase();
      return (!svcOnlyRunning || s.state === 'running') && (!f || s.name.toLowerCase().includes(f) || s.display.toLowerCase().includes(f) || s.description.toLowerCase().includes(f));
    }),
  );
  async function loadServices() {
    svcLoading = true;
    try {
      services = await get<Svc[]>('/api/services');
    } catch (e) {
      toastError(e, 'Could not list services');
      services = [];
    } finally {
      svcLoading = false;
    }
  }
  async function svcAct(s: Svc, action: string) {
    if ((action === 'stop' || action === 'disabled') && !(await confirmDialog(`${action === 'stop' ? 'Stop' : 'Disable'} “${s.display || s.name}”?`, s.description || undefined, { ok: action === 'stop' ? 'Stop' : 'Disable', danger: true }))) return;
    try {
      await post(`/api/services/${encodeURIComponent(s.name)}/${action}`);
      toast('ok', `${s.display || s.name}: ${action === 'auto' ? 'automatic start' : action === 'manual' ? 'manual start' : action}`);
      setTimeout(loadServices, 700);
    } catch (e) {
      toastError(e, `Could not ${action} ${s.name}`);
    }
  }
  let svcInfo = $state<null | { s: Svc; on: string[] | null; by: string[] | null; error: string }>(null);
  async function showSvc(s: Svc) {
    svcInfo = { s, on: null, by: null, error: '' };
    try {
      const d = await get<{ depends_on: string[]; required_by: string[] }>(`/api/services/deps${qs({ name: s.name })}`);
      if (svcInfo?.s === s) svcInfo = { s, on: d.depends_on, by: d.required_by, error: '' };
    } catch (e) {
      if (svcInfo?.s === s) svcInfo = { s, on: [], by: [], error: e instanceof Error ? e.message : String(e) };
    }
  }
  function svcByName(n: string) {
    return services?.find((x) => x.name === n || x.name === n + '.service');
  }

  function svcMenu(e: MouseEvent, s: Svc) {
    e.preventDefault();
    openMenu(e, [
      { label: s.display || s.name, disabled: true },
      { sep: true },
      { label: 'Details and dependencies', icon: Info, run: () => showSvc(s) },
      { label: 'Start', icon: Play, disabled: s.state === 'running', run: () => svcAct(s, 'start') },
      { label: 'Stop', icon: Square, disabled: s.state !== 'running', danger: true, run: () => svcAct(s, 'stop') },
      { label: 'Restart', icon: RotateCw, run: () => svcAct(s, 'restart') },
      { sep: true },
      { label: 'Startup type', disabled: true },
      { label: (s.start === 'auto' ? '● ' : '　') + 'Automatic', run: () => svcAct(s, 'auto') },
      { label: (s.start === 'manual' ? '● ' : '　') + 'Manual', run: () => svcAct(s, 'manual') },
      { label: (s.start === 'disabled' ? '● ' : '　') + 'Disabled', danger: true, run: () => svcAct(s, 'disabled') },
      ...(s.pid ? [{ sep: true }, { label: `Go to process ${s.pid}`, icon: ListTree, run: () => ((filter = String(s.pid)), setTab('processes')) }] : []),
    ]);
  }
  const svcTone = (st: string) => (st === 'running' ? 'ok' : st === 'failed' ? 'danger' : st === 'starting' || st === 'stopping' ? 'warn' : '');

  // ---------- startup ----------
  let startup = $state<Startup[] | null>(null);
  async function loadStartup() {
    try {
      startup = await get<Startup[]>('/api/startup');
    } catch (e) {
      toastError(e);
      startup = [];
    }
  }
  async function setStartup(s: Startup, enabled: boolean) {
    try {
      await post(`/api/startup/${encodeURIComponent(s.id)}`, { enabled });
      s.enabled = enabled;
    } catch (e) {
      toastError(e, 'Could not change startup item');
      loadStartup();
    }
  }

  // ---------- users ----------
  let sessions = $state<Sess[] | null>(null);
  async function loadSessions() {
    try {
      sessions = await get<Sess[]>('/api/sessions');
    } catch (e) {
      toastError(e);
      sessions = [];
    }
  }
  async function sessAct(s: Sess, action: string) {
    let message = '';
    if (action === 'message') {
      const m = await promptDialog(`Message to ${s.user}`, '', { ok: 'Send', multiline: true });
      if (!m) return;
      message = m;
    } else if (action === 'logoff' && !(await confirmDialog(`Sign out ${s.user}?`, 'Their open programs close without saving.', { ok: 'Sign out', danger: true }))) return;
    try {
      await req(`/api/sessions/${encodeURIComponent(s.id)}/${action}?message=${encodeURIComponent(message)}`, { method: 'POST' });
      toast('ok', action === 'message' ? 'Message sent' : 'Done');
      setTimeout(loadSessions, 800);
    } catch (e) {
      toastError(e);
    }
  }

  // ---------- lifecycle: only stream what is on screen ----------
  $effect(() => {
    if (tab === 'processes') openProcWs();
    else {
      const w = procWs;
      procWs = null;
      w?.close();
    }
    if (tab === 'services' && !services) loadServices();
    if (tab === 'startup' && !startup) loadStartup();
    if (tab === 'users') loadSessions();
  });
  // perf feeds the header meters too, so it always runs while the app is open
  openPerfWs();
  $effect(() => localStorage.setItem('ls.tasks.tree', tree ? '1' : '0'));

  onDestroy(() => {
    const a = procWs,
      b = perfWs;
    procWs = perfWs = null;
    a?.close();
    b?.close();
  });

  const memPct = $derived(perf?.mem_total ? (perf.mem_used / perf.mem_total) * 100 : sysMem.total ? (sysMem.used / sysMem.total) * 100 : NaN);
  const SortIcon = $derived(sortAsc ? ArrowUp : ArrowDown);
</script>

<svelte:window onkeydown={procKey} />

<div class="tasks">
  <AppBar title={meta.name} icon={meta.icon} color={meta.color}>
    <span class="meter" title="CPU"><Cpu size={14} /> {(perf?.cpu ?? sysCpu).toFixed(0)}%</span>
    <span class="meter" title="Memory">RAM {Number.isFinite(memPct) ? memPct.toFixed(0) + '%' : '–'}</span>
  </AppBar>

  <nav class="tabs" aria-label="Sections">
    {#each TABS as t}
      <button class:on={tab === t.id} onclick={() => setTab(t.id)}>{t.name}</button>
    {/each}
  </nav>

  {#if tab === 'processes'}
    <div class="tools">
      <div class="search"><Search size={15} /><input placeholder="Filter by name, PID, user or command" bind:value={filter} />{#if filter}<button class="btn ghost icon sm" aria-label="Clear" onclick={() => (filter = '')}><X size={14} /></button>{/if}</div>
      <button class="btn ghost sm" class:on={tree} title="Show as tree" onclick={() => (tree = !tree)}><ListTree size={16} /> <span class="lbl">Tree</span></button>
      <button class="btn ghost sm" class:on={paused} title="Pause updates" onclick={() => (paused = !paused)}>{#if paused}<Play size={16} />{:else}<Pause size={16} />{/if} <span class="lbl">{paused ? 'Resume' : 'Pause'}</span></button>
      {#if !P.narrow}<span class="dim small">{procs.length} processes</span>{/if}
    </div>
    <div class="table-wrap">
      {#if !procs.length}
        <div class="empty"><span class="spinner"></span></div>
      {:else}
        <table class="procs">
          <thead>
            <tr>
              <th class="name"><button onclick={() => sortBy('name')}>Name {#if sortKey === 'name'}<SortIcon size={12} />{/if}</button></th>
              {#if !P.narrow}<th class="n"><button onclick={() => sortBy('pid')}>PID {#if sortKey === 'pid'}<SortIcon size={12} />{/if}</button></th>
                <th><button onclick={() => sortBy('user')}>User {#if sortKey === 'user'}<SortIcon size={12} />{/if}</button></th>{/if}
              <th class="n"><button onclick={() => sortBy('cpu')}>CPU {#if sortKey === 'cpu'}<SortIcon size={12} />{/if}</button></th>
              <th class="n"><button onclick={() => sortBy('mem')}>Memory {#if sortKey === 'mem'}<SortIcon size={12} />{/if}</button></th>
              {#if !P.narrow}<th class="n"><button onclick={() => sortBy('io')}>Disk {#if sortKey === 'io'}<SortIcon size={12} />{/if}</button></th>{/if}
              <th class="act"></th>
            </tr>
          </thead>
          <tbody>
            {#each rows as r (r.p.pid)}
              {@const p = r.p}
              {@const cpu = tree && !expanded.has(p.pid) ? r.aggCpu : p.cpu}
              {@const mem = tree && !expanded.has(p.pid) ? r.aggMem : p.mem}
              <tr class:sel={selPid === p.pid} class:stopped={p.status === 'stopped'} onclick={() => (selPid = p.pid)} ondblclick={() => (details = p)} oncontextmenu={(e) => procMenu(e, p)}>
                <td class="name" title={p.cmd || p.exe}><div class="nm" style="padding-left:{r.depth * 16}px">
                  {#if tree && r.kids}
                    <button class="exp" aria-label={expanded.has(p.pid) ? 'Collapse' : 'Expand'} onclick={(e) => (e.stopPropagation(), toggleExp(p.pid))}>{#if expanded.has(p.pid)}<ChevronDown size={14} />{:else}<ChevronRight size={14} />{/if}</button>
                  {:else if tree}<span class="exp"></span>{/if}
                  <span class="ellipsis">{p.name}</span>
                  {#if tree && r.kids && !expanded.has(p.pid)}<span class="kids">{r.kids}</span>{/if}
                  {#if p.status === 'stopped'}<span class="badge">suspended</span>{/if}
                  {#if P.narrow}<span class="sub dim">{p.pid} · {p.user}</span>{/if}
                </div></td>
                {#if !P.narrow}<td class="n dim">{p.pid}</td><td class="dim ellipsis user">{p.user}</td>{/if}
                <td class="n heat" style="--h:{Math.min(1, cpu / 50)}">{cpu.toFixed(1)}%</td>
                <td class="n heat" style="--h:{Math.min(1, mem / (sysMem.total * 0.25))}">{fmtBytes(mem)}</td>
                {#if !P.narrow}<td class="n dim">{ioOf(p) ? rate(ioOf(p)) : '—'}</td>{/if}
                <td class="act"><button class="btn ghost icon sm" aria-label="Actions for {p.name}" onclick={(e) => (e.stopPropagation(), procMenu(e, p))}><MoreVertical size={16} /></button></td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </div>
  {:else if tab === 'performance'}
    <div class="perf">
      {#if !perf}
        <div class="empty"><span class="spinner"></span></div>
      {:else}
        <div class="res">
          <button class:on={perfSel === 'cpu'} onclick={() => (perfSel = 'cpu')}>
            <span class="rn">CPU</span><span class="rv">{pct(perf.cpu)}{perf.cpu_freq ? ` · ${(perf.cpu_freq / 1000).toFixed(2)} GHz` : ''}</span>
            <Chart series={[{ name: 'CPU', values: hist.cpu, color: 'var(--series-1)' }]} max={100} height={36} compact points={N} />
          </button>
          <button class:on={perfSel === 'mem'} onclick={() => (perfSel = 'mem')}>
            <span class="rn">Memory</span><span class="rv">{fmtBytes(perf.mem_used)} / {fmtBytes(perf.mem_total)}</span>
            <Chart series={[{ name: 'Memory', values: hist.mem, color: 'var(--series-1)' }]} max={perf.mem_total} height={36} compact points={N} />
          </button>
          <button class:on={perfSel === 'disk'} onclick={() => (perfSel = 'disk')}>
            <span class="rn">Disk</span><span class="rv">R {rate(perf.disk_read_bps)} · W {rate(perf.disk_write_bps)}</span>
            <Chart series={[{ name: 'Read', values: hist.dr, color: 'var(--series-1)' }, { name: 'Write', values: hist.dw, color: 'var(--series-2)' }]} height={36} compact points={N} />
          </button>
          <button class:on={perfSel === 'net'} onclick={() => (perfSel = 'net')}>
            <span class="rn">Network</span><span class="rv">↓ {rate(perf.net_rx_bps)} · ↑ {rate(perf.net_tx_bps)}</span>
            <Chart series={[{ name: 'Receive', values: hist.rx, color: 'var(--series-1)' }, { name: 'Send', values: hist.tx, color: 'var(--series-2)' }]} height={36} compact points={N} />
          </button>
          {#each perf.gpu as g, i}
            <button class:on={perfSel === `gpu${i}`} onclick={() => (perfSel = `gpu${i}`)}>
              <span class="rn">GPU {perf.gpu.length > 1 ? i : ''}</span><span class="rv">{pct(g.util)}</span>
              <Chart series={[{ name: 'GPU', values: hist.gpu[i] ?? [], color: 'var(--series-1)' }]} max={100} height={36} compact points={N} />
            </button>
          {/each}
        </div>
        <div class="detail">
          {#if perfSel === 'cpu'}
            <div class="dh"><h2>CPU</h2><span class="dim ellipsis">{perf.cpu_name}</span></div>
            <Chart label="CPU utilization, last 60 seconds" series={[{ name: 'CPU', values: hist.cpu, color: 'var(--series-1)' }]} max={100} fmt={pct} height={P.narrow ? 150 : 220} points={N} />
            <div class="stats">
              <div><span>Utilization</span><b>{pct(perf.cpu)}</b></div>
              {#if perf.cpu_freq}<div><span>Speed</span><b>{(perf.cpu_freq / 1000).toFixed(2)} GHz</b></div>{/if}
              <div><span>Logical processors</span><b>{perf.cores.length}</b></div>
              <div><span>Processes</span><b>{perf.procs}</b></div>
              <div><span>Up time</span><b>{fmtDuration(perf.uptime)}</b></div>
            </div>
            <h3>Per logical processor</h3>
            <div class="cores">
              {#each perf.cores as c, i}
                <div class="core" title="CPU {i}: {c.toFixed(0)}%">
                  <Chart series={[{ name: `CPU ${i}`, values: hist.cores[i] ?? [], color: 'var(--series-1)' }]} max={100} height={42} compact points={N} />
                  <span class="dim">{i} · {c.toFixed(0)}%</span>
                </div>
              {/each}
            </div>
          {:else if perfSel === 'mem'}
            <div class="dh"><h2>Memory</h2><span class="dim">{fmtBytes(perf.mem_total)} total</span></div>
            <Chart label="Memory in use, last 60 seconds" series={[{ name: 'In use', values: hist.mem, color: 'var(--series-1)' }]} max={perf.mem_total} fmt={(v) => fmtBytes(v)} height={P.narrow ? 150 : 220} points={N} />
            <div class="stats">
              <div><span>In use</span><b>{fmtBytes(perf.mem_used)}</b></div>
              <div><span>Available</span><b>{fmtBytes(perf.mem_total - perf.mem_used)}</b></div>
              <div><span>Used</span><b>{memPct.toFixed(0)}%</b></div>
              {#if perf.swap_total}<div><span>Swap / page file</span><b>{fmtBytes(perf.swap_used)} / {fmtBytes(perf.swap_total)}</b></div>{/if}
            </div>
          {:else if perfSel === 'disk'}
            <div class="dh"><h2>Disk</h2><span class="dim">all drives</span></div>
            <Chart label="Disk throughput, last 60 seconds" series={[{ name: 'Read', values: hist.dr, color: 'var(--series-1)' }, { name: 'Write', values: hist.dw, color: 'var(--series-2)' }]} fmt={rate} height={P.narrow ? 150 : 220} points={N} />
          {:else if perfSel === 'net'}
            <div class="dh"><h2>Network</h2><span class="dim">all adapters</span></div>
            <Chart label="Network throughput, last 60 seconds" series={[{ name: 'Receive', values: hist.rx, color: 'var(--series-1)' }, { name: 'Send', values: hist.tx, color: 'var(--series-2)' }]} fmt={rate} height={P.narrow ? 150 : 220} points={N} />
          {:else}
            {@const i = Number(perfSel.slice(3))}
            {@const g = perf.gpu[i]}
            {#if g}
              <div class="dh"><h2>GPU {i}</h2><span class="dim ellipsis">{g.name}</span></div>
              <Chart label="GPU utilization, last 60 seconds" series={[{ name: 'GPU', values: hist.gpu[i] ?? [], color: 'var(--series-1)' }]} max={100} fmt={pct} height={P.narrow ? 150 : 220} points={N} />
              <div class="stats">
                <div><span>Utilization</span><b>{pct(g.util)}</b></div>
                {#if g.mem_total}<div><span>Dedicated memory</span><b>{fmtBytes(g.mem_used)} / {fmtBytes(g.mem_total)}</b></div>{/if}
              </div>
            {/if}
          {/if}
        </div>
      {/if}
    </div>
  {:else if tab === 'services'}
    <div class="tools">
      <div class="search"><Search size={15} /><input placeholder="Filter services" bind:value={svcFilter} /></div>
      <label class="row small chk"><input type="checkbox" bind:checked={svcOnlyRunning} /> Running only</label>
      <button class="btn ghost icon sm" aria-label="Refresh" onclick={loadServices}><RefreshCw size={16} class={svcLoading ? 'spin' : ''} /></button>
      <span class="dim small">{svcShown.length}</span>
    </div>
    <div class="table-wrap">
      {#if !services}
        <div class="empty"><span class="spinner"></span></div>
      {:else if !svcShown.length}
        <div class="empty dim">No services match.</div>
      {:else}
        <table class="svcs">
          <thead><tr><th>Service</th>{#if !P.narrow}<th>Status</th><th>Startup</th><th class="n">PID</th>{/if}<th class="act"></th></tr></thead>
          <tbody>
            {#each svcShown as s (s.name)}
              <tr oncontextmenu={(e) => svcMenu(e, s)}>
                <td class="name" title={s.description}><div class="nm">
                  <button class="linkish ellipsis" onclick={() => showSvc(s)}><b>{s.display || s.name}</b></button>
                  <span class="sub dim ellipsis">{s.display && s.display !== s.name ? s.name : ''}{P.narrow ? ` · ${s.state} · ${s.start}` : ''}</span>
                </div></td>
                {#if !P.narrow}
                  <td><span class="badge {svcTone(s.state)}">{s.state}</span></td>
                  <td class="dim">{s.start}</td>
                  <td class="n dim">{s.pid ?? ''}</td>
                {/if}
                <td class="act">
                  {#if s.state === 'running'}
                    <button class="btn ghost icon sm" title="Restart" aria-label="Restart {s.name}" onclick={() => svcAct(s, 'restart')}><RotateCw size={15} /></button>
                  {:else}
                    <button class="btn ghost icon sm" title="Start" aria-label="Start {s.name}" onclick={() => svcAct(s, 'start')}><Play size={15} /></button>
                  {/if}
                  <button class="btn ghost icon sm" aria-label="More for {s.name}" onclick={(e) => svcMenu(e, s)}><MoreVertical size={15} /></button>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </div>
  {:else if tab === 'startup'}
    <div class="table-wrap pad">
      {#if !startup}
        <div class="empty"><span class="spinner"></span></div>
      {:else if !startup.length}
        <div class="empty dim">No startup programs found.</div>
      {:else}
        <p class="dim small hint">Programs that start when you sign in. Changes apply at the next sign-in.</p>
        {#each startup as s (s.id)}
          <div class="card srow">
            <div class="grow col">
              <b class="ellipsis">{s.name}</b>
              <span class="dim small ellipsis mono" title={s.command}>{s.command}</span>
              <span class="dim small">{s.location}</span>
            </div>
            <input type="checkbox" class="switch" aria-label="Start {s.name} at sign-in" title={s.enabled ? 'Enabled' : 'Disabled'} checked={s.enabled} onchange={(e) => setStartup(s, (e.currentTarget as HTMLInputElement).checked)} />
          </div>
        {/each}
      {/if}
    </div>
  {:else if tab === 'users'}
    <div class="table-wrap pad">
      {#if !sessions}
        <div class="empty"><span class="spinner"></span></div>
      {:else if !sessions.length}
        <div class="empty dim">Nobody is signed in.</div>
      {:else}
        {#each sessions as s (s.id)}
          <div class="card srow">
            <div class="grow col">
              <b>{s.user}</b>
              <span class="dim small">Session {s.id} · {s.kind} · {s.state}{s.since ? ` · since ${fmtTime(s.since)}` : ''}</span>
            </div>
            <button class="btn ghost sm" onclick={() => sessAct(s, 'message')}><MessageSquare size={15} /> <span class="lbl">Message</span></button>
            <button class="btn ghost icon sm" aria-label="More for {s.user}" onclick={(e) =>
                openMenu(e, [
                  { label: 'Lock', icon: Lock, run: () => sessAct(s, 'lock') },
                  { label: 'Disconnect', icon: Power, run: () => sessAct(s, 'disconnect') },
                  { label: 'Sign out', icon: LogOut, danger: true, run: () => sessAct(s, 'logoff') },
                ])}><MoreVertical size={16} /></button>
          </div>
        {/each}
      {/if}
    </div>
  {/if}
</div>

{#if details}
  <Modal title={details.name} width={560} onclose={() => (details = null)}>
    <dl class="kv">
      <dt>PID</dt><dd>{details.pid}</dd>
      <dt>Parent</dt><dd>{details.ppid ?? '—'}</dd>
      <dt>User</dt><dd>{details.user || '—'}</dd>
      <dt>Status</dt><dd>{details.status}</dd>
      <dt>Started</dt><dd>{details.start ? fmtTime(details.start) : '—'}</dd>
      <dt>CPU</dt><dd>{details.cpu.toFixed(1)}%</dd>
      <dt>Memory</dt><dd>{fmtBytes(details.mem)} (virtual {fmtBytes(details.vmem)})</dd>
      <dt>Executable</dt><dd class="mono">{details.exe || '—'}</dd>
      <dt>Command</dt><dd class="mono">{details.cmd || '—'}</dd>
    </dl>
    {#snippet footer()}
      <button class="btn danger" onclick={() => { const p = details!; details = null; endTask(p); }}>End task</button>
      <button class="btn" onclick={() => (details = null)}>Close</button>
    {/snippet}
  </Modal>
{/if}

{#if svcInfo}
  {@const s = svcInfo.s}
  <Modal title={s.display || s.name} width={560} onclose={() => (svcInfo = null)}>
    <dl class="kv">
      <dt>Name</dt><dd class="mono">{s.name}</dd>
      <dt>Status</dt><dd>{s.state}{s.pid ? ` · PID ${s.pid}` : ''}</dd>
      <dt>Startup</dt><dd>{s.start}</dd>
      {#if s.description}<dt>Description</dt><dd>{s.description}</dd>{/if}
    </dl>
    {#if svcInfo.error}
      <p class="small dim">Dependencies unavailable: {svcInfo.error}</p>
    {:else}
      {#each [['Depends on', svcInfo.on], ['Needed by', svcInfo.by]] as [label, list]}
        <h4 class="deps-h">{label}</h4>
        {#if list === null}
          <p class="small dim">Loading…</p>
        {:else if !(list as string[]).length}
          <p class="small dim">Nothing</p>
        {:else}
          <div class="deps">
            {#each list as string[] as d}
              {@const other = svcByName(d)}
              {#if other}
                <button class="chip" onclick={() => showSvc(other)} title={other.description}>{other.display || d}<span class="dim"> · {other.state}</span></button>
              {:else}
                <span class="chip dim">{d}</span>
              {/if}
            {/each}
          </div>
        {/if}
      {/each}
    {/if}
    {#snippet footer()}
      <button class="btn" disabled={s.state === 'running'} onclick={() => svcAct(s, 'start')}>Start</button>
      <button class="btn" onclick={() => svcAct(s, 'restart')}>Restart</button>
      <button class="btn danger" disabled={s.state !== 'running'} onclick={() => svcAct(s, 'stop')}>Stop</button>
      <button class="btn" onclick={() => (svcInfo = null)}>Close</button>
    {/snippet}
  </Modal>
{/if}

{#if affinity}
  <Modal title="CPU affinity · {affinity.p.name}" width={440} onclose={() => (affinity = null)}>
    <p class="dim small">Which processors may run this process?</p>
    <div class="aff">
      {#each affinity.cpus as _, i}
        <label class="row small"><input type="checkbox" bind:checked={affinity.cpus[i]} /> CPU {i}</label>
      {/each}
    </div>
    {#snippet footer()}
      <button class="btn" onclick={() => affinity && (affinity.cpus = affinity.cpus.map(() => true))}>All</button>
      <button class="btn primary" onclick={saveAffinity}>Apply</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .linkish {
    all: unset;
    cursor: pointer;
    display: block;
    max-width: 100%;
  }
  .linkish:hover b,
  .linkish:focus-visible b {
    text-decoration: underline;
  }
  .deps-h {
    margin: 14px 0 6px;
    font-size: 13px;
    font-weight: 600;
  }
  .deps {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .deps .chip {
    font: inherit;
    font-size: 12.5px;
    padding: 4px 10px;
    border-radius: 999px;
    border: 1px solid var(--border);
    background: var(--bg-2);
    color: inherit;
    cursor: pointer;
  }
  .deps span.chip {
    cursor: default;
  }
  .tasks {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    --series-1: #257de0;
    --series-2: #f47230;
  }
  :global([data-theme='dark']) .tasks {
    --series-1: #338ced;
    --series-2: #e76624;
  }
  .meter {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 12.5px;
    font-variant-numeric: tabular-nums;
    color: var(--fg-2);
    padding: 3px 8px;
    border-radius: 999px;
    background: var(--bg-3);
  }
  .tabs {
    flex: none;
    display: flex;
    gap: 2px;
    overflow-x: auto;
    scrollbar-width: none;
    padding: 0 8px;
    border-bottom: 1px solid var(--line);
    background: var(--bg-2);
  }
  .tabs button {
    flex: none;
    border: 0;
    background: none;
    color: var(--fg-3);
    font: inherit;
    font-size: 14px;
    padding: 11px 12px 9px;
    border-bottom: 2px solid transparent;
    cursor: pointer;
  }
  .tabs button.on {
    color: var(--fg);
    border-bottom-color: var(--accent);
    font-weight: 600;
  }
  .tools {
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--line);
  }
  .search {
    flex: 1;
    max-width: 420px;
    display: flex;
    align-items: center;
    gap: 6px;
    height: 34px;
    padding: 0 6px 0 10px;
    border-radius: 8px;
    background: var(--bg-3);
    color: var(--fg-3);
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    font-size: 14px;
    outline: none;
  }
  .on {
    color: var(--accent);
  }
  .table-wrap {
    flex: 1;
    min-height: 0;
    overflow: auto;
  }
  .table-wrap.pad {
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    table-layout: fixed;
    font-size: 13.5px;
  }
  thead th {
    position: sticky;
    top: 0;
    z-index: 1;
    background: var(--bg);
    border-bottom: 1px solid var(--line);
    text-align: left;
    font-weight: 500;
    padding: 8px;
    font-size: 12px;
    color: var(--fg-3);
  }
  thead th:has(button) {
    padding: 0;
  }
  th button {
    width: 100%;
    border: 0;
    background: none;
    color: var(--fg-3);
    font: inherit;
    font-size: 12px;
    padding: 8px;
    text-align: inherit;
    cursor: pointer;
    display: flex;
    gap: 3px;
    align-items: center;
    justify-content: inherit;
  }
  th.n,
  td.n {
    text-align: right;
    justify-content: flex-end;
    font-variant-numeric: tabular-nums;
  }
  th.n button {
    justify-content: flex-end;
  }
  .procs th:nth-child(1) {
    width: auto;
  }
  .procs th.n {
    width: 92px;
  }
  .procs th:not(.n):not(.name):not(.act) {
    width: 120px;
  }
  th.act {
    width: 44px;
  }
  .svcs th.act {
    width: 84px;
  }
  .svcs th:nth-child(2),
  .svcs th:nth-child(3) {
    width: 110px;
  }
  .svcs th.n {
    width: 70px;
  }
  td {
    padding: 4px 8px;
    border-bottom: 1px solid color-mix(in srgb, var(--line) 50%, transparent);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  tbody tr {
    cursor: default;
  }
  tbody tr:hover {
    background: var(--bg-2);
  }
  tbody tr.sel {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
  }
  tr.stopped {
    opacity: 0.6;
  }
  .nm {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-wrap: wrap;
    min-height: 30px;
    white-space: normal;
  }
  .nm .ellipsis {
    max-width: 100%;
  }
  .sub {
    flex-basis: 100%;
    font-size: 12px;
    padding-left: 0;
  }
  .procs td.name .sub {
    padding-left: 22px;
  }
  .exp {
    flex: none;
    width: 18px;
    height: 18px;
    border: 0;
    background: none;
    color: var(--fg-3);
    padding: 0;
    display: grid;
    place-items: center;
    cursor: pointer;
  }
  .kids {
    font-size: 11px;
    color: var(--fg-3);
    background: var(--bg-3);
    padding: 0 5px;
    border-radius: 999px;
  }
  .heat {
    background: color-mix(in srgb, var(--series-1) calc(var(--h) * 28%), transparent);
  }
  td.act {
    text-align: right;
    padding: 0 4px;
  }
  .empty {
    display: grid;
    place-items: center;
    padding: 60px 20px;
  }
  .perf {
    flex: 1;
    min-height: 0;
    display: flex;
    overflow: hidden;
  }
  .res {
    width: 250px;
    flex: none;
    overflow-y: auto;
    border-right: 1px solid var(--line);
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .res button {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 2px;
    min-width: 0;
    text-align: left;
    border: 1px solid transparent;
    background: none;
    border-radius: 10px;
    padding: 8px;
    color: var(--fg);
    font: inherit;
    cursor: pointer;
  }
  .res button:hover {
    background: var(--bg-2);
  }
  .res button.on {
    background: var(--bg-2);
    border-color: var(--accent);
  }
  .rn {
    font-weight: 600;
    font-size: 14px;
  }
  .rv {
    font-size: 12px;
    color: var(--fg-3);
    margin-bottom: 4px;
    font-variant-numeric: tabular-nums;
  }
  .detail {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    padding: 16px 20px calc(20px + var(--safe-bottom));
  }
  .dh {
    display: flex;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 10px;
    min-width: 0;
  }
  .dh h2 {
    margin: 0;
    font-size: 22px;
  }
  h3 {
    font-size: 13px;
    font-weight: 600;
    color: var(--fg-2);
    margin: 20px 0 8px;
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: 10px 28px;
    margin-top: 14px;
  }
  .stats div {
    display: flex;
    flex-direction: column;
  }
  .stats span {
    font-size: 12px;
    color: var(--fg-3);
  }
  .stats b {
    font-size: 18px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .cores {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(92px, 1fr));
    gap: 8px;
  }
  .core span {
    font-size: 11px;
  }
  .srow {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px 14px;
  }
  .col {
    display: flex;
    flex-direction: column;
    min-width: 0;
    gap: 2px;
  }
  .mono {
    font-family: var(--mono);
  }
  .hint {
    margin: 0 0 4px;
  }
  .kv {
    display: grid;
    grid-template-columns: 100px 1fr;
    gap: 6px 12px;
    margin: 0;
    font-size: 13.5px;
  }
  .kv dt {
    color: var(--fg-3);
  }
  .kv dd {
    margin: 0;
    word-break: break-all;
  }
  .aff {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(90px, 1fr));
    gap: 6px;
  }
  .chk {
    gap: 6px;
  }
  .badge.ok {
    color: var(--ok, #2fb47c);
  }
  .badge.danger {
    color: var(--danger);
  }
  .badge.warn {
    color: #d28e05;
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
    .lbl {
      display: none;
    }
    .perf {
      flex-direction: column;
      overflow-y: auto;
    }
    .res {
      width: auto;
      flex-direction: row;
      overflow-x: auto;
      overflow-y: visible;
      border-right: 0;
      border-bottom: 1px solid var(--line);
    }
    .res button {
      flex: none;
      width: 150px;
    }
    .detail {
      overflow: visible;
      padding: 12px;
    }
  }
</style>
