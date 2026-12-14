<script lang="ts">
  import Modal from './Modal.svelte';
  import { runner } from '../lib/runner.svelte';
  import { del, wsUrl } from '../lib/api';
  import { toastError } from '../lib/state.svelte';
  import { pane } from '../lib/pane.svelte';
  const { go } = pane();
  import { onDestroy } from 'svelte';

  let { id, name, inline = false }: { id: string; name: string; inline?: boolean } = $props();
  let out = $state('');
  let status = $state('running');
  let ms = $state(0);
  let pre: HTMLPreElement | undefined = $state();
  let ws: WebSocket | null = null;

  function scroll() {
    queueMicrotask(() => {
      if (pre && pre.scrollHeight - pre.scrollTop - pre.clientHeight < 80) pre.scrollTop = pre.scrollHeight;
    });
  }

  $effect(() => {
    const runId = id;
    out = '';
    status = 'running';
    ws = new WebSocket(wsUrl(`/api/runs/${encodeURIComponent(runId)}/ws`));
    ws.onmessage = (m) => {
      const v = JSON.parse(m.data);
      if (v.t === 'snapshot') {
        out = v.output;
        status = v.status;
      } else if (v.t === 'line') out += (v.stream === 'stderr' ? '\u001b' : '') + v.text + '\n';
      else if (v.t === 'step') out += `▸ ${v.label}\n`;
      else if (v.t === 'open_app') go(v.app, [], v.params ?? {});
      else if (v.t === 'done') {
        status = v.status;
        ms = v.ms ?? 0;
      }
      scroll();
    };
    return () => ws?.close();
  });
  onDestroy(() => ws?.close());

  const lines = $derived(out.split('\n'));

  async function cancel() {
    try {
      await del(`/api/runs/${encodeURIComponent(id)}`);
    } catch (e) {
      toastError(e);
    }
  }
</script>

{#snippet body()}
  <div class="head row">
    <span class="badge {status === 'ok' ? 'ok' : status === 'running' ? 'accent' : 'danger'}">{status}{ms ? ` · ${(ms / 1000).toFixed(1)}s` : ''}</span>
    <span class="grow"></span>
    {#if status === 'running'}<button class="btn sm danger" onclick={cancel}>Stop</button>{/if}
  </div>
  <pre bind:this={pre}>{#each lines as l}<span class:err={l.startsWith('\u001b')} class:step={l.startsWith('▸')}>{l.replace('\u001b', '')}
</span>{/each}</pre>
{/snippet}

{#if inline}
  {@render body()}
{:else}
  <Modal title={name} width={760} onclose={() => (runner.panel = null)}>
    {@render body()}
  </Modal>
{/if}

<style>
  .head {
    margin-bottom: 8px;
  }
  pre {
    margin: 0;
    max-height: 60vh;
    min-height: 120px;
    overflow: auto;
    padding: 12px;
    border-radius: var(--radius-sm);
    background: #0a0c10;
    color: #d6dae4;
    font: 12.5px/1.5 var(--mono);
    white-space: pre-wrap;
    word-break: break-word;
  }
  .err {
    color: #ff8a8a;
  }
  .step {
    color: #8fb0ff;
  }
</style>
