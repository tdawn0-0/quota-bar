//! The login item: a LaunchAgent on macOS, an autostart entry on Linux.

/// The login item: a LaunchAgent on macOS, an autostart entry on Linux.
fn autostart_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    #[cfg(target_os = "macos")]
    {
        Some(home.join("Library/LaunchAgents/bar.jyeu.quota.plist"))
    }
    #[cfg(target_os = "linux")]
    {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        Some(config.join("autostart/quota-bar.desktop"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = home;
        None
    }
}

pub(crate) fn autostart_enabled() -> bool {
    autostart_path().is_some_and(|path| path.is_file())
}

pub(crate) fn set_autostart(on: bool) -> Result<(), String> {
    let path = autostart_path().ok_or("no home directory")?;
    if !on {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        };
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let exe = exe.to_string_lossy();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    #[cfg(target_os = "macos")]
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>bar.jyeu.quota</string>
  <key>ProgramArguments</key><array><string>{exe}</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#
    );
    #[cfg(target_os = "linux")]
    let body = format!(
        "[Desktop Entry]\nType=Application\nName=Quota Bar\nExec={exe}\nX-GNOME-Autostart-enabled=true\n"
    );
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let body = String::new();
    std::fs::write(&path, body).map_err(|error| format!("{}: {error}", path.display()))
}
