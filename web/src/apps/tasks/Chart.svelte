<script lang="ts" module>
  export interface Series {
    name: string;
    values: number[];
    /** CSS color; slot vars --series-1/--series-2 are defined in Tasks.svelte. */
    color: string;
  }
</script>

<script lang="ts">
  // Time-series line chart with a hover crosshair. One series gets a soft area fill;
  // two series are lines only, with a legend so identity never relies on color alone.
  let {
    series,
    max,
    fmt = (v: number) => v.toFixed(0),
    height = 120,
    points = 60,
    interval = 1,
    compact = false,
    label = '',
  }: { series: Series[]; max?: number; fmt?: (v: number) => string; height?: number; points?: number; interval?: number; compact?: boolean; label?: string } = $props();

  let w = $state(300);
  let hover = $state<number | null>(null);
  const top = $derived(Math.max(1e-9, max ?? Math.max(1, ...series.flatMap((s) => s.values)) * 1.15));
  const pad = 2;
  const x = (i: number) => (i / (points - 1)) * w;
  const y = (v: number) => pad + (1 - Math.min(1, v / top)) * (height - pad * 2);

  function path(vals: number[]) {
    const off = points - vals.length;
    return vals.map((v, i) => `${i ? 'L' : 'M'}${x(i + off).toFixed(1)},${y(v).toFixed(1)}`).join('');
  }
  function area(vals: number[]) {
    if (!vals.length) return '';
    const off = points - vals.length;
    return `${path(vals)}L${x(points - 1)},${height}L${x(off)},${height}Z`;
  }

  function move(e: PointerEvent) {
    const r = (e.currentTarget as SVGElement).getBoundingClientRect();
    hover = Math.round(((e.clientX - r.left) / r.width) * (points - 1));
  }
  const at = (s: Series, i: number) => s.values[i - (points - s.values.length)];
  const ago = (i: number) => (points - 1 - i) * interval;
</script>

<div class="chart" class:compact>
  {#if series.length > 1 && !compact}
    <div class="legend">
      {#each series as s}
        <span><i style="background:{s.color}"></i>{s.name} <b>{fmt(s.values.at(-1) ?? 0)}</b></span>
      {/each}
    </div>
  {/if}
  <div class="plot" bind:clientWidth={w} style="height:{height}px">
    <svg width={w} {height} role="img" aria-label={label} onpointermove={move} onpointerleave={() => (hover = null)}>
      {#if !compact}
        {#each [0.25, 0.5, 0.75] as g}<line class="grid" x1="0" x2={w} y1={height * g} y2={height * g} />{/each}
      {/if}
      {#if series.length === 1}
        <path d={area(series[0].values)} fill={series[0].color} opacity="0.14" />
      {/if}
      {#each series as s}
        <path d={path(s.values)} fill="none" stroke={s.color} stroke-width={compact ? 1.5 : 2} stroke-linejoin="round" stroke-linecap="round" />
      {/each}
      {#if hover !== null && !compact}
        <line class="cross" x1={x(hover)} x2={x(hover)} y1="0" y2={height} />
        {#each series as s}
          {#if at(s, hover) !== undefined}<circle cx={x(hover)} cy={y(at(s, hover))} r="4" fill={s.color} stroke="var(--bg)" stroke-width="2" />{/if}
        {/each}
      {/if}
    </svg>
    {#if hover !== null && !compact && series.some((s) => at(s, hover!) !== undefined)}
      <div class="tip" style="left:{Math.min(Math.max(x(hover), 70), w - 70)}px">
        <div class="dim">{ago(hover) ? `${ago(hover)}s ago` : 'now'}</div>
        {#each series as s}
          {#if at(s, hover) !== undefined}<div><i style="background:{s.color}"></i>{series.length > 1 ? s.name + ' ' : ''}<b>{fmt(at(s, hover))}</b></div>{/if}
        {/each}
      </div>
    {/if}
  </div>
  {#if !compact}<div class="axis dim"><span>{(points - 1) * interval}s</span><span>{fmt(top)} max</span><span>now</span></div>{/if}
</div>

<style>
  .chart {
    width: 100%;
    min-width: 0;
  }
  .plot {
    position: relative;
    border-radius: 8px;
    background: var(--bg-2);
    border: 1px solid var(--line);
    overflow: hidden;
  }
  .compact .plot {
    border-radius: 6px;
  }
  svg {
    position: absolute;
    inset: 0;
    display: block;
    touch-action: pan-y;
  }
  .grid {
    stroke: var(--line);
    stroke-width: 1;
  }
  .cross {
    stroke: var(--fg-3);
    stroke-width: 1;
    stroke-dasharray: 3 3;
  }
  .legend {
    display: flex;
    gap: 14px;
    flex-wrap: wrap;
    font-size: 12.5px;
    color: var(--fg-2);
    margin-bottom: 6px;
  }
  .legend b {
    color: var(--fg);
    font-weight: 600;
  }
  i {
    display: inline-block;
    width: 10px;
    height: 3px;
    border-radius: 2px;
    margin-right: 6px;
    vertical-align: middle;
  }
  .tip {
    position: absolute;
    top: 6px;
    transform: translateX(-50%);
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 5px 9px;
    font-size: 12px;
    pointer-events: none;
    box-shadow: var(--shadow);
    white-space: nowrap;
  }
  .axis {
    display: flex;
    justify-content: space-between;
    font-size: 11px;
    margin-top: 3px;
  }
</style>
