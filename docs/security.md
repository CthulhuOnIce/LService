# Security

LService gives full control of a PC to whoever signs in, so the design assumes that the network is hostile. The only trusted party is the PC's one owner.

## Threat model

| Threat | Mitigation |
|---|---|
| Someone on the internet | The server listens on `127.0.0.1` by default. The only way in is `tailscale serve` (HTTPS) from your tailnet. On Windows the firewall rules also only admit Tailscale address ranges if you bind elsewhere. |
| Hijacking the WebRTC media channel | The offer and answer travel over the authenticated WebSocket, so DTLS only accepts the browser that is signed in. When LService listens on loopback (the default) it only offers Tailscale and loopback addresses as ICE candidates. The channel carries only video and audio; input stays on the WebSocket. |
| Another person or device on your tailnet | **Claiming:** a one-time claim code shown only on the PC (admin-only on Windows) is needed to claim it.<br>**After claiming:** every request needs your session. Tailscale identity sign-in only works for the login that claimed the PC, and only when the identity header comes from `tailscaled` itself: LService checks the process at the other end of the loopback connection. |
| A stolen phone with an open session | **Re-checks:** dangerous actions need a step-up (passkey or password) that lasts 5 minutes.<br>**Revoking:** Settings → Security lists sessions and can revoke them.<br>**Expiry:** sessions expire after 30 days idle. |
| Password guessing | Argon2id hashes. Each source IP is limited to 8 failures per 15 minutes. Optional TOTP. Passkeys are preferred. |
| CSRF / cross-site WebSockets | The session cookie is `HttpOnly; SameSite=Strict` (and `Secure` over HTTPS). Every state-changing request and every WebSocket upgrade must send an `Origin` that matches the `Host`. |
| Other local users on the PC | **Data folder:** on Windows it is restricted to SYSTEM and Administrators. It holds the database, session hashes and the claim code.<br>**Helper channel:** the desktop helper authenticates to the service with a random token over named pipes.<br>**Session tokens:** stored as hashes. |
| Malicious update | Updates are only installed if their minisign signature verifies against the public key built into the binary, or one you set in Settings. |
| Injection through action-app inputs | Inputs reach scripts as environment variables (`LS_INPUT_*`), never as script text. Templated fields (`{{inputs.x}}`) are passed as single arguments, not through a shell. |

## Step-up actions

These ask for your passkey or password again:

- elevated or SYSTEM terminals and elevated file access;
- changing a service's start type;
- restart, shutdown and log off;
- changing security-related settings;
- managing passkeys, password, TOTP and the Tailscale binding;
- saving action apps that run elevated/SYSTEM commands, control services, end the session or accept webhooks.

## Audit log

Settings → Audit log records the following, with the source IP and time:

- sign-ins and failed sign-ins;
- claims;
- step-ups;
- terminals opened;
- remote desktop sessions;
- file changes;
- service, power and session actions;
- app edits and runs;
- settings changes, backups and restores.

## Recovery

If you lose access, run `lservice reset-owner` on the PC (as admin/root). It forgets the password, passkeys, TOTP, Tailscale binding and sessions, and prints a new claim code.

## Reporting

Please report vulnerabilities privately through GitHub's "Report a vulnerability" on the repository, not in public issues.
