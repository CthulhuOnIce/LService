import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { applyTheme } from './lib/state.svelte';

applyTheme();
const app = mount(App, { target: document.getElementById('app')! });

if ('serviceWorker' in navigator && window.isSecureContext && !import.meta.env.DEV) {
  navigator.serviceWorker.register('/sw.js').catch(() => {});
}

export default app;
