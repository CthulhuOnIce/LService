# Development

## Layout

- `agent/`: the Rust server. It is one binary with several roles, chosen by subcommand.
- `web/`: the Svelte 5 UI, embedded into the binary at build time from `web/dist`.
- `web/e2e/`: the Playwright suite. It drives a real agent.
- `installer/windows/`: the WiX MSI.

## Build and run

```sh
cd web && npm ci && npm run build && cd ..
cargo run -- --data-dir ./devdata run         # http://127.0.0.1:7820
cargo run -- --data-dir ./devdata claim-code  # first-run code
```

For UI work, run the agent and `npm run dev` in `web/`. Vite proxies `/api` to the agent; set `LSERVICE_DEV_AGENT` to point elsewhere.

Useful environment variables:

| Variable | Effect |
|---|---|
| `LSERVICE_FAKE_DESKTOP=1` | Synthetic two-monitor desktop and a no-op input sink (no display needed). |
| `LSERVICE_FORCE_HELPER=1` | Use the separate desktop-helper process even when not needed (to exercise the IPC). |
| `LSERVICE_NO_HW=1` | Skip hardware encoders. |
| `RUST_LOG=debug` | More logging. |

Linux packages: `libpulse-dev libasound2-dev libxcb1-dev cmake` (libopus is built from source and linked statically; see `.cargo/config.toml`). To test a real X desktop headless, use `Xvfb :55 -screen 0 1920x1080x24 &` and `DISPLAY=:55 cargo run -- run`.

## Tests

```sh
cargo test                        # agent unit tests
cd web && npm test                # UI unit tests (vitest)
cd web && npm run check           # svelte-check / TypeScript
cargo build && cd web && npx playwright test   # end-to-end (starts its own agent on :7899)
```

The e2e suite does the following:

- claims a fresh instance through the UI;
- exercises Terminal, Files, Editor, Tasks, an action app with inputs, desktop display switching and Settings;
- checks the phone layout.

Set `LSERVICE_BIN` to test another binary and `PW_CHROMIUM` to use a specific Chromium.

### Windows code without Windows

```sh
rustup target add x86_64-pc-windows-gnu && sudo apt-get install mingw-w64
cargo clippy --target x86_64-pc-windows-gnu --all-targets
```

This type-checks all Windows code. CI builds and tests natively on `windows-latest` and `macos-latest`, and builds the MSI. See [windows.md](windows.md) for the manual hardware checklist.

## Releases

Push a tag `vX.Y.Z`. `release.yml` then does the following:

1. builds Windows, Linux and macOS (arm64 and x64) binaries;
2. builds the MSI;
3. signs the binaries with minisign (secrets `MINISIGN_SECRET_KEY`, `MINISIGN_PASSWORD`; the public key goes in `MINISIGN_PUBLIC_KEY` and is compiled into the binary for self-update);
4. publishes a GitHub release.
