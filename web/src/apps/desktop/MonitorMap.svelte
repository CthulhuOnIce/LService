<script lang="ts">
  import { bounds, type DisplayInfo } from './proto';
  import { ExternalLink, LayoutGrid } from '@lucide/svelte';

  let {
    displays,
    current,
    thumbs,
    onpick,
    onpopout,
    width = 320,
  }: {
    displays: DisplayInfo[];
    current: number;
    thumbs: Record<number, string>;
    onpick: (i: number) => void;
    onpopout?: (i: number) => void;
    width?: number;
  } = $props();

  const b = $derived(bounds(displays));
  const scale = $derived(Math.min(width / b.width, 170 / b.height));
</script>

<div class="map">
  <div class="area" style="width:{b.width * scale}px;height:{b.height * scale}px">
    {#each displays as d (d.index)}
      <button
        class="mon"
        class:on={current === d.index}
        style="left:{(d.x - b.x) * scale}px;top:{(d.y - b.y) * scale}px;width:{d.width * scale - 4}px;height:{d.height * scale - 4}px"
        title="{d.name} · {d.width}×{d.height}"
        onclick={() => onpick(d.index)}
      >
        {#if thumbs[d.index]}<img src={thumbs[d.index]} alt="" draggable="false" />{/if}
        <span class="num">{d.index + 1}{d.primary ? ' ★' : ''}</span>
        {#if onpopout}
          <span
            class="pop"
            role="button"
            tabindex="0"
            title="Open in a new window"
            onclick={(e) => {
              e.stopPropagation();
              onpopout(d.index);
            }}
            onkeydown={(e) => e.key === 'Enter' && onpopout(d.index)}><ExternalLink size={12} /></span
          >
        {/if}
      </button>
    {/each}
  </div>
  {#if displays.length > 1}
    <button class="btn sm all" class:primary={current === -1} onclick={() => onpick(-1)}><LayoutGrid size={14} /> All displays</button>
  {/if}
  <div class="hint">
    {#if displays.length > 1}<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>1</kbd>…<kbd>9</kbd> jump · <kbd>0</kbd> all · <kbd>←</kbd>/<kbd>→</kbd> prev/next{/if}
  </div>
</div>

<style>
  .map {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
  }
  .area {
    position: relative;
    margin: 4px auto 0;
  }
  .mon {
    position: absolute;
    padding: 0;
    border: 2px solid var(--line-2);
    border-radius: 6px;
    background: var(--bg-4);
    overflow: hidden;
    cursor: pointer;
    transition: border-color 0.12s, transform 0.08s;
  }
  .mon:hover {
    border-color: var(--fg-3);
  }
  .mon.on {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 30%, transparent);
  }
  .mon:active {
    transform: scale(0.97);
  }
  img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .num {
    position: absolute;
    left: 5px;
    bottom: 4px;
    padding: 0 6px;
    border-radius: 9px;
    font-size: 11px;
    font-weight: 600;
    background: rgba(0, 0, 0, 0.6);
    color: #fff;
  }
  .pop {
    position: absolute;
    right: 4px;
    top: 4px;
    width: 20px;
    height: 20px;
    border-radius: 5px;
    display: grid;
    place-items: center;
    background: rgba(0, 0, 0, 0.55);
    color: #fff;
  }
  .all {
    width: 100%;
  }
  .hint {
    font-size: 11.5px;
    color: var(--fg-3);
    text-align: center;
  }
</style>
