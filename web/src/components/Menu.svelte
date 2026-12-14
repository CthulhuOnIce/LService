<script lang="ts" module>
  export interface MenuItem {
    label?: string;
    icon?: any;
    danger?: boolean;
    disabled?: boolean;
    hint?: string;
    run?: () => void;
    sep?: boolean;
  }
</script>

<script lang="ts">
  // Dropdown / context menu anchored at a point or element.
  let { items, x, y, onclose }: { items: MenuItem[]; x: number; y: number; onclose: () => void } = $props();
  let el: HTMLDivElement | undefined = $state();
  let pos = $state({ left: 0, top: 0 });

  $effect(() => {
    if (!el) return;
    const r = el.getBoundingClientRect();
    pos = {
      left: Math.max(8, Math.min(x, innerWidth - r.width - 8)),
      top: y + r.height > innerHeight - 8 ? Math.max(8, y - r.height) : y,
    };
    el.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
  });

  function key(e: KeyboardEvent) {
    if (e.key === 'Escape') onclose();
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const bs = [...(el?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])];
      const i = bs.indexOf(document.activeElement as HTMLButtonElement);
      bs[(i + (e.key === 'ArrowDown' ? 1 : -1) + bs.length) % bs.length]?.focus();
    }
  }
</script>

<svelte:window onkeydown={key} />
<div class="scrim" role="presentation" onpointerdown={onclose} oncontextmenu={(e) => { e.preventDefault(); onclose(); }}></div>
<div class="menu card" bind:this={el} style="left:{pos.left}px;top:{pos.top}px" role="menu">
  {#each items as it}
    {#if it.sep}
      <div class="sep"></div>
    {:else}
      <button
        role="menuitem"
        class:danger={it.danger}
        disabled={it.disabled}
        onclick={() => {
          onclose();
          it.run?.();
        }}
      >
        <span class="ic">{#if it.icon}<it.icon size={16} />{/if}</span>
        <span class="grow">{it.label}</span>
        {#if it.hint}<span class="hint">{it.hint}</span>{/if}
      </button>
    {/if}
  {/each}
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 900;
  }
  .menu {
    position: fixed;
    z-index: 901;
    min-width: 200px;
    max-width: 320px;
    max-height: 70vh;
    overflow: auto;
    padding: 5px;
    box-shadow: var(--shadow);
    animation: m 0.1s ease-out;
  }
  button {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 34px;
    padding: 0 10px;
    border: 0;
    border-radius: 6px;
    background: none;
    cursor: pointer;
    text-align: left;
    font-size: 14px;
  }
  button:hover:not(:disabled),
  button:focus-visible {
    background: var(--bg-4);
    outline: none;
  }
  button:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .danger {
    color: var(--danger);
  }
  .ic {
    width: 16px;
    display: grid;
    place-items: center;
    color: var(--fg-2);
  }
  .danger .ic {
    color: var(--danger);
  }
  .sep {
    height: 1px;
    margin: 4px 6px;
    background: var(--line);
  }
  @keyframes m {
    from {
      opacity: 0;
      transform: translateY(-4px);
    }
  }
</style>
