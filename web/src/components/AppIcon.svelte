<script lang="ts">
  import { icons } from '../lib/icons';
  import { Zap } from '@lucide/svelte';
  import type { Component } from 'svelte';
  let { icon = '', comp, color = 'var(--accent)', size = 52 }: { icon?: string; comp?: Component<any>; color?: string; size?: number } = $props();
  const name = $derived(icon.startsWith('lucide:') ? icon.slice(7) : icon);
  const Comp = $derived(comp ?? icons[name]);
  const isText = $derived(!Comp && !!icon && !icon.startsWith('lucide:'));
</script>

<span class="ai" style="--c:{color || 'var(--accent)'};--s:{size}px">
  {#if Comp}<Comp size={Math.round(size * 0.48)} />{:else if isText}<span class="t" style="font-size:{Math.round(size * 0.5)}px">{icon}</span>{:else}<Zap size={Math.round(size * 0.48)} />{/if}
</span>

<style>
  .ai {
    flex: none;
    width: var(--s);
    height: var(--s);
    border-radius: calc(var(--s) * 0.28);
    display: grid;
    place-items: center;
    color: #fff;
    background: linear-gradient(145deg, color-mix(in srgb, var(--c) 100%, white 12%), color-mix(in srgb, var(--c) 100%, black 18%));
    box-shadow: 0 4px 14px color-mix(in srgb, var(--c) 30%, transparent), inset 0 1px 0 rgba(255, 255, 255, 0.18);
  }
  .t {
    line-height: 1;
  }
</style>
