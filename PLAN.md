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

**Non-goals (v1)**
- Linux or macOS *hosts* (the code is kept portable where it costs nothing, see §9).
- Relays or NAT traversal. Tailscale handles reachability.
- Multi-tenant SaaS. A later "hub" mode (§11) only lists other LService PCs on the same tailnet.

---

## 2. Architecture

```
 Browser (desktop / phone PWA)
   │  HTTPS + WebSocket   (tailscale serve → 127.0.0.1:7820)
   ▼
┌──────────────────────────────────────────────────────────────┐
│ lservice.exe  (Windows service, LocalSystem, Session 0)       │
│  ├─ HTTP/WS server (axum) + embedded web UI                   │
│  ├─ Auth (Tailscale identity / password+TOTP / passkeys)      │
│  ├─ Shell manager (ConPTY, persistent sessions)               │
│  ├─ FS service (impersonates the requesting user's mapping)   │
│  ├─ Sysmon (processes, perf, services, startup)               │
│  ├─ Action engine (custom apps, run history)                  │
│  ├─ Session watcher (WTS notifications)                       │
│  └─ SQLite (users, audit, run history) + config.toml          │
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

---

## 4. Built-in apps

### 4.1 Terminal
- **Backend**: `CreatePseudoConsole` (ConPTY) with
  `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` + `CreateProcessAsUser`.
- **Profiles** are auto-detected: PowerShell 7, Windows PowerShell, cmd, WSL distros, Git
  Bash, plus custom ones.
- **Run as**: *logged-in user* (default), *elevated user* (linked token), or *SYSTEM* (admins
  only, requires re-authentication).
- **Persistence**: sessions live in the service. Each keeps a 1–5 MB ring buffer of output
  that is replayed on reattach. A session survives browser disconnects and is killed after a
  configurable idle time.
- **UI**: tabs, splits, search, pinch or `Ctrl ±` to zoom the font, copy-on-select option, and
  links that open in Editor or Files when they are paths.
- **Mobile**: Key Bar, long-press to enter select mode, and a paste button.
- **Protocol**: WS `/api/term/:id`, raw bytes both ways, plus JSON control frames (resize, title,
  exit).

### 4.2 Remote Desktop
**Pipeline**: DXGI Desktop Duplication per output → dirty-rect aware → Media Foundation H.264
encoder (NVENC, QuickSync, or AMF via the hardware MFT, low-latency mode, on-demand IDR).
OpenH264 is the software fallback for VMs or machines without a GPU. Frames go over WS as
binary to WebCodecs and then the canvas. A JPEG-tile fallback serves browsers without
WebCodecs.

**Flow control**: the client acks each frame. The helper keeps no more than N frames in flight.
When the client falls behind, the helper skips frames and lowers the bitrate, then recovers
when acks catch up. Presets: *Auto / Crisp text (high QP floor, 4:4:4 later) / Smooth / Low
bandwidth*.

**Cursor** is sent separately (shape bitmap and position) and drawn locally on the client.
The pointer feels instant even when video lags.

**Displays**: monitor picker or all monitors stitched together. An optional "match my
screen" mode temporarily sets the remote resolution to fit the device and reverts on
disconnect.

**Secure desktop**: the helper follows `OpenInputDesktop` changes, so the lock screen, UAC, and
Ctrl+Alt+Del work. Ctrl+Alt+Del uses `SendSAS`, and the installer sets the
`SoftwareSASGeneration` policy that this needs.

**Clipboard**: text is synced both ways (images later). **File drop**: files dropped onto the
canvas are uploaded to the remote Desktop folder.

**Privacy**: a small "Remote session active" overlay on the PC (can be turned off), and a
"block local input / blank screen" option (later, because it needs a driver or Magnification
API).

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

**Later**: audio (WASAPI loopback → Opus → WebCodecs AudioDecoder), H.265 or AV1, and WebRTC
transport (pion is not an option in Rust, so `webrtc-rs`) for lossy networks.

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
- **Identity**: operations run as the requesting user's mapped Windows account by
  impersonation by default. Admins can toggle "elevated" mode. Long paths (`\\?\`) and UNC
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
Users and roles, auth methods, Tailscale status, terminal profiles, desktop quality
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
roles: [admin, user]            # who can see/run it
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
  1. **Tailscale identity**: `tailscale serve` injects `Tailscale-User-Login` headers, which
     are trusted *only* on loopback connections. In direct-bind mode, identity comes from
     LocalAPI `whois` on the peer IP. Tailnet users map to LService users and roles, and users
     not on the allowlist are denied.
  2. **Local accounts**: Argon2id password, plus TOTP and/or **passkeys (WebAuthn)**. These
     cover non-Tailscale setups and serve as a second factor.
- **First run**: the installer prints or shows a one-time **claim code**. The first person to
  enter it becomes admin. Alternatively, the device owner's tailnet identity is
  auto-proposed.
- **Sessions**: `HttpOnly; Secure; SameSite=Strict` cookies, with **Origin checks on every
  WebSocket** (blocks cross-site WS hijacking). Login is rate-limited.
- **Roles**: admin, user, and viewer (view-only desktop, no shell). App-level permissions.
  **Step-up re-auth** is required for SYSTEM shells and for creating SYSTEM-level actions.
- **Audit log**: logins, sessions opened, file writes and deletes, kills, and action runs.
- **Hardening**:
  - The named pipe ACL allows SYSTEM only, and the helper verifies the service PID.
  - Signed releases, and the self-updater verifies signatures.
  - The firewall rule is limited to the Tailscale interface.
  - The CSP is strict and the UI loads no third-party resources.

---

## 7. API surface (sketch)

```
GET  /api/me · POST /api/auth/login · /logout · /webauthn/*
GET  /api/system/summary
WS   /api/events                       # notifications, job progress, presence

POST /api/term              → {id}     # create (profile, run_as, cwd, size)
GET  /api/term                         # list live sessions
WS   /api/term/:id                     # attach (replays scrollback)

WS   /api/desktop?display=0&preset=auto
     ↑ client: input (mouse/key/unicode/wheel), ack, clipboard, quality, sas
     ↓ server: config, video NAL units, cursor shape/pos, clipboard, displays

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
├─ agent/                    Rust workspace
│  ├─ lservice/              bin: subcommands service|desktop-helper|install|uninstall|run (dev)
│  └─ crates/
│     ├─ core/               config, db, auth, audit, router, embed web
│     ├─ winsvc/             service host, WTS session watcher, helper spawner
│     ├─ ipc/                service ↔ helper named-pipe protocol
│     ├─ desktop/            capture, encode, input, cursor, clipboard
│     ├─ shell/              ConPTY sessions (+ portable-pty on non-Windows for dev)
│     ├─ fs/                 listing, ops jobs, shortcuts, thumbnails, transfers
│     ├─ sysmon/             processes, perf counters, services, startup
│     └─ actions/            app definitions, validator, runner, triggers
├─ web/                      Svelte 5 + Vite + TS
│  └─ src/
│     ├─ shell/              home, dock, switcher, palette, split view
│     ├─ apps/{desktop,terminal,files,tasks,editor,builder,settings}/
│     └─ lib/{api,ws,keybar,gestures,ime,theme}/
├─ installer/                WiX MSI, winget manifest
├─ docs/                     protocol.md, security.md, action-apps.md
└─ .github/workflows/        ci.yml (windows-latest + ubuntu), release.yml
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
- **Manual matrix** for desktop: Win10 and Win11; NVIDIA, Intel, and no-GPU VM; lock screen and
  UAC; multi-monitor and mixed DPI. Clients: Chrome Android with Gboard and Samsung Keyboard,
  iOS Safari, desktop Chrome, Firefox, and Safari.

---

## 10. Milestones

| # | Milestone | Done when |
|---|---|---|
| **M0** | **Skeleton**: workspace, axum server, embedded Svelte, home screen, Tailscale-header and password auth, claim flow, SQLite, CI, `lservice install` as a service | You open the tailnet URL on a phone, log in, and see the app grid |
| **M1** | **Terminal**: ConPTY, profiles, run-as, persistent sessions with replay, tabs, Key Bar | PowerShell is usable from a phone, and a session survives closing the tab |
| **M2** | **Files + Editor**: listing, shortcuts/favorites, ops jobs, upload/download, previews, CodeMirror with encoding/EOL and conflict handling | You can edit a CRLF UTF-16 file without corrupting it, and `.lnk` files navigate |
| **M3** | **Tasks**: processes, perf charts, services, startup | Kill a process tree and restart a service from a phone |
| **M4** | **Desktop v1**: helper spawn, DDA + MF H.264, WebCodecs, desktop mouse/keyboard, cursor channel, flow control | 1080p60 at < 80 ms glass-to-glass on LAN via Tailscale |
| **M5** | **Desktop v2**: trackpad and direct modes, IME keyboard, `visualViewport`, multi-monitor, clipboard, secure desktop/UAC, SAS, presets, privacy overlay, OpenH264 fallback | You can unlock the PC, approve UAC, and type an email with swipe keyboard, all from a phone |
| **M6** | **Action apps**: YAML schema, App Builder UI, runner, all step types, output streaming, history, Quick actions, PWA shortcuts, then schedules and webhooks | You build a "Game mode" macro in the UI in under 2 minutes |
| **M7** | **Ship**: MSI, code signing, self-update, audit viewer, docs, threat model review | Clean install on a fresh Win11 box in less than 5 minutes |
| Later | Audio, file drag-out, WebRTC transport, LSP, web-bundle apps, **hub mode** (lists other LService agents via Tailscale LocalAPI peers with tag `tag:lservice`), session picker for RDP sessions | — |

M1–M3 can proceed in parallel with M4 once M0 is done. Desktop is the long pole and should
start early.

---

## 11. Key risks and mitigations

| Risk | Mitigation |
|---|---|
| Secure desktop and UAC capture or input fails | SYSTEM helper in the user session. Recreate DDA on `ACCESS_LOST` and on desktop switch. GDI fallback for the Winlogon desktop if DDA fails. Test early (spike in M0). |
| No hardware H.264 (VMs, RDP-only boxes) | OpenH264 software encoder plus a lower default resolution and fps. JPEG-tile last resort. |
| Mobile IME inconsistency | Input layer based on `beforeinput`/composition. Device test matrix. A "raw key mode" toggle as an escape hatch. |
| Antivirus flags it as a RAT | Code signing, a public repo, reproducible builds, an obvious installer and tray/overlay indicator, and submission to Microsoft for analysis. |
| Running as SYSTEM increases the blast radius | Least privilege by default (user token for shells, files, and actions), step-up for SYSTEM, audit log, loopback-only bind. |
| WebCodecs gaps on older iOS | Feature detection, with a JPEG fallback path. |

---

## 12. Open questions (defaults assumed)

1. **Users**: just you, or a small household or team? *Default: multi-user with roles. It
   costs little.*
2. **Multiple sessions**: control RDP and fast-user-switch sessions too, or only the
   console? *Default: console only in v1.*
3. **Hub mode**: one UI for several PCs? *Default: per-PC UI now, hub later.*
4. **Non-Tailscale use**: LAN with your own certificate, or a reverse proxy? *Default:
   supported via a direct-bind + cert config, documented but not the primary path.*
5. **License**: *Default: MIT or Apache-2.0 dual license (Rust norm). Pick AGPL-3.0 if you
   want forks to stay open.*
