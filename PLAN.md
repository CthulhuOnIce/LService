# LService: Implementation Plan

A self-hosted, open-source remote-access agent for **Windows** that you reach from a
browser, usually over **Tailscale**. It covers what DWService does (shell, remote desktop,
files, task manager, editor) and adds user-defined **action apps**. The aim is to feel
like one coherent app and not a set of separate session windows.

---

## 1. Goals and non-goals

**Goals**
- One URL (`https://<pc>.<tailnet>.ts.net`). It opens on a home screen of apps and doesn't
  sit on an "agent connecting…" step.
- Built-in apps: **Desktop**, **Terminal**, **Files**, **Tasks**, **Editor**, plus **App Builder**
  and **Settings**.
- User-made **action apps**: tap an icon to run a command, script, or macro, with optional
  input forms and live output.
- Mobile is a priority: touchpad-style control, a keyboard that works with Android and iOS
  IMEs, and an extra-keys bar.
- Installable as a PWA. Deep links to everything (`/terminal?profile=pwsh&cwd=D:\src`).
- Sessions persist: terminals and running actions keep going when the tab closes, and you
  can reattach.
- Ships as a single signed binary plus an MSI. Nothing is hosted in the cloud.
- **Single owner.** One person (you) uses it. There are no user accounts, roles or sharing.
- **One PC, one address.** Each PC runs its own LService at its own tailnet URL. To use several
  PCs, install one PWA per address. Each PWA is labelled per machine (§3).
- Licence: **AGPL-3.0**.

**Non-goals (v1)**
- Linux or macOS *hosts* (the code is kept portable where it costs nothing, see §9).
- Relays or NAT traversal. Tailscale handles reachability.
- Multi-tenant SaaS, multiple users, or a central "hub" that manages several PCs.

---

## 2. Architecture

```
 Browser (desktop / phone PWA)
   │  HTTPS + WebSocket   (tailscale serve → 127.0.0.1:7820)
   ▼
┌──────────────────────────────────────────────────────────────┐
│ lservice.exe  (Windows service, LocalSystem, Session 0)       │
│  ├─ HTTP/WS server (axum) + embedded web UI                   │
│  ├─ Auth (owner's Tailscale identity / passkey / password)    │
│  ├─ Shell manager (ConPTY, persistent sessions)               │
│  ├─ FS service (impersonates the logged-in Windows user)      │
│  ├─ Sysmon (processes, perf, services, startup)               │
│  ├─ Action engine (custom apps, run history)                  │
│  ├─ Session watcher (WTS notifications)                       │
│  └─ SQLite (audit, run history) + config.toml                 │
│          │ named pipe (ACL: SYSTEM only)                       │
│          ▼                                                     │
│  lservice.exe desktop-helper --session N                      │
│   (SYSTEM token re-targeted to the interactive session,       │
│    lives in WinSta0, follows Default ↔ Winlogon desktops)     │
│   ├─ Capture: DXGI Desktop Duplication (GDI fallback)          │
│   ├─ Encode: Media Foundation H.264 HW MFT → OpenH264 fallback │
│   ├─ Input: SendInput (scancodes + unicode), SendSAS           │
│   ├─ Cursor shape/position, clipboard, display enumeration     │
│   └─ Privacy indicator overlay ("Remote session active")       │
└──────────────────────────────────────────────────────────────┘
```

### Why two processes
A service runs in Session 0 and cannot see the user's desktop. DWService and similar tools
handle this by duplicating the SYSTEM token, setting `TokenSessionId` to the active console
session, and calling `CreateProcessAsUser` into `WinSta0\Default`. A SYSTEM process in the
user's session can also attach to the **Winlogon (secure) desktop**. That gives you the lock
screen, the login screen, and UAC prompts, which a process running under the user's own
token can never reach. The service restarts the helper on session change or crash
(`WTSRegisterSessionNotification`).

GUI programs launched on the user's behalf (by Files "open on PC" or action apps) use
`WTSQueryUserToken` and `CreateProcessAsUser` so they appear on the user's desktop under
their own account.

### Language and stack choices

