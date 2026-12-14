// Promise-based confirm/prompt dialogs rendered by <Dialogs/>.
export interface DialogSpec {
  id: number;
  kind: 'confirm' | 'prompt';
  title: string;
  body?: string;
  ok?: string;
  danger?: boolean;
  value?: string;
  placeholder?: string;
  multiline?: boolean;
  resolve: (v: any) => void;
}

export const dialogs = $state<DialogSpec[]>([]);
let n = 0;

export function confirmDialog(title: string, body?: string, opts: { ok?: string; danger?: boolean } = {}): Promise<boolean> {
  return new Promise((resolve) => dialogs.push({ id: ++n, kind: 'confirm', title, body, ...opts, resolve }));
}

export function promptDialog(title: string, value = '', opts: { body?: string; ok?: string; placeholder?: string; multiline?: boolean } = {}): Promise<string | null> {
  return new Promise((resolve) => dialogs.push({ id: ++n, kind: 'prompt', title, value, ...opts, resolve }));
}

export function closeDialog(id: number, v: any) {
  const i = dialogs.findIndex((d) => d.id === id);
  if (i >= 0) {
    dialogs[i].resolve(v);
    dialogs.splice(i, 1);
  }
}
