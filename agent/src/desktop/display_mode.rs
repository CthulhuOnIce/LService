//! "Match resolution": switch a remote display to the mode that best fits the viewer's screen,
//! and restore it afterwards (on request, or when the last viewer disconnects).
use super::capture::{DisplayInfo, Target};

#[derive(Debug, Clone, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh: f64,
}

/// What to restore.
#[derive(Debug, Clone)]
pub struct Revert {
    pub output: String,
    pub mode: Mode,
}

/// Pick the largest mode that fits inside `w`×`h`, preferring the same orientation and aspect
/// ratio and the current refresh rate. Falls back to the smallest mode.
pub fn best_fit(modes: &[Mode], w: u32, h: u32, refresh: f64) -> Option<Mode> {
    let target_aspect = w as f64 / h.max(1) as f64;
    let score = |m: &Mode| {
        let fits = m.width <= w && m.height <= h;
        let area = m.width as f64 * m.height as f64;
        let aspect = (m.width as f64 / m.height.max(1) as f64 - target_aspect).abs();
        let rate = (m.refresh - refresh).abs();
        (fits, area * (1.0 - aspect.min(0.9)), -rate)
    };
    modes
        .iter()
        .max_by(|a, b| {
            let (sa, sb) = (score(a), score(b));
            sa.0.cmp(&sb.0).then(sa.1.partial_cmp(&sb.1).unwrap()).then(sa.2.partial_cmp(&sb.2).unwrap())
        })
        .cloned()
        .and_then(|m| if m.width <= w && m.height <= h { Some(m) } else { modes.iter().min_by_key(|m| m.width * m.height).cloned() })
}

pub fn set(target: &Target, display: &DisplayInfo, w: u32, h: u32) -> anyhow::Result<Revert> {
    #[cfg(target_os = "linux")]
    {
        return linux::set(target, display, w, h);
    }
    #[cfg(windows)]
    {
        let _ = target;
        return win::set(display, w, h);
    }
    #[allow(unreachable_code)]
    {
        let _ = (target, display, w, h);
        anyhow::bail!("changing the resolution is not supported on this OS yet")
    }
}

