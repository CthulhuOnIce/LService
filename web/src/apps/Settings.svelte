<script lang="ts">
  import { onMount } from 'svelte';
  import AppBar from '../components/AppBar.svelte';
  import AppIcon from '../components/AppIcon.svelte';
  import Modal from '../components/Modal.svelte';
  import { get, post, put, del, req, qs, fmtTime, fmtAgo, passkeyRegister, passkeysSupported } from '../lib/api';
  import { app, toast, toastError, setTheme, applyAccent, refreshStatus, refreshSummary } from '../lib/state.svelte';
  import { pane } from '../lib/pane.svelte';
  import { confirmDialog, promptDialog } from '../lib/dialog.svelte';
  import { builtinApps } from '../lib/apps';
  import { Settings2, Shield, Monitor, SquareTerminal, Globe, Download, ScrollText, Info, KeyRound, Fingerprint, Smartphone, Trash2, LogOut, Plus, Check, ChevronLeft, RefreshCw, Copy, ExternalLink, Upload, Keyboard } from '@lucide/svelte';
  import KeyBar from '../components/KeyBar.svelte';
  import { keybar, saveKeybar, resetKeybar, barKeys, parseChars, KEYS, KEY_NAMES } from '../lib/keybar.svelte';

  const P = pane();
  const { route, replaceRoute } = P;

  const meta = builtinApps.find((a) => a.id === 'settings')!;
  const SECTIONS = [
    { id: 'general', name: 'General', icon: Settings2 },
    { id: 'security', name: 'Sign-in & security', icon: Shield },
    { id: 'desktop', name: 'Remote desktop', icon: Monitor },
    { id: 'terminal', name: 'Terminal', icon: SquareTerminal },
    { id: 'keys', name: 'Extra keys', icon: Keyboard },
    { id: 'network', name: 'Network & Tailscale', icon: Globe },
    { id: 'updates', name: 'Updates', icon: Download },
    { id: 'audit', name: 'Activity log', icon: ScrollText },
    { id: 'about', name: 'About', icon: Info },
  ] as const;
  type Sec = (typeof SECTIONS)[number]['id'];

  const sec = $derived((route.path[0] as Sec) || (P.narrow ? '' : 'general'));
  const open = (s: Sec | '') => replaceRoute('settings', s ? [s] : []);

  let cfg = $state<any>(null);
  let saved = $state('');
  let saving = $state(false);
  const dirty = $derived(cfg && JSON.stringify(cfg) !== saved);

  async function loadCfg() {
    try {
      cfg = await get('/api/settings');
      saved = JSON.stringify(cfg);
    } catch (e) {
      toastError(e);
    }
  }

  async function save() {
    saving = true;
    try {
      const body = { ...$state.snapshot(cfg) };
      delete body.data_dir;
      const r = await put<{ restart_needed: boolean }>('/api/settings', body);
      saved = JSON.stringify(cfg);
      applyAccent(cfg.accent);
      document.title = cfg.pc_name;
      refreshSummary();
      refreshStatus();
      toast('ok', 'Settings saved', r.restart_needed ? 'Restart LService for the new address to take effect.' : undefined);
    } catch (e) {
      toastError(e, 'Could not save settings');
    } finally {
      saving = false;
    }
  }

  // ---------- security ----------
  let passkeys = $state<any[]>([]);
  let sessions = $state<any[]>([]);
  let totp = $state<{ secret: string; url: string; qr_png_base64: string } | null>(null);
  let totpCode = $state('');
  let pw = $state({ a: '', b: '' });

  // ---------- backup ----------
  let restoreInput = $state<HTMLInputElement | null>(null);
  async function restoreFrom(f: File | undefined) {
    if (!f) return;
    try {
      const b = JSON.parse(await f.text());
      if (!b || b.lservice_backup !== 1) throw new Error("This isn't an LService backup file.");
      const n = Object.keys(b.apps ?? {}).length;
      const ok = await confirmDialog(
        'Restore this backup?',
        `Settings from “${b.pc_name ?? 'unknown PC'}” (${b.created ? fmtTime(Date.parse(b.created) / 1000) : 'unknown date'}) replace the current ones, and ${n} app${n === 1 ? '' : 's'} are added or replaced. Network settings and sign-in methods stay as they are.`,
        { ok: 'Restore' },
      );
      if (!ok) return;
      const r = await post('/api/settings/restore', { ...b, network: false });
      toast('ok', 'Backup restored', `${r.apps} app${r.apps === 1 ? '' : 's'}`);
      await loadCfg();
      await refreshSummary();
    } catch (e) {
      toastError(e, "Couldn't restore the backup");
    } finally {
      if (restoreInput) restoreInput.value = '';
    }
  }

  async function loadSecurity() {
    try {
      [passkeys, sessions] = await Promise.all([get('/api/auth/passkeys'), get('/api/auth/sessions')]);
      await refreshStatus();
    } catch (e) {
      toastError(e);
    }
  }

  async function addPasskey() {
    const name = await promptDialog('Name this passkey', /iPhone|iPad/.test(navigator.userAgent) ? 'iPhone' : /Android/.test(navigator.userAgent) ? 'Android phone' : 'This device', { ok: 'Continue' });
    if (!name) return;
    try {
      await passkeyRegister(name);
      toast('ok', 'Passkey added', name);
      loadSecurity();
    } catch (e) {
      toastError(e, 'Could not add the passkey');
    }
  }
  async function removePasskey(p: any) {
    if (!(await confirmDialog(`Remove passkey “${p.name}”?`, undefined, { ok: 'Remove', danger: true }))) return;
    try {
      await del(`/api/auth/passkeys/${encodeURIComponent(p.id)}`);
      loadSecurity();
    } catch (e) {
      toastError(e);
    }
  }
  async function changePassword() {
    if (pw.a.length < 8) return toast('error', 'Use at least 8 characters');
    if (pw.a !== pw.b) return toast('error', 'The passwords don’t match');
    try {
      await post('/api/auth/password', { password: pw.a });
      pw = { a: '', b: '' };
      toast('ok', 'Password changed');
      refreshStatus();
    } catch (e) {
      toastError(e);
    }
  }
  async function startTotp() {
    try {
      totp = await post('/api/auth/totp/setup');
      totpCode = '';
    } catch (e) {
      toastError(e);
    }
  }
  async function enableTotp() {
    try {
      await post('/api/auth/totp/enable', { code: totpCode.replace(/\s/g, '') });
      totp = null;
      toast('ok', 'Two-factor codes are on');
      refreshStatus();
    } catch (e) {
      toastError(e);
    }
  }
  async function disableTotp() {
    if (!(await confirmDialog('Turn off two-factor codes?', 'Signing in with the password alone will work again.', { ok: 'Turn off', danger: true }))) return;
    try {
      await del('/api/auth/totp');
      refreshStatus();
    } catch (e) {
      toastError(e);
    }
  }
  async function bindTs() {
    try {
      const r = await post<{ login: string }>('/api/auth/tailscale');
      toast('ok', 'Linked to your Tailscale login', r.login);
      refreshStatus();
    } catch (e) {
      toastError(e, 'Could not link Tailscale');
    }
  }
  async function unbindTs() {
    if (!(await confirmDialog('Unlink your Tailscale login?', 'You will need the password or a passkey to sign in.', { ok: 'Unlink', danger: true }))) return;
    try {
      await del('/api/auth/tailscale');
      refreshStatus();
    } catch (e) {
      toastError(e);
    }
  }
  async function revoke(id: string) {
    await del(`/api/auth/sessions/${encodeURIComponent(id)}`).catch(toastError);
    loadSecurity();
  }
  async function revokeOthers() {
    if (!(await confirmDialog('Sign out everywhere else?', undefined, { ok: 'Sign out others', danger: true }))) return;
    await del('/api/auth/sessions').catch(toastError);
    loadSecurity();
  }

  // ---------- terminal ----------
  let profiles = $state<{ id: string; name: string }[]>([]);
  async function loadProfiles() {
    profiles = (await get('/api/term/profiles').catch(() => ({ profiles: [] }))).profiles;
  }
  function addProfile() {
    cfg.terminal.custom_profiles.push({ id: `custom${cfg.terminal.custom_profiles.length + 1}`, name: 'My shell', command: '', args: [] });
  }

  // ---------- network ----------
  let ts = $state<any>(null);
  async function loadTs() {
    ts = await get('/api/tailscale').catch(() => ({ installed: false }));
  }
  async function setServe(enable: boolean) {
    try {
      const r = await post<{ ok: boolean; output: string }>('/api/tailscale/serve', { enable });
      if (!r.ok) toast('error', 'Tailscale said', r.output);
      else toast('ok', enable ? 'HTTPS on your tailnet is on' : 'Tailscale serve turned off');
      loadTs();
    } catch (e) {
      toastError(e);
    }
  }

  // ---------- updates ----------
  let upd = $state<any>(null);
  let updErr = $state('');
  let checking = $state(false);
  async function checkUpdate() {
    checking = true;
    updErr = '';
    try {
      upd = await get('/api/update');
    } catch (e) {
      updErr = e instanceof Error ? e.message : String(e);
    } finally {
      checking = false;
    }
  }
  async function installUpdate() {
    if (!(await confirmDialog(`Install ${upd.latest}?`, 'LService restarts; open sessions reconnect by themselves.', { ok: 'Install' }))) return;
    try {
      await post('/api/update/install');
      toast('info', 'Installing update…', 'The page reconnects when it’s done.');
    } catch (e) {
      toastError(e, 'Update failed');
    }
  }

  // ---------- audit ----------
  let audit = $state<any[]>([]);
  let auditQ = $state('');
  let auditMore = $state(true);
  async function loadAudit(more = false) {
    const before = more && audit.length ? audit[audit.length - 1].id : undefined;
    const rows = await get<any[]>(`/api/audit${qs({ before, q: auditQ || undefined })}`).catch(() => []);
    audit = more ? [...audit, ...rows] : rows;
    auditMore = rows.length === 200;
  }

  $effect(() => {
    if (sec === 'security') loadSecurity();
    if (sec === 'terminal') loadProfiles();
    if (sec === 'network') loadTs();
    if (sec === 'updates' && !upd) checkUpdate();
    if (sec === 'audit') loadAudit();
  });

  onMount(loadCfg);

  const ACCENTS = ['#5b7cfa', '#7c5cff', '#22c55e', '#14b8a6', '#0ea5e9', '#e5a00d', '#f97316', '#ef4444', '#ec4899', '#64748b'];
  const methodLabel = (m: string) => ({ password: 'Password', passkey: 'Passkey', tailscale: 'Tailscale', claim: 'Setup' })[m] ?? m;
  const device = (ua: string) => {
    if (/iPhone/.test(ua)) return 'iPhone';
    if (/iPad/.test(ua)) return 'iPad';
    if (/Android/.test(ua)) return 'Android';
    if (/Windows/.test(ua)) return 'Windows';
    if (/Mac OS/.test(ua)) return 'Mac';
    if (/Linux/.test(ua)) return 'Linux';
    return 'Browser';
  };
  const browser = (ua: string) => (/Edg\//.test(ua) ? 'Edge' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : '');
  const title = $derived(SECTIONS.find((s) => s.id === sec)?.name ?? meta.name);
</script>

<div class="settings">
  <AppBar title={P.narrow && sec ? title : meta.name} icon={meta.icon} color={meta.color}>
    {#if dirty}
      <button class="btn ghost sm" onclick={() => (cfg = JSON.parse(saved))}>Discard</button>
      <button class="btn primary sm" disabled={saving} onclick={save}>{#if saving}<span class="spinner sm"></span>{:else}<Check size={16} />{/if} Save</button>
    {/if}
  </AppBar>

  <div class="body">
    {#if !P.narrow || !sec}
      <nav class="nav" aria-label="Settings sections">
        {#each SECTIONS as s}
          {@const I = s.icon}
          <button class:on={sec === s.id} onclick={() => open(s.id)}><I size={17} /> {s.name}</button>
        {/each}
      </nav>
    {/if}

    {#if sec}
      <main class="content">
        {#if P.narrow}<button class="btn ghost sm back" onclick={() => open('')}><ChevronLeft size={16} /> Settings</button>{/if}
        {#if !cfg}
          <div class="empty"><span class="spinner"></span></div>
        {:else if sec === 'general'}
          <h2>General</h2>
          <div class="card group">
            <div class="preview row">
              <AppIcon icon={cfg.icon_badge || cfg.pc_name.slice(0, 2).toUpperCase()} color={cfg.accent} size={56} />
              <div>
                <b>{cfg.pc_name}</b>
                <p class="dim small">This name and colour are used for the installed app’s icon and title, so each PC is easy to tell apart on your home screen.</p>
              </div>
            </div>
            <label class="f"><span>PC name</span><input class="input" bind:value={cfg.pc_name} maxlength="40" /></label>
            <div class="f"><span>Accent colour</span>
              <div class="swatches">
                {#each ACCENTS as c}<button class="sw" class:on={cfg.accent === c} style="background:{c}" aria-label="Accent {c}" onclick={() => (cfg.accent = c)}></button>{/each}
                <input type="color" bind:value={cfg.accent} aria-label="Custom accent" />
              </div>
            </div>
            <label class="f"><span>Icon letters or emoji</span><input class="input short" bind:value={cfg.icon_badge} maxlength="2" placeholder={cfg.pc_name.slice(0, 2).toUpperCase()} /></label>
            <label class="sw-row"><span><b>Open straight into Remote desktop</b><small class="dim">When launched from the home-screen icon.</small></span><input type="checkbox" class="switch" bind:checked={cfg.open_desktop_on_launch} /></label>
          </div>
          <h3>Appearance on this device</h3>
          <div class="card group">
            <div class="seg">
              {#each [['system', 'Automatic'], ['light', 'Light'], ['dark', 'Dark']] as [v, l]}
                <button class:on={app.theme === v} onclick={() => setTheme(v as any)}>{l}</button>
              {/each}
            </div>
          </div>
        {:else if sec === 'security'}
          <h2>Sign-in & security</h2>
          <div class="card group">
            <div class="row hd"><Globe size={18} /><b class="grow">Tailscale login</b></div>
            {#if app.status?.owner_login}
              <p class="small">Linked to <b>{app.status.owner_login}</b>. Opening this PC from that Tailscale account signs you in automatically{cfg.tailscale.auto_login ? '' : ' (turned off below)'}; other people on your tailnet are refused.</p>
              <div class="row gap">
                <button class="btn sm" onclick={unbindTs}>Unlink</button>
              </div>
            {:else}
              <p class="small dim">Link your Tailscale account so this PC trusts it. You must be using LService through its tailnet address{app.status?.tailscale_login ? ` (this request comes from ${app.status.tailscale_login})` : ''}.</p>
              <button class="btn sm" disabled={!app.status?.tailscale_login} onclick={bindTs}>Link {app.status?.tailscale_login ?? 'Tailscale'}</button>
            {/if}
            <label class="sw-row"><span><b>Sign in automatically with Tailscale</b></span><input type="checkbox" class="switch" bind:checked={cfg.tailscale.auto_login} /></label>
          </div>

          <div class="card group">
            <div class="row hd"><Fingerprint size={18} /><b class="grow">Passkeys</b>{#if passkeysSupported()}<button class="btn sm" onclick={addPasskey}><Plus size={15} /> Add</button>{/if}</div>
            {#if !passkeysSupported()}<p class="small dim">Passkeys need HTTPS (e.g. your tailnet address) and a supporting browser.</p>{/if}
            {#each passkeys as p (p.id)}
              <div class="item row">
                <KeyRound size={16} class="dim" />
                <span class="grow"><b>{p.name}</b><small class="dim">Added {fmtTime(p.created)}{p.last_used ? ` · used ${fmtAgo(p.last_used)}` : ''}</small></span>
                <button class="btn ghost icon sm" aria-label="Remove {p.name}" onclick={() => removePasskey(p)}><Trash2 size={15} /></button>
              </div>
            {:else}
              <p class="small dim">No passkeys yet. A passkey signs you in with your fingerprint, face or PIN, and confirms risky actions.</p>
            {/each}
          </div>

          <div class="card group">
            <div class="row hd"><KeyRound size={18} /><b class="grow">Password</b>{#if app.status?.has_password}<span class="badge">set</span>{/if}</div>
            <div class="pwrow">
              <input class="input" type="password" placeholder="New password" autocomplete="new-password" bind:value={pw.a} />
              <input class="input" type="password" placeholder="Repeat" autocomplete="new-password" bind:value={pw.b} />
              <button class="btn sm" disabled={!pw.a} onclick={changePassword}>Change</button>
            </div>
          </div>

          <div class="card group">
            <div class="row hd"><Smartphone size={18} /><b class="grow">Two-factor codes</b>{#if app.status?.has_totp}<span class="badge ok">on</span>{/if}</div>
            {#if app.status?.has_totp}
              <p class="small dim">An authenticator-app code is asked for after the password.</p>
              <button class="btn sm" onclick={disableTotp}>Turn off</button>
            {:else}
              <p class="small dim">Ask for a code from an authenticator app after the password.</p>
              <button class="btn sm" onclick={startTotp}>Set up</button>
            {/if}
          </div>

          <div class="card group">
            <div class="row hd"><LogOut size={18} /><b class="grow">Signed-in devices</b>{#if sessions.length > 1}<button class="btn sm" onclick={revokeOthers}>Sign out others</button>{/if}</div>
            {#each sessions as s (s.id)}
              <div class="item row">
                <span class="grow"><b>{device(s.user_agent)} {browser(s.user_agent)}</b>{#if s.current}<span class="badge ok">this device</span>{/if}<small class="dim">{methodLabel(s.method)} · {s.ip} · active {fmtAgo(s.last_seen)}</small></span>
                {#if !s.current}<button class="btn ghost icon sm" aria-label="Sign out" onclick={() => revoke(s.id)}><LogOut size={15} /></button>{/if}
              </div>
            {/each}
          </div>
        {:else if sec === 'desktop'}
          <h2>Remote desktop</h2>
          <p class="dim small">Defaults for new connections. Each device can still change them from the desktop toolbar.</p>
          <div class="card group">
            <label class="f"><span>Quality</span>
              <select class="input" bind:value={cfg.desktop.preset}>
                <option value="auto">Automatic (adapts to the connection)</option>
                <option value="crisp">Crisp text</option>
                <option value="smooth">Smooth motion</option>
                <option value="low">Low bandwidth</option>
              </select>
            </label>
            <label class="f"><span>Video codec</span>
              <select class="input" bind:value={cfg.desktop.codec}>
                <option value="auto">Automatic</option><option value="h264">H.264</option><option value="h265">H.265 / HEVC</option><option value="av1">AV1</option><option value="jpeg">JPEG (most compatible)</option>
              </select>
            </label>
            <label class="f"><span>Connection</span>
              <select class="input" bind:value={cfg.desktop.transport}>
                <option value="auto">Automatic</option><option value="ws">WebSocket</option><option value="webrtc">WebRTC (better on mobile data)</option>
              </select>
            </label>
            <label class="f"><span>Max frame rate</span><input class="input short" type="number" min="5" max="144" bind:value={cfg.desktop.max_fps} /></label>
            <label class="f"><span>Clipboard sync</span>
              <select class="input" bind:value={cfg.desktop.clipboard}>
                <option value="auto">Automatic</option><option value="manual">Only when I ask</option><option value="off">Off</option>
              </select>
            </label>
            <label class="sw-row"><span><b>Play the PC’s sound</b></span><input type="checkbox" class="switch" bind:checked={cfg.desktop.audio} /></label>
            <label class="sw-row"><span><b>Move the mouse with the view</b><small class="dim">When switching monitors, put the cursor on the new one.</small></span><input type="checkbox" class="switch" bind:checked={cfg.desktop.cursor_follows_switch} /></label>
            <label class="sw-row"><span><b>Switch monitors at the edge</b><small class="dim">In trackpad mode, pushing past the edge shows the next monitor.</small></span><input type="checkbox" class="switch" bind:checked={cfg.desktop.edge_switch} /></label>
            <label class="sw-row"><span><b>Show that someone is connected</b><small class="dim">A small notice on the PC while you’re viewing it.</small></span><input type="checkbox" class="switch" bind:checked={cfg.desktop.privacy_indicator} /></label>
          </div>
        {:else if sec === 'keys'}
          <h2>Extra keys</h2>
          <p class="dim small">The row of keys above the on-screen keyboard. These choices are saved on this device only.</p>
          {#each [['desktop', 'Remote desktop'], ['terminal', 'Terminal']] as const as [bar, label] (bar)}
            <div class="card group kbset" aria-label="{label} keys">
              <div class="row kbhead"><b class="grow">{label}</b><button class="btn sm ghost" onclick={() => resetKeybar(bar)}>Reset</button></div>
              <div class="chips" role="group" aria-label="{label} keys to show">
                {#each KEYS.filter(([c]) => bar === 'desktop' || c !== 'PrintScreen') as [code, l] (code)}
                  {@const on = keybar[bar].keys.includes(code)}
                  <button
                    class="chip"
                    class:on
                    aria-pressed={on}
                    onclick={() => {
                      keybar[bar].keys = on ? keybar[bar].keys.filter((k) => k !== code) : [...keybar[bar].keys, code];
                      saveKeybar();
                    }}>{typeof l === 'string' ? l : KEY_NAMES[code]}</button
                  >
                {/each}
              </div>
              <label class="f"><span>Characters and combos</span>
                <input class="input mono" placeholder="| ~ / - ^C ^D" bind:value={keybar[bar].chars} oninput={saveKeybar} aria-label="{label} characters" />
              </label>
              <small class="dim">Separate with spaces. <code>^C</code> means Ctrl+C.</small>
              <div class="preview"><KeyBar sticky={[]} locked={[]} ontoggle={() => {}} onkey={() => {}} keys={barKeys(bar)} chars={parseChars(keybar[bar].chars)} mods={bar === 'terminal' ? [['c', 'Ctrl'], ['a', 'Alt'], ['s', 'Shift']] : undefined} /></div>
            </div>
          {/each}
        {:else if sec === 'terminal'}
          <h2>Terminal</h2>
          <div class="card group">
            <label class="f"><span>Default shell</span>
              <select class="input" bind:value={cfg.terminal.default_profile}>
                <option value="">Automatic</option>
                {#each profiles as p}<option value={p.id}>{p.name}</option>{/each}
              </select>
            </label>
            <label class="f"><span>Close detached terminals after (minutes, 0 = never)</span><input class="input short" type="number" min="0" bind:value={cfg.terminal.idle_timeout_min} /></label>
            <label class="f"><span>Scrollback kept on the PC (MB)</span><input class="input short" type="number" min="1" value={Math.round(cfg.terminal.scrollback_bytes / 1048576)} oninput={(e) => (cfg.terminal.scrollback_bytes = Number((e.currentTarget as HTMLInputElement).value) * 1048576)} /></label>
          </div>
          <h3>Custom shells</h3>
          <div class="card group">
            {#each cfg.terminal.custom_profiles as p, i}
              <div class="prof">
                <input class="input" bind:value={p.name} placeholder="Name" aria-label="Name" />
                <input class="input mono" bind:value={p.command} placeholder="Command, e.g. C:\msys64\usr\bin\bash.exe" aria-label="Command" />
                <input class="input mono" value={p.args.join(' ')} oninput={(e) => (p.args = (e.currentTarget as HTMLInputElement).value.split(' ').filter(Boolean))} placeholder="Arguments" aria-label="Arguments" />
                <button class="btn ghost icon sm" aria-label="Remove" onclick={() => cfg.terminal.custom_profiles.splice(i, 1)}><Trash2 size={15} /></button>
              </div>
            {/each}
            <button class="btn sm" onclick={addProfile}><Plus size={15} /> Add shell</button>
            <p class="small dim">Changing shells asks you to confirm it’s you.</p>
          </div>
        {:else if sec === 'network'}
          <h2>Network & Tailscale</h2>
          <div class="card group">
            <div class="row hd"><Globe size={18} /><b class="grow">Tailscale</b>{#if ts}<button class="btn ghost icon sm" aria-label="Refresh" onclick={loadTs}><RefreshCw size={15} /></button>{/if}</div>
            {#if !ts}
              <span class="spinner"></span>
            {:else if !ts.installed}
              <p class="small">Tailscale isn’t installed on this PC. Install it and sign in, then turn on HTTPS below so your devices reach this PC at a private https:// address.</p>
              <a class="btn sm" href="https://tailscale.com/download" target="_blank" rel="noopener"><ExternalLink size={15} /> Get Tailscale</a>
            {:else}
              <dl class="kv">
                <dt>State</dt><dd>{ts.backend_state ?? '—'}</dd>
                <dt>Account</dt><dd>{ts.user ?? '—'}</dd>
                <dt>Address</dt><dd>{#if ts.url}<a href={ts.url} target="_blank" rel="noopener">{ts.url}</a> <button class="btn ghost icon xs" aria-label="Copy" onclick={() => navigator.clipboard?.writeText(ts.url)}><Copy size={13} /></button>{:else}—{/if}</dd>
                <dt>IPs</dt><dd class="mono">{(ts.ips ?? []).join(', ')}</dd>
                <dt>HTTPS (serve)</dt><dd>{ts.serve && Object.keys(ts.serve).length ? 'on' : 'off'}</dd>
              </dl>
              <div class="row gap">
                <button class="btn sm primary" onclick={() => setServe(true)}>Turn on HTTPS on my tailnet</button>
                <button class="btn sm" onclick={() => setServe(false)}>Turn off</button>
              </div>
            {/if}
          </div>
          <h3>Advanced</h3>
          <div class="card group">
            <label class="f"><span>Listen address</span><input class="input mono" bind:value={cfg.bind} /></label>
            <label class="f"><span>Port</span><input class="input short" type="number" bind:value={cfg.port} /></label>
            <label class="f"><span>Trust Tailscale identity headers</span>
              <select class="input" bind:value={cfg.tailscale.identity_headers}>
                <option value="verify">Only from tailscaled (recommended)</option>
                <option value="trust">From any local proxy</option>
                <option value="ignore">Never</option>
              </select>
            </label>
            <label class="f"><span>TLS certificate (PEM path)</span><input class="input mono" bind:value={cfg.tls.cert} placeholder="only when not using Tailscale serve" /></label>
            <label class="f"><span>TLS key (PEM path)</span><input class="input mono" bind:value={cfg.tls.key} /></label>
            <p class="small dim">The default, 127.0.0.1 behind Tailscale serve, keeps LService off your LAN. Changing these needs a restart.</p>
          </div>
        {:else if sec === 'updates'}
          <h2>Updates</h2>
          <div class="card group">
            {#if checking}
              <div class="row gap"><span class="spinner"></span> Checking…</div>
            {:else if updErr}
              <p class="small">Couldn’t check: {updErr}</p>
            {:else if upd}
              {#if upd.newer}
                <p><b>LService {upd.latest}</b> is available (you have {upd.current}).</p>
                {#if upd.notes}<pre class="notes">{upd.notes}</pre>{/if}
                <div class="row gap"><button class="btn primary sm" onclick={installUpdate}>Install and restart</button>{#if upd.url}<a class="btn sm" href={upd.url} target="_blank" rel="noopener">Release notes</a>{/if}</div>
              {:else}
                <p class="row gap"><Check size={18} /> You’re up to date ({upd.current}).</p>
              {/if}
            {/if}
            <button class="btn ghost sm" onclick={checkUpdate}><RefreshCw size={15} /> Check again</button>
            <label class="sw-row"><span><b>Check for updates automatically</b><small class="dim">Updates are signed; LService refuses any that don’t verify.</small></span><input type="checkbox" class="switch" bind:checked={cfg.updates.check} /></label>
            <label class="f"><span>Release repository</span><input class="input mono" bind:value={cfg.updates.repo} /></label>
            <label class="f"><span>Release server API <small class="dim">GitHub, or a Gitea/Forgejo mirror’s <code>/api/v1</code></small></span><input class="input mono" placeholder="https://api.github.com" bind:value={cfg.updates.api} /></label>
            <label class="f"><span>Signing public key <small class="dim">Leave empty to use the key built into this release</small></span><input class="input mono" placeholder="RWQ…" bind:value={cfg.updates.pubkey} /></label>
          </div>
        {:else if sec === 'audit'}
          <h2>Activity log</h2>
          <form class="row gap" onsubmit={(e) => (e.preventDefault(), loadAudit())}>
            <input class="input grow" placeholder="Search actions and details" bind:value={auditQ} />
            <button class="btn sm">Search</button>
          </form>
          <div class="card audit">
            {#each audit as a (a.id)}
              <div class="arow">
                <span class="dim small when">{fmtTime(a.ts)}</span>
                <b class="act">{a.action.replace(/_/g, ' ')}</b>
                <span class="small ellipsis det" title={a.detail}>{a.detail}</span>
                <span class="dim small ip">{a.ip}</span>
              </div>
            {:else}
              <p class="dim small pad">Nothing logged yet.</p>
            {/each}
          </div>
          {#if auditMore && audit.length}<button class="btn sm" onclick={() => loadAudit(true)}>Load more</button>{/if}
        {:else if sec === 'about'}
          <h2>About</h2>
          <div class="card group">
            <dl class="kv">
              <dt>Version</dt><dd>{app.summary?.version ?? app.status?.version}</dd>
              <dt>PC</dt><dd>{app.summary?.hostname}</dd>
              <dt>System</dt><dd>{app.summary?.os}</dd>
              <dt>Signed-in user</dt><dd>{app.summary?.user ?? '—'}</dd>
              <dt>Data folder</dt><dd class="mono">{cfg.data_dir}</dd>
              <dt>Video encoders</dt><dd>{app.summary?.caps?.hw_encoders?.length ? `Hardware: ${app.summary.caps.hw_encoders.map((c) => c.toUpperCase()).join(', ')} · software H.264, JPEG` : 'Software H.264, JPEG'}</dd>
            </dl>
            <p class="small dim">LService is free software under the GNU AGPL v3. Your apps live as YAML files in the data folder’s <code>apps</code> directory.</p>
          </div>
          <h3>Backup</h3>
          <div class="card group">
            <p class="small">One file with your settings and apps, to keep or to set up another PC the same way. Passwords, passkeys and sign-ins are not included.</p>
            <div class="row">
              <a class="btn" href="/api/settings/backup" download><Download size={16} /> Download backup</a>
              <button class="btn" onclick={() => restoreInput?.click()}><Upload size={16} /> Restore…</button>
              <input type="file" accept="application/json,.json" hidden bind:this={restoreInput} onchange={(e) => restoreFrom((e.currentTarget as HTMLInputElement).files?.[0])} />
            </div>
          </div>
        {/if}
      </main>
    {/if}
  </div>
</div>

{#if totp}
  <Modal title="Set up two-factor codes" width={420} onclose={() => (totp = null)}>
    <p class="small">Scan this with your authenticator app, then type the 6-digit code it shows.</p>
    <img class="qr" src="data:image/png;base64,{totp.qr_png_base64}" alt="QR code for the authenticator app" />
    <p class="small dim">Or enter this key: <code class="key">{totp.secret}</code></p>
    <input class="input code" inputmode="numeric" autocomplete="one-time-code" maxlength="7" placeholder="123456" bind:value={totpCode} onkeydown={(e) => e.key === 'Enter' && enableTotp()} />
    {#snippet footer()}
      <button class="btn" onclick={() => (totp = null)}>Cancel</button>
      <button class="btn primary" disabled={totpCode.replace(/\s/g, '').length < 6} onclick={enableTotp}>Turn on</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .settings {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .nav {
    width: 240px;
    flex: none;
    padding: 12px 8px;
    border-right: 1px solid var(--line);
    background: var(--bg-2);
    display: flex;
    flex-direction: column;
    gap: 2px;
    overflow-y: auto;
  }
  .nav button {
    display: flex;
    align-items: center;
    gap: 10px;
    border: 0;
    background: none;
    color: var(--fg-2);
    font: inherit;
    font-size: 14px;
    padding: 9px 10px;
    border-radius: 8px;
    text-align: left;
    cursor: pointer;
  }
  .nav button:hover {
    background: var(--bg-3);
  }
  .nav button.on {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    color: var(--fg);
  }
  .content {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    padding: 20px 24px calc(40px + var(--safe-bottom));
  }
  .content > :global(*) {
    max-width: 720px;
  }
  h2 {
    margin: 0 0 14px;
    font-size: 22px;
  }
  h3 {
    margin: 26px 0 10px;
    font-size: 15px;
  }
  .back {
    margin: -8px 0 8px -8px;
  }
  .group {
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    margin-bottom: 14px;
  }
  .group p {
    margin: 0;
  }
  .group > :global(.btn) {
    align-self: flex-start;
  }
  .hd {
    gap: 10px;
  }
  .gap {
    gap: 8px;
  }
  .f {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .f > span {
    font-size: 13px;
    font-weight: 600;
    color: var(--fg-2);
  }
  .short {
    max-width: 140px;
  }
  .mono {
    font-family: var(--mono);
    font-size: 13px;
  }
  .sw-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    cursor: pointer;
  }
  .sw-row > span:first-child {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 14px;
  }
  .sw-row b {
    font-weight: 500;
  }
  small {
    font-size: 12.5px;
    display: block;
  }
  .preview {
    gap: 14px;
  }
  .preview p {
    margin: 4px 0 0;
  }
  .swatches {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    align-items: center;
  }
  .sw {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    border: 2px solid transparent;
    cursor: pointer;
  }
  .sw.on {
    border-color: var(--fg);
    box-shadow: 0 0 0 2px var(--bg-2) inset;
  }
  input[type='color'] {
    width: 32px;
    height: 32px;
    border: 0;
    padding: 0;
    background: none;
  }
  .item {
    gap: 10px;
    padding: 8px 0;
    border-top: 1px solid var(--line);
  }
  .item span.grow {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .item .badge {
    align-self: flex-start;
    margin: 2px 0;
  }
  .badge.ok {
    color: #2fb47c;
  }
  .pwrow {
    display: grid;
    grid-template-columns: 1fr 1fr auto;
    gap: 8px;
  }
  .prof {
    display: grid;
    grid-template-columns: 1fr 2fr 1fr auto;
    gap: 6px;
  }
  .kv {
    display: grid;
    grid-template-columns: 140px 1fr;
    gap: 6px 12px;
    margin: 0;
    font-size: 14px;
  }
  .kv dt {
    color: var(--fg-3);
  }
  .kv dd {
    margin: 0;
    word-break: break-all;
  }
  .notes {
    white-space: pre-wrap;
    font-size: 13px;
    background: var(--bg-3);
    padding: 10px;
    border-radius: 8px;
    max-height: 240px;
    overflow: auto;
  }
  .audit {
    margin: 12px 0;
    padding: 4px 0;
  }
  .arow {
    display: grid;
    grid-template-columns: 150px 140px 1fr auto;
    gap: 10px;
    align-items: baseline;
    padding: 7px 14px;
    border-bottom: 1px solid color-mix(in srgb, var(--line) 50%, transparent);
  }
  .act {
    font-size: 13px;
    font-weight: 500;
  }
  .pad {
    padding: 14px;
  }
  .empty {
    display: grid;
    place-items: center;
    padding: 60px;
  }
  .qr {
    display: block;
    width: 200px;
    height: 200px;
    margin: 12px auto;
    image-rendering: pixelated;
    background: #fff;
    border-radius: 8px;
  }
  .key {
    word-break: break-all;
  }
  .code {
    font-size: 22px;
    letter-spacing: 0.2em;
    text-align: center;
  }
  @container pane (max-width: 720px) {
    .nav {
      width: 100%;
      border-right: 0;
      background: none;
      padding: 12px;
    }
    .nav button {
      padding: 14px 12px;
      font-size: 15px;
      border-bottom: 1px solid var(--line);
      border-radius: 0;
    }
    .content {
      padding: 14px;
    }
    .pwrow,
    .prof {
      grid-template-columns: 1fr;
    }
    .arow {
      grid-template-columns: 1fr auto;
    }
    .arow .det {
      grid-column: 1 / -1;
    }
    .arow .ip {
      display: none;
    }
    .kv {
      grid-template-columns: 110px 1fr;
    }
  }
  .kbset {
    margin-bottom: 14px;
  }
  .kbhead {
    padding: 2px 0 6px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding-bottom: 8px;
  }
  .chip {
    min-width: 44px;
    height: 32px;
    padding: 0 10px;
    border-radius: 8px;
    border: 1px solid var(--line-2);
    background: var(--bg-3);
    color: var(--fg-2);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }
  .chip.on {
    background: color-mix(in srgb, var(--accent) 22%, var(--bg-3));
    border-color: var(--accent);
    color: var(--fg);
  }
  .preview {
    margin-top: 10px;
    border-radius: 10px;
    overflow: hidden;
    pointer-events: none;
  }
</style>
