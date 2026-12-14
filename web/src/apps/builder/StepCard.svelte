<script lang="ts">
  import { stepType, stepSummary, type Field } from './steps';
  import { builtinApps } from '../../lib/apps';
  import { ChevronDown, ChevronRight, ArrowUp, ArrowDown, Trash2, Copy, Plus, X } from '@lucide/svelte';

  let {
    step = $bindable(),
    index,
    count,
    open = false,
    onmove,
    onremove,
    onduplicate,
    ontoggle,
  }: { step: any; index: number; count: number; open?: boolean; onmove: (d: number) => void; onremove: () => void; onduplicate: () => void; ontoggle: () => void } = $props();

  const meta = $derived(stepType(step.type));
  const Icon = $derived(meta.icon);
  const visible = (f: Field) => !f.show || f.show(step);

  function listText(v: any) {
    return Array.isArray(v) ? v.join('\n') : '';
  }
  function setList(key: string, t: string) {
    step[key] = t.split('\n').filter((x) => x.length);
  }
  function mapRows(key: string): [string, string][] {
    return Object.entries(step[key] ?? {}).map(([k, v]) => [k, String(v)]);
  }
  function setMap(key: string, rows: [string, string][]) {
    const o: Record<string, string> = {};
    for (const [k, v] of rows) if (k) o[k] = v;
    step[key] = o;
  }
  function mapEdit(key: string, i: number, col: 0 | 1, v: string) {
    const rows = mapRows(key);
    rows[i][col] = v;
    setMap(key, rows);
  }
  // A pending blank row for adding entries (maps can't hold an empty key).
  let newRow = $state<Record<string, [string, string]>>({});
  function addRow(key: string) {
    const r = newRow[key];
    if (!r?.[0]) return;
    setMap(key, [...mapRows(key), r]);
    newRow[key] = ['', ''];
  }
  const num = (v: string) => (v === '' ? undefined : Number(v));
</script>