| Layer | Choice | Why |
|---|---|---|
| Agent | **Rust** (`windows` crate, tokio, axum) | Heavy Win32/COM use (DXGI, Media Foundation, ConPTY, IShellLink, IFileOperation, WTS). Microsoft's `windows-rs` bindings are the best available. Produces one static exe with low memory use. |
| Web UI | **Svelte 5 + Vite + TypeScript**, embedded via `rust-embed` | Small bundles, which matters on phones. Simple state handling. |
| Terminal | **xterm.js** (+ fit, webgl, search, web-links, unicode11) | Industry standard. |
| Editor | **CodeMirror 6** | Works well on mobile. Monaco is poor on touch and heavy. |
| Video decode | **WebCodecs `VideoDecoder`** → `<canvas>` | Hardware decode with low latency. Works on Chrome, Edge, Firefox 130+, and Safari 16.4+. |
| Storage | SQLite (`rusqlite`), TOML config, YAML app definitions | App definitions are plain files that are easy to version and share. |
| Installer | WiX v4 MSI (+ `winget` manifest later) | Installs the service, sets registry policy and firewall rules, and is signed. |

Alternative considered: Go with `tsnet` (embedding a Tailscale node gives automatic TLS and
identity). It was rejected because Go's COM/Media Foundation story is much weaker, and the
remote desktop is the hardest part of the project. We get Tailscale identity anyway through
`tailscale serve` headers or the LocalAPI (§6).

---

## 3. UX shell ("less awkward")

- **Remote Desktop is the main app.** It's the first and largest tile on the home screen. A
  setting (on by default) opens the PWA straight into the desktop, and you can go home from its
  toolbar.
- **Home screen**: a grid of app icons with pinned action apps and a "Recent" row (recent
  files, terminals, actions). It also shows a one-line machine status (CPU, RAM, uptime, who's
  connected).
- **Navigation**: one app is full-screen at a time. A **dock** (desktop) or **bottom bar and
  app switcher** (mobile) shows running apps and their live sessions. Wide screens get
  **split view** (for example Editor | Terminal). There are deliberately **no floating windows**:
  a window manager inside a browser that is itself controlling a desktop is the awkward part.
- **Command palette** (`Ctrl/⌘+K`): jump to any app, file, terminal session, or action.
- **Everything is a URL**. Any app, session, or folder can open in its own browser tab or PWA
  window.
- **Shared mobile component, the Key Bar**: a configurable row above the on-screen keyboard
  (Esc, Tab, sticky Ctrl/Alt/Shift/Win with lock state, arrows, Home/End/PgUp/PgDn, F-keys
  popover, and common combos). Desktop, Terminal, and Editor all use it.
- Light and dark themes, and a responsive layout from 360px phone to ultrawide.
- **One PWA per PC.** The web app manifest is generated per machine. Its `name` and
  `short_name` are the PC's name (editable in Settings), and you can pick an accent colour and
  icon badge. Several installed PWAs ("Workstation", "Media PC", "Laptop") are then easy to tell
  apart on a phone home screen or taskbar. Each address is a separate origin, so logins and
  local storage stay separate per PC with no extra work.

---

## 4. Built-in apps

### 4.1 Terminal
- **Backend**: `CreatePseudoConsole` (ConPTY) with
  `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` + `CreateProcessAsUser`.
- **Profiles** are auto-detected: PowerShell 7, Windows PowerShell, cmd, WSL distros, Git
  Bash, plus custom ones.
- **Run as**: *logged-in user* (default), *elevated user* (linked token), or *SYSTEM* (requires
  re-authentication).
- **Persistence**: sessions live in the service. Each keeps a 1–5 MB ring buffer of output
  that is replayed on reattach. A session survives browser disconnects and is killed after a
  configurable idle time.
- **UI**: tabs, splits, search, pinch or `Ctrl ±` to zoom the font, copy-on-select option, and
  links that open in Editor or Files when they are paths.
- **Mobile**: Key Bar, long-press to enter select mode, and a paste button.
- **Protocol**: WS `/api/term/:id`, raw bytes both ways, plus JSON control frames (resize, title,
  exit).

### 4.2 Remote Desktop

This is the main feature. **Everything in this section is in scope for 1.0, and none of it
is deferred.** It is built first, right after the skeleton (§10).

**Pipeline**: DXGI Desktop Duplication per output → dirty-rect aware → Media Foundation H.264
encoder (NVENC, QuickSync, or AMF via the hardware MFT, low-latency mode, on-demand IDR).
OpenH264 is the software fallback for VMs or machines without a GPU. Frames go over WS as
binary to WebCodecs and then the canvas. A JPEG-tile fallback serves browsers without
WebCodecs.

