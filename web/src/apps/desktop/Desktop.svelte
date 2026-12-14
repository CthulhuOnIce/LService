<script lang="ts">
  import { onMount, onDestroy, tick } from 'svelte';
  import { get, post, wsUrl, qs } from '../../lib/api';
  import { app, route, go, replaceRoute, toast, toastError, isTouch } from '../../lib/state.svelte';
  import { openMenu } from '../../lib/menu.svelte';
  import { confirmDialog } from '../../lib/dialog.svelte';
  import { uploadFile, joinPath, filesFromDrop } from '../../lib/upload.svelte';
  import Modal from '../../components/Modal.svelte';
  import { Renderer, decodableCodecs } from './video';
  import { RtcMedia, rtcSupported, lossyNetwork } from './rtc';
  import { AudioPlayer } from './audio';
  import { InputController, type InputMode } from './input';
  import { KeyboardController } from './keyboard';
  import MonitorMap from './MonitorMap.svelte';
  import KeyBar from '../../components/KeyBar.svelte';
  import { keybar, barKeys, parseChars, type Char } from '../../lib/keybar.svelte';
  import * as P from './proto';
  import {
    House, Monitor, MousePointer2, Hand, Smartphone, Keyboard, Command, ClipboardCopy, Ellipsis, Maximize, Minimize, Volume2, VolumeX,
    EyeOff, Ban, Gauge, Expand, ExternalLink, Unplug, ChevronDown, RefreshCw, ShieldAlert, Download, Upload, Files, Layers, LogIn,
  } from '@lucide/svelte';

  // ---------------- settings ----------------
  type Prefs = { preset: string; codec: string; mode: InputMode; audio: boolean; stats: boolean; scale: 'fit' | '1:1'; keysbar: boolean; clipboard: string; monKeys: MonKeys };
  /** Modifiers for the monitor shortcuts (…+1…9, …+0, …+←/→). */
  type MonKeys = 'ctrl+alt' | 'ctrl+shift' | 'alt+shift' | 'off';
  const MON_KEYS: [MonKeys, string][] = [
    ['ctrl+alt', 'Ctrl+Alt'],
    ['ctrl+shift', 'Ctrl+Shift'],
    ['alt+shift', 'Alt+Shift'],
    ['off', 'Off'],
  ];
  const defaults = app.summary?.desktop_defaults ?? {};
  // Choices made in the viewer are remembered per browser, but when the PC's defaults change in
  // Settings, the new default wins for that option (`_d` remembers the defaults last seen).
  const pcDefaults = { preset: defaults.preset ?? 'auto', codec: defaults.codec ?? 'auto', audio: !!defaults.audio, clipboard: defaults.clipboard ?? 'auto' };
  const stored: any = JSON.parse(localStorage.getItem('ls.desktop') ?? '{}');
  for (const k of Object.keys(pcDefaults) as (keyof typeof pcDefaults)[]) {
    if (stored._d && stored._d[k] !== pcDefaults[k]) delete stored[k];
  }
  delete stored._d;
  const prefs = $state<Prefs>({
    ...pcDefaults,
    mode: isTouch() && !matchMedia('(pointer: fine)').matches ? 'trackpad' : 'mouse',
    stats: false,
    scale: 'fit',
    keysbar: isTouch(),
    monKeys: 'ctrl+alt',
    ...stored,
  });
  $effect(() => localStorage.setItem('ls.desktop', JSON.stringify({ ...prefs, _d: pcDefaults })));
  const caps = $derived(app.summary?.caps);
  const popout = route.query.get('popout') === '1';

  // ---------------- connection state ----------------
  let status = $state<'connecting' | 'live' | 'reconnecting' | 'error'>('connecting');
  let errorMsg = $state('');
  let session = $state(route.query.get('session') ?? '');
  let sessions = $state<any[]>([]);
  let displays = $state<P.DisplayInfo[]>([]);
  // the display last viewed in each session is remembered on this device
  const displayKey = (s: string) => `ls.desktop.display:${s || 'console'}`;
  const remembered = (s: string) => {
    const v = localStorage.getItem(displayKey(s));
    return v === null ? NaN : Number(v);
  };
  // svelte-ignore state_referenced_locally
  let current = $state<number>(route.query.has('display') ? Number(route.query.get('display')) : remembered(session));
  let region = $state({ x: 0, y: 0, width: 1920, height: 1080 });
  let codec = $state('');
  let stats = $state<any>(null);
  let secure = $state(false);
  let captureErr = $state('');
  let privacy = $state({ blank: false, block: false });
  let thumbs = $state<Record<number, string>>({});
  let remoteClip = $state<any>(null);
  let gotFrame = $state(false);

  // ---------------- view ----------------
  let container: HTMLDivElement | undefined = $state();
  let canvas: HTMLCanvasElement | undefined = $state();
  let sink: HTMLTextAreaElement | undefined = $state();
  let cw = $state(0),
    ch = $state(0);
  let zoom = $state(1);
  let off = $state({ x: 0, y: 0 });
  const dpr = typeof devicePixelRatio === 'number' ? devicePixelRatio : 1;

  const base = $derived(prefs.scale === '1:1' ? 1 / dpr : Math.min(cw / Math.max(1, region.width), ch / Math.max(1, region.height)) || 1);
  const scale = $derived(base * zoom);
  const contentW = $derived(region.width * scale);
  const contentH = $derived(region.height * scale);
  const left = $derived(contentW <= cw ? (cw - contentW) / 2 : Math.min(0, Math.max(cw - contentW, off.x)));
  const top = $derived(contentH <= ch ? (ch - contentH) / 2 : Math.min(0, Math.max(ch - contentH, off.y)));

  // ---------------- cursor ----------------
  let cursor = $state({ x: 0, y: 0, visible: false });
  let shape = $state<{ url: string; w: number; h: number; hx: number; hy: number } | null>(null);
  const cursorScale = $derived(Math.min(2, Math.max(0.7, scale * dpr > 1.5 ? scale : scale * 1.2)));
  const cssCursor = $derived(prefs.mode !== 'mouse' ? 'none' : !cursor.visible && gotFrame ? 'none' : shape ? `url(${shape.url}) ${shape.hx} ${shape.hy}, default` : 'default');

  // ---------------- modifiers / keyboard ----------------
  let sticky = $state<string[]>([]);
  let locked = $state<string[]>([]);
  let lastStickyTap: Record<string, number> = {};
  let kbdOpen = $state(false);
  let vvh = $state(0);

  let ws: WebSocket | null = null;
  let rtc: RtcMedia | null = null;
  let rtcTried = false;
  let rtcTimer: number | null = null;
  let slowStats = 0;
  let serverTransport = 'auto';
  let rtcAvailable = false;
  let transport = $state<'ws' | 'webrtc'>('ws');
  let renderer: Renderer | null = null;
  let audio: AudioPlayer | null = null;
  let input: InputController;
  let keyboard: KeyboardController | null = null;
  let retry = 0;
  let closedByUs = false;
  let retryTimer: number | null = null;
  let codecs = $state<string[]>([]);
  let showMap = $state(false);
  let showSessions = $state(false);
  let barVisible = $state(true);
  let barTimer: number | null = null;
  let fullscreen = $state(false);
  let dragOver = $state(false);

  function send(m: any) {
    if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(m));
  }

  // ---------------- connect ----------------
  async function connect() {
    if (retryTimer) clearTimeout(retryTimer);
    closedByUs = false;
    if (!codecs.length) codecs = await decodableCodecs();
    const longest = Math.max(screen.width, screen.height) * dpr;
    const params = {
      display: Number.isNaN(current) ? undefined : current,
      preset: prefs.preset,
      codec: prefs.codec,
      codecs: codecs.join(','),
      maxw: isTouch() ? Math.round(Math.max(1280, longest)) : 0,
      audio: prefs.audio,
      thumbs: showMap,
      clipboard: prefs.clipboard,
    };
    status = retry ? 'reconnecting' : 'connecting';
    const s = new WebSocket(wsUrl(`/api/desktop/ws${qs({ session, p: JSON.stringify(params) })}`));
    s.binaryType = 'arraybuffer';
    ws = s;
    s.onmessage = (m) => (typeof m.data === 'string' ? onText(JSON.parse(m.data)) : onBinary(m.data));
    s.onclose = () => {
      if (ws !== s) return;
      ws = null;
      closeRtc();
      input?.releaseAll();
      if (closedByUs) return;
      if (status !== 'error') status = 'reconnecting';
      const delay = Math.min(8000, 400 * 2 ** retry++);
      retryTimer = window.setTimeout(connect, delay);
    };
    s.onopen = () => {
      retry = 0;
    };
  }

  // ---------------- WebRTC media transport ----------------
  function maybeRtc(slow = false) {
    if (rtc || rtcTried || !rtcAvailable || !rtcSupported() || serverTransport === 'ws') return;
    if (serverTransport === 'webrtc' || slow || lossyNetwork()) startRtc();
  }

  function startRtc() {
    rtcTried = true;
    const r = new RtcMedia({ signal: send, message: onBinary });
    rtc = r;
    r.start().catch((e) => {
      console.warn('webrtc', e);
      closeRtc();
    });
    rtcTimer = window.setTimeout(() => {
      if (rtc === r && !r.up) {
        send({ t: 'rtc_close' });
        closeRtc();
      }
    }, 8000);
  }

  function closeRtc() {
    if (rtcTimer) clearTimeout(rtcTimer);
    rtcTimer = null;
    rtc?.close();
    rtc = null;
    transport = 'ws';
  }

  function disconnect() {
    closedByUs = true;
    closeRtc();
    if (retryTimer) clearTimeout(retryTimer);
    ws?.close();
    ws = null;
  }

  function onText(m: any) {
    switch (m.t) {
      case 'hello':
        status = 'live';
        errorMsg = '';
        keepAwake();
        // a new connection numbers its frames from the start again
        renderer?.reset();
        serverTransport = m.transport ?? 'auto';
        rtcAvailable = !!m.caps?.webrtc;
        closeRtc();
        rtcTried = false;
        slowStats = 0;
        maybeRtc();
        break;
      case 'rtc_answer':
        rtc?.answer(m.sdp).catch((e) => {
          console.warn('webrtc', e);
          send({ t: 'rtc_close' });
          closeRtc();
        });
        break;
      case 'rtc_up':
        if (rtc) {
          rtc.up = true;
          transport = 'webrtc';
          if (rtcTimer) clearTimeout(rtcTimer);
        }
        break;
      case 'rtc_down':
        if (rtc?.up) toast('info', 'Back on the WebSocket connection', m.reason, undefined, 2500);
        closeRtc();
        break;
      case 'switched':
        status = 'live';
        region = { x: m.x, y: m.y, width: m.w, height: m.h };
        current = m.display;
        if (!popout) localStorage.setItem(displayKey(session), String(current));
        displays = m.displays ?? displays;
        codec = m.codec;
        if (m.privacy) privacy = m.privacy;
        zoom = 1;
        replaceRoute('desktop', [], { session: session || undefined, display: String(current), popout: popout ? '1' : undefined });
        break;
      case 'displays':
        displays = m.displays;
        break;
      case 'stats':
        stats = m;
        // automatic transport: move media to WebRTC when the socket keeps lagging
        if (serverTransport === 'auto' && transport === 'ws') {
          slowStats = m.rtt > 250 ? slowStats + 1 : 0;
          if (slowStats >= 3) maybeRtc(true);
        }
        codec = m.codec ?? codec;
        break;
      case 'secure':
        secure = m.on;
        break;
      case 'capture_error':
        captureErr = m.error ?? '';
        break;
      case 'privacy':
        privacy = { blank: m.blank, block: m.block };
        break;
      case 'clip':
        onRemoteClip(m);
        break;
      case 'res':
        toast('ok', m.reset ? 'Resolution restored' : 'Resolution changed');
        break;
      case 'audio_error':
        toast('warn', "Can't play the PC's sound", m.error);
        prefs.audio = false;
        break;
      case 'error':
        toast('error', m.error);
        break;
      case 'fatal':
        status = 'error';
        errorMsg = m.error;
        break;
      case 'closed':
        break;
    }
  }

  function onBinary(b: ArrayBuffer) {
    const t = new Uint8Array(b, 0, 1)[0];
    switch (t) {
      case P.T_VIDEO: {
        const v = P.parseVideo(b);
        renderer?.push(v);
        break;
      }
      case P.T_CURSOR: {
        const c = P.parseCursor(b);
        cursor = c;
        input?.syncCursor(region.x + c.x, region.y + c.y);
        break;
      }
      case P.T_SHAPE: {
        const s = P.parseShape(b);
        if (shape) URL.revokeObjectURL(shape.url);
        shape = { url: URL.createObjectURL(new Blob([s.png as BlobPart], { type: 'image/png' })), w: s.w, h: s.h, hx: s.hx, hy: s.hy };
        break;
      }
      case P.T_AUDIO: {
        const a = P.parseAudio(b);
        audio?.push(a.codec, a.channels, a.rate, a.seq, a.data);
        break;
      }
      case P.T_THUMB: {
        const th = P.parseThumb(b);
        if (thumbs[th.display]) URL.revokeObjectURL(thumbs[th.display]);
        thumbs[th.display] = URL.createObjectURL(new Blob([th.data as BlobPart], { type: 'image/jpeg' }));
        break;
      }
      case P.T_REFINE: {
        const r = P.parseRefine(b);
        renderer?.refine(r.seq, r.data);
        break;
      }
    }
  }

  // ---------------- displays ----------------
  function pick(i: number, center = app.summary?.desktop_defaults?.cursor_follows_switch ?? true) {
    showMap = false;
    send({ t: 'thumbs', on: false });
    if (i === current) return;
    send({ t: 'display', i, center: center && i >= 0 });
  }
  function step(dir: 'next' | 'prev') {
    if (displays.length < 2) return;
    const ord = P.orderDisplays(displays);
    const at = Math.max(0, ord.findIndex((d) => d.index === current));
    const n = ord[(at + (dir === 'next' ? 1 : ord.length - 1)) % ord.length];
    send({ t: 'display', i: n.index, center: false });
    toast('info', `Display ${n.index + 1}`, undefined, undefined, 1200);
  }
  function popoutDisplay(i: number) {
    window.open(`#/desktop?display=${i}&popout=1${session ? `&session=${encodeURIComponent(session)}` : ''}`, `ls-display-${i}`, 'popup,width=1280,height=800');
  }
  function toggleMap() {
    showMap = !showMap;
    send({ t: 'thumbs', on: showMap });
  }

  // ---------------- view ops ----------------
  function zoomBy(f: number, cx: number, cy: number) {
    const nz = Math.min(8, Math.max(1, zoom * f));
    const rx = (cx - left) / scale,
      ry = (cy - top) / scale;
    const ns = base * nz;
    off = { x: cx - rx * ns, y: cy - ry * ns };
    zoom = nz;
  }
  function panBy(dx: number, dy: number) {
    off = { x: left + dx, y: top + dy };
  }
  function followCursor(gx: number, gy: number) {
    if (zoom <= 1.01) return;
    const sx = left + (gx - region.x) * scale,
      sy = top + (gy - region.y) * scale;
    const m = Math.min(cw, ch) * 0.15;
    let nx = left,
      ny = top;
    if (sx < m) nx += m - sx;
    if (sx > cw - m) nx -= sx - (cw - m);
    if (sy < m) ny += m - sy;
    if (sy > ch - m) ny -= sy - (ch - m);
    if (nx !== left || ny !== top) off = { x: nx, y: ny };
  }

  // ---------------- keyboard ----------------
  function toggleSticky(code: string) {
    const now = performance.now();
    if (locked.includes(code)) {
      locked = locked.filter((c) => c !== code);
      sticky = sticky.filter((c) => c !== code);
    } else if (sticky.includes(code)) {
      if (now - (lastStickyTap[code] ?? 0) < 400) locked = [...locked, code];
      else sticky = sticky.filter((c) => c !== code);
    } else sticky = [...sticky, code];
    lastStickyTap[code] = now;
  }
  function takeSticky(): string[] {
    const s = [...sticky];
    sticky = sticky.filter((c) => locked.includes(c));
    return s;
  }

  function shortcut(e: KeyboardEvent): boolean | 'native' {
    const mk = prefs.monKeys;
    const monMods =
      !e.metaKey &&
      ((mk === 'ctrl+alt' && e.ctrlKey && e.altKey && !e.shiftKey) || (mk === 'ctrl+shift' && e.ctrlKey && e.shiftKey && !e.altKey) || (mk === 'alt+shift' && e.altKey && e.shiftKey && !e.ctrlKey));
    if (monMods) {
      if (/^Digit[1-9]$/.test(e.code)) {
        const i = Number(e.code.slice(5)) - 1;
        if (i < displays.length) {
          pick(i);
          return true;
        }
      }
      if (e.code === 'Digit0' && displays.length > 1) return pick(-1), true;
      if (e.code === 'ArrowRight' && displays.length > 1) return step('next'), true;
      if (e.code === 'ArrowLeft' && displays.length > 1) return step('prev'), true;
    }
    // paste: let the browser fire a paste event so we can send the clipboard first
    if ((e.ctrlKey || e.metaKey) && e.code === 'KeyV' && !e.altKey && prefs.clipboard !== 'off') return 'native';
    return false;
  }

  function barChar(c: Char) {
    if (c.ctrl) send({ t: 'combo', s: 'ControlLeft+' + (/[A-Z]/.test(c.ctrl) ? 'Key' + c.ctrl : ({ '[': 'BracketLeft', ']': 'BracketRight', '\\': 'Backslash', '@': 'Digit2', '^': 'Digit6', _: 'Minus' } as Record<string, string>)[c.ctrl]) });
    else if (c.text) send({ t: 'txt', s: c.text });
    focusSink();
  }
  function tapKey(code: string) {
    keyboard?.tap(code);
    focusSink();
  }

  function focusSink() {
    sink?.focus({ preventScroll: true });
  }

  function toggleKeyboard() {
    if (document.activeElement === sink && kbdOpen) {
      sink?.blur();
      kbdOpen = false;
    } else {
      // must happen inside the user gesture for mobile keyboards to open
      sink?.focus({ preventScroll: true });
      kbdOpen = true;
      if (isTouch()) prefs.keysbar = true;
    }
  }

  const combos: [string, string][] = [
    ['Ctrl+Alt+Delete', 'sas'],
    ['Alt+Tab', 'AltLeft+Tab'],
    ['Win', 'MetaLeft'],
    ['Win+D (show desktop)', 'MetaLeft+KeyD'],
    ['Win+E (explorer)', 'MetaLeft+KeyE'],
    ['Win+R (run)', 'MetaLeft+KeyR'],
    ['Win+L (lock)', 'MetaLeft+KeyL'],
    ['Ctrl+Shift+Esc (task manager)', 'ControlLeft+ShiftLeft+Escape'],
    ['Alt+F4', 'AltLeft+F4'],
    ['Ctrl+C', 'ControlLeft+KeyC'],
    ['Ctrl+V', 'ControlLeft+KeyV'],
    ['Ctrl+Z', 'ControlLeft+KeyZ'],
    ['Print Screen', 'PrintScreen'],
  ];
  function combosMenu(e: MouseEvent) {
    openMenu(
      e,
      combos.map(([label, c]) => ({
        label,
        run: () => {
          if (c === 'sas') send({ t: 'sas' });
          else send({ t: 'combo', s: c });
          focusSink();
        },
      })),
    );
  }

  // ---------------- clipboard ----------------
  async function onRemoteClip(m: any) {
    if (m.empty) {
      toast('info', 'The PC clipboard is empty');
      return;
    }
    remoteClip = m;
    if (m.text !== undefined && !m.files) {
      try {
        await navigator.clipboard.writeText(m.text);
        return;
      } catch {
        /* needs a gesture: offer a button */
      }
    }
    if (m.image && 'ClipboardItem' in window) {
      try {
        const blob = await (await fetch(`data:image/png;base64,${m.image}`)).blob();
        await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
        return;
      } catch {
        /* offer a button */
      }
    }
  }

  async function copyRemoteClip() {
    if (!remoteClip) return;
    try {
      if (remoteClip.text !== undefined) await navigator.clipboard.writeText(remoteClip.text);
      else if (remoteClip.image) {
        const blob = await (await fetch(`data:image/png;base64,${remoteClip.image}`)).blob();
        await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
      }
      toast('ok', 'Copied');
      if (!remoteClip.files) remoteClip = null;
    } catch (e) {
      toastError(e, "Couldn't copy");
    }
  }

  async function sendLocalClipboard() {
    try {
      if (navigator.clipboard.read) {
        const items = await navigator.clipboard.read();
        for (const it of items) {
          const img = it.types.find((t) => t.startsWith('image/'));
          if (img) {
            const b = await it.getType(img);
            const b64 = await blobToB64(b);
            send({ t: 'clip', image: b64 });
            toast('ok', 'Image sent to the PC clipboard');
            return;
          }
          if (it.types.includes('text/plain')) {
            send({ t: 'clip', text: await (await it.getType('text/plain')).text() });
            toast('ok', 'Text sent to the PC clipboard');
            return;
          }
        }
      }
      send({ t: 'clip', text: await navigator.clipboard.readText() });
      toast('ok', 'Text sent to the PC clipboard');
    } catch (e) {
      toastError(e, "Couldn't read your clipboard");
    }
  }

  function blobToB64(b: Blob): Promise<string> {
    return new Promise((res, rej) => {
      const r = new FileReader();
      r.onload = () => res(String(r.result).split(',')[1] ?? '');
      r.onerror = rej;
      r.readAsDataURL(b);
    });
  }

  async function onPaste(e: ClipboardEvent) {
    e.preventDefault();
    const dt = e.clipboardData;
    if (dt) {
      const img = [...dt.items].find((i) => i.type.startsWith('image/'));
      const file = img?.getAsFile();
      if (file) send({ t: 'clip', image: await blobToB64(file) });
      else {
        const text = dt.getData('text/plain');
        if (text) send({ t: 'clip', text });
      }
    }
    // give the PC a moment to take the clipboard, then paste there
    setTimeout(() => send({ t: 'combo', s: 'ControlLeft+KeyV' }), 60);
  }

  function clipMenu(e: MouseEvent) {
    const items: any[] = [
      { label: 'Send my clipboard to the PC', icon: Upload, run: sendLocalClipboard },
      { label: "Get the PC's clipboard", icon: Download, run: () => send({ t: 'clipget' }) },
      { sep: true },
      { label: prefs.clipboard === 'auto' ? '✓ Sync automatically' : 'Sync automatically', run: () => (prefs.clipboard = prefs.clipboard === 'auto' ? 'manual' : 'auto') },
    ];
    openMenu(e, items);
  }

  // ---------------- files: drop onto the screen ----------------
  async function onDrop(e: DragEvent) {
    e.preventDefault();
    dragOver = false;
    if (!e.dataTransfer) return;
    const files = await filesFromDrop(e.dataTransfer);
    if (!files.length) return;
    try {
      const { path } = await get('/api/desktop/drop-dir');
      const done: string[] = [];
      for (const f of files) done.push(await uploadFile(f.file, joinPath(path, f.rel)));
      const tops = [...new Set(files.map((f) => joinPath(path, f.rel.split('/')[0])))];
      send({ t: 'clip', files: tops.length === files.length ? done : tops });
      toast('ok', `Copied ${files.length} file${files.length > 1 ? 's' : ''} to the PC`, `Saved in ${path}. They're on the PC's clipboard too — press Ctrl+V in a folder to paste them.`, undefined, 8000);
    } catch (e) {
      toastError(e, 'Upload failed');
    }
  }

  function downloadUrl(p: string) {
    return `/api/fs/download${qs({ path: p })}`;
  }
  function dragOut(e: DragEvent, p: string) {
    const name = p.split(/[\\/]/).pop() ?? 'file';
    e.dataTransfer?.setData('DownloadURL', `application/octet-stream:${name}:${location.origin}${downloadUrl(p)}`);
  }

  // ---------------- misc actions ----------------
  async function toggleAudio() {
    prefs.audio = !prefs.audio;
    if (prefs.audio) {
      audio ??= new AudioPlayer();
      await audio.resume();
    }
    send({ t: 'audio', on: prefs.audio });
  }

  async function setPrivacy(blank: boolean, block: boolean) {
    if ((blank && !privacy.blank) || (block && !privacy.block)) {
      const what = blank && block ? "blank the PC's screen and block its keyboard and mouse" : blank ? "blank the PC's screen" : "block the PC's keyboard and mouse";
      if (!(await confirmDialog('Privacy mode', `This will ${what} while you're connected. It turns off when you disconnect, or when someone presses Ctrl+Alt+Del at the PC.`, { ok: 'Turn on' }))) return;
    }
    send({ t: 'privacy', blank, block });
  }

  function matchResolution() {
    send({ t: 'res', w: Math.round(cw * dpr), h: Math.round(ch * dpr) });
  }

  async function toggleFullscreen() {
    try {
      if (!document.fullscreenElement) {
        await document.documentElement.requestFullscreen({ navigationUI: 'hide' });
        await (navigator as any).keyboard?.lock?.().catch(() => {});
      } else {
        (navigator as any).keyboard?.unlock?.();
        await document.exitFullscreen();
      }
    } catch (e) {
      toastError(e, 'Fullscreen not available');
    }
  }

  function setPreset(p: string) {
    prefs.preset = p;
    send({ t: 'quality', preset: p });
  }
  function setCodec(c: string) {
    prefs.codec = c;
    send({ t: 'quality', codec: c });
  }

  function cycleMode() {
    prefs.mode = prefs.mode === 'mouse' ? 'trackpad' : prefs.mode === 'trackpad' ? 'touch' : 'mouse';
    toast('info', prefs.mode === 'mouse' ? 'Mouse mode' : prefs.mode === 'trackpad' ? 'Trackpad mode' : 'Touch mode', prefs.mode === 'trackpad' ? 'Drag to move · tap to click · two fingers to scroll or right-click' : prefs.mode === 'touch' ? 'Tap where you want to click · hold to right-click' : undefined, undefined, 2500);
  }

  let showQuality = $state(false);
  const monKeysLabel = $derived(MON_KEYS.find(([k]) => k === prefs.monKeys)?.[1] ?? 'Ctrl+Alt');
  function moreMenu(e: MouseEvent) {
    const items: any[] = [
      { label: 'Quality & codec…', icon: Gauge, run: () => (showQuality = true) },
      { label: prefs.audio ? 'Mute PC sound' : 'Play PC sound', icon: prefs.audio ? VolumeX : Volume2, run: toggleAudio, disabled: caps?.audio === false },
      { sep: true },
      { label: privacy.blank ? '✓ Blank the PC screen' : 'Blank the PC screen', icon: EyeOff, run: () => setPrivacy(!privacy.blank, privacy.block), disabled: caps?.blank_screen === false },
      { label: privacy.block ? "✓ Block the PC's keyboard & mouse" : "Block the PC's keyboard & mouse", icon: Ban, run: () => setPrivacy(privacy.blank, !privacy.block), disabled: caps?.block_input === false },
      { sep: true },
      { label: 'Match resolution to this window', icon: Expand, run: matchResolution, disabled: caps?.match_resolution === false || current < 0 },
      { label: 'Restore resolution', run: () => send({ t: 'res', w: 0, h: 0 }), disabled: caps?.match_resolution === false || current < 0 },
      { label: prefs.scale === 'fit' ? 'Actual size (1:1)' : 'Fit to window', run: () => ((prefs.scale = prefs.scale === 'fit' ? '1:1' : 'fit'), (zoom = 1)) },
      { label: prefs.stats ? 'Hide statistics' : 'Show statistics', run: () => (prefs.stats = !prefs.stats) },
      { label: prefs.keysbar ? 'Hide extra keys' : 'Show extra keys', run: () => (prefs.keysbar = !prefs.keysbar) },
      { label: `Monitor shortcuts: ${monKeysLabel}…`, icon: Keyboard, run: () => setTimeout(() => openMenu({ x: e.clientX, y: e.clientY }, MON_KEYS.map(([k, l]) => ({ label: `${prefs.monKeys === k ? '✓ ' : ''}${l}${k === 'off' ? '' : ' + 1…9, 0, ←/→'}`, run: () => (prefs.monKeys = k) })))) },
      { sep: true },
    ];
    if (displays.length > 1 && current >= 0) items.push({ label: 'Open this display in a new window', icon: ExternalLink, run: () => popoutDisplay(current) });
    if (sessions.length > 1 || caps?.desktop_sessions) items.push({ label: 'Sessions…', icon: Layers, run: openSessions });
    items.push({ label: 'Reconnect', icon: RefreshCw, run: () => (disconnect(), (retry = 0), connect()) });
    items.push({ label: 'Disconnect', icon: Unplug, danger: true, run: () => go('') });
    openMenu(e, items);
  }

  async function loadSessions() {
    try {
      const r = await get('/api/desktop/sessions');
      sessions = r.sessions;
    } catch {
      /* ignore */
    }
  }
  async function openSessions() {
    await loadSessions();
    showSessions = true;
  }
  async function useSession(id: string) {
    showSessions = false;
    if (id === session) return;
    session = id;
    current = remembered(id);
    disconnect();
    retry = 0;
    gotFrame = false;
    renderer?.reset();
    connect();
  }
  async function toConsole(id: string) {
    if (!(await confirmDialog('Bring to the screen', 'This session moves onto the PC’s physical monitor; whoever is signed in there now is disconnected (not signed out).', { ok: 'Bring to screen' }))) return;
    try {
      await post(`/api/desktop/sessions/${encodeURIComponent(id)}/to-console`);
      toast('ok', 'Session moved to the screen');
      setTimeout(loadSessions, 1500);
    } catch (e) {
      toastError(e, "Couldn't move the session");
    }
  }

  // ---------------- toolbar auto-hide ----------------
  function poke() {
    barVisible = true;
    if (barTimer) clearTimeout(barTimer);
    if (fullscreen || popout || (isTouch() && cw < 700)) barTimer = window.setTimeout(() => (barVisible = showMap || showQuality ? true : false), 3500);
  }

  // ---------------- lifecycle ----------------
  function onPointerDown(e: PointerEvent) {
    focusSink();
    if (prefs.audio && audio) audio.resume();
    input.pointerDown(e);
  }

  // keep the phone's screen on while looking at the PC (released by the browser when hidden)
  let wakeLock: any = null;
  async function keepAwake() {
    try {
      if (!document.hidden && !wakeLock && 'wakeLock' in navigator) {
        wakeLock = await (navigator as any).wakeLock.request('screen');
        wakeLock.addEventListener?.('release', () => (wakeLock = null));
      }
    } catch {
      /* not allowed (battery saver, insecure context) */
    }
  }

  function onVisibility() {
    if (document.hidden) {
      input?.releaseAll();
      keyboard?.releaseAll();
    } else {
      send({ t: 'kf' });
      keepAwake();
    }
  }

  function onResize() {
    if (!container) return;
    cw = container.clientWidth;
    ch = container.clientHeight;
  }

  onMount(() => {
    renderer = new Renderer(canvas!, {
      ack: (seq) => send({ t: 'ack', seq }),
      needKeyframe: () => send({ t: 'kf' }),
      resize: () => {},
      drawn: () => {
        if (!gotFrame) gotFrame = true;
      },
    });
    input = new InputController(container!, {
      send,
      view: () => ({ region, displays, scale, left, top }),
      zoomBy,
      panBy,
      switchDisplay: (i) => (i === 'next' || i === 'prev' ? step(i) : pick(i, false)),
      cursorMoved: (gx, gy) => {
        cursor = { x: gx - region.x, y: gy - region.y, visible: true };
        followCursor(gx, gy);
      },
      mode: () => prefs.mode,
      edgeSwitch: () => app.summary?.desktop_defaults?.edge_switch ?? true,
      haptic: () => navigator.vibrate?.(12),
      keyboard: (show) => {
        if (show !== (kbdOpen && document.activeElement === sink)) toggleKeyboard();
      },
    });
    keyboard = new KeyboardController(sink!, {
      send,
      shortcut,
      takeSticky,
      stickyActive: () => sticky.length > 0,
    });
    sink!.addEventListener('paste', onPaste);
    sink!.addEventListener('focus', () => (kbdOpen = true));
    sink!.addEventListener('blur', () => (kbdOpen = false));
    if (prefs.audio) audio = new AudioPlayer();
    const ro = new ResizeObserver(onResize);
    ro.observe(container!);
    onResize();
    const fs = () => {
      fullscreen = !!document.fullscreenElement;
      poke();
    };
    document.addEventListener('fullscreenchange', fs);
    document.addEventListener('visibilitychange', onVisibility);
    const vv = () => (vvh = window.visualViewport ? window.visualViewport.height : 0);
    window.visualViewport?.addEventListener('resize', vv);
    vv();
    // the wheel listener must be non-passive to prevent page zoom/scroll
    const wheel = (e: WheelEvent) => input.wheel(e);
    container!.addEventListener('wheel', wheel, { passive: false });
    loadSessions();
    connect();
    poke();
    focusSink();
    return () => {
      ro.disconnect();
      document.removeEventListener('fullscreenchange', fs);
      document.removeEventListener('visibilitychange', onVisibility);
      window.visualViewport?.removeEventListener('resize', vv);
      container?.removeEventListener('wheel', wheel);
    };
  });

  onDestroy(() => {
    wakeLock?.release?.().catch(() => {});
    wakeLock = null;
    disconnect();
    renderer?.dispose();
    audio?.close();
    keyboard?.dispose();
    if (shape) URL.revokeObjectURL(shape.url);
    Object.values(thumbs).forEach((u) => URL.revokeObjectURL(u));
    if (barTimer) clearTimeout(barTimer);
  });

  const currentName = $derived(current === -1 ? 'All displays' : displays.length > 1 ? `Display ${current + 1}` : (displays[0]?.name ?? 'Desktop'));
  const sessionInfo = $derived(sessions.find((s) => s.id === session) ?? sessions.find((s) => s.default));
  const ModeIcon = $derived(prefs.mode === 'mouse' ? MousePointer2 : prefs.mode === 'trackpad' ? Hand : Smartphone);
  const keyboardOffset = $derived(vvh && kbdOpen && isTouch() ? Math.max(0, window.innerHeight - vvh) : 0);
