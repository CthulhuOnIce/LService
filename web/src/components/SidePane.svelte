<script lang="ts">
  import type { Component } from 'svelte';
  import { appById } from '../lib/apps';
  import { provideSidePane, split } from '../lib/pane.svelte';

  provideSidePane();

  const current = $derived(appById(split.route.app));
  const loaded = $state<Record<string, Component<any>>>({});
  let err = $state('');
  $effect(() => {
    const a = current;
    if (a && !loaded[a.id]) {
      err = '';
      a.load()
        .then((m) => (loaded[a.id] = m.default))
        .catch((e) => (err = String(e)));
    }
  });
</script>

{#if current && loaded[current.id]}
  {@const C = loaded[current.id]}
  {#key current.id}<C />{/key}
{:else if err}
  <div class="center dim">{err}</div>
{:else}
  <div class="center"><div class="spinner"></div></div>
{/if}

<style>
  .center {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
  }
</style>