**Flow control**: the client acks each frame. The helper keeps no more than N frames in flight.
When the client falls behind, the helper skips frames and lowers the bitrate, then recovers
when acks catch up. Presets: *Auto / Crisp text / Smooth / Low bandwidth*.
- **Crisp text** uses a low QP. When the screen goes still, it sends a near-lossless
  **refinement frame**, so text is sharp once you stop scrolling.
- It uses 4:4:4 chroma where the PC's encoder and your browser's decoder both support it.

**Codecs**:
- H.264 is the baseline. **H.265 and AV1** are used automatically when the GPU encoder and the
  browser decoder both support them (probed with `VideoDecoder.isConfigSupported`). They give
  better quality at the same bitrate on cellular.
- You can force a codec in Settings.

**Transport**:
- A WebSocket is the default. It is simple and works well on Wi-Fi and Tailscale direct paths.
- **WebRTC** (`webrtc-rs`, Tailscale IPs as ICE candidates) is an alternative transport for
  lossy links such as mobile data. Lost packets then cause a brief glitch instead of a
  stall.
- "Auto" picks WebRTC when it measures loss or jitter. Both transports carry the same
  message types.

**Cursor** is sent separately (shape bitmap and position) and drawn locally on the client.
The pointer feels instant even when video lags.

**Displays**: see *Multi-monitor and screen switching* below. An optional "match my screen"
mode temporarily sets the remote resolution of the viewed monitor to fit the device and
reverts on disconnect.

**Windows sessions, including RDP**:
- The service lists every Windows session: the physical console, **active RDP sessions**, and
  disconnected ones. The Desktop toolbar has a **session picker** showing user, state, and
  whether the session is on the console or RDP.
- The service starts a desktop helper **in whichever session you pick**. The console
  session is the default.
- Inside RDP sessions, Desktop Duplication may be unavailable on some Windows builds. The
  helper probes it and falls back to GDI capture.
- A disconnected session has no screen to capture. The picker offers **"Bring to console"**
  (`WTSConnectSession`, like `tscon`), which reattaches the session to the physical display,
  then connects.
- **Headless PCs** (no monitor plugged in): LService detects that there is no active display. It
  can optionally install the open-source Indirect Display virtual display driver, so there is
  always a screen to capture at the resolution you want. A dummy HDMI plug works too.

**Reboots and reconnects**:
- When you trigger a restart from the toolbar or the Tasks app, the client shows "Restarting…"
  and keeps trying to connect. You land straight back on the login screen when the service is
  back up.
- Network drops reconnect automatically and resume at the same monitor, zoom level, and input
  mode.

**Secure desktop**: the helper follows `OpenInputDesktop` changes, so the lock screen, UAC, and
Ctrl+Alt+Del work. Ctrl+Alt+Del uses `SendSAS`, and the installer sets the
`SoftwareSASGeneration` policy that this needs.

**Clipboard**: syncs both ways.
- **Text and images** (PNG) sync automatically. This can be turned off, or set to sync on
  request only.
- **Files**: copying files on the PC (Ctrl+C in Explorer) shows a "3 files on remote
  clipboard" chip in the client with a download button.
- Pasting files from your device uploads them and puts them on the PC's clipboard (as
  `CF_HDROP`), so Ctrl+V in Explorer pastes them.

**File transfer**:
- Files dropped onto the canvas upload to the folder of the Explorer window under the cursor.
  If there is no Explorer window there, they go to the Desktop.
- In Chromium browsers, files can be dragged **out** of a remote Explorer window to your local
  machine (`DownloadURL`). In other browsers they are downloaded through the clipboard chip.

**Audio**:
- PC sound is captured by WASAPI loopback and encoded to Opus. The browser decodes it with
  WebCodecs `AudioDecoder`, or a WASM Opus decoder where that's missing.
- It is synced to video timestamps.
- There's a mute toggle, and a toggle to mute the PC's speakers while you're connected.

**Privacy**:
- A small "Remote session active" indicator on the PC (can be turned off).
- **Blank the physical screen**: a topmost black window covers each monitor, showing "Remote
  session in progress". It uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (Windows 10
  2004+), so it is invisible to LService's own capture. No driver is needed.
- **Block local input**: low-level keyboard and mouse hooks drop physical input
  (non-`LLKHF_INJECTED`) while LService's injected input passes through.
- Ctrl+Alt+Del at the PC always cancels both, as a safety exit.

**Input: desktop browsers**
- Mouse is mapped to absolute `SendInput`. High-resolution wheel deltas give smooth trackpad
  scrolling.
