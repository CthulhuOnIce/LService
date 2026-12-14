<script lang="ts">
  import { onMount, onDestroy, tick } from 'svelte';
  import { parse, stringify } from 'yaml';
  import AppBar from '../../components/AppBar.svelte';
  import AppIcon from '../../components/AppIcon.svelte';
  import Modal from '../../components/Modal.svelte';
  import StepCard from './StepCard.svelte';
  import { stepTypes, inputKinds, cronPresets, clean } from './steps';
  import { get, post, put, del, fmtTime, fmtAgo } from '../../lib/api';
  import { toast, toastError } from '../../lib/state.svelte';
  import { pane } from '../../lib/pane.svelte';
  import { confirmDialog } from '../../lib/dialog.svelte';
  import { openMenu } from '../../lib/menu.svelte';
  import { runApp, runner } from '../../lib/runner.svelte';
  import { icons } from '../../lib/icons';
  import { comp, createState, languageByName, EditorView } from '../editor/cm';
  import { Save, Play, Plus, Trash2, Code, LayoutList, Copy, RefreshCw, TriangleAlert, CircleCheck, X, ArrowUp, ArrowDown, ArrowLeft } from '@lucide/svelte';

  const P = pane();
  const { go } = P;

  let { id = '', template = '' }: { id?: string; template?: string } = $props();

  const COLORS = ['#4f7cff', '#22c55e', '#e5a00d', '#ef4444', '#a855f7', '#ec4899', '#14b8a6', '#f97316', '#64748b', '#0ea5e9'];
  const EVENTS = [
    { id: 'startup', label: 'When the PC starts' },
    { id: 'logon', label: 'When you sign in' },
    { id: 'unlock', label: 'When the PC is unlocked' },
    { id: 'lock', label: 'When the PC is locked' },
  ];

  let def = $state<any>(null);
  let yamlText = $state('');
  let mode = $state<'visual' | 'yaml'>((localStorage.getItem('ls.builder.mode') as any) ?? 'visual');
  let error = $state('');
  let parseError = $state('');
  let nextRuns = $state<number[]>([]);
  let dirty = $state(false);
  let saving = $state(false);
  let webhookPath = $state<string | null>(null);
  let runs = $state<any[]>([]);
  let openStep = $state(0);
  let iconPicker = $state(false);
  let iconFilter = $state('');
  let cmHost: HTMLDivElement | undefined = $state();
  let view: EditorView | null = null;
  let loaded = false;
  const isNew = $derived(!id);

  // ---------- load ----------
  onMount(async () => {
    try {
      if (id) {
        const d = await get(`/api/apps/${encodeURIComponent(id)}`);
        yamlText = d.yaml;
        webhookPath = d.webhook_path;
        runs = d.runs ?? [];
        error = d.error ?? '';
      } else if (template) {
        const t = (await get<{ name: string; yaml: string }[]>('/api/apps/templates')).find((x) => x.name === template);
        yamlText = t?.yaml ?? '';
      }
      if (!yamlText) yamlText = stringify({ name: 'New app', icon: 'lucide:zap', color: '#4f7cff', steps: [{ type: 'notify', message: 'Hello from LService' }], output: 'toast' });
      fromYaml(yamlText);
      if (!def) def = { name: 'New app', steps: [] };
      normalize();
      loaded = true;
      validate();
    } catch (e) {
      toastError(e, 'Could not load the app');
    }
  });

  function normalize() {
    def.steps ??= [];
    def.inputs ??= [];
    def.triggers ??= {};
    def.triggers.events ??= [];
    def.output ??= 'toast';
    def.concurrency ??= 'allow';
    def.icon ??= 'lucide:zap';
    def.color ??= '#4f7cff';
  }

  function fromYaml(t: string) {
    try {
      const v = parse(t);
      if (!v || typeof v !== 'object') throw new Error('The YAML must describe an object with name and steps.');
      def = v;
      normalize();
      parseError = '';
      return true;
    } catch (e) {
      parseError = e instanceof Error ? e.message : String(e);
      return false;
    }
  }

  // Visual edits regenerate the YAML (comments are only kept while editing YAML directly).
  $effect(() => {
    if (!def || mode !== 'visual') return;
    const out = stringify(clean($state.snapshot(def)), { lineWidth: 0 });
    if (out !== yamlText) {
      yamlText = out;
      if (loaded) {
        dirty = true;
        scheduleValidate();
      }
    }
  });

  let vTimer: ReturnType<typeof setTimeout> | undefined;
  function scheduleValidate() {
    clearTimeout(vTimer);
    vTimer = setTimeout(validate, 500);
  }
  async function validate() {
    try {
      const r = await post<{ ok: boolean; error?: string; next?: number[] }>('/api/apps/validate', { yaml: yamlText });
      error = r.ok ? '' : (r.error ?? 'Invalid');
      nextRuns = r.next ?? [];
    } catch {
      /* offline */
    }
  }

  // ---------- YAML mode ----------
  async function setMode(m: 'visual' | 'yaml') {
    if (m === mode) return;
    if (m === 'visual') {
      if (view) yamlText = view.state.doc.toString();
      if (!fromYaml(yamlText)) return toast('error', 'Fix the YAML first', parseError);
    }
    mode = m;
    localStorage.setItem('ls.builder.mode', m);
    if (m === 'yaml') {
      await tick();
      mountYaml();
    } else {
      view?.destroy();
      view = null;
    }
  }

  async function mountYaml() {
    if (!cmHost) return;
    view?.destroy();
    const st = createState(
      yamlText,
      { dark: document.documentElement.dataset.theme !== 'light', wrap: true, fontSize: 13, tabSize: 2 },
      false,
      (s, changed) => {
        if (!changed) return;
        yamlText = s.doc.toString();
        dirty = true;
        fromYaml(yamlText);
        scheduleValidate();
      },
      () => (save(), true),
    );
    view = new EditorView({ state: st, parent: cmHost });
    const lang = languageByName('YAML');
    if (lang) view.dispatch({ effects: comp.lang.reconfigure(await lang.load()) });
  }

  $effect(() => {
    if (cmHost && mode === 'yaml' && !view && def) mountYaml();
  });
  onDestroy(() => view?.destroy());

  // ---------- steps & inputs ----------
  function addStep(type: string) {
    const t = stepTypes.find((s) => s.type === type)!;
    def.steps.push({ type, ...structuredClone(t.defaults) });
    openStep = def.steps.length - 1;
  }
  function addStepMenu(e: MouseEvent) {
    openMenu(
      e,
      stepTypes.map((t) => ({ label: t.label, icon: t.icon, run: () => addStep(t.type) })),
    );
  }
  function moveStep(i: number, d: number) {
    const [s] = def.steps.splice(i, 1);
    def.steps.splice(i + d, 0, s);
    openStep = i + d;
  }
  function moveInput(i: number, d: number) {
    const [s] = def.inputs.splice(i, 1);
    def.inputs.splice(i + d, 0, s);
  }
  function addInput() {
    const n = def.inputs.length + 1;
    def.inputs.push({ id: `input${n}`, label: `Input ${n}`, type: 'text' });
  }

  // ---------- save / run ----------
  async function save(): Promise<string | null> {
    if (mode === 'yaml' && view) yamlText = view.state.doc.toString();
    saving = true;
    try {
      let newId = id;
      if (isNew) {
        const r = await post<{ id: string }>('/api/apps', { yaml: yamlText });
        newId = r.id;
      } else await put(`/api/apps/${encodeURIComponent(id)}`, { yaml: yamlText });
      dirty = false;
      error = '';
      // A webhook switched on gets its secret URL right away.
      if (def?.triggers?.webhook && !webhookPath) {
        const w = await post<{ path: string }>(`/api/apps/${encodeURIComponent(newId)}/webhook`);
        webhookPath = w.path;
      }
      toast('ok', 'Saved', def?.name);
      if (isNew) go('apps', ['edit', newId]);
      return newId;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
      toastError(e, 'Could not save');
      return null;
    } finally {
      saving = false;
    }
  }

  async function testRun() {
    const saved = dirty || isNew ? await save() : id;
    if (!saved) return;
    const list = await get<{ apps: any[] }>('/api/apps');
    const a = list.apps.find((x) => x.id === saved);
    if (a) await runApp({ ...a, output: a.output === 'none' || a.output === 'toast' ? 'panel' : a.output });
    setTimeout(refreshRuns, 1500);
  }

  async function refreshRuns() {
    if (!id) return;
    try {
      runs = (await get(`/api/apps/${encodeURIComponent(id)}`)).runs ?? [];
    } catch {
      /* ignore */
    }
  }

  async function remove() {
    if (!(await confirmDialog(`Delete “${def?.name}”?`, 'Its YAML file is removed from the PC.', { ok: 'Delete', danger: true }))) return;
    try {
      await del(`/api/apps/${encodeURIComponent(id)}`);
      go('apps');
    } catch (e) {
      toastError(e);
    }
  }

  async function rotateHook() {
    if (webhookPath && !(await confirmDialog('Make a new webhook URL?', 'The old URL stops working.', { ok: 'Rotate' }))) return;
    try {
      webhookPath = (await post<{ path: string }>(`/api/apps/${encodeURIComponent(id)}/webhook`)).path;
    } catch (e) {
      toastError(e);
    }
  }

  const hookUrl = $derived(webhookPath ? location.origin + webhookPath : '');
  function copy(t: string) {
    navigator.clipboard?.writeText(t).then(() => toast('ok', 'Copied'));
  }

  function back() {
    if (dirty) confirmDialog('Leave without saving?', undefined, { ok: 'Leave', danger: true }).then((ok) => ok && go('apps'));
    else go('apps');
  }

  function toggleEvent(ev: string, on: boolean) {
    const s = new Set<string>(def.triggers.events);
    if (on) s.add(ev);
    else s.delete(ev);
    def.triggers.events = [...s];
  }

  const iconNames = $derived(Object.keys(icons).filter((n) => !iconFilter || n.includes(iconFilter.toLowerCase())));
  const curIcon = $derived(def?.icon ?? '');

  function onKey(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      save();
    }
  }
