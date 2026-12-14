// Field metadata for the visual App Builder. Mirrors agent/src/actions/model.rs.
import type { Component } from 'svelte';
import { SquareTerminal, Rocket, Keyboard, MousePointerClick, Timer, Server, Power, Music, Globe, AppWindow, Bell, Zap } from '@lucide/svelte';

export type FieldKind = 'text' | 'code' | 'textarea' | 'number' | 'select' | 'toggle' | 'list' | 'map' | 'app';
export interface Field {
  key: string;
  label: string;
  kind: FieldKind;
  options?: string[];
  placeholder?: string;
  help?: string;
  /** Only show when this returns true. */
  show?: (s: any) => boolean;
  wide?: boolean;
}
export interface StepType {
  type: string;
  label: string;
  desc: string;
  icon: Component<any>;
  defaults: Record<string, any>;
  fields: Field[];
}

const isWin = () => /Win/.test(navigator.platform);

export const stepTypes: StepType[] = [
  {
    type: 'command',
    label: 'Run a command',
    desc: 'A script in PowerShell, cmd, sh, bash or Python, or a program.',
    icon: SquareTerminal,
    defaults: { shell: isWin() ? 'pwsh' : 'sh', script: '', run_as: 'user', window: 'hidden', timeout_s: 600 },
    fields: [
      { key: 'shell', label: 'Shell', kind: 'select', options: ['pwsh', 'powershell', 'cmd', 'sh', 'bash', 'zsh', 'python', 'exe'] },
      { key: 'run_as', label: 'Run as', kind: 'select', options: ['user', 'elevated', 'system'], help: 'user = you in your desktop session; elevated = as administrator; system = the service account.' },
      { key: 'script', label: 'Script', kind: 'code', wide: true, show: (s) => s.shell !== 'exe', help: 'Inputs are environment variables: $env:LS_INPUT_URL (PowerShell), %LS_INPUT_URL% (cmd), "$LS_INPUT_URL" (sh). They are never pasted into the script text.' },
      { key: 'program', label: 'Program', kind: 'text', placeholder: 'C:\\Tools\\app.exe', show: (s) => s.shell === 'exe', wide: true },
      { key: 'args', label: 'Arguments', kind: 'list', show: (s) => s.shell === 'exe', help: 'One per line. {{inputs.name}} is replaced.' },
      { key: 'cwd', label: 'Working folder', kind: 'text', placeholder: 'default: home folder' },
      { key: 'window', label: 'Window', kind: 'select', options: ['hidden', 'visible'] },
      { key: 'timeout_s', label: 'Timeout (seconds)', kind: 'number' },
      { key: 'env', label: 'Environment variables', kind: 'map' },
    ],
  },
  {
    type: 'launch',
    label: 'Open a program, file or URL',
    desc: 'Opens it visibly on the PC, as if double-clicked.',
    icon: Rocket,
    defaults: { target: '' },
    fields: [
      { key: 'target', label: 'Target', kind: 'text', placeholder: 'C:\\Program Files\\App\\app.exe, a document or https://…', wide: true },
      { key: 'args', label: 'Arguments', kind: 'list', help: 'One per line.' },
    ],
  },
  {
    type: 'keys',
    label: 'Press keys / type text',
    desc: 'Sends keystrokes to whatever has focus on the PC.',
    icon: Keyboard,
    defaults: { combo: '', text: '' },
    fields: [
      { key: 'combo', label: 'Key combination', kind: 'text', placeholder: 'Win+D   or   Ctrl+Shift+Esc   (several separated by spaces)' },
      { key: 'text', label: 'Text to type', kind: 'textarea' },
      { key: 'delay_ms', label: 'Delay between keys (ms)', kind: 'number' },
    ],
  },
  {
    type: 'mouse',
    label: 'Mouse click',
    desc: 'Moves and clicks the mouse at a position on a monitor.',
    icon: MousePointerClick,
    defaults: { x: 0, y: 0, button: 'left', action: 'click' },
    fields: [
      { key: 'x', label: 'X', kind: 'number' },
      { key: 'y', label: 'Y', kind: 'number' },
      { key: 'display', label: 'Monitor (0 = first)', kind: 'number' },
      { key: 'button', label: 'Button', kind: 'select', options: ['left', 'right', 'middle'] },
      { key: 'action', label: 'Action', kind: 'select', options: ['click', 'double', 'move', 'down', 'up'] },
    ],
  },
  {
    type: 'wait',
    label: 'Wait',
    desc: 'For a time, until a program is running, or until a port is open.',
    icon: Timer,
    defaults: { ms: 1000 },
    fields: [
      { key: 'ms', label: 'Milliseconds', kind: 'number' },
      { key: 'process', label: 'Until process is running', kind: 'text', placeholder: 'e.g. steam.exe' },
      { key: 'port', label: 'Until local port is open', kind: 'number' },
      { key: 'timeout_s', label: 'Give up after (seconds)', kind: 'number' },
    ],
  },
  {
    type: 'service',
    label: 'Control a service',
    desc: 'Start, stop or restart a Windows service or systemd unit.',
    icon: Server,
    defaults: { name: '', action: 'restart' },
    fields: [
      { key: 'name', label: 'Service name', kind: 'text' },
      { key: 'action', label: 'Action', kind: 'select', options: ['start', 'stop', 'restart'] },
    ],
  },
  {
    type: 'power',
    label: 'Power',
    desc: 'Lock, sleep, restart, shut down, sign out or turn the screens off.',
    icon: Power,
    defaults: { action: 'lock' },
    fields: [{ key: 'action', label: 'Action', kind: 'select', options: ['lock', 'sleep', 'hibernate', 'restart', 'shutdown', 'logoff', 'monitor_off'] }],
  },
  {
    type: 'media',
    label: 'Media / volume',
    desc: 'Play/pause, next track, volume.',
    icon: Music,
    defaults: { action: 'play_pause', repeat: 1 },
    fields: [
      { key: 'action', label: 'Action', kind: 'select', options: ['play_pause', 'next', 'previous', 'stop', 'volume_up', 'volume_down', 'mute'] },
      { key: 'repeat', label: 'Repeat', kind: 'number' },
    ],
  },
  {
    type: 'http',
    label: 'Call a web address',
    desc: 'An HTTP request, e.g. a Home Assistant webhook.',
    icon: Globe,
    defaults: { method: 'GET', url: '' },
    fields: [
      { key: 'method', label: 'Method', kind: 'select', options: ['GET', 'POST', 'PUT', 'PATCH', 'DELETE'] },
      { key: 'url', label: 'URL', kind: 'text', wide: true, placeholder: 'https://…' },
      { key: 'headers', label: 'Headers', kind: 'map' },
      { key: 'body', label: 'Body', kind: 'textarea', show: (s) => s.method !== 'GET' },
      { key: 'expect_status', label: 'Expected status', kind: 'number' },
    ],
  },
  {
    type: 'open_app',
    label: 'Open an app here',
    desc: 'Opens a built-in app in your browser, e.g. Files at a folder.',
    icon: AppWindow,
    defaults: { app: 'files', params: {} },
    fields: [
      { key: 'app', label: 'App', kind: 'app' },
      { key: 'params', label: 'Parameters', kind: 'map', help: 'Files: path. Editor: path. Terminal: cwd. Desktop: display.' },
    ],
  },
  {
    type: 'notify',
    label: 'Notify',
    desc: 'Shows a message here, and optionally on the PC.',
    icon: Bell,
    defaults: { message: '' },
    fields: [
      { key: 'title', label: 'Title', kind: 'text' },
      { key: 'message', label: 'Message', kind: 'textarea', wide: true },
      { key: 'on_pc', label: 'Also show on the PC', kind: 'toggle' },
    ],
  },
  {
    type: 'run_action',
    label: 'Run another app',
    desc: 'Runs one of your other custom apps.',
    icon: Zap,
    defaults: { id: '' },
    fields: [
      { key: 'id', label: 'App id', kind: 'text' },
      { key: 'inputs', label: 'Inputs', kind: 'map' },
    ],
  },
];

