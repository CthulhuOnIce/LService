//! macOS specifics. LService runs as a LaunchAgent inside the user's session, which is what
//! screen capture (Screen Recording permission) and input (Accessibility permission) require.
async fn run(args: &[&str]) -> anyhow::Result<()> {
    let o = tokio::process::Command::new(args[0]).args(&args[1..]).output().await?;
    if !o.status.success() {
        anyhow::bail!("{} failed: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

pub async fn power(action: &str) -> anyhow::Result<()> {
    match action {
        "lock" => run(&["pmset", "displaysleepnow"]).await,
        "sleep" => run(&["pmset", "sleepnow"]).await,
        "restart" => run(&["osascript", "-e", "tell app \"System Events\" to restart"]).await,
        "shutdown" => run(&["osascript", "-e", "tell app \"System Events\" to shut down"]).await,
        "logoff" => run(&["osascript", "-e", "tell app \"System Events\" to log out"]).await,
        "monitor_off" => run(&["pmset", "displaysleepnow"]).await,
        other => anyhow::bail!("unknown power action {other}"),
    }
}