<div class="step card" class:open>
  <div class="head">
    <button class="toggle" onclick={ontoggle} aria-expanded={open}>
      <span class="n">{index + 1}</span>
      <span class="ic"><Icon size={16} /></span>
      <span class="t">
        <b>{step.name || meta.label}</b>
        {#if !open}<span class="dim small ellipsis">{stepSummary(step)}</span>{/if}
      </span>
      {#if step.if}<span class="badge">if {step.if}</span>{/if}
      {#if open}<ChevronDown size={16} />{:else}<ChevronRight size={16} />{/if}
    </button>
    <div class="acts">
      <button class="btn ghost icon sm" aria-label="Move up" disabled={index === 0} onclick={() => onmove(-1)}><ArrowUp size={15} /></button>
      <button class="btn ghost icon sm" aria-label="Move down" disabled={index === count - 1} onclick={() => onmove(1)}><ArrowDown size={15} /></button>
      <button class="btn ghost icon sm" aria-label="Duplicate step" onclick={onduplicate}><Copy size={15} /></button>
      <button class="btn ghost icon sm danger" aria-label="Delete step" onclick={onremove}><Trash2 size={15} /></button>
    </div>
  </div>

  {#if open}
    <div class="body">
      <p class="dim small desc">{meta.desc}</p>
      <div class="grid">
        {#each meta.fields.filter(visible) as f (f.key)}
          <label class="field" class:wide={f.wide || f.kind === 'code' || f.kind === 'textarea' || f.kind === 'map' || f.kind === 'list'}>
            <span class="lbl">{f.label}</span>
            {#if f.kind === 'text'}
              <input class="input" bind:value={step[f.key]} placeholder={f.placeholder} spellcheck="false" />
            {:else if f.kind === 'number'}
              <input class="input" type="number" value={step[f.key] ?? ''} oninput={(e) => (step[f.key] = num((e.currentTarget as HTMLInputElement).value))} />
            {:else if f.kind === 'select'}
              <select class="input" bind:value={step[f.key]}>
                {#each f.options ?? [] as o}<option value={o}>{o.replace('_', ' ')}</option>{/each}
              </select>
            {:else if f.kind === 'app'}
              <select class="input" bind:value={step[f.key]}>
                {#each builtinApps as a}<option value={a.id}>{a.name}</option>{/each}
              </select>
            {:else if f.kind === 'toggle'}
              <span class="switch"><input type="checkbox" bind:checked={step[f.key]} /><span></span></span>
            {:else if f.kind === 'code'}
              <textarea class="input code" rows="6" bind:value={step[f.key]} spellcheck="false" autocapitalize="off" placeholder={f.placeholder}></textarea>
            {:else if f.kind === 'textarea'}
              <textarea class="input" rows="3" bind:value={step[f.key]}></textarea>
            {:else if f.kind === 'list'}
              <textarea class="input code" rows="3" value={listText(step[f.key])} oninput={(e) => setList(f.key, (e.currentTarget as HTMLTextAreaElement).value)} spellcheck="false"></textarea>
            {:else if f.kind === 'map'}
              <div class="map">
                {#each mapRows(f.key) as [k, v], i (k + i)}
                  <div class="kv">
                    <input class="input sm" value={k} onchange={(e) => mapEdit(f.key, i, 0, (e.currentTarget as HTMLInputElement).value)} placeholder="name" />
                    <input class="input sm" value={v} onchange={(e) => mapEdit(f.key, i, 1, (e.currentTarget as HTMLInputElement).value)} placeholder="value" />
                    <button class="btn ghost icon sm" aria-label="Remove" onclick={() => setMap(f.key, mapRows(f.key).filter((_, j) => j !== i))}><X size={14} /></button>
                  </div>
                {/each}
                <div class="kv">
                  <input class="input sm" placeholder="name" value={newRow[f.key]?.[0] ?? ''} oninput={(e) => (newRow[f.key] = [(e.currentTarget as HTMLInputElement).value, newRow[f.key]?.[1] ?? ''])} />
                  <input class="input sm" placeholder="value" value={newRow[f.key]?.[1] ?? ''} oninput={(e) => (newRow[f.key] = [newRow[f.key]?.[0] ?? '', (e.currentTarget as HTMLInputElement).value])} onkeydown={(e) => e.key === 'Enter' && addRow(f.key)} />
                  <button class="btn ghost icon sm" aria-label="Add" onclick={() => addRow(f.key)}><Plus size={14} /></button>
                </div>
              </div>
            {/if}
            {#if f.help}<span class="help dim">{f.help}</span>{/if}
          </label>
        {/each}
      </div>
      <details class="adv">
        <summary class="dim small">Label, condition, errors</summary>
        <div class="grid">
          <label class="field"><span class="lbl">Label</span><input class="input" bind:value={step.name} placeholder={meta.label} /></label>
          <label class="field"><span class="lbl">Only if</span><input class="input" bind:value={step.if} placeholder="prev.ok · !prev.ok · prev.exit == 3 · inputs.x == true" spellcheck="false" /></label>
          <label class="field row chk"><input type="checkbox" bind:checked={step.continue_on_error} /> Keep going if this step fails</label>
        </div>
      </details>
    </div>
  {/if}
</div>

<style>
  .step {
    padding: 0;
    overflow: hidden;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 4px;
    padding-right: 6px;
  }
  .toggle {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
    border: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .n {
    flex: none;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    background: var(--bg-3);
    font-size: 11px;
    display: grid;
    place-items: center;
    color: var(--fg-3);
  }
  .ic {
    flex: none;
    width: 30px;
    height: 30px;
    border-radius: 8px;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--accent) 15%, transparent);
    color: var(--accent);
  }
  .t {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .acts {
    display: flex;
    flex: none;
  }
  .danger {
    color: var(--danger);
  }
  .body {
    padding: 0 14px 14px;
    border-top: 1px solid var(--line);
  }
  .desc {
    margin: 10px 0;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
    gap: 10px 14px;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .field.wide {
    grid-column: 1 / -1;
  }
  .lbl {
    font-size: 12px;
    font-weight: 600;
    color: var(--fg-2);
  }
  .help {
    font-size: 11.5px;
  }
  .code {
    font-family: var(--mono);
    font-size: 13px;
    resize: vertical;
  }
  textarea {
    resize: vertical;
  }
  .map {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .kv {
    display: grid;
    grid-template-columns: 1fr 2fr auto;
    gap: 4px;
  }
  .adv {
    margin-top: 12px;
  }
  .adv summary {
    cursor: pointer;
    margin-bottom: 8px;
  }
  .chk {
    flex-direction: row;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    align-self: end;
  }
  @media (max-width: 720px) {
    .acts .btn:nth-child(3) {
      display: none;
    }
  }
</style>