export const stepType = (t: string) => stepTypes.find((s) => s.type === t) ?? stepTypes[0];

export function stepSummary(s: any): string {
  switch (s.type) {
    case 'command':
      return s.shell === 'exe' ? `${s.program ?? ''} ${(s.args ?? []).join(' ')}` : (s.script ?? '').split('\n')[0];
    case 'launch':
      return s.target ?? '';
    case 'keys':
      return s.combo || (s.text ? `type “${String(s.text).slice(0, 40)}”` : '');
    case 'mouse':
      return `${s.action ?? 'click'} ${s.button ?? 'left'} at ${s.x}, ${s.y}`;
    case 'wait':
      return s.process ? `until ${s.process} runs` : s.port ? `until port ${s.port} opens` : `${s.ms ?? 0} ms`;
    case 'service':
      return `${s.action} ${s.name}`;
    case 'power':
    case 'media':
      return String(s.action ?? '').replace('_', ' ');
    case 'http':
      return `${s.method ?? 'GET'} ${s.url ?? ''}`;
    case 'open_app':
      return s.app;
    case 'notify':
      return s.message ?? '';
    case 'run_action':
      return s.id;
  }
  return '';
}

export const inputKinds = ['text', 'textarea', 'number', 'select', 'toggle', 'password', 'path'];

export const cronPresets: { label: string; expr: string }[] = [
  { label: 'Every 15 minutes', expr: '*/15 * * * *' },
  { label: 'Every hour', expr: '0 * * * *' },
  { label: 'Every day at 03:30', expr: '30 3 * * *' },
  { label: 'Weekdays at 08:00', expr: '0 8 * * 1-5' },
  { label: 'Sundays at 22:00', expr: '0 22 * * 0' },
  { label: 'First of the month', expr: '0 9 1 * *' },
];

const DEFAULTS: Record<string, unknown> = { continue_on_error: false, pinned: false, webhook: false, required: false, on_pc: false, concurrency: 'allow', window: 'hidden', run_as: 'user', confirm: false };

/** Drop empty/default-ish values so the generated YAML stays readable. */
export function clean(v: any): any {
  if (Array.isArray(v)) return v.map(clean);
  if (v && typeof v === 'object') {
    const o: any = {};
    for (const [k, x] of Object.entries(v)) {
      if (x === '' || x === null || x === undefined) continue;
      if (Array.isArray(x) && !x.length) continue;
      if (x && typeof x === 'object' && !Array.isArray(x) && !Object.keys(x).length) continue;
      if (k in DEFAULTS && DEFAULTS[k] === x) continue;
      o[k] = clean(x);
    }
    return o;
  }
  return v;
}
