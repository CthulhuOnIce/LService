<script lang="ts">
  import { post, passkeyAssert, passkeysSupported, ApiError } from '../lib/api';
  import { app, refreshStatus } from '../lib/state.svelte';
  import { Fingerprint, KeyRound, Monitor } from '@lucide/svelte';

  let { onauthed }: { onauthed: () => void } = $props();
  const claiming = $derived(!app.status?.claimed);
  let code = $state('');
  let password = $state('');
  let password2 = $state('');
  let totp = $state('');
  let needTotp = $state(false);
  let err = $state('');
  let busy = $state(false);

  async function claim(e: Event) {
    e.preventDefault();
    err = '';
    if (password.length < 8) return (err = 'Use at least 8 characters.');
    if (password !== password2) return (err = "The passwords don't match.");
    busy = true;
    try {
      await post('/api/auth/claim', { code: code.trim().toUpperCase(), password });
      await refreshStatus();
      onauthed();
    } catch (e) {
      err = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  async function login(e: Event) {
    e.preventDefault();
    err = '';
    busy = true;
    try {
      await post('/api/auth/login', { password, totp });
      await refreshStatus();
      onauthed();
    } catch (e) {
      if (e instanceof ApiError && e.message === 'totp required') {
        needTotp = true;
        err = '';
      } else err = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  async function passkey() {
    err = '';
    busy = true;
    try {
      const o = await post('/api/auth/passkey/login/start');
      await post('/api/auth/passkey/login/finish', await passkeyAssert(o));
      await refreshStatus();
      onauthed();
    } catch (e) {
      err = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  // format claim code as XXXX-XXXX-XXXX while typing
  function fmtCode(e: Event) {
    const el = e.target as HTMLInputElement;
    const raw = el.value.toUpperCase().replace(/[^A-Z0-9]/g, '').slice(0, 12);
    code = raw.match(/.{1,4}/g)?.join('-') ?? '';
  }
</script>

<div class="wrap">
  <div class="panel card">
    <div class="logo"><Monitor size={30} /></div>
    <h1>{app.status?.pc_name ?? 'LService'}</h1>
    {#if claiming}
      <p class="muted">Set up this PC. Enter the claim code shown when LService was installed (also in <code>claim-code.txt</code> in its data folder), and choose a password.</p>
      <form class="col" style="gap:12px" onsubmit={claim}>
        <label class="field">Claim code<input class="input mono code" value={code} oninput={fmtCode} placeholder="XXXX-XXXX-XXXX" autocomplete="off" autocapitalize="characters" spellcheck="false" /></label>
        <label class="field">Password<input class="input" type="password" autocomplete="new-password" bind:value={password} /></label>
        <label class="field">Repeat password<input class="input" type="password" autocomplete="new-password" bind:value={password2} /></label>
        {#if app.status?.tailscale_login}
          <div class="hint">You'll be signed in automatically from your Tailscale account <b>{app.status.tailscale_login}</b>.</div>
        {/if}
        {#if err}<div class="err">{err}</div>{/if}
        <button class="btn primary block" disabled={busy || code.length < 14}>Claim this PC</button>
      </form>
    {:else}
      {#if app.status?.tailscale_login && !app.status.authenticated}
        <p class="hint">Signed in to Tailscale as {app.status.tailscale_login}, which isn't the owner of this PC.</p>
      {/if}
      {#if (app.status?.passkeys ?? 0) > 0 && passkeysSupported()}
        <button class="btn primary block lg" disabled={busy} onclick={passkey}><Fingerprint size={20} /> Sign in with a passkey</button>
        <div class="or dim">or use your password</div>
      {/if}
      <form class="col" style="gap:12px" onsubmit={login}>
        <input class="input" type="password" autocomplete="current-password" placeholder="Password" bind:value={password} />
        {#if needTotp}
          <input class="input mono" inputmode="numeric" autocomplete="one-time-code" placeholder="6-digit code from your authenticator" maxlength="6" bind:value={totp} />
        {/if}
        {#if err}<div class="err">{err}</div>{/if}
        <button class="btn block {(app.status?.passkeys ?? 0) > 0 ? '' : 'primary'}" disabled={busy || !password}><KeyRound size={18} /> Sign in</button>
      </form>
    {/if}
    <div class="ver dim">LService {app.status?.version ?? ''}</div>
  </div>
</div>

<style>
  .wrap {
    min-height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px 16px calc(24px + var(--safe-bottom));
    background: radial-gradient(1200px 600px at 50% -10%, color-mix(in srgb, var(--accent) 18%, transparent), transparent);
  }
  .panel {
    width: min(400px, 100%);
    padding: 28px 24px 18px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    box-shadow: var(--shadow);
  }
  .logo {
    width: 56px;
    height: 56px;
    border-radius: 16px;
    display: grid;
    place-items: center;
    background: var(--accent);
    color: var(--accent-fg);
  }
  h1 {
    margin: 4px 0 0;
    font-size: 22px;
  }
  p {
    margin: 0;
    font-size: 14px;
  }
  .code {
    letter-spacing: 2px;
    font-size: 16px;
    text-align: center;
  }
  .lg {
    height: 44px;
  }
  .or {
    text-align: center;
    font-size: 12px;
  }
  .err {
    color: var(--danger);
    font-size: 13px;
  }
  .ver {
    text-align: center;
    font-size: 11px;
    margin-top: 6px;
  }
</style>
