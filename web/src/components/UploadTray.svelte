<script lang="ts">
  import { uploads, cancelUpload, clearFinished } from '../lib/upload.svelte';
  import { fmtBytes } from '../lib/api';
  import { X, Upload as UpIcon, CircleCheck, CircleAlert } from '@lucide/svelte';
</script>

{#if uploads.length}
  <div class="tray card">
    <div class="row head">
      <UpIcon size={16} />
      <b class="grow">Uploads</b>
      <button class="btn ghost sm" onclick={clearFinished}>Clear</button>
    </div>
    {#each uploads as u (u.id)}
      <div class="item">
        <div class="row">
          <span class="grow ellipsis" title={u.dest}>{u.name}</span>
          {#if u.status === 'done'}<CircleCheck size={16} color="var(--ok)" />{:else if u.status === 'error' || u.status === 'cancelled'}<span title={u.error}><CircleAlert size={16} color="var(--danger)" /></span>{:else}
            <span class="dim tiny">{fmtBytes(u.sent)} / {fmtBytes(u.size)}</span>
            <button class="btn ghost icon sm" aria-label="Cancel" onclick={() => cancelUpload(u.id)}><X size={14} /></button>
          {/if}
        </div>
        {#if u.status === 'uploading'}<div class="bar"><i style="width:{u.size ? (u.sent / u.size) * 100 : 100}%"></i></div>{/if}
      </div>
    {/each}
  </div>
{/if}

<style>
  .tray {
    position: fixed;
    z-index: 1200;
    left: 16px;
    bottom: calc(16px + var(--safe-bottom));
    width: min(340px, calc(100vw - 32px));
    max-height: 40vh;
    overflow: auto;
    padding: 10px 12px;
    box-shadow: var(--shadow);
  }
  .head {
    margin-bottom: 6px;
  }
  .item {
    padding: 6px 0;
    font-size: 13px;
  }
  .tiny {
    font-size: 11.5px;
  }
  .bar {
    height: 3px;
    margin-top: 5px;
    border-radius: 2px;
    background: var(--bg-4);
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--accent);
  }
</style>