- Keyboard uses `KeyboardEvent.code` → **scancodes**, so the layout is independent of the
  client. In fullscreen, `navigator.keyboard.lock()` captures Win, Alt+Tab, and Esc in
  Chromium.
- Optional pointer lock gives relative mode for games and 3D apps.

**Input: mobile (a key design area)**
- **Trackpad mode** (default on phones). The phone screen acts as a laptop touchpad:
  - Moving one finger moves the cursor, with an acceleration curve.
  - Tapping is a left click, and a two-finger tap is a right click.
  - Double-tap-and-hold then drag performs a drag or selection.
  - Two-finger drag scrolls, with inertia.
  - Pinch zooms the *viewport* (client-side). Panning follows the cursor when you zoom in.
  - Three-finger swipe up opens the Key Bar or keyboard.
- **Direct-touch mode**: tapping clicks where you touch, and a long press is a right click.
  Switch with one tap on the toolbar.
- **Keyboard**: a hidden `<textarea>` brings up the OS keyboard. Text is read from
  `beforeinput`/`input` and composition events, not `keydown`, because Android Gboard sends
  keyCode 229. It is sent as `KEYEVENTF_UNICODE`, so emoji, accents, and swipe-typing work.
  Special keys come from the Key Bar.
- The **`visualViewport`** API keeps the area around the cursor visible above the on-screen
  keyboard.
- Also on mobile: Screen Wake Lock, landscape/fullscreen PWA, and haptic tick on click
  (Android).

**Multi-monitor and screen switching**

Workstations with several monitors are a first-class case.
- **Display enumeration**: the helper lists outputs with name, resolution, DPI scale,
  position in the virtual desktop and which one is primary. It pushes an update when a
  monitor is plugged in or removed, or when resolution or arrangement changes.
