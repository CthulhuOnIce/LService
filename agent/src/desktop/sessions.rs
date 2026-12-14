//! Desktop sessions the remote desktop can attach to.
//!
//! - Windows: the physical console session, active RDP sessions and disconnected sessions
//!   (WTS). A disconnected session has no display; "bring to console" moves it onto the
//!   physical screen (tscon) so it can be captured.
//! - Linux: every X11 display with a reachable server (the console seat, Xvfb/Xvnc/xrdp
//!   sessions...).
//! - macOS: the console.
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionInfo {
    /// Stable id used in URLs: the WTS session id on Windows, the X display on Linux.
    pub id: String,
    pub user: Option<String>,
    /// "console", "rdp", "x11", "xvfb", ...
    pub kind: String,
    /// "active", "disconnected", "locked"...
    pub state: String,
    /// Whether it can be viewed right now.
    pub attachable: bool,
    /// Whether "bring to console" applies.
    pub can_bring_to_console: bool,
    /// The session the remote desktop opens by default.
    pub default: bool,
}

pub fn list() -> Vec<SessionInfo> {
    #[cfg(windows)]
    {
        return crate::platform::windows::wts_sessions()
            .into_iter()
            .filter(|s| s.kind != "services" && s.kind != "listener")
            .map(|s| {
                let disconnected = s.state == "disconnected";
                SessionInfo {
                    default: s.kind == "console" && s.state == "active",
                    attachable: !disconnected,
                    can_bring_to_console: disconnected || s.kind == "rdp",
                    id: s.id.to_string(),
                    user: (!s.user.is_empty()).then_some(s.user),
                    kind: s.kind,
                    state: s.state,
                }
            })
            .collect();
    }
    #[cfg(target_os = "linux")]
    {
        let xs = crate::platform::linux::x_sessions();
        let default_id = xs.iter().find(|s| s.active && s.kind == "x11").or_else(|| xs.first()).map(|s| s.id.clone());
        return xs
            .into_iter()
            .map(|s| SessionInfo {
                default: Some(&s.id) == default_id.as_ref(),
                attachable: true,
                can_bring_to_console: false,
                id: s.id,
                user: s.user,
                kind: s.kind,
                state: if s.active { "active".into() } else { "background".into() },
            })
            .collect();
    }
    #[allow(unreachable_code)]
    vec![SessionInfo {
        id: "console".into(),
        user: crate::platform::interactive_user(),
        kind: "console".into(),
        state: "active".into(),
        attachable: true,
        can_bring_to_console: false,
        default: true,
    }]
}

pub fn default_id() -> Option<String> {
    let l = list();
    l.iter().find(|s| s.default).or_else(|| l.iter().find(|s| s.attachable)).map(|s| s.id.clone())
}

/// Move a (disconnected or RDP) session onto the physical console.
pub fn bring_to_console(id: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let n: u32 = id.parse()?;
        return crate::platform::windows::session_to_console(n);
    }
    #[allow(unreachable_code)]
    {
        let _ = id;
        anyhow::bail!("not supported on this OS")
    }
}

/// Session-change events for action-app triggers: "logon", "logoff", "lock", "unlock",
/// "connect", "disconnect". Produced by polling the session list.
pub fn diff_events(old: &[SessionInfo], new: &[SessionInfo]) -> Vec<String> {
    let mut ev = vec![];
    for n in new {
        match old.iter().find(|o| o.id == n.id) {
            None if n.user.is_some() => ev.push("logon".to_string()),
            Some(o) => {
                if o.user.is_none() && n.user.is_some() {
                    ev.push("logon".into());
                }
                if o.user.is_some() && n.user.is_none() {
                    ev.push("logoff".into());
                }
                if o.state != n.state {
                    match (o.state.as_str(), n.state.as_str()) {
                        (_, "locked") => ev.push("lock".into()),
                        ("locked", _) => ev.push("unlock".into()),
                        (_, "disconnected") => ev.push("disconnect".into()),
                        ("disconnected", _) => ev.push("connect".into()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    for o in old {
        if o.user.is_some() && !new.iter().any(|n| n.id == o.id) {
            ev.push("logoff".into());
        }
    }
    ev
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(id: &str, user: Option<&str>, state: &str) -> SessionInfo {
        SessionInfo { id: id.into(), user: user.map(Into::into), kind: "console".into(), state: state.into(), attachable: true, can_bring_to_console: false, default: false }
    }
    #[test]
    fn events() {
        assert_eq!(diff_events(&[], &[s("1", Some("me"), "active")]), vec!["logon"]);
        assert_eq!(diff_events(&[s("1", Some("me"), "active")], &[s("1", Some("me"), "locked")]), vec!["lock"]);
        assert_eq!(diff_events(&[s("1", Some("me"), "locked")], &[s("1", Some("me"), "active")]), vec!["unlock"]);
        assert_eq!(diff_events(&[s("1", Some("me"), "active")], &[]), vec!["logoff"]);
        assert_eq!(diff_events(&[s("2", Some("me"), "active")], &[s("2", Some("me"), "disconnected")]), vec!["disconnect"]);
    }
    #[test]
    fn list_has_default_or_empty() {
        let l = list();
        assert!(l.is_empty() || l.iter().filter(|s| s.default).count() <= 1);
    }
}
