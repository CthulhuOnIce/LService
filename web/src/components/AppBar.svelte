<script lang="ts">
  import type { Snippet, Component } from 'svelte';
  import { House, X } from '@lucide/svelte';
  import { pane } from '../lib/pane.svelte';

  const P = pane();
  const { go } = P;

  let {
    title,
    icon: Icon,
    color = 'var(--accent)',
    children,
    left,
    compact = false,
  }: { title: string; icon?: Component<any>; color?: string; children?: Snippet; left?: Snippet; compact?: boolean } = $props();
</script>

<header class="bar" class:compact>
  {#if P.side}
    <button class="btn ghost icon home" aria-label="Close side by side" title="Close side by side" onclick={() => go('')}><X size={19} /></button>
  {:else}
    <button class="btn ghost icon home" aria-label="Home" title="Home" onclick={() => go('')}><House size={19} /></button>
  {/if}
  {#if left}{@render left()}{:else}
    <div class="title row">
      {#if Icon}<span class="ic" style="background:{color}"><Icon size={15} /></span>{/if}
      <span class="ellipsis">{title}</span>
    </div>
  {/if}
  <div class="actions row">{@render children?.()}</div>
</header>

<style>
  .bar {
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
    height: calc(var(--topbar) + var(--safe-top));
    padding: var(--safe-top) calc(8px + var(--safe-right)) 0 calc(6px + var(--safe-left));
    border-bottom: 1px solid var(--line);
    background: var(--bg-2);
    min-width: 0;
  }
  .bar.compact {
    height: calc(44px + var(--safe-top));
  }
  .title {
    flex: 1;
    min-width: 0;
    font-weight: 600;
    font-size: 15.5px;
    gap: 9px;
  }
  .ic {
    flex: none;
    width: 26px;
    height: 26px;
    border-radius: 7px;
    display: grid;
    place-items: center;
    color: #fff;
  }
  .actions {
    flex: none;
    gap: 4px;
    margin-left: auto;
  }
</style>
