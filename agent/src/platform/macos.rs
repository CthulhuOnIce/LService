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

/// A display in both coordinate spaces. macOS positions displays in points; LService's
/// virtual desktop is in pixels (what capture produces), so each display's pixel origin is its
/// point origin times its own scale.
#[derive(Clone, Debug)]
pub struct MacDisplay {
    pub id: u32,
    /// x, y, width, height in points
    pub pt: (f64, f64, f64, f64),
    /// x, y, width, height in pixels
    pub px: (i32, i32, u32, u32),
    pub scale: f64,
    pub main: bool,
}

pub fn displays() -> Vec<MacDisplay> {
    use core_graphics::display::CGDisplay;
    let ids = CGDisplay::active_displays().unwrap_or_default();
    ids.into_iter()
        .map(|id| {
            let d = CGDisplay::new(id);
            let b = d.bounds();
            let pw = d.pixels_wide() as u32;
            let scale = if b.size.width > 0.0 { pw as f64 / b.size.width } else { 1.0 };
            let ph = d.pixels_high() as u32;
            MacDisplay {
                id,
                pt: (b.origin.x, b.origin.y, b.size.width, b.size.height),
                px: ((b.origin.x * scale).round() as i32, (b.origin.y * scale).round() as i32, pw, ph),
                scale,
                main: d.is_main(),
            }
        })
        .collect()
}

/// Virtual pixel -> global point.
pub fn px_to_pt(ds: &[MacDisplay], x: i32, y: i32) -> (f64, f64) {
    let d = ds
        .iter()
        .find(|d| x >= d.px.0 && y >= d.px.1 && x < d.px.0 + d.px.2 as i32 && y < d.px.1 + d.px.3 as i32)
        .or_else(|| ds.iter().find(|d| d.main))
        .or(ds.first());
    match d {
        Some(d) => (d.pt.0 + (x - d.px.0) as f64 / d.scale, d.pt.1 + (y - d.px.1) as f64 / d.scale),
        None => (x as f64, y as f64),
    }
}

/// Global point -> virtual pixel.
pub fn pt_to_px(ds: &[MacDisplay], x: f64, y: f64) -> (i32, i32) {
    let d = ds
        .iter()
        .find(|d| x >= d.pt.0 && y >= d.pt.1 && x < d.pt.0 + d.pt.2 && y < d.pt.1 + d.pt.3)
        .or_else(|| ds.iter().find(|d| d.main))
        .or(ds.first());
    match d {
        Some(d) => (d.px.0 + ((x - d.pt.0) * d.scale).round() as i32, d.px.1 + ((y - d.pt.1) * d.scale).round() as i32),
        None => (x as i32, y as i32),
    }
}
