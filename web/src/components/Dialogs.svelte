<script lang="ts">
  import Modal from './Modal.svelte';
  import { dialogs, closeDialog } from '../lib/dialog.svelte';

  function autofocus(el: HTMLInputElement | HTMLTextAreaElement) {
    setTimeout(() => {
      el.focus();
      el.select();
    }, 30);
  }
</script>

{#each dialogs as d (d.id)}
  <Modal title={d.title} onclose={() => closeDialog(d.id, d.kind === 'confirm' ? false : null)}>
    <form
      class="col"
      style="gap:14px"
      onsubmit={(e) => {
        e.preventDefault();
        closeDialog(d.id, d.kind === 'confirm' ? true : d.value);
      }}
    >
      {#if d.body}<p class="muted" style="margin:0;white-space:pre-wrap">{d.body}</p>{/if}
      {#if d.kind === 'prompt'}
        {#if d.multiline}
          <textarea class="input mono" rows="6" bind:value={d.value} placeholder={d.placeholder} use:autofocus></textarea>
        {:else}
          <input class="input" bind:value={d.value} placeholder={d.placeholder} use:autofocus />
        {/if}
      {/if}
      <div class="row" style="justify-content:flex-end">
        <button type="button" class="btn" onclick={() => closeDialog(d.id, d.kind === 'confirm' ? false : null)}>Cancel</button>
        <button type="submit" class="btn {d.danger ? 'danger solid' : 'primary'}">{d.ok ?? 'OK'}</button>
      </div>
    </form>
  </Modal>
{/each}
