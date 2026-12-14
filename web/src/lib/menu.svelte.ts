import type { MenuItem } from '../components/Menu.svelte';
export const menu = $state({ open: null as null | { items: MenuItem[]; x: number; y: number } });
export function openMenu(e: MouseEvent | { x: number; y: number }, items: MenuItem[]) {
  if ('currentTarget' in e && e.currentTarget instanceof HTMLElement && e.type === 'click') {
    const r = e.currentTarget.getBoundingClientRect();
    menu.open = { items, x: r.left, y: r.bottom + 4 };
  } else {
    menu.open = { items, x: (e as any).clientX ?? (e as any).x, y: (e as any).clientY ?? (e as any).y };
  }
}
