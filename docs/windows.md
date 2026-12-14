# LService on Windows

## How it runs

`lservice.exe` is installed as the **LService** service:

- **Account and start:** runs as LocalSystem and starts automatically.
- **Recovery:** restarts after 3, 10 and 60 seconds if it stops unexpectedly.
- **Data:** `%ProgramData%\LService`, readable only by SYSTEM and Administrators.

A service lives in session 0, which has no desktop, so LService works in the user's session in three ways:

| Need | How |
|---|---|
| Terminals and action-app commands | Created with the logged-on user's token (`WTSQueryUserToken` + `CreateProcessAsUserW`), with their environment and profile folder. **Elevated** uses the user's linked admin token (only for admin accounts). **System** runs as LocalSystem. Terminals use ConPTY. |
| Remote desktop | A helper (`lservice desktop-helper`) runs as SYSTEM *inside* the user's session (`winsta0\default`). It follows the input desktop, so the lock screen, Ctrl+Alt+Del and UAC prompts are visible and controllable. It talks to the service over two named pipes and authenticates with a random token. |
| Opening files/URLs, locking, monitor off | A short-lived `lservice user-action …` process runs as the user in their session (`ShellExecute`, `LockWorkStation`, …). |
| File access in Files/Editor | The thread impersonates the logged-on user, so NTFS permissions apply as they do at the PC. "Elevated" file access (after step-up) uses the service account. |

### Capture, input and encoding

- **Capture:**
  - **Default:** DXGI Desktop Duplication per monitor. A monitor is captured only while someone is viewing it.
  - **GDI fallback:** `BitBlt` is used where DXGI is unavailable: RDP sessions without a GPU, rotated monitors and some secure desktops. Each monitor falls back on its own.
  - **DPI:** the process is per-monitor DPI aware, so coordinates are physical pixels.
- **Cursor:** sent separately as an image, including monochrome and inverting cursors, and drawn by the browser.
- **Input:** `SendInput` with scan codes, so the PC's keyboard layout applies. Text uses Unicode events, so IME and emoji work. Scrolling is smooth (sub-notch).
- **Encoding:** Media Foundation hardware encoders (NVENC, Quick Sync, AMF) for H.264, HEVC and AV1 in low-latency mode. It falls back to OpenH264 (software), then JPEG.
- **Sessions:** the desktop session picker lists the console session and RDP sessions. **Bring to console** (`tscon`) moves a disconnected or RDP session onto the physical display so it can be captured.
- **Ctrl+Alt+Del:** `SendSAS` from the service. The installer sets `SoftwareSASGeneration` to allow it.
- **Privacy mode:** black windows excluded from capture (`WDA_EXCLUDEFROMCAPTURE`, Windows 10 2004+) cover the PC's monitors, and low-level hooks block local input. Ctrl+Alt+Del at the PC always ends privacy mode.

### Installer

The MSI (`installer/windows/lservice.wxs`, WiX v5) does the following:

- copies `lservice.exe` to `C:\Program Files\LService` and adds it to `PATH`;
- runs `lservice service install`, which:
  - registers the service and sets up recovery;
  - restricts the data folder;
  - enables software Ctrl+Alt+Del;
  - adds firewall rules (TCP, and UDP for WebRTC) that only accept Tailscale addresses (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`);
  - runs `tailscale serve`;
- finally runs `lservice setup --dialog`, which shows the address and the claim code. It asks for elevation, because the code is stored in the admin-only data folder.

Uninstalling stops and removes the service and the firewall rules, and keeps your data.

## What has been verified

| Area | Verified by |
|---|---|
| All Windows code compiles (`x86_64-pc-windows-gnu` cross-build and `windows-latest` MSVC build) with clippy `-D warnings` | CI |
| Unit tests (command-line quoting, GPU counter parsing, `SendInput` coordinate normalisation, shortcuts, file ops, action engine…) | CI on `windows-latest` |
| The server starts, serves the UI and API, and issues a claim code | CI smoke test on `windows-latest` |
| The MSI builds from `lservice.wxs` | CI on `windows-latest` |
| The MSI installs silently, registers the service (automatic, LocalSystem), starts it, sets `SoftwareSASGeneration` and adds the two tailnet-only firewall rules; the service answers on `127.0.0.1:7820` | CI on `windows-latest` |
| After the service process is killed, the SCM restarts it (self-update relies on this) | CI on `windows-latest` |
| Uninstalling removes the service, the program and the firewall rules | CI on `windows-latest` |
| Self-update: a release is found, downloaded, checked against its minisign signature and swapped in; a build signed by another key, or no key, is refused | Unit tests on all three OSes, against a local fake release server |
| Self-update of the installed service: `lservice.exe update` replaces `C:\Program Files\LService\lservice.exe` while the service is running it, a tampered download is refused with the exe untouched, the service comes back on the new binary after a restart and deletes `lservice.old` | CI on `windows-latest` (MSI install, fake signed release) |
| The same on Linux under systemd, with the release signed by the `minisign` tool and a password-protected key exactly as `release.yml` signs | CI on `ubuntu-latest` |
| The release build: `release.yml` builds all four binaries and the MSI; each is signed and verified with minisign as the publish job does; the Linux binary starts on a bare Debian image with only `libpulse0` | Manual run of `release.yml` (nothing published) |
| The same install, restart and uninstall checks for a systemd system service (Linux) and a LaunchAgent (macOS) | CI on `ubuntu-latest` and `macos-latest` |
| **Desktop, in a real logged-in session** (the MSI-installed service on a GitHub `windows-latest` runner, Windows Server 2025, driven through the real web UI by `web/e2e-windows`): | |
| The logged-in console session is listed as the default, attachable, with its user; its display is listed | CI |
| The service starts the desktop helper in the user's session; the viewer streams the real screen (H.264 through openh264 on this GPU-less machine) | CI |
| A click in the viewer lands on the same spot of the PC's screen; typed text arrives with its case (`SendInput`) | CI |
| The "being viewed" indicator is on the PC's screen and excluded from capture | CI |
| Privacy mode: a full-screen black window covers the PC's screen, excluded from capture, while the remote picture stays live; turning it off removes it | CI |
| A clipboard change on the PC reaches the viewer | CI |
| Ctrl+Alt+Del from the viewer (`SendSAS`) shows the secure desktop, the viewer captures it, and Escape returns | CI |
| Terminals run as the logged-in user, as administrator (High integrity) and as SYSTEM; action apps run as the user; the drop folder is in the user's profile | CI |
| The setup dialog (`setup --dialog`) shows the claim code and closes with Cancel | CI |
| Hardware encoders (NVENC, Quick Sync, AMF, Media Foundation), several monitors, RDP and disconnected sessions with "bring to console" (`tscon`), PC sound, blocking the PC's own keyboard and mouse (it needs real, non-injected input), Windows 10/11 client editions, `tailscale serve` | **Not yet verified:** the runner has no GPU, one display, one console session, no audio device and no Tailscale. Use the checklist below. |

Bugs these tests found and fixed: capital letters typed in the viewer arrived in lower case; the terminal's "Choose shell" menu (other shells, as administrator, as SYSTEM) never opened; the first copy on the PC after an empty clipboard wasn't sent; viewer statistics never appeared on a still screen; and Windows privacy mode could report "Private" without confirming the screen was blanked.

To run the desktop test on your own PC: install the MSI, start `scripts\ci\input-probe.ps1`, then in `web` run `npx playwright test -c playwright.windows.config.ts`. It claims the service, so use a fresh install.

Please report results from a real PC (or failures, with `%ProgramData%\LService\logs`) in an issue.

## Test checklist

Run on a Windows 10 or 11 PC with Tailscale signed in.

1. **Install:** install the MSI. Expect a dialog with `https://<pc>.<tailnet>.ts.net` and a claim code.
   - Also check: `sc query LService` shows RUNNING, and `icacls %ProgramData%\LService` lists only SYSTEM and Administrators.
2. **Claim:** open the URL on a phone and claim. Then add a passkey in Settings → Security.
3. **Terminal:**
   - Open PowerShell. `whoami` should print *your* user and `$env:USERPROFILE` your profile.
   - Open an **Elevated** tab (step-up). `whoami /groups` should show `Mandatory Label\High`.
   - Open a **System** tab: `whoami` should print `nt authority\system`.
4. **Desktop:**
   - **Picture:** the picture appears, with the right cursor shapes (arrow, I-beam, resize).
   - **Monitors:** with two monitors, the map shows both; `Ctrl+Alt+1/2/0` switches between them and All. Reconnect without `display=` in the address: it should open the monitor you last viewed.
   - **Mixed DPI:** with one monitor at 100% and another at 150%, clicks land where you tap.
   - **Lock screen:** press **Win+L** from the toolbar. The lock screen is visible and you can type the PIN.
   - **UAC:** start an elevated program. The UAC prompt is visible and clickable.
   - **Ctrl+Alt+Del:** the toolbar button opens the security screen.
   - **Privacy mode:** the PC's monitors go black and you still see the desktop remotely. Pressing Ctrl+Alt+Del at the PC ends it.
   - **Encoder:** Settings → About lists hardware encoders. With an NVIDIA, Intel or AMD GPU the stream stats show `mf:…`.
   - **WebRTC:** set Settings → Desktop → Transport to WebRTC, open Desktop on a phone over mobile data, and turn on statistics: they end in `WebRTC`, and the picture keeps up.
   - **RDP:** connect with Remote Desktop from another PC. The session picker shows it, and Desktop can attach to it (GDI capture). **Bring to console** moves it to the monitor.
5. **Files:**
   - Browse `C:\Users\<you>`. Opening `C:\Users\<other user>` is denied unless you choose elevated.
   - A `.lnk` on the Desktop opens its target folder.
   - Delete goes to the Recycle Bin.
6. **Tasks:**
   - Services list with start types. Stopping and starting a service works.
   - Startup apps show the Run keys and the Startup folder, and toggling matches Task Manager's Startup tab.
   - GPU graphs move while a video plays.
7. **Action apps:**
   - The "Open a program" step opens it visibly on the desktop.
   - "Power → lock" locks the PC.
   - "Notify (on PC)" shows a message box.
8. **Updates:** after a newer signed release, Settings → Updates installs it and the service restarts on the new version.
9. **Uninstall:** uninstall from Settings → Apps. The service and firewall rules are gone, and `%ProgramData%\LService` remains.

## Troubleshooting

- **Logs:** `%ProgramData%\LService\logs` (elevated prompt). Set `RUST_LOG=debug` on the service for more detail:

  ```cmd
  reg add HKLM\SYSTEM\CurrentControlSet\Services\LService /v Environment /t REG_MULTI_SZ /d RUST_LOG=debug
  ```

- **No desktop picture, "cannot open the desktop":**
  - Make sure someone is logged on at the PC or over RDP.
  - With no monitor attached, use a dummy HDMI plug or a virtual display driver.
- **Hardware encoder not used:** set `LSERVICE_NO_HW=1` to force the software encoder for comparison, and check GPU drivers.
- **Start over:** `lservice reset-owner` (elevated) forgets the owner and prints a new claim code.