pub fn revert(target: &Target, r: Revert) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        return linux::apply(target, &r.output, &r.mode);
    }
    #[cfg(windows)]
    {
        let _ = target;
        return win::apply(&r.output, &r.mode);
    }
    #[allow(unreachable_code)]
    {
        let _ = (target, r);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub mod linux {
    use super::*;

    pub struct Output {
        pub name: String,
        pub x: i32,
        pub y: i32,
        pub current: Option<Mode>,
        pub modes: Vec<Mode>,
    }

    /// Parse `xrandr --query` output.
    pub fn parse(q: &str) -> Vec<Output> {
        let mut outs: Vec<Output> = vec![];
        for line in q.lines() {
            if !line.starts_with(' ') {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 && parts[1] == "connected" {
                    let geo = parts.iter().skip(2).find(|p| p.contains('x') && p.contains('+'));
                    let (mut x, mut y) = (0, 0);
                    if let Some(g) = geo {
                        let nums: Vec<i32> = g.split(['x', '+']).filter_map(|n| n.parse().ok()).collect();
                        if nums.len() == 4 {
                            x = nums[2];
                            y = nums[3];
                        }
                    }
                    outs.push(Output { name: parts[0].to_string(), x, y, current: None, modes: vec![] });
                } else if parts.len() >= 2 {
                    // disconnected output: its mode lines must not attach to the previous output
                    outs.push(Output { name: String::new(), x: 0, y: 0, current: None, modes: vec![] });
                }
                continue;
            }
            let Some(o) = outs.last_mut() else { continue };
            let mut it = line.split_whitespace();
            let Some(res) = it.next() else { continue };
            let Some((w, h)) = res.split_once('x') else { continue };
            let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.trim_end_matches('i').parse::<u32>()) else { continue };
            for r in it {
                let cur = r.contains('*');
                let Ok(rate) = r.trim_end_matches(['*', '+']).parse::<f64>() else { continue };
                let m = Mode { width: w, height: h, refresh: rate };
                if cur {
                    o.current = Some(m.clone());
                }
                o.modes.push(m);
            }
        }
        outs.retain(|o| !o.name.is_empty());
        outs
    }

    fn xrandr(target: &Target, args: &[&str]) -> anyhow::Result<String> {
        let mut c = std::process::Command::new("xrandr");
        c.args(args);
        if let Some(d) = &target.display {
            c.env("DISPLAY", d);
        }
        if let Some(x) = &target.xauthority {
            c.env("XAUTHORITY", x);
        }
        let o = c.output().map_err(|e| anyhow::anyhow!("xrandr not available: {e}"))?;
        if !o.status.success() {
            anyhow::bail!("xrandr: {}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    pub fn set(target: &Target, d: &DisplayInfo, w: u32, h: u32) -> anyhow::Result<Revert> {
        let outs = parse(&xrandr(target, &["--query"])?);
        let o = outs
            .iter()
            .find(|o| o.name == d.name)
            .or_else(|| outs.iter().find(|o| o.x == d.x && o.y == d.y))
            .ok_or_else(|| anyhow::anyhow!("no RandR output for {}", d.name))?;
        let cur = o.current.clone().ok_or_else(|| anyhow::anyhow!("{} has no active mode", o.name))?;
        let m = best_fit(&o.modes, w, h, cur.refresh).ok_or_else(|| anyhow::anyhow!("no modes for {}", o.name))?;
        apply(target, &o.name, &m)?;
        Ok(Revert { output: o.name.clone(), mode: cur })
    }

    pub fn apply(target: &Target, output: &str, m: &Mode) -> anyhow::Result<()> {
        xrandr(target, &["--output", output, "--mode", &format!("{}x{}", m.width, m.height), "--rate", &format!("{:.2}", m.refresh)])?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn parse_query() {
            let q = "Screen 0: minimum 8 x 8, current 3840 x 1080, maximum 32767 x 32767
DP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00*+  50.00    59.94
   1280x720      60.00    50.00
   800x600       60.32
HDMI-1 disconnected (normal left inverted right x axis y axis)
   1024x768      60.00
DP-2 connected 1920x1080+1920+0 (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00*+
   1600x900      60.00
";
            let o = parse(q);
            assert_eq!(o.len(), 2);
            assert_eq!(o[0].name, "DP-1");
            assert_eq!(o[0].modes.len(), 6);
            assert_eq!(o[0].current, Some(Mode { width: 1920, height: 1080, refresh: 60.0 }));
            assert_eq!(o[1].x, 1920);
            assert_eq!(o[1].modes.len(), 2);
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn modes(dev: &[u16]) -> (Vec<Mode>, Option<Mode>) {
        let mut v = vec![];
        let mut cur = None;
        unsafe {
            let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
            if EnumDisplaySettingsW(PCWSTR(dev.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
                cur = Some(Mode { width: dm.dmPelsWidth, height: dm.dmPelsHeight, refresh: dm.dmDisplayFrequency as f64 });
            }
            let mut i = 0;
            while EnumDisplaySettingsW(PCWSTR(dev.as_ptr()), ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm).as_bool() {
                if dm.dmBitsPerPel >= 24 {
                    let m = Mode { width: dm.dmPelsWidth, height: dm.dmPelsHeight, refresh: dm.dmDisplayFrequency as f64 };
                    if !v.contains(&m) {
                        v.push(m);
                    }
                }
                i += 1;
            }
        }
        (v, cur)
    }

    pub fn set(d: &DisplayInfo, w: u32, h: u32) -> anyhow::Result<Revert> {
        let dev = wide(&d.name);
        let (all, cur) = modes(&dev);
        let cur = cur.ok_or_else(|| anyhow::anyhow!("cannot read the current mode of {}", d.name))?;
        let m = best_fit(&all, w, h, cur.refresh).ok_or_else(|| anyhow::anyhow!("no modes for {}", d.name))?;
        apply(&d.name, &m)?;
        Ok(Revert { output: d.name.clone(), mode: cur })
    }

    pub fn apply(output: &str, m: &Mode) -> anyhow::Result<()> {
        let dev = wide(output);
        unsafe {
            let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
            dm.dmPelsWidth = m.width;
            dm.dmPelsHeight = m.height;
            dm.dmDisplayFrequency = m.refresh.round() as u32;
            dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
            // CDS_FULLSCREEN: temporary, not written to the registry (reverts at reboot).
            let r = ChangeDisplaySettingsExW(PCWSTR(dev.as_ptr()), Some(&dm), None, CDS_FULLSCREEN, None);
            if r != DISP_CHANGE_SUCCESSFUL {
                anyhow::bail!("ChangeDisplaySettingsEx failed ({})", r.0);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit() {
        let modes = vec![
            Mode { width: 3840, height: 2160, refresh: 60.0 },
            Mode { width: 2560, height: 1440, refresh: 60.0 },
            Mode { width: 1920, height: 1080, refresh: 60.0 },
            Mode { width: 1920, height: 1080, refresh: 30.0 },
            Mode { width: 1280, height: 1024, refresh: 60.0 },
            Mode { width: 1280, height: 720, refresh: 60.0 },
        ];
        assert_eq!(best_fit(&modes, 2000, 1200, 60.0).unwrap(), Mode { width: 1920, height: 1080, refresh: 60.0 });
        assert_eq!(best_fit(&modes, 1300, 800, 60.0).unwrap(), Mode { width: 1280, height: 720, refresh: 60.0 });
        // nothing fits: smallest
        assert_eq!(best_fit(&modes, 400, 800, 60.0).unwrap().width, 1280);
    }
}
