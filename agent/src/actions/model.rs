//! Action app definitions (YAML files in `<data>/apps/`).
use crate::platform::RunAs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppDef {
    pub id: String,
    pub name: String,
    /// lucide:<name> | emoji:<char> | url:<data-url>
    pub icon: String,
    pub color: String,
    pub description: String,
    /// false, true, or a custom confirmation prompt.
    pub confirm: Confirm,
    /// Show on the home screen's Quick actions row and as a PWA shortcut.
    pub pinned: bool,
    pub inputs: Vec<Input>,
    pub steps: Vec<Step>,
    /// none | toast | stream | panel
    pub output: String,
    /// allow | queue | single
    pub concurrency: String,
    pub triggers: Triggers,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Confirm {
    Flag(bool),
    Prompt(String),
}
impl Default for Confirm {
    fn default() -> Self {
        Confirm::Flag(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Triggers {
    /// Cron expression, 5 fields (min hour dom mon dow) or 6 with seconds.
    pub schedule: String,
    /// Allow POST /hook/<id>/<token>.
    pub webhook: bool,
    /// logon | unlock | lock | startup
    pub events: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Input {
    pub id: String,
    pub label: String,
    /// text | textarea | number | select | toggle | password | path
    #[serde(rename = "type")]
    pub kind: String,
    pub required: bool,
    pub default: serde_json::Value,
    pub options: Vec<String>,
    pub placeholder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StepCommon {
    /// Optional label shown in run output.
    pub name: String,
    /// Condition, e.g. `prev.ok`, `!prev.ok`, `prev.exit == 3`, `inputs.audio_only == true`.
    #[serde(rename = "if")]
    pub when: String,
    pub continue_on_error: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Step {
    Command {
        #[serde(flatten)]
        common: StepCommon,
        /// pwsh | powershell | cmd | sh | bash | zsh | python | exe
        #[serde(default = "default_shell")]
        shell: String,
        #[serde(default)]
        script: String,
        /// For shell: exe
        #[serde(default)]
        program: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        run_as: RunAs,
        /// hidden | visible
        #[serde(default = "hidden")]
        window: String,
        #[serde(default)]
        cwd: String,
        #[serde(default = "default_timeout")]
        timeout_s: u64,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Launch {
        #[serde(flatten)]
        common: StepCommon,
        target: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Keys {
        #[serde(flatten)]
        common: StepCommon,
        /// A combo like `Ctrl+Shift+Esc` or `Win+D`; several separated by spaces run in order.
        #[serde(default)]
        combo: String,
        /// Text to type.
        #[serde(default)]
        text: String,
        #[serde(default)]
        delay_ms: u64,
    },
    Mouse {
        #[serde(flatten)]
        common: StepCommon,
        x: i32,
        y: i32,
        /// Monitor index the coordinates are relative to (default: primary).
        #[serde(default)]
        display: Option<usize>,
        /// left | right | middle
        #[serde(default = "left")]
        button: String,
        /// click | double | move | down | up
        #[serde(default = "click")]
        action: String,
    },
    Wait {
        #[serde(flatten)]
        common: StepCommon,
        #[serde(default)]
        ms: u64,
        /// Wait until a process with this name is running.
        #[serde(default)]
        process: String,
        /// Wait until a TCP port on localhost accepts connections.
        #[serde(default)]
        port: u16,
        #[serde(default = "default_wait_timeout")]
        timeout_s: u64,
    },
    Service {
        #[serde(flatten)]
        common: StepCommon,
        name: String,
        /// start | stop | restart
        action: String,
    },
    Power {
        #[serde(flatten)]
        common: StepCommon,
        /// lock | sleep | hibernate | restart | shutdown | logoff | monitor_off
        action: String,
    },
    Media {
        #[serde(flatten)]
        common: StepCommon,
        /// volume_up | volume_down | mute | play_pause | next | previous | stop
        action: String,
        #[serde(default = "one")]
        repeat: u32,
    },
    Http {
        #[serde(flatten)]
        common: StepCommon,
        url: String,
        #[serde(default = "get")]
        method: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        body: String,
        #[serde(default)]
        expect_status: Option<u16>,
    },
    OpenApp {
        #[serde(flatten)]
        common: StepCommon,
        /// desktop | terminal | files | editor | tasks | <action-app id>
        app: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
    },
    Notify {
        #[serde(flatten)]
        common: StepCommon,
        #[serde(default)]
        title: String,
        message: String,
        /// Also show a notification on the PC.
        #[serde(default)]
        on_pc: bool,
    },
    RunAction {
        #[serde(flatten)]
        common: StepCommon,
        id: String,
        #[serde(default)]
        inputs: BTreeMap<String, serde_json::Value>,
    },
}

fn default_shell() -> String {
    if cfg!(windows) { "pwsh".into() } else { "sh".into() }
}
fn hidden() -> String {
    "hidden".into()
}
fn default_timeout() -> u64 {
    600
}
fn default_wait_timeout() -> u64 {
    60
}
fn left() -> String {
    "left".into()
}
fn click() -> String {
    "click".into()
}
fn one() -> u32 {
    1
}
fn get() -> String {
    "GET".into()
}

impl Step {
    pub fn common(&self) -> &StepCommon {
        match self {
            Step::Command { common, .. }
            | Step::Launch { common, .. }
            | Step::Keys { common, .. }
            | Step::Mouse { common, .. }
            | Step::Wait { common, .. }
            | Step::Service { common, .. }
            | Step::Power { common, .. }
            | Step::Media { common, .. }
            | Step::Http { common, .. }
            | Step::OpenApp { common, .. }
            | Step::Notify { common, .. }
            | Step::RunAction { common, .. } => common,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Step::Command { .. } => "command",
            Step::Launch { .. } => "launch",
            Step::Keys { .. } => "keys",
            Step::Mouse { .. } => "mouse",
            Step::Wait { .. } => "wait",
            Step::Service { .. } => "service",
            Step::Power { .. } => "power",
            Step::Media { .. } => "media",
            Step::Http { .. } => "http",
            Step::OpenApp { .. } => "open_app",
            Step::Notify { .. } => "notify",
            Step::RunAction { .. } => "run_action",
        }
    }
    /// Whether this step runs with more privilege than the desktop user.
    /// Steps that need a fresh step-up when the app is saved: admin/SYSTEM commands, service
    /// control, and power actions that end the session.
    pub fn privileged(&self) -> bool {
        match self {
            Step::Command { run_as: RunAs::System | RunAs::Elevated, .. } => true,
            Step::Service { .. } => true,
            Step::Power { action, .. } => matches!(action.as_str(), "restart" | "shutdown" | "logoff"),
            _ => false,
        }
    }
}

impl AppDef {
    pub fn validate(&mut self) -> Result<(), String> {
        self.id = self.id.trim().to_string();
        if self.id.is_empty() {
            self.id = slug(&self.name);
        }
        if self.id.is_empty() || !self.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("id must contain only letters, digits, '-' or '_'".into());
        }
        if self.name.trim().is_empty() {
            return Err("name is required".into());
        }
        if self.steps.is_empty() {
            return Err("an action needs at least one step".into());
        }
        if self.output.is_empty() {
            self.output = "toast".into();
        }
        if !["none", "toast", "stream", "panel"].contains(&self.output.as_str()) {
            return Err("output must be none, toast, stream or panel".into());
        }
        if self.concurrency.is_empty() {
            self.concurrency = "allow".into();
        }
        if !["allow", "queue", "single"].contains(&self.concurrency.as_str()) {
            return Err("concurrency must be allow, queue or single".into());
        }
        let mut ids = std::collections::HashSet::new();
        for i in &self.inputs {
            if i.id.is_empty() || !i.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(format!("input id '{}' must be letters, digits or '_'", i.id));
            }
            if !ids.insert(i.id.clone()) {
                return Err(format!("duplicate input id '{}'", i.id));
            }
            if !["text", "textarea", "number", "select", "toggle", "password", "path", ""].contains(&i.kind.as_str()) {
                return Err(format!("input '{}' has unknown type '{}'", i.id, i.kind));
            }
        }
        if !self.triggers.schedule.trim().is_empty() {
            super::parse_cron(&self.triggers.schedule).map_err(|e| format!("schedule: {e}"))?;
        }
        for (n, s) in self.steps.iter().enumerate() {
            if !s.common().when.trim().is_empty() {
                super::cond::parse(&s.common().when).map_err(|e| format!("step {}: if: {e}", n + 1))?;
            }
            match s {
                Step::Command { shell, script, program, .. } => {
                    if shell == "exe" && program.is_empty() {
                        return Err(format!("step {}: 'exe' commands need a program", n + 1));
                    }
                    if shell != "exe" && script.trim().is_empty() {
                        return Err(format!("step {}: script is empty", n + 1));
                    }
                }
                Step::Keys { combo, text, .. } if combo.is_empty() && text.is_empty() => {
                    return Err(format!("step {}: keys needs a combo or text", n + 1));
                }
                Step::Keys { combo, .. } if !combo.is_empty() => {
                    for c in combo.split_whitespace() {
                        crate::desktop::keymap::parse_combo(c).map_err(|e| format!("step {}: {e}", n + 1))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(48).collect()
}

/// Built-in examples offered by the App Builder.
pub fn templates() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "Restart a service",
            "name: Restart Plex\nicon: lucide:refresh-cw\ncolor: \"#e5a00d\"\nconfirm: Restart Plex Media Server?\nsteps:\n  - type: service\n    name: PlexService\n    action: restart\n  - type: notify\n    message: Plex restarted\noutput: toast\n",
        ),
        (
            "Download a video (inputs)",
            "name: Download video\nicon: lucide:download\ncolor: \"#4f7cff\"\ninputs:\n  - { id: url, label: Video URL, type: text, required: true }\n  - { id: audio_only, label: Audio only, type: toggle, default: false }\nsteps:\n  - type: command\n    shell: pwsh\n    script: |\n      $a = @($env:LS_INPUT_URL)\n      if ($env:LS_INPUT_AUDIO_ONLY -eq 'true') { $a = @('-x') + $a }\n      yt-dlp -P \"$env:USERPROFILE\\Downloads\" @a\noutput: stream\n",
        ),
        (
            "Game mode macro",
            "name: Game mode\nicon: lucide:gamepad-2\ncolor: \"#22c55e\"\nsteps:\n  - type: launch\n    target: C:\\Program Files (x86)\\Steam\\steam.exe\n    args: [\"-bigpicture\"]\n  - type: wait\n    ms: 3000\n  - type: keys\n    combo: Win+Up\n  - type: open_app\n    app: desktop\noutput: none\n",
        ),
        (
            "Lock and turn off screens",
            "name: Lock PC\nicon: lucide:lock\ncolor: \"#64748b\"\nsteps:\n  - type: power\n    action: lock\n  - type: power\n    action: monitor_off\noutput: toast\n",
        ),
        (
            "Disk usage report (shell)",
            "name: Disk usage\nicon: lucide:hard-drive\nsteps:\n  - type: command\n    shell: sh\n    script: df -h\noutput: panel\n",
        ),
        (
            "Nightly backup (schedule)",
            "name: Nightly backup\nicon: lucide:archive\ntriggers:\n  schedule: \"30 3 * * *\"\nsteps:\n  - type: command\n    shell: pwsh\n    script: robocopy D:\\Projects E:\\Backup\\Projects /MIR /R:1 /W:1\n  - type: notify\n    if: \"!prev.ok\"\n    title: Backup failed\n    message: Check the run log\n    on_pc: true\noutput: toast\n",
        ),
        (
            "Home automation webhook",
            "name: Lights off\nicon: lucide:lightbulb-off\nsteps:\n  - type: http\n    method: POST\n    url: http://homeassistant.local:8123/api/webhook/lights_off\noutput: toast\n",
        ),
        (
            "Media remote",
            "name: Play / pause\nicon: lucide:play\npinned: true\nsteps:\n  - type: media\n    action: play_pause\noutput: none\n",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn templates_parse_and_validate() {
        for (name, y) in templates() {
            let mut d: AppDef = serde_yaml::from_str(y).unwrap_or_else(|e| panic!("{name}: {e}"));
            d.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    #[test]
    fn rejects_bad() {
        let mut d: AppDef = serde_yaml::from_str("name: x\nsteps: []").unwrap();
        assert!(d.validate().is_err());
        let mut d: AppDef = serde_yaml::from_str("name: x\nsteps:\n  - type: keys\n    combo: Ctrl+Nope\n").unwrap();
        assert!(d.validate().is_err());
        let mut d: AppDef = serde_yaml::from_str("name: x\ntriggers: { schedule: 'bad cron' }\nsteps:\n  - type: wait\n    ms: 1\n").unwrap();
        assert!(d.validate().is_err());
    }
    #[test]
    fn slugs() {
        assert_eq!(slug("Restart Plex!"), "restart-plex");
    }
}
