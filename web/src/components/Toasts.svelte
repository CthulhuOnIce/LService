<script lang="ts">
  import { toasts, dismiss } from '../lib/state.svelte';
  import { CircleCheck, CircleAlert, Info, TriangleAlert, X } from '@lucide/svelte';
</script>

<div class="toasts" aria-live="polite">
  {#each toasts as t (t.id)}
    <div class="toast card {t.level}">
      <span class="ic">
        {#if t.level === 'ok'}<CircleCheck size={18} />{:else if t.level === 'error'}<CircleAlert size={18} />{:else if t.level === 'warn'}<TriangleAlert size={18} />{:else}<Info size={18} />{/if}
      </span>
      <div class="grow">
        <div class="title">{t.title}</div>
        {#if t.body}<div class="b">{t.body}</div>{/if}
      </div>
      {#if t.action}
        <button
          class="btn sm"
          onclick={() => {
            t.action!.run();
            dismiss(t.id);
          }}>{t.action.label}</button
        >
      {/if}
      <button class="btn ghost icon sm" aria-label="Dismiss" onclick={() => dismiss(t.id)}><X size={16} /></button>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    z-index: 2000;
    right: 16px;
    bottom: calc(16px + var(--safe-bottom));
    display: flex;
    flex-direction: column;
    gap: 8px;
    width: min(380px, calc(100vw - 32px));
    pointer-events: none;
  }
  .toast {
    pointer-events: auto;
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 12px 10px 12px 14px;
    box-shadow: var(--shadow);
    animation: up 0.16s ease-out;
  }
  .ic {
    margin-top: 1px;
    color: var(--accent);
  }
  .ok .ic {
    color: var(--ok);
  }
  .error .ic {
    color: var(--danger);
  }
  .warn .ic {
    color: var(--warn);
  }
  .title {
    font-weight: 600;
    font-size: 14px;
  }
  .b {
    font-size: 13px;
    color: var(--fg-2);
    word-break: break-word;
  }
  @keyframes up {
    from {
      transform: translateY(10px);
      opacity: 0;
    }
  }
  @media (max-width: 520px) {
    .toasts {
      left: 16px;
      right: 16px;
      width: auto;
      top: calc(10px + var(--safe-top));
      bottom: auto;
    }
  }
</style>
