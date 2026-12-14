<script lang="ts">
  import Modal from './Modal.svelte';
  import { runner, start } from '../lib/runner.svelte';
  import { toastError } from '../lib/state.svelte';

  const f = $derived(runner.form!);
  let busy = $state(false);

  async function submit(e: Event) {
    e.preventDefault();
    busy = true;
    try {
      const a = f.app;
      await start(a.id, a.name, a.output, $state.snapshot(f.values));
      runner.form = null;
    } catch (e) {
      toastError(e, 'Run failed');
    } finally {
      busy = false;
    }
  }
</script>

<Modal title={f.app.name} onclose={() => (runner.form = null)}>
  <form class="col" style="gap:14px" onsubmit={submit}>
    {#if f.app.description}<p class="muted" style="margin:0">{f.app.description}</p>{/if}
    {#each f.app.inputs as i (i.id)}
      {#if i.type === 'toggle'}
        <label class="check"><input type="checkbox" class="switch" bind:checked={f.values[i.id]} /> {i.label || i.id}</label>
      {:else}
        <label class="field">
          {i.label || i.id}{i.required ? ' *' : ''}
          {#if i.type === 'textarea'}
            <textarea class="input" rows="4" placeholder={i.placeholder} required={i.required} bind:value={f.values[i.id]}></textarea>
          {:else if i.type === 'select'}
            <select class="input select" required={i.required} bind:value={f.values[i.id]}>
              {#each i.options as o}<option value={o}>{o}</option>{/each}
            </select>
          {:else if i.type === 'number'}
            <input class="input" type="number" placeholder={i.placeholder} required={i.required} bind:value={f.values[i.id]} />
          {:else}
            <input class="input" class:mono={i.type === 'path'} type={i.type === 'password' ? 'password' : 'text'} placeholder={i.placeholder} required={i.required} bind:value={f.values[i.id]} />
          {/if}
        </label>
      {/if}
    {/each}
    <div class="row" style="justify-content:flex-end">
      <button type="button" class="btn" onclick={() => (runner.form = null)}>Cancel</button>
      <button class="btn primary" disabled={busy}>Run</button>
    </div>
  </form>
</Modal>