</script>

<svelte:window onkeydown={onKey} onbeforeunload={(e) => dirty && e.preventDefault()} />

<div class="ed">
  <AppBar title={def?.name || 'App'}>
    {#snippet left()}
      <button class="btn ghost icon" aria-label="Back to apps" onclick={back}><ArrowLeft size={19} /></button>
      <div class="title row">
        {#if def}<AppIcon icon={def.icon} color={def.color} size={26} />{/if}
        <span class="ellipsis"><b>{def?.name || 'App'}</b>{#if dirty}<span class="dim"> · unsaved</span>{/if}</span>
      </div>
    {/snippet}
    <div class="seg" role="tablist">
      <button class:on={mode === 'visual'} onclick={() => setMode('visual')} title="Visual editor"><LayoutList size={15} /> <span class="lbl">Visual</span></button>
      <button class:on={mode === 'yaml'} onclick={() => setMode('yaml')} title="YAML"><Code size={15} /> <span class="lbl">YAML</span></button>
    </div>
    <button class="btn ghost sm" onclick={testRun} title="Save and run"><Play size={16} /> <span class="lbl">Run</span></button>
    <button class="btn primary sm" disabled={saving || (!dirty && !isNew)} onclick={save}>{#if saving}<span class="spinner sm"></span>{:else}<Save size={16} />{/if} <span class="lbl">Save</span></button>
  </AppBar>

  {#if error || parseError}
    <div class="err row"><TriangleAlert size={16} /> <span class="grow">{parseError || error}</span></div>
  {/if}

  {#if !def}
    <div class="empty"><span class="spinner"></span></div>
  {:else if mode === 'yaml'}
    <div class="yaml" bind:this={cmHost}></div>
    <div class="yhelp dim small">
      Step types: {stepTypes.map((s) => s.type).join(', ')} · Inputs reach scripts as <code>LS_INPUT_&lt;ID&gt;</code> environment variables, and other fields as <code>{'{{inputs.id}}'}</code>.
    </div>
  {:else}
    <div class="scroll">
      <div class="col">
        <!-- Basics -->
        <section class="card basics">
          <button class="iconbtn" aria-label="Change icon" onclick={() => (iconPicker = true)}><AppIcon icon={def.icon} color={def.color} size={64} /></button>
          <div class="grow fields">
            <input class="input name" bind:value={def.name} placeholder="App name" aria-label="Name" />
            <input class="input" bind:value={def.description} placeholder="What it does (optional)" aria-label="Description" />
            <div class="swatches">
              {#each COLORS as c}<button class="sw" class:on={def.color === c} style="background:{c}" aria-label="Color {c}" onclick={() => (def.color = c)}></button>{/each}
              <input type="color" bind:value={def.color} aria-label="Custom color" />
            </div>
          </div>
        </section>

        <!-- Steps -->
        <h3>Steps <span class="dim small">run in order; a failing step stops the run unless told otherwise</span></h3>
        <div class="steps">
          {#each def.steps as _, i (i)}
            <StepCard
              bind:step={def.steps[i]}
              index={i}
              count={def.steps.length}
              open={openStep === i}
              ontoggle={() => (openStep = openStep === i ? -1 : i)}
              onmove={(d) => moveStep(i, d)}
              onremove={() => def.steps.splice(i, 1)}
              onduplicate={() => (def.steps.splice(i + 1, 0, structuredClone($state.snapshot(def.steps[i]))), (openStep = i + 1))}
            />
          {/each}
          <button class="btn add" onclick={addStepMenu}><Plus size={16} /> Add step</button>
        </div>

        <!-- Inputs -->
        <h3>Inputs <span class="dim small">a form shown before the app runs</span></h3>
        <div class="inputs">
          {#each def.inputs as inp, i (i)}
            <div class="card inp">
              <div class="igrid">
                <label><span class="lbl">Label</span><input class="input sm" bind:value={inp.label} /></label>
                <label><span class="lbl">Id</span><input class="input sm mono" bind:value={inp.id} spellcheck="false" /></label>
                <label><span class="lbl">Type</span>
                  <select class="input sm" bind:value={inp.type}>{#each inputKinds as k}<option>{k}</option>{/each}</select>
                </label>
                {#if inp.type === 'select'}
                  <label class="wide"><span class="lbl">Options (comma separated)</span><input class="input sm" value={(inp.options ?? []).join(', ')} oninput={(e) => (inp.options = (e.currentTarget as HTMLInputElement).value.split(',').map((s) => s.trim()).filter(Boolean))} /></label>
                {/if}
                {#if inp.type === 'toggle'}
                  <label class="row chk"><input type="checkbox" bind:checked={inp.default} /> On by default</label>
                {:else}
                  <label><span class="lbl">Default</span><input class="input sm" bind:value={inp.default} /></label>
                {/if}
                <label class="row chk"><input type="checkbox" bind:checked={inp.required} /> Required</label>
              </div>
              <div class="iacts">
                <button class="btn ghost icon sm" aria-label="Move up" disabled={i === 0} onclick={() => moveInput(i, -1)}><ArrowUp size={14} /></button>
                <button class="btn ghost icon sm" aria-label="Move down" disabled={i === def.inputs.length - 1} onclick={() => moveInput(i, 1)}><ArrowDown size={14} /></button>
                <button class="btn ghost icon sm danger" aria-label="Remove input" onclick={() => def.inputs.splice(i, 1)}><Trash2 size={14} /></button>
              </div>
              <span class="dim small envhint">In scripts: <code>LS_INPUT_{String(inp.id || '').toUpperCase()}</code></span>
            </div>
          {/each}
          <button class="btn add" onclick={addInput}><Plus size={16} /> Add input</button>
        </div>

        <!-- Behaviour -->
        <h3>Behaviour</h3>
        <section class="card opts">
          <label><span class="lbl">Show output</span>
            <select class="input" bind:value={def.output}>
              <option value="toast">As a notification</option>
              <option value="panel">In a panel</option>
              <option value="stream">Live, as it runs</option>
              <option value="none">Don’t show</option>
            </select>
          </label>
          <label><span class="lbl">If already running</span>
            <select class="input" bind:value={def.concurrency}>
              <option value="allow">Run again</option>
              <option value="queue">Wait, then run</option>
              <option value="single">Don’t start another</option>
            </select>
          </label>
          <label><span class="lbl">Ask before running</span>
            <select class="input" value={def.confirm === true ? 'yes' : typeof def.confirm === 'string' && def.confirm ? 'custom' : 'no'} onchange={(e) => {
              const v = (e.currentTarget as HTMLSelectElement).value;
              def.confirm = v === 'no' ? false : v === 'yes' ? true : `Run ${def.name}?`;
            }}>
              <option value="no">No</option>
              <option value="yes">Yes</option>
              <option value="custom">Yes, with my message</option>
            </select>
          </label>
          {#if typeof def.confirm === 'string'}
            <label class="wide"><span class="lbl">Confirmation message</span><input class="input" bind:value={def.confirm} /></label>
          {/if}
          <label class="row chk wide"><input type="checkbox" bind:checked={def.pinned} /> Pin to Quick actions on the home screen (and the app icon’s shortcut menu)</label>
        </section>

        <!-- Triggers -->
        <h3>Triggers <span class="dim small">besides tapping it</span></h3>
        <section class="card opts">
          <label class="wide"><span class="lbl">Schedule (cron, PC local time)</span>
            <div class="row cron">
              <input class="input mono grow" bind:value={def.triggers.schedule} placeholder="min hour day month weekday — e.g. 30 3 * * *" spellcheck="false" />
              <button class="btn sm" onclick={(e) => openMenu(e, [...cronPresets.map((p) => ({ label: p.label, hint: p.expr, run: () => (def.triggers.schedule = p.expr) })), { sep: true }, { label: 'No schedule', run: () => (def.triggers.schedule = '') }])}>Presets</button>
            </div>
            {#if def.triggers.schedule && nextRuns.length}
              <span class="dim small">Next: {nextRuns.map((t) => fmtTime(t)).join(' · ')}</span>
            {/if}
          </label>
          <div class="wide evs">
            <span class="lbl">Events</span>
            {#each EVENTS as ev}
              <label class="row chk"><input type="checkbox" checked={def.triggers.events.includes(ev.id)} onchange={(e) => toggleEvent(ev.id, (e.currentTarget as HTMLInputElement).checked)} /> {ev.label}</label>
            {/each}
          </div>
          <div class="wide">
            <label class="row chk"><input type="checkbox" bind:checked={def.triggers.webhook} /> Webhook: run it with an HTTP POST from other devices</label>
            {#if def.triggers.webhook}
              {#if hookUrl}
                <div class="row hook">
                  <code class="grow ellipsis" title={hookUrl}>{hookUrl}</code>
                  <button class="btn ghost icon sm" aria-label="Copy webhook URL" onclick={() => copy(hookUrl)}><Copy size={15} /></button>
                  <button class="btn ghost icon sm" aria-label="New webhook URL" title="New URL" onclick={rotateHook}><RefreshCw size={15} /></button>
                </div>
                <span class="dim small">POST a JSON object to pass inputs, e.g. <code>{'{"url": "…"}'}</code>. Keep the URL secret: it works without signing in.</span>
              {:else}
                <span class="dim small">The URL is created when you save.</span>
              {/if}
            {/if}
          </div>
        </section>

        {#if !isNew}
          <h3>Recent runs</h3>
          <section class="card runs">
            {#if !runs.length}
              <p class="dim small">Not run yet.</p>
            {:else}
              {#each runs.slice(0, 10) as r (r.id)}
                <button class="run" onclick={() => (runner.panel = { id: r.id, name: r.app_name })}>
                  {#if r.status === 'ok'}<CircleCheck size={16} class="ok" />{:else if r.status === 'running'}<span class="spinner sm"></span>{:else}<X size={16} class="bad" />{/if}
                  <span class="grow">{fmtAgo(r.started)}</span>
                  <span class="dim small">{r.trigger}</span>
                  <span class="dim small">{r.status}</span>
                </button>
              {/each}
            {/if}
          </section>
          <div class="danger-zone">
            <button class="btn ghost danger" onclick={remove}><Trash2 size={16} /> Delete app</button>
          </div>
        {/if}
      </div>
    </div>
  {/if}
</div>

{#if iconPicker && def}
  <Modal title="Icon" width={560} onclose={() => (iconPicker = false)}>
    <div class="row ip-top">
      <input class="input grow" placeholder="Search icons, or type an emoji" bind:value={iconFilter} />
      {#if iconFilter && !/^[a-z0-9-]+$/i.test(iconFilter)}
        <button class="btn" onclick={() => ((def.icon = iconFilter), (iconPicker = false))}>Use “{iconFilter}”</button>
      {/if}
    </div>
    <div class="icons">
      {#each iconNames as n (n)}
        {@const I = icons[n]}
        <button class="ib" class:on={curIcon === 'lucide:' + n} title={n} aria-label={n} onclick={() => ((def.icon = 'lucide:' + n), (iconPicker = false))}><I size={20} /></button>
      {/each}
    </div>
  </Modal>
{/if}

<style>
  .ed {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .title {
    gap: 10px;
    min-width: 0;
    flex: 1;
    font-size: 15px;
  }
  .seg {
    display: inline-flex;
    background: var(--bg-3);
    border-radius: 8px;
    padding: 2px;
  }
  .seg button {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    border: 0;
    background: none;
    color: var(--fg-3);
    font: inherit;
    font-size: 13px;
    padding: 5px 10px;
    border-radius: 6px;
    cursor: pointer;
  }
  .seg button.on {
    background: var(--bg);
    color: var(--fg);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.15);
  }
  .err {
    gap: 8px;
    padding: 8px 14px;
    background: color-mix(in srgb, var(--danger) 14%, var(--bg-2));
    color: var(--fg);
    font-size: 13px;
  }
  .empty {
    display: grid;
    place-items: center;
    flex: 1;
  }
  .yaml {
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }
  .yaml :global(.cm-editor) {
    height: 100%;
  }
  .yhelp {
    padding: 6px 12px calc(6px + var(--safe-bottom));
    border-top: 1px solid var(--line);
  }
  .scroll {
    flex: 1;
    overflow-y: auto;
  }
  .col {
    max-width: 860px;
    margin: 0 auto;
    padding: 16px 16px calc(40px + var(--safe-bottom));
  }
  h3 {
    font-size: 15px;
    margin: 26px 0 10px;
    display: flex;
    gap: 10px;
    align-items: baseline;
    flex-wrap: wrap;
  }
  h3 .small {
    font-weight: 400;
  }
  .basics {
    padding: 14px;
    display: flex;
    gap: 16px;
    align-items: flex-start;
  }
  .iconbtn {
    border: 0;
    background: none;
    padding: 0;
    cursor: pointer;
    border-radius: 18px;
  }
  .fields {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  .name {
    font-size: 18px;
    font-weight: 600;
  }
  .swatches {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    align-items: center;
  }
  .sw {
    width: 24px;
    height: 24px;
    border-radius: 50%;
    border: 2px solid transparent;
    cursor: pointer;
  }
  .sw.on {
    border-color: var(--fg);
    box-shadow: 0 0 0 2px var(--bg) inset;
  }
  input[type='color'] {
    width: 28px;
    height: 28px;
    border: 0;
    padding: 0;
    background: none;
  }
  .steps,
  .inputs {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .add {
    align-self: flex-start;
  }
  .inp {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 6px;
    padding: 12px;
  }
  .igrid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 8px 10px;
  }
  .igrid label,
  .opts label {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .igrid .wide,
  .opts .wide {
    grid-column: 1 / -1;
  }
  .iacts {
    display: flex;
    flex-direction: column;
  }
  .envhint {
    grid-column: 1 / -1;
  }
  .lbl {
    font-size: 12px;
    font-weight: 600;
    color: var(--fg-2);
  }
  .chk {
    flex-direction: row !important;
    align-items: center;
    gap: 8px !important;
    font-size: 13.5px;
  }
  .opts {
    padding: 14px;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: 14px;
  }
  .cron {
    gap: 6px;
  }
  .evs {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .hook {
    gap: 4px;
    margin: 8px 0 4px;
    padding: 6px 6px 6px 10px;
    background: var(--bg-3);
    border-radius: 8px;
  }
  .hook code {
    font-size: 12.5px;
  }
  .mono {
    font-family: var(--mono);
  }
  .runs {
    padding: 6px;
  }
  .runs p {
    margin: 8px;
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
  }
  .run:hover {
    background: var(--bg-3);
  }
  .run :global(.ok) {
    color: #2fb47c;
  }
  .run :global(.bad) {
    color: var(--danger);
  }
  .danger-zone {
    margin-top: 24px;
  }
  .danger {
    color: var(--danger);
  }
  .ip-top {
    gap: 8px;
    margin-bottom: 10px;
  }
  .icons {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(44px, 1fr));
    gap: 4px;
    max-height: 50vh;
    overflow-y: auto;
  }
  .ib {
    height: 44px;
    border: 1px solid transparent;
    border-radius: 10px;
    background: var(--bg-2);
    color: var(--fg);
    cursor: pointer;
    display: grid;
    place-items: center;
  }
  .ib:hover {
    background: var(--bg-3);
  }
  .ib.on {
    border-color: var(--accent);
    color: var(--accent);
  }
  @container pane (max-width: 720px) {
    .lbl:is(.seg *, .btn *) {
      display: none;
    }
    .basics {
      flex-direction: column;
      align-items: center;
    }
    .fields {
      width: 100%;
    }
  }
</style>
