// Running action apps from anywhere (home screen, builder, shortcuts).
import { get, post } from './api';
import { confirmDialog } from './dialog.svelte';
import { toast, toastError } from './state.svelte';
import { remember } from './recent.svelte';

export interface AppSummary {
  id: string;
  name: string;
  icon: string;
  color: string;
  description: string;
  pinned: boolean;
  has_inputs: boolean;
  confirm: boolean | string;
  output: string;
  schedule: string;
  webhook: boolean;
  error: string | null;
  file: string;
}

export const runner = $state({
  /** App whose input form is open. */
  form: null as null | { app: any; values: Record<string, any> },
  /** Run whose output panel is open. */
  panel: null as null | { id: string; name: string },
});

export async function runApp(a: AppSummary) {
  try {
    if (a.error) {
      toast('error', `${a.name} has errors`, a.error);
      return;
    }
    if (a.confirm) {
      const msg = typeof a.confirm === 'string' ? a.confirm : `Run ${a.name}?`;
      if (!(await confirmDialog(a.name, msg, { ok: 'Run' }))) return;
    }
    if (a.has_inputs) {
      const d = await get(`/api/apps/${encodeURIComponent(a.id)}`);
      const values: Record<string, any> = {};
      for (const i of d.app.inputs ?? []) values[i.id] = i.default ?? (i.type === 'toggle' ? false : '');
      runner.form = { app: d.app, values };
      return;
    }
    await start(a.id, a.name, a.output, {});
  } catch (e) {
    toastError(e, `Couldn't run ${a.name}`);
  }
}

export async function start(id: string, name: string, output: string, inputs: Record<string, any>) {
  const r = await post(`/api/apps/${encodeURIComponent(id)}/run`, { inputs });
  const runId = r.run;
  remember('action', id, name, 'Your app');
  if (output === 'stream' || output === 'panel') runner.panel = { id: runId, name };
  else if (output !== 'none') toast('info', `${name} started`);
  return runId;
}
