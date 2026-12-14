<script lang="ts">
  import Modal from './Modal.svelte';
  import { post, passkeyAssert, passkeysSupported, ApiError } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { ShieldCheck, Fingerprint } from '@lucide/svelte';

  let { done }: { done: (ok: boolean) => void } = $props();
  let password = $state('');
  let totp = $state('');
  let needTotp = $state(app.status?.has_totp ?? false);
  let err = $state('');
  let busy = $state(false);

  async function submit(e: Event) {
    e.preventDefault();
    busy = true;
    err = '';
    try {
      await post('/api/auth/stepup', { password, totp });
      done(true);
    } catch (e) {
      if (e instanceof ApiError && e.message === 'totp required') needTotp = true;
      err = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  async function passkey() {
    busy = true;
    err = '';
    try {
      const o = await post('/api/auth/stepup/passkey/start');
      await post('/api/auth/stepup/passkey/finish', await passkeyAssert(o));
      done(true);
    } catch (e) {
      err = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title="Confirm it's you" onclose={() => done(false)} width={400}>
  <form class="col" style="gap:14px" onsubmit={submit}>
    <div class="row muted" style="gap:10px;align-items:flex-start">
      <ShieldCheck size={20} style="flex:none;margin-top:2px;color:var(--accent)" />
      <span>This action is protected. Confirm with your password or a passkey; it stays unlocked for 5 minutes.</span>
    </div>
    {#if (app.status?.passkeys ?? 0) > 0 && passkeysSupported()}
      <button type="button" class="btn primary block" disabled={busy} onclick={passkey}><Fingerprint size={18} /> Use a passkey</button>
      <div class="or dim">or</div>
    {/if}
    {#if app.status?.has_password}
      <input class="input" type="password" autocomplete="current-password" placeholder="Password" bind:value={password} />
      {#if needTotp}
        <input class="input mono" inputmode="numeric" autocomplete="one-time-code" placeholder="6-digit code" bind:value={totp} maxlength="6" />
      {/if}
      {#if err}<div class="err">{err}</div>{/if}
      <div class="row" style="justify-content:flex-end">
        <button type="button" class="btn" onclick={() => done(false)}>Cancel</button>
        <button class="btn primary" disabled={busy || !password}>Confirm</button>
      </div>
    {:else if err}
      <div class="err">{err}</div>
    {/if}
  </form>
</Modal>

<style>
  .or {
    text-align: center;
    font-size: 12px;
  }
  .err {
    color: var(--danger);
    font-size: 13px;
  }
</style>
