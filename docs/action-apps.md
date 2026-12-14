# Action apps

An action app is a button on the home screen that runs a list of steps. Build one visually in **App Builder** or write YAML. Both edit the same file in the data folder's `apps` directory (`<id>.yaml`), and either view can edit it.

```yaml
name: Game mode
icon: lucide:gamepad-2        # any Lucide icon name
color: "#e5534b"
pinned: true                  # also show in Quick actions and as a home-screen shortcut
confirm: "Close Discord and switch the display?"   # or true / false
output: toast                 # none | toast | stream | panel
concurrency: single           # allow | queue | single
inputs:
  - id: profile
    label: Display profile
    type: select              # text | textarea | number | select | toggle | password | path
    options: [tv, desk]
    default: tv
    required: true
steps:
  - type: command
    shell: pwsh
    script: Stop-Process -Name Discord -ErrorAction SilentlyContinue
    continue_on_error: true
  - type: launch
    target: C:\Tools\displayswitch.exe
    args: ["/{{inputs.profile}}"]
  - type: notify
    if: "!prev.ok"
    title: Game mode
    message: Display switch failed
triggers:
  schedule: ""                # cron, e.g. "30 3 * * *" (local time)
  events: []                  # startup | logon | lock | unlock
  webhook: false              # POST /hook/<id>/<token>
```

## Inputs and templating

- **In scripts:** inputs reach `command` scripts as environment variables `LS_INPUT_<ID>`. For example, `$env:LS_INPUT_PROFILE` in PowerShell or `"$LS_INPUT_PROFILE"` in sh. They are never pasted into the script text, so a value can't inject commands.
- **In other fields:** `{{inputs.<id>}}` is replaced as plain text. This applies to arguments, URLs, keys and messages.

## Steps

| `type` | Fields |
|---|---|
| `command` | `shell` (`pwsh`, `powershell`, `cmd`, `sh`, `bash`, `zsh`, `python`, `exe`), `script` or `program` + `args`, `run_as` (`user`, `elevated`, `system`), `cwd`, `window` (`hidden`, `visible`), `timeout_s`, `env` |
| `launch` | `target` (program, document, folder or URL), `args`. Opens visibly on the PC's desktop. |
| `keys` | `combo` (e.g. `Win+D`, `Ctrl+Shift+Esc`; several separated by spaces), `text`, `delay_ms` |
| `mouse` | `x`, `y`, `display`, `button` (`left`, `right`, `middle`), `action` (`click`, `double`, `move`, `down`, `up`) |
| `wait` | `ms`, or until `process` is running / local `port` is open, with `timeout_s` |
| `service` | `name`, `action` (`start`, `stop`, `restart`) |
| `power` | `action` (`lock`, `sleep`, `hibernate`, `restart`, `shutdown`, `logoff`, `monitor_off`) |
| `media` | `action` (`play_pause`, `next`, `previous`, `stop`, `volume_up`, `volume_down`, `mute`), `repeat` |
| `http` | `method`, `url`, `headers`, `body`, `expect_status` |
| `open_app` | `app` (`files`, `editor`, `terminal`, `desktop`, …) and `params` (e.g. `path`, `cwd`, `display`). Opens it in your browser when you run the app. |
| `notify` | `title`, `message`, `on_pc` (also show a message on the PC) |
| `run_action` | `id` of another app, `inputs` |

### Fields every step accepts

- `name`: a label shown in the run output.
- `continue_on_error`: keep going if this step fails.
- `if`: run the step only when a condition holds. Supported conditions:
  - `prev.ok` or `!prev.ok`;
  - `prev.exit == 3`;
  - `steps.2.ok`, where steps are numbered from 1;
  - `inputs.<id> == value`.

  The operators are `== != > < >= <=`.

## Triggers

- **Schedule:** 5-field cron in the PC's local time zone, or 6 fields with seconds. App Builder previews the next three run times.
- **Events:**
  - `startup`: when LService starts;
  - `logon`, `lock`, `unlock`: for the interactive session.
- **Webhook:** App Builder creates a secret URL `https://<pc>/hook/<id>/<token>`. You can regenerate or disable it. The JSON body's top-level fields become inputs.

## Security

- **Step-up:** saving an app that has `elevated`/`system` commands, service steps, restart/shutdown/log-off power steps, or a webhook asks for your passkey or password again.
- **Audit log:** every run is recorded and appears in the app's recent runs.
