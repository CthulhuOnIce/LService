# LService

Self-hosted remote access to your own PCs from a browser. You get a remote desktop, terminal, files, task manager, code editor and your own one-tap "action apps" over your [Tailscale](https://tailscale.com) network. Each PC runs one small program, so there is no cloud service and no account to create.

Open the PC's tailnet address on your phone or laptop, install it as an app named after the PC, and it opens like a native app. To manage several PCs, install one app per PC.

> Status: pre-1.0. Linux and the web UI are tested end to end in CI. On Windows, CI installs the MSI and drives the real desktop of a logged-in session: screen capture, input, privacy mode, Ctrl+Alt+Del, terminals as user/admin/SYSTEM, self-update. Hardware encoders, several monitors, RDP sessions and sound still need testing on real hardware; see [docs/windows.md](docs/windows.md).

## Apps

| App | What it does |
|---|---|
| **Desktop** | Live screen with H.264, HEVC or AV1 (hardware encoders where available) or JPEG.<br>**Monitors:** switch with a monitor map, `Ctrl+Alt+1…9`/`0` (the modifiers can be changed), or two-finger swipes. Each device remembers the monitor it last viewed.<br>**Phone:** trackpad and direct-touch modes, a keyboard that handles IME and swipe typing, and an extra-keys bar. Swipe up with three fingers to bring up the keyboard, or down to hide it.<br>**Also:** audio, clipboard and file drop, blanking the PC's screen and blocking its local input, Ctrl+Alt+Del, lock screen and UAC prompts, attaching to RDP sessions, automatic reconnect.<br>**Mobile data:** video and audio can move to a WebRTC data channel that drops late frames instead of stalling. |
| **Terminal** | Tabs with PowerShell, cmd, WSL, bash and other shells, as you or elevated. Split panes, search, copy on select, pinch to zoom, clickable paths that open in Files or the Editor, and extra keys for phones. |
| **Files** | Browse, upload (resumable), download (folders as zip), copy/move in the background, Recycle Bin, thumbnails and previews, and favorites; folders can be pinned to the home screen.<br>Windows `.lnk`/`.url` shortcuts and symlinks are followed. |
| **Editor** | CodeMirror with syntax highlighting for 100+ languages. It keeps the file's encoding and line endings, warns about conflicts with a diff view, and can save as admin. Unsaved changes survive a reload or a dropped connection. |
| **Tasks** | Processes (list or tree), performance graphs, services with their dependencies, startup apps and signed-in users. |
| **App Builder** | Build your own buttons. Each one is a list of steps: commands, launching programs, keys and mouse, waits, services, power, media, HTTP calls, notifications or another app.<br>Apps can ask for inputs and run on a schedule, at logon/lock/unlock, or from a webhook. |
| **Settings** | PC name and colour, passkeys, password and TOTP, sign-in sessions, desktop defaults, Tailscale Serve, updates, the audit log, and backup/restore of settings and apps. |

**Getting around:**
- **`Ctrl/⌘+K`:** jump to any app, path, terminal session or recent file.
- **Home:** lists recent files, folders, sessions and apps.
- **Switching apps:** each app reopens where you left it.
- **Phone:** a bottom dock holds your recent apps and a switcher, which also lists live terminal and desktop sessions.
- **Wide screens:** two apps can sit side by side, for example Files beside the Editor, where opening a file in Files shows it in the Editor.

## Install

### Windows (10/11)

1. Install [Tailscale](https://tailscale.com/download) and sign in.
2. Run `LService-x.y.z-x64.msi` from the [releases](https://github.com/CthulhuOnIce/LService/releases). The installer:
   - registers the `LService` service;
   - publishes it on your tailnet with `tailscale serve`;
   - shows you a one-time **claim code**.
3. On your phone, open `https://<pc-name>.<tailnet>.ts.net`, enter the claim code and choose a password. Then add a passkey in Settings.
4. In the browser menu, choose **Install app** / **Add to Home Screen**.

If you use the bare `.exe`, run `lservice service install` from an elevated prompt instead.

### Linux

Needs PulseAudio's client library, which desktop installs already have (on a minimal system: `sudo apt install libpulse0`, or `pulseaudio-libs` on Fedora).

```sh
sudo install lservice-linux-x86_64 /usr/local/bin/lservice
sudo lservice service install       # system service: every X session, root shells
# or, without root: lservice service install   (a user service in your desktop session)
```

### macOS

```sh
sudo install lservice-macos-aarch64 /usr/local/bin/lservice
lservice service install            # LaunchAgent in your session
```

Then grant **Screen Recording** and **Accessibility** to `lservice` in System Settings → Privacy & Security.

On macOS the remote desktop shows a standard arrow instead of the Mac's actual cursor shape, and capture uses CoreGraphics snapshots with software H.264, so the picture is smoothest on Windows, which captures with DXGI and encodes on the GPU.

On every OS, `lservice setup` shows the address and claim code again and (re)configures `tailscale serve`.

## Security in short

- The server listens on `127.0.0.1` only. You reach it through `tailscale serve` (HTTPS), so only your tailnet can connect.
- **One owner per PC.**
  - **Claiming:** the PC is claimed once with the claim code shown at install.
  - **Signing in:** with your Tailscale identity (when you claimed from your tailnet login), a passkey, or a password plus optional TOTP.
  - **Other people on the tailnet:** they get the sign-in page and nothing else.
- **Re-checking risky actions:** these ask for your passkey or password again (step-up):
  - elevated or SYSTEM/root terminals and elevated file access;
  - changing a service's start type;
  - restart, shutdown and log off;
  - security settings;
  - saving apps that run privileged steps or accept webhooks.
- **Audit log:** everything sensitive is recorded in the log you can view in Settings.
- **Updates:** downloaded from GitHub releases (or a Gitea/Forgejo mirror: Settings → Updates → Release server API) and installed only if their minisign signature matches the key built into the binary, or the one set in Settings.

More in [docs/security.md](docs/security.md).

## Documentation

- [docs/windows.md](docs/windows.md): how the Windows service works, what is verified and a test checklist
- [docs/action-apps.md](docs/action-apps.md): the action-app YAML format
- [docs/security.md](docs/security.md): threat model and hardening
- [docs/development.md](docs/development.md): building, running and testing
- [PLAN.md](PLAN.md): the design document

## Build from source

```sh
cd web && npm ci && npm run build && cd ..
cargo build --release          # binary: target/release/lservice
```

Linux needs `libpulse-dev libasound2-dev libxcb1-dev cmake` (libopus is built from source and linked statically). See [docs/development.md](docs/development.md).

## License

[AGPL-3.0-only](LICENSE). If you run a modified version for others, you must offer them its source.