</script>

<svelte:window onpointermove={(e) => e.clientY < 60 && poke()} onblur={() => (input?.releaseAll(), keyboard?.releaseAll())} />

<div class="desk" class:fs={fullscreen} style="--kbd:{keyboardOffset}px">
  <!-- toolbar -->
  <div class="bar" class:hidden={!barVisible}>
    {#if !popout}
      <button class="btn ghost icon" aria-label="Home" title="Home" onclick={() => go('')}><House size={18} /></button>
    {/if}
    <button class="btn ghost disp" onclick={toggleMap} title="Switch display">
      <Monitor size={17} />
      <span class="ellipsis">{currentName}</span>
      {#if displays.length > 1}<ChevronDown size={15} />{/if}
    </button>
    {#if sessionInfo && sessions.length > 1}
      <button class="btn ghost sm hide-narrow" onclick={openSessions} title="Sessions">{sessionInfo.user ?? sessionInfo.kind} <ChevronDown size={14} /></button>
    {/if}
    {#if secure}<span class="badge warn" title="UAC prompt or lock screen"><ShieldAlert size={13} /> Secure screen</span>{/if}
    {#if privacy.blank || privacy.block}<span class="badge accent" title="Privacy mode is on"><EyeOff size={13} /> Private</span>{/if}
    <span class="grow"></span>
    <button class="btn ghost icon" title="Input: {prefs.mode} (tap to change)" aria-label="Input mode" onclick={cycleMode}><ModeIcon size={18} /></button>
    <button class="btn ghost icon" title="Keyboard" aria-label="Keyboard" class:on={kbdOpen} onpointerdown={(e) => e.preventDefault()} onclick={toggleKeyboard}><Keyboard size={18} /></button>
    <button class="btn ghost icon" title="Special keys" aria-label="Special keys" onclick={combosMenu}><Command size={18} /></button>
    <button class="btn ghost icon" title="Clipboard" aria-label="Clipboard" onclick={clipMenu}><ClipboardCopy size={18} /></button>
    <button class="btn ghost icon hide-narrow" title={prefs.audio ? 'Mute' : 'Sound'} aria-label="Sound" onclick={toggleAudio} disabled={caps?.audio === false}>{#if prefs.audio}<Volume2 size={18} />{:else}<VolumeX size={18} />{/if}</button>
    <button class="btn ghost icon" title="Fullscreen" aria-label="Fullscreen" onclick={toggleFullscreen}>{#if fullscreen}<Minimize size={18} />{:else}<Maximize size={18} />{/if}</button>
    <button class="btn ghost icon" title="More" aria-label="More" onclick={moreMenu}><Ellipsis size={18} /></button>
  </div>
  {#if !barVisible}
    <button class="handle" aria-label="Show toolbar" onclick={poke}></button>
  {/if}

  {#if showMap}
    <div class="pop card">
      <MonitorMap {displays} {current} {thumbs} onpick={(i) => pick(i)} onpopout={popout ? undefined : popoutDisplay} />
    </div>
    <div class="pop-scrim" role="presentation" onpointerdown={() => ((showMap = false), send({ t: 'thumbs', on: false }))}></div>
  {/if}

  <!-- screen -->
  <div
    class="screen"
    data-transport={transport}
    bind:this={container}
    style="cursor:{cssCursor}"
    role="application"
    aria-label="Remote screen"
    onpointerdown={onPointerDown}
    onpointermove={(e) => input?.pointerMove(e)}
    onpointerup={(e) => input?.pointerUp(e)}
    onpointercancel={(e) => input?.pointerCancel(e)}
    oncontextmenu={(e) => e.preventDefault()}
    ondragover={(e) => {
      e.preventDefault();
      dragOver = true;
    }}
    ondragleave={() => (dragOver = false)}
    ondrop={onDrop}
  >
    <div class="stage" style="transform:translate({left}px,{top}px);width:{contentW}px;height:{contentH}px">
      <canvas bind:this={canvas} class:pixel={scale * dpr > 1.6}></canvas>
    </div>
    {#if prefs.mode !== 'mouse' && shape && cursor.visible}
      <img
        class="rcursor"
        src={shape.url}
        alt=""
        style="left:{left + cursor.x * scale - shape.hx * cursorScale}px;top:{top + cursor.y * scale - shape.hy * cursorScale}px;width:{shape.w * cursorScale}px;height:{shape.h * cursorScale}px"
      />
    {:else if prefs.mode !== 'mouse' && cursor.visible}
      <div class="rcursor dot" style="left:{left + cursor.x * scale - 6}px;top:{top + cursor.y * scale - 6}px"></div>
    {/if}

    {#if status !== 'live' || !gotFrame}
      <div class="overlay">
        {#if status === 'error'}
          <div class="msg card">
            <b>Can't show the desktop</b>
            <div class="muted">{errorMsg}</div>
            <div class="row" style="justify-content:center">
              <button class="btn" onclick={() => ((retry = 0), (status = 'connecting'), connect())}><RefreshCw size={16} /> Try again</button>
              {#if sessions.length}<button class="btn" onclick={openSessions}><Layers size={16} /> Sessions</button>{/if}
            </div>
          </div>
        {:else}
          <div class="spinner"></div>
          <div class="muted">{status === 'reconnecting' ? 'Reconnecting…' : 'Connecting…'}</div>
        {/if}
      </div>
    {/if}
    {#if captureErr && status === 'live'}
      <div class="banner">Screen capture problem: {captureErr}</div>
    {/if}
    {#if dragOver}
      <div class="drop"><Upload size={28} /> Drop to copy to the PC</div>
    {/if}
    {#if prefs.stats && stats}
      <div class="stats mono">
        {stats.fps} fps · {stats.kbps} kbps · {stats.rtt} ms · {transport === 'webrtc' ? 'WebRTC' : 'WebSocket'}<br />
        {stats.codec} · {stats.encoder} · {stats.enc_ms} ms enc · {Math.round(region.width)}×{Math.round(region.height)}{zoom > 1 ? ` · ${zoom.toFixed(1)}×` : ''}
      </div>
    {/if}
    {#if remoteClip && (remoteClip.files || ((remoteClip.text !== undefined || remoteClip.image) && prefs.clipboard === 'manual'))}
      <div class="clip card">
        {#if remoteClip.files}
          <div class="row"><Files size={16} /> <b class="grow">Files on the PC clipboard</b><button class="btn ghost sm" onclick={() => (remoteClip = null)}>✕</button></div>
          {#each remoteClip.files.slice(0, 6) as f}
            <a class="file ellipsis" href={downloadUrl(f)} download draggable="true" ondragstart={(e) => dragOut(e, f)} title={f}><Download size={14} /> {f.split(/[\\/]/).pop()}</a>
          {/each}
        {:else}
          <div class="row"><ClipboardCopy size={16} /> <span class="grow">PC clipboard changed</span><button class="btn sm primary" onclick={copyRemoteClip}>Copy</button><button class="btn ghost sm" onclick={() => (remoteClip = null)}>✕</button></div>
        {/if}
      </div>
    {/if}
  </div>

  {#if prefs.keysbar}
    <KeyBar {sticky} {locked} ontoggle={toggleSticky} onkey={tapKey} onkeyboard={toggleKeyboard} keys={barKeys('desktop')} chars={parseChars(keybar.desktop.chars)} onchar={barChar} />
  {/if}

  <textarea
    bind:this={sink}
    class="sink"
    aria-label="Keyboard input"
    autocapitalize="off"
    autocomplete="off"
    spellcheck="false"
    inputmode="text"
    enterkeyhint="enter"
  ></textarea>
</div>

{#if showQuality}
  <Modal title="Quality" onclose={() => (showQuality = false)} width={420}>
    <div class="col" style="gap:16px">
      <div class="col">
        <div class="muted small">Picture</div>
        <div class="seg">
          {#each [['auto', 'Auto'], ['crisp', 'Crisp'], ['smooth', 'Smooth'], ['low', 'Low data']] as [v, l]}
            <button class:on={prefs.preset === v} onclick={() => setPreset(v)}>{l}</button>
          {/each}
        </div>
        <div class="hint">Auto adapts to your connection. Crisp favours sharp text, Smooth favours motion, Low data suits mobile networks.</div>
      </div>
      <div class="col">
        <div class="muted small">Codec</div>
        <div class="seg">
          {#each [['auto', 'Auto'], ['h264', 'H.264'], ['h265', 'H.265'], ['av1', 'AV1'], ['jpeg', 'JPEG']] as [v, l]}
            <button class:on={prefs.codec === v} disabled={v !== 'auto' && !codecs.includes(v)} onclick={() => setCodec(v)}>{l}</button>
          {/each}
        </div>
        <div class="hint">Using {codec || '—'}{stats?.encoder ? ` (${stats.encoder})` : ''}. Codecs your browser can't decode are greyed out.</div>
      </div>
    </div>
  </Modal>
{/if}

{#if showSessions}
  <Modal title="Sessions" onclose={() => (showSessions = false)} width={460}>
    <div class="col" style="gap:8px">
      {#each sessions as s (s.id)}
        <div class="sess card row">
          <Monitor size={18} />
          <div class="grow">
            <div><b>{s.user ?? 'No one signed in'}</b> <span class="dim">· {s.kind}</span></div>
            <div class="dim small">{s.state}{s.default ? ' · default' : ''}</div>
          </div>
          {#if s.can_bring_to_console}<button class="btn sm" onclick={() => toConsole(s.id)}>To screen</button>{/if}
          <button class="btn sm {s.id === (session || sessionInfo?.id) ? '' : 'primary'}" disabled={!s.attachable} onclick={() => useSession(s.id)}><LogIn size={14} /> View</button>
        </div>
      {:else}
        <div class="empty">No desktop sessions found.</div>
      {/each}
    </div>
  </Modal>
{/if}

<style>
  .desk {
    position: relative;
    height: 100%;
    display: flex;
    flex-direction: column;
    background: #000;
    overflow: hidden;
    padding-bottom: var(--kbd);
  }
  .bar {
    position: relative;
    z-index: 20;
    flex: none;
    display: flex;
    align-items: center;
    gap: 2px;
    height: calc(46px + var(--safe-top));
    padding: var(--safe-top) calc(6px + var(--safe-right)) 0 calc(6px + var(--safe-left));
    background: var(--bg-2);
    border-bottom: 1px solid var(--line);
    transition: margin-top 0.2s;
    min-width: 0;
  }
  .bar.hidden {
    margin-top: calc(-46px - var(--safe-top));
  }
  .bar .btn.on {
    color: var(--accent);
  }
  .disp {
    max-width: 44vw;
    gap: 6px;
    padding: 0 8px;
  }
  .handle {
    position: absolute;
    z-index: 21;
    top: calc(2px + var(--safe-top));
    left: 50%;
    width: 64px;
    height: 14px;
    transform: translateX(-50%);
    border: 0;
    border-radius: 7px;
    background: rgba(255, 255, 255, 0.28);
    cursor: pointer;
  }
  .screen {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
    outline: none;
  }
  .stage {
    position: absolute;
    left: 0;
    top: 0;
    transform-origin: 0 0;
  }
  canvas {
    display: block;
    width: 100%;
    height: 100%;
  }
  canvas.pixel {
    image-rendering: pixelated;
  }
  .rcursor {
    position: absolute;
    pointer-events: none;
    z-index: 5;
    image-rendering: pixelated;
  }
  .rcursor.dot {
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: #fff;
    border: 2px solid #000;
  }
  .overlay {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    color: #fff;
    background: rgba(0, 0, 0, 0.35);
    z-index: 10;
  }
  .msg {
    max-width: 420px;
    margin: 16px;
    padding: 18px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    text-align: center;
    color: var(--fg);
  }
  .banner {
    position: absolute;
    left: 50%;
    top: 10px;
    transform: translateX(-50%);
    z-index: 10;
    max-width: 90%;
    padding: 6px 12px;
    border-radius: 8px;
    font-size: 13px;
    background: var(--warn);
    color: #111;
  }
  .drop {
    position: absolute;
    inset: 12px;
    z-index: 15;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    border: 3px dashed var(--accent);
    border-radius: 16px;
    background: color-mix(in srgb, var(--accent) 18%, rgba(0, 0, 0, 0.5));
    color: #fff;
    font-size: 18px;
    font-weight: 600;
    pointer-events: none;
  }
  .stats {
    position: absolute;
    right: 8px;
    bottom: 8px;
    z-index: 6;
    padding: 6px 9px;
    border-radius: 8px;
    font-size: 11.5px;
    line-height: 1.5;
    background: rgba(0, 0, 0, 0.65);
    color: #d8f5e0;
    pointer-events: none;
  }
  .clip {
    position: absolute;
    left: 10px;
    bottom: 10px;
    z-index: 12;
    width: min(360px, calc(100% - 20px));
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13.5px;
    box-shadow: var(--shadow);
  }
  .file {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--fg);
    text-decoration: none;
    padding: 4px 6px;
    border-radius: 6px;
  }
  .file:hover {
    background: var(--bg-3);
  }
  .pop {
    position: absolute;
    z-index: 30;
    top: calc(50px + var(--safe-top));
    left: 50%;
    transform: translateX(-50%);
    padding: 14px;
    box-shadow: var(--shadow);
    max-width: calc(100vw - 16px);
  }
  .pop-scrim {
    position: absolute;
    inset: 0;
    z-index: 25;
  }
  .sink {
    position: absolute;
    left: 0;
    bottom: 0;
    width: 1px;
    height: 1px;
    opacity: 0;
    border: 0;
    padding: 0;
    resize: none;
    font-size: 16px; /* avoids iOS zoom-on-focus */
    pointer-events: none;
  }
  .sess {
    padding: 10px 12px;
  }
  .small {
    font-size: 12.5px;
  }
  @media (max-width: 560px) {
    .hide-narrow {
      display: none;
    }
  }
</style>
