<script lang="ts">
  import { qs, fmtBytes, fmtTime } from '../../lib/api';
  import { pane } from '../../lib/pane.svelte';
  import { portal } from '../../lib/portal';
  import { isImage, isVideo, isAudio, isPdf, isText, type Entry } from './fileutil';
  import { X, Download, ChevronLeft, ChevronRight, FileCode, ExternalLink } from '@lucide/svelte';

  const P = pane();
  const { go } = P;

  let { entry, siblings = [], elevated = false, onclose, onopenpc }: { entry: Entry; siblings?: Entry[]; elevated?: boolean; onclose: () => void; onopenpc: (e: Entry) => void } = $props();
  // svelte-ignore state_referenced_locally
  let cur = $state<Entry>(entry);
  const media = $derived(siblings.filter((s) => isImage(s.ext) || isVideo(s.ext)));
  const idx = $derived(media.findIndex((m) => m.path === cur.path));
  const src = $derived(`/api/fs/raw${qs({ path: cur.path, elevated: elevated ? 'true' : undefined })}`);
  const dl = $derived(`/api/fs/download${qs({ path: cur.path, elevated: elevated ? 'true' : undefined })}`);

  function step(d: number) {
    if (idx < 0 || media.length < 2) return;
    cur = media[(idx + d + media.length) % media.length];
  }
  function key(e: KeyboardEvent) {
    if (e.key === 'Escape') onclose();
    if (e.key === 'ArrowRight') step(1);
    if (e.key === 'ArrowLeft') step(-1);
  }
  let sx = 0;
</script>

<svelte:window onkeydown={key} />
<div class="pv" use:portal role="dialog" aria-label={cur.name}>
  <header class="row">
    <div class="grow ellipsis"><b>{cur.name}</b> <span class="dim">· {fmtBytes(cur.size)} · {fmtTime(cur.mtime)}</span></div>
    {#if isText(cur.ext)}<button class="btn ghost icon" title="Edit" aria-label="Edit" onclick={() => go('editor', [], { path: cur.path })}><FileCode size={18} /></button>{/if}
    <button class="btn ghost icon" title="Open on the PC" aria-label="Open on the PC" onclick={() => onopenpc(cur)}><ExternalLink size={18} /></button>
    <a class="btn ghost icon" href={dl} download title="Download" aria-label="Download"><Download size={18} /></a>
    <button class="btn ghost icon" aria-label="Close" onclick={onclose}><X size={20} /></button>
  </header>
  <div
    class="body"
    role="presentation"
    ontouchstart={(e) => (sx = e.touches[0].clientX)}
    ontouchend={(e) => {
      const dx = e.changedTouches[0].clientX - sx;
      if (Math.abs(dx) > 60) step(dx < 0 ? 1 : -1);
    }}
  >
    {#if isImage(cur.ext)}
      <img {src} alt={cur.name} />
    {:else if isVideo(cur.ext)}
      <!-- svelte-ignore a11y_media_has_caption -->
      <video {src} controls autoplay playsinline></video>
    {:else if isAudio(cur.ext)}
      <audio {src} controls autoplay></audio>
    {:else if isPdf(cur.ext)}
      <iframe {src} title={cur.name}></iframe>
    {:else}
      <div class="none">
        <p>No preview for this kind of file.</p>
        <a class="btn primary" href={dl} download><Download size={16} /> Download</a>
      </div>
    {/if}
    {#if media.length > 1 && idx >= 0}
      <button class="nav l" aria-label="Previous" onclick={() => step(-1)}><ChevronLeft size={26} /></button>
      <button class="nav r" aria-label="Next" onclick={() => step(1)}><ChevronRight size={26} /></button>
    {/if}
  </div>
</div>

<style>
  .pv {
    position: fixed;
    inset: 0;
    z-index: 950;
    display: flex;
    flex-direction: column;
    background: rgba(6, 8, 12, 0.985);
    backdrop-filter: blur(6px);
    color: #eee;
  }
  header {
    padding: calc(8px + var(--safe-top)) 10px 8px 16px;
    gap: 4px;
  }
  header .btn {
    color: #eee;
  }
  .body {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 8px 8px calc(8px + var(--safe-bottom));
  }
  img,
  video {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }
  iframe {
    width: 100%;
    height: 100%;
    border: 0;
    background: #fff;
    border-radius: 6px;
  }
  .none {
    text-align: center;
  }
  .nav {
    position: absolute;
    top: 50%;
    transform: translateY(-50%);
    width: 44px;
    height: 64px;
    border: 0;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.08);
    color: #fff;
    cursor: pointer;
    display: grid;
    place-items: center;
  }
  .nav:hover {
    background: rgba(255, 255, 255, 0.16);
  }
  .l {
    left: 10px;
  }
  .r {
    right: 10px;
  }
</style>
