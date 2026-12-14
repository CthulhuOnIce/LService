import type { Component } from 'svelte';
import { Monitor, SquareTerminal, FolderOpen, FileCode, Activity, Blocks, Settings } from '@lucide/svelte';

export interface BuiltinApp {
  id: string;
  name: string;
  description: string;
  icon: Component<any>;
  color: string;
  load: () => Promise<{ default: Component<any> }>;
  /** Hidden when the capability is missing. */
  needs?: 'desktop';
}

export const builtinApps: BuiltinApp[] = [
  { id: 'desktop', name: 'Desktop', description: 'See and control the screen', icon: Monitor, color: '#5b7cfa', load: () => import('../apps/desktop/Desktop.svelte'), needs: 'desktop' },
  { id: 'terminal', name: 'Terminal', description: 'Shells on this PC', icon: SquareTerminal, color: '#2fb47c', load: () => import('../apps/Terminal.svelte') },
  { id: 'files', name: 'Files', description: 'Browse, upload and download', icon: FolderOpen, color: '#e7a33e', load: () => import('../apps/files/Files.svelte') },
  { id: 'editor', name: 'Editor', description: 'Edit code and text files', icon: FileCode, color: '#9b6cf0', load: () => import('../apps/Editor.svelte') },
  { id: 'tasks', name: 'Tasks', description: 'Processes, performance, services', icon: Activity, color: '#e5534b', load: () => import('../apps/tasks/Tasks.svelte') },
  { id: 'apps', name: 'App Builder', description: 'Your own buttons and macros', icon: Blocks, color: '#1fa2c9', load: () => import('../apps/builder/Builder.svelte') },
  { id: 'settings', name: 'Settings', description: 'Security, desktop, updates', icon: Settings, color: '#7b8196', load: () => import('../apps/Settings.svelte') },
];

export const appById = (id: string) => builtinApps.find((a) => a.id === id);