- **Screen switcher**:
  - The toolbar shows a **mini layout map**: one live thumbnail per monitor (refreshed about
    once a second, low resolution), arranged like Windows display settings. Tap a monitor to
    switch to it.
  - The **All** view shows the whole virtual desktop stitched at reduced scale. It is useful to
    find a window, then tap to zoom into that monitor.
  - Desktop browsers: `Ctrl+Alt+1…9` switches to monitor N, `Ctrl+Alt+0` shows All, and
    `Ctrl+Alt+←/→` goes to the previous or next monitor. All shortcuts can be rebound.
  - Mobile: a **two-finger edge swipe** left or right moves to the neighbouring monitor (it
    doesn't clash with two-finger scroll, which starts away from the edge). The switcher is
    also always one tap away on the toolbar.
- **Cursor follows the screen**: switching monitors can move the remote cursor to the centre
  of the new monitor (on by default, optional). In trackpad mode, pushing the cursor past a
  monitor edge **switches the view automatically** to the monitor it moved onto. In
  direct-touch mode, taps map into the monitor you're viewing.
- **Several monitors at once** (desktop clients): "Pop out" opens a monitor in its own browser
  window, so with two local screens you can put remote monitor 1 on one and monitor 2 on the
  other. Each window is an independent stream (`/api/desktop?display=N`) sharing one input
  path.
- **Implementation**:
  - One DDA duplication and one encoder per *viewed* output. Encoding stops for monitors
    nobody is watching. Thumbnails come from a cheap downscaled grab, not the H.264 stream.
  - Switching sends an IDR (full frame) request, so the new screen appears in one frame and
    doesn't build up from a grey picture.
  - Input coordinates use the virtual-desktop space (`MOUSEEVENTF_VIRTUALDESK`), so mixed DPI
    and negative-origin layouts (a monitor left of or above the primary) work.
  - Your last-viewed monitor is remembered per device.

**Explicitly excluded**: forwarding your phone's **microphone** to the PC. It needs a signed
virtual audio driver, which is a separate kernel component. Tell me if you want it, and it
becomes its own workstream.

### 4.3 Files
- **Sidebar**: drives, known folders (Desktop, Documents, Downloads…), **pinned
  favorites/bookmarks**, recent locations, and network shares.
- **Shortcuts**:
  - `.lnk` files are resolved through `IShellLinkW`/`IPersistFile` and shown with their target.
    Opening one navigates to a target folder or offers to open a target file.
  - `.url` files open in a new tab.
  - Symlinks and junctions are shown and followed.
  - "Create shortcut" is available, and any folder can be pinned to the sidebar or the home
    screen.
  - Keyboard shortcuts: arrows, Enter, Backspace, F2, Del, Ctrl+C/X/V, Ctrl+A, and type-ahead.
- **Operations**: virtualized list and grid views, sorting, filtering, and search (optional
  integration with Everything or the Windows Search index). New file or folder, rename,
  **delete to Recycle Bin** (`IFileOperation`), and copy/move as background **jobs** with
  progress and cancel.
- **Transfer**: chunked, resumable uploads (drag and drop, or the mobile picker). Downloading a
  file streams it; downloading a folder streams it as a zip.
- **Preview**: thumbnails via `IShellItemImageFactory`, plus image, video, audio, PDF, and text
  preview. Properties are shown (size, dates, attributes, owner).
- **Actions**: "Open in Editor", "Open Terminal here", "Open on PC" (launches in the user
  session), and "Copy path".
- **Identity**: operations run as the logged-in Windows user by impersonation by default. You
  can toggle "elevated" mode (with re-authentication). Long paths (`\\?\`) and UNC
  paths are supported.

### 4.4 Tasks (task manager)
- **Processes**: name and icon, PID, user, session, CPU %, memory (private working set), disk
  I/O, elevated flag, and command line. Tree or flat view with search.
  - Actions: kill and kill tree, suspend or resume, set priority or affinity, and open file
    location.
- **Performance**: live charts for CPU (overall and per core), memory, disks, network, and GPU
  (PDH GPU Engine counters), streamed over WS at 1 Hz.
- **Services**: list, start, stop, restart, startup type, and a dependencies view.
- **Startup apps**: Run keys and Startup folders, enabled or disabled via `StartupApproved`.
- **Sessions/users**: logged-in sessions, disconnect or log off, send message.
- **Power**: lock, sleep, restart, shutdown (with confirmation).
- **Implementation**: `NtQuerySystemInformation` for cheap process snapshots and PDH for
  counters. Data is only collected while a client is subscribed.

### 4.5 Editor
- CodeMirror 6 with language modes for common languages, search and replace (regex), multiple
  tabs, a file-tree sidebar (reuses the Files API), minimap-less, and word wrap toggle.
- **Windows-aware**: detects and preserves encoding (UTF-8 with or without BOM, UTF-16LE) and
  line endings (CRLF/LF), and shows both in the status bar.
- **Safe saves**: each file has an ETag (mtime + size). A changed file triggers a conflict
  dialog with a diff. The editor writes to a temp file and renames atomically. Drafts are
  auto-saved locally (IndexedDB).
- Files larger than about 5 MB open read-only and paged. Binary files are detected.
- **Mobile**: a toolbar with undo/redo, Tab/Shift-Tab, bracket keys, and search, plus the Key
  Bar.
- **Later**: LSP over WS for languages whose servers are installed, and a "Run" button bound to
  an action app.

### 4.6 Settings
PC name, accent colour and icon (used by the PWA manifest), auth methods (passkeys,
password, allowed Tailscale login), Tailscale status, terminal profiles, desktop quality
defaults, Key Bar layout, audit log viewer, updates, and backup/export of config and apps.

---

## 5. Custom action apps

Action apps are user-defined tiles that **trigger commands or macros**. You create them in
the **App Builder** with a form UI, or by dropping YAML into
`%ProgramData%\LService\apps\`. Both stay in sync because the files are the source of
truth.

### 5.1 Definition

```yaml
id: download-video
name: Download video
icon: lucide:download          # lucide:*, emoji:*, file:icon.png, exe:C:\path\app.exe
color: "#4f7cff"
description: Grab a video into Downloads with yt-dlp
confirm: false                  # or a string prompt
inputs:
  - { id: url, label: Video URL, type: text, required: true }
  - { id: audio_only, label: Audio only, type: toggle, default: false }
steps:
  - type: command
    shell: pwsh                 # pwsh | powershell | cmd | exe
    run_as: user                # user | elevated | system
    window: hidden              # hidden | visible (in the interactive session)
    script: |
      $a = @($env:LS_INPUT_URL)
      if ($env:LS_INPUT_AUDIO_ONLY -eq 'true') { $a = @('-x') + $a }
      yt-dlp -P "$env:USERPROFILE\Downloads" @a
output: stream                  # none | toast | stream | panel
```

**Inputs are never interpolated into script text.** They are passed as environment
variables (`LS_INPUT_*`) or as discrete argv entries, which prevents command injection.

### 5.2 Step types
| Step | Does |
|---|---|
| `command` | Run a script or exe. Captures stdout/stderr and the exit code. Timeout. |
| `launch` | Open a program, file, or URL on the PC desktop (in the user session). |
| `keys` | Send a hotkey or sequence (`Win+D`, `Ctrl+Shift+Esc`), or type text. |
| `mouse` | Move or click at coordinates (relative to a monitor). |
| `wait` | Delay, wait for a process or window, or wait for a port. |
| `service` | Start, stop, or restart a Windows service. |
| `power` | Lock, sleep, monitor off, restart, or shutdown. |
| `media` | Volume up/down/mute, play/pause, next. |
| `http` | Call a webhook (home automation and similar). |
| `open_app` | Finish by opening a built-in app at a location, for example Files at `D:\Projects`, Terminal with a profile and initial command, or Desktop on monitor 2. |
| `notify` | Toast in the web UI and/or a Windows notification. |
| `run_action` | Call another action (composition). |

Each step can set `if:` (on the previous exit code or an input value) and
`continue_on_error`.

### 5.3 Runtime
- Runs execute in the service as jobs with an ID. Output streams over WS and the history is
  kept in SQLite, so you can close the page and check back later.
- Concurrency policy per app: allow, queue, or single instance.
- **Triggers beyond tapping** (phase 6): cron schedule, a signed webhook URL, and "on
  login/unlock" events.
- The **Quick actions** row on the home screen and the command palette both list action apps.
  Any action app can also be added as its own PWA shortcut (via the manifest `shortcuts`).

### 5.4 Later: web-bundle apps
A custom app can be a static HTML/JS bundle served in a sandboxed iframe. It gets a small
`lservice` JS SDK limited to the permissions it declares (for example `fs:read:D:\Media`,
`actions:run:foo`). Use this for dashboards and widgets.

---

## 6. Networking, auth, and security

The agent runs as SYSTEM and is a remote-control tool, so security is a first-class concern.

- **Binding**: the default is `127.0.0.1:7820` behind **`tailscale serve`**, which provides
  HTTPS on `*.ts.net`. HTTPS is required because WebCodecs, clipboard, wake lock, and PWA all
  need a secure context. An alternative is to bind to the Tailscale interface IP and use a
  `tailscale cert` certificate. The agent **never** binds `0.0.0.0` by default.
- **Identity**:
  There is **one owner** and no user accounts.
  1. **Tailscale identity**: `tailscale serve` injects `Tailscale-User-Login` headers, which
     are trusted *only* on loopback connections. In direct-bind mode, identity comes from
     LocalAPI `whois` on the peer IP. Only the owner's tailnet login is let in. Any other
     tailnet device or shared-in user is denied.
  2. **Owner credential**: a **passkey (WebAuthn)** and/or an Argon2id password with TOTP. It
     is used for non-Tailscale setups, and as the step-up check before dangerous actions.
- **First run**: the installer shows a one-time **claim code**. Entering it binds the
  instance to your tailnet login and lets you register a passkey. Later claims are
  refused unless you reset from the PC itself (`lservice reset-owner`).
- **Sessions**: `HttpOnly; Secure; SameSite=Strict` cookies, with **Origin checks on every
  WebSocket** (blocks cross-site WS hijacking). Login is rate-limited.
- **Step-up re-auth** (passkey or password) is required for SYSTEM shells, elevated file
  mode, and saving actions that run as SYSTEM. It lasts a few minutes.
- **Audit log**: logins, sessions opened, file writes and deletes, kills, and action runs.
- **Hardening**:
  - The named pipe ACL allows SYSTEM only, and the helper verifies the service PID.
  - Signed releases, and the self-updater verifies signatures.
  - The firewall rule is limited to the Tailscale interface.
  - The CSP is strict and the UI loads no third-party resources.

---

## 7. API surface (sketch)

```
GET  /api/me · POST /api/auth/login · /logout · /stepup · /webauthn/*
GET  /manifest.webmanifest              # generated per PC (name, colour, icon)
GET  /api/system/summary
WS   /api/events                       # notifications, job progress, presence

POST /api/term              → {id}     # create (profile, run_as, cwd, size)
GET  /api/term                         # list live sessions
WS   /api/term/:id                     # attach (replays scrollback)

GET  /api/desktop/displays             # layout map
GET  /api/desktop/sessions             # console + RDP + disconnected
POST /api/desktop/sessions/:id/to-console
WS   /api/desktop?session=N&display=0|all&preset=auto&transport=ws|webrtc
     ↑ client: input (mouse/key/unicode/wheel), ack, clipboard, quality, sas, switch_display,
               privacy (blank/block), audio on/off
     ↓ server: config, video NAL units, Opus audio, cursor shape/pos, clipboard (text/image/
               file list), displays_changed, session_changed
WS   /api/desktop/thumbs                # low-rate per-monitor thumbnails

GET  /api/fs/list?path=  · /stat · /resolve-shortcut · /thumb · /download
PUT  /api/fs/upload (tus-style chunks) · POST /api/fs/ops (copy/move/delete/rename/mkdir)
GET/PUT /api/fs/file (editor read/write with ETag)

GET  /api/proc · WS /api/proc/stream · POST /api/proc/:pid/{kill,suspend,priority}
GET  /api/services · POST /api/services/:name/{start,stop,restart}
GET  /api/perf/stream (WS)

GET/POST/PUT/DELETE /api/apps · POST /api/apps/:id/run → {job}
WS   /api/jobs/:id
```

The desktop wire format uses binary frames: `u8 type | u32 seq | payload`, and the types are
documented in `docs/protocol.md`.

---

## 8. Repository layout

```
LService/
├─ agent/                    Rust crate `lservice` (one binary, all roles)
│  └─ src/
│     ├─ main.rs             subcommands: run | service … | setup | claim-code | reset-owner |
│     │                      desktop-helper | user-action | update
│     ├─ server.rs, api/     axum router, embedded web UI, settings, health, PWA manifest
│     ├─ auth/               claim, password + TOTP, passkeys (WebAuthn), Tailscale identity, step-up
│     ├─ desktop/            engine, capture/{x11,windows,macos,synthetic}, encode/{mf,h264,jpeg},
│     │                      input/{x11,windows,macos}, audio, clipboard, privacy, sessions, ipc
│     ├─ shell.rs            terminals (portable-pty; ConPTY as the session user on Windows)
│     ├─ fs.rs               listing, jobs, shortcuts (.lnk/.url/symlinks), thumbnails, transfers
│     ├─ sysmon.rs           processes, performance, services, startup apps, user sessions
│     ├─ actions/            action-app model, validator, runner, schedules/webhooks/events
│     └─ platform/           windows.rs, linux.rs, macos.rs, service.rs (OS service install)
├─ web/                      Svelte 5 + Vite + TS
│  ├─ src/{components,lib}/  shell: home, app bar, dialogs, menus, run panel, state, API
│  ├─ src/apps/              desktop/, files/, tasks/, editor/, builder/, Terminal, Settings
│  └─ e2e/                   Playwright suite (runs against a real agent)
├─ installer/windows/        WiX MSI
├─ docs/                     install, security, action apps, development
└─ .github/workflows/        ci.yml (Linux + Windows + macOS, e2e), release.yml
```

---

## 9. Dev and test strategy

- **Portable core**: `core`, `fs`, `actions`, `sysmon` (via `sysinfo` off Windows) and `shell`
  (via `portable-pty`) compile and run on Linux and macOS through `lservice run`. Most of the UI
  can then be developed anywhere. Desktop uses a **synthetic test-pattern source** off Windows.
  That keeps the protocol and mobile gestures testable everywhere.
- **Unit tests**: protocol codecs, action validator and templating (including injection tests),
  path normalization, ETag/conflict logic, and gesture recognizers (TS).
- **Windows CI** (`windows-latest`): ConPTY round-trip, fs ops including `.lnk` resolution and
  Recycle Bin, service install/uninstall, and encoder fallback to OpenH264.
- **E2E**: Playwright against `lservice run`, with emulated phone devices for trackpad and Key
  Bar flows.
- **Manual matrix** for desktop: Win10 and Win11; NVIDIA, Intel, AMD, and no-GPU VM; console and
  RDP sessions; headless with the virtual display; lock screen and
  UAC; multi-monitor and mixed DPI. Clients: Chrome Android with Gboard and Samsung Keyboard,
  iOS Safari, desktop Chrome, Firefox, and Safari.

---

## 10. Milestones

| # | Milestone | Done when |
|---|---|---|
| **M0** | **Skeleton + desktop spike**: workspace, axum server, embedded Svelte, home screen, owner auth (Tailscale identity + passkey/password), claim flow, per-PC PWA manifest, SQLite, CI, `lservice install` as a service. **Spike**: SYSTEM helper captures the lock screen and a UAC prompt | You open the tailnet URL on a phone, install it as an app named after the PC, and see the app grid. The spike proves secure-desktop capture |
| **M1** | **Desktop core**: helper spawn, DDA + MF H.264 + OpenH264 fallback, WebCodecs, desktop mouse/keyboard, cursor channel, flow control, presets, display enumeration and screen switching, secure desktop/UAC, SAS, auto-reconnect including across reboots | 1080p60 at < 80 ms glass-to-glass on LAN via Tailscale. Switch monitors, unlock the PC, and approve UAC from a laptop browser |
| **M2** | **Desktop on mobile + multi-monitor**: trackpad and direct modes, IME keyboard, Key Bar, `visualViewport`, wake lock, layout map with thumbnails, swipe/hotkeys, cursor-follows and edge-switch, All view, pop-out windows, hotplug, "match my screen" | Type an email with swipe keyboard and drag a window between monitors, all from a phone |
| **M3** | **Desktop complete**: session picker (console, RDP, disconnected, bring-to-console), GDI capture for RDP sessions, headless virtual display, audio, clipboard text/image/files, file drop and drag-out, blank screen and block input, privacy indicator, refinement frames and 4:4:4, H.265/AV1, WebRTC transport | Connect into an RDP session, hear audio, copy a file out, and use it over mobile data with no stalls |
| **M4** | **Terminal**: ConPTY, profiles, run-as, persistent sessions with replay, tabs, Key Bar | PowerShell is usable from a phone, and a session survives closing the tab |
| **M5** | **Files + Editor**: listing, shortcuts/favorites, ops jobs, upload/download, previews, CodeMirror with encoding/EOL and conflict handling | You can edit a CRLF UTF-16 file without corrupting it, and `.lnk` files navigate |
| **M6** | **Tasks**: processes, perf charts, services, startup | Kill a process tree and restart a service from a phone |
| **M7** | **Action apps**: YAML schema, App Builder UI, runner, all step types, output streaming, history, Quick actions, PWA shortcuts, schedules and webhooks | You build a "Game mode" macro in the UI in under 2 minutes |
| **M8** | **Ship 1.0**: MSI, code signing, self-update, audit viewer, docs, threat model review | Clean install on a fresh Win11 box in less than 5 minutes |
| After 1.0 | Editor LSP, web-bundle custom apps. *No desktop items are deferred.* | — |

The desktop milestones (M1–M3) go first because it is the main app. M4–M6 are mostly
independent of it and can run alongside it if there's capacity. They reuse the Key Bar built
in M2.

## 11. Key risks and mitigations

| Risk | Mitigation |
|---|---|
| Secure desktop and UAC capture or input fails | SYSTEM helper in the user session. Recreate DDA on `ACCESS_LOST` and on desktop switch. GDI fallback for the Winlogon desktop if DDA fails. Test early (spike in M0). |
| No hardware H.264 (VMs, RDP-only boxes) | OpenH264 software encoder plus a lower default resolution and fps. JPEG-tile last resort. |
| Mobile IME inconsistency | Input layer based on `beforeinput`/composition. Device test matrix. A "raw key mode" toggle as an escape hatch. |
| Antivirus flags it as a RAT | Code signing, a public repo, reproducible builds, an obvious installer and tray/overlay indicator, and submission to Microsoft for analysis. |
| Running as SYSTEM increases the blast radius | Least privilege by default (user token for shells, files, and actions), step-up for SYSTEM, audit log, loopback-only bind. |
| WebCodecs gaps on older iOS | Feature detection, with a JPEG fallback path. |
| Desktop Duplication unavailable inside RDP sessions on some builds | Runtime probe with GDI fallback. Test on Win10 22H2 and Win11 24H2, with RDP sessions. |
| Capture stops when a session is disconnected or has no monitor | "Bring to console" flow, plus the optional virtual display driver. |
| Mixed-DPI and odd monitor layouts break input mapping | Use virtual-desktop coordinates throughout. Mark the helper per-monitor DPI aware (v2 awareness mode). Test with a negative-origin and portrait monitor. |

---

## 12. Decisions

- **Licence**: AGPL-3.0 (see `LICENSE`).
- **Users**: single owner, with no accounts or roles.
- **Multiple PCs**: one address per PC, with one PWA installed per address and no hub.
- **Remote desktop is primary**: every desktop feature is in 1.0 and built first. That includes
  RDP and disconnected sessions, audio, full clipboard, privacy, WebRTC, and newer codecs. The
  only exclusion is phone-microphone forwarding, because it needs a driver.
- **Non-Tailscale use**: supported via direct bind with your own certificate. It's documented
  but isn't the primary path.
