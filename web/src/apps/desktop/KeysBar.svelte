<script lang="ts">
  // Extra keys for touch devices: sticky modifiers (tap = once, double-tap = lock),
  // navigation keys, function keys.
  import { ArrowUp, ArrowDown, ArrowLeft, ArrowRight, Keyboard, ChevronUp, ChevronDown } from '@lucide/svelte';

  let {
    sticky,
    locked,
    ontoggle,
    onkey,
    onkeyboard,
  }: {
    sticky: string[];
    locked: string[];
    ontoggle: (code: string) => void;
    onkey: (code: string) => void;
    onkeyboard: () => void;
  } = $props();

  let fkeys = $state(false);
  const mods: [string, string][] = [
    ['ControlLeft', 'Ctrl'],
    ['AltLeft', 'Alt'],
    ['ShiftLeft', 'Shift'],
    ['MetaLeft', 'Win'],
  ];
  const keys: [string, any][] = [
    ['Escape', 'Esc'],
    ['Tab', 'Tab'],
    ['ArrowLeft', ArrowLeft],
    ['ArrowUp', ArrowUp],
    ['ArrowDown', ArrowDown],
    ['ArrowRight', ArrowRight],
    ['Home', 'Home'],
    ['End', 'End'],
    ['PageUp', 'PgUp'],
    ['PageDown', 'PgDn'],
    ['Delete', 'Del'],
    ['Insert', 'Ins'],
    ['PrintScreen', 'PrtSc'],
  ];
</script>

<div class="kb" role="toolbar" aria-label="Extra keys">
  <button class="k" title="Keyboard" aria-label="Show keyboard" onpointerdown={(e) => e.preventDefault()} onclick={onkeyboard}><Keyboard size={18} /></button>
  {#each mods as [code, label]}
    <button class="k mod" class:on={sticky.includes(code)} class:lock={locked.includes(code)} onpointerdown={(e) => e.preventDefault()} onclick={() => ontoggle(code)}>{label}</button>
  {/each}
  <span class="sep"></span>
  {#each keys as [code, label]}
    <button class="k" onpointerdown={(e) => e.preventDefault()} onclick={() => onkey(code)} aria-label={code}>
      {#if typeof label === 'string'}{label}{:else}{@const L = label}<L size={17} />{/if}
    </button>
  {/each}
  <button class="k" onpointerdown={(e) => e.preventDefault()} onclick={() => (fkeys = !fkeys)} aria-label="Function keys">F{#if fkeys}<ChevronDown size={14} />{:else}<ChevronUp size={14} />{/if}</button>
  {#if fkeys}
    {#each Array.from({ length: 12 }, (_, i) => i + 1) as n}
      <button class="k" onpointerdown={(e) => e.preventDefault()} onclick={() => onkey('F' + n)}>F{n}</button>
    {/each}
  {/if}
</div>

<style>
  .kb {
    display: flex;
    gap: 5px;
    padding: 6px 8px calc(6px + var(--safe-bottom));
    overflow-x: auto;
    background: color-mix(in srgb, var(--bg-2) 92%, transparent);
    backdrop-filter: blur(10px);
    border-top: 1px solid var(--line);
    scrollbar-width: none;
    touch-action: pan-x;
  }
  .kb::-webkit-scrollbar {
    display: none;
  }
  .k {
    flex: none;
    min-width: 42px;
    height: 38px;
    padding: 0 10px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 2px;
    border: 1px solid var(--line-2);
    border-bottom-width: 2px;
    border-radius: 8px;
    background: var(--bg-3);
    font-size: 13.5px;
    font-weight: 500;
    cursor: pointer;
    user-select: none;
    -webkit-user-select: none;
  }
  .k:active {
    background: var(--bg-4);
    transform: translateY(1px);
  }
  .mod.on {
    background: color-mix(in srgb, var(--accent) 30%, var(--bg-3));
    border-color: var(--accent);
  }
  .mod.lock {
    background: var(--accent);
    color: var(--accent-fg);
  }
  .sep {
    flex: none;
    width: 1px;
    margin: 4px 2px;
    background: var(--line-2);
  }
</style>
