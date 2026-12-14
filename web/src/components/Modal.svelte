<script lang="ts">
  import type { Snippet } from 'svelte';
  import { X } from '@lucide/svelte';
  import { portal } from '../lib/portal';

  let {
    title,
    onclose,
    children,
    footer,
    width = 440,
    closable = true,
  }: { title?: string; onclose?: () => void; children: Snippet; footer?: Snippet; width?: number; closable?: boolean } = $props();

  function key(e: KeyboardEvent) {
    if (e.key === 'Escape' && closable) {
      e.stopPropagation();
      onclose?.();
    }
  }
</script>

<svelte:window onkeydown={key} />

<div class="backdrop" use:portal role="presentation" onpointerdown={(e) => e.target === e.currentTarget && closable && onclose?.()}>
  <div class="modal card" style="--w:{width}px" role="dialog" aria-modal="true" aria-label={title}>
    {#if title}
      <header>
        <h2>{title}</h2>
        {#if closable}
          <button class="btn ghost icon sm" aria-label="Close" onclick={() => onclose?.()}><X size={18} /></button>
        {/if}
      </header>
    {/if}
    <div class="body">{@render children()}</div>
    {#if footer}
      <footer>{@render footer()}</footer>
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 1000;
    background: rgba(5, 7, 12, 0.55);
    backdrop-filter: blur(3px);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    padding-bottom: calc(16px + var(--safe-bottom));
    animation: fade 0.12s ease-out;
  }
  .modal {
    width: min(var(--w), 100%);
    max-height: calc(100dvh - 32px);
    display: flex;
    flex-direction: column;
    box-shadow: var(--shadow);
    animation: pop 0.14s ease-out;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 14px 14px 0 18px;
  }
  h2 {
    flex: 1;
    margin: 0;
    font-size: 17px;
    font-weight: 600;
  }
  .body {
    padding: 14px 18px 18px;
    overflow: auto;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px 18px;
    border-top: 1px solid var(--line);
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  @keyframes pop {
    from {
      transform: translateY(8px) scale(0.98);
      opacity: 0;
    }
  }
  @media (max-width: 520px) {
    .backdrop {
      align-items: flex-end;
      padding: 0;
    }
    .modal {
      width: 100%;
      border-radius: 16px 16px 0 0;
      padding-bottom: var(--safe-bottom);
      max-height: 92dvh;
    }
  }
</style>
