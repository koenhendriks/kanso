//! Starting Kanso at login (`[ui] start_at_login`): an XDG autostart entry,
//! `~/.config/autostart/kanso.desktop`, that runs `kanso --login`. Desktops
//! run these at login: GNOME and KDE themselves, Hyprland and others through
//! systemd's xdg-autostart-generator (as uwsm and Omarchy do).

use std::path::{Path, PathBuf};

/// Marks the entry as Kanso's own, so turning the setting off removes only
/// a file Kanso wrote.
const MARK: &str = "X-Kanso-Login=true";

pub fn path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("autostart").join("kanso.desktop"))
}

/// Writes the entry when `on`, naming this program (so a Kanso installed
/// elsewhere since corrects it), and removes Kanso's own entry when not.
pub fn sync(on: bool) -> std::io::Result<()> {
    let Some(path) = path() else {
        return Ok(());
    };
    if on {
        let program = crate::singleton::program()?;
        let text = entry(&program);
        if std::fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, text)?;
        tracing::info!(path = %path.display(), "Kanso starts at login");
    } else if std::fs::read_to_string(&path).is_ok_and(|text| text.contains(MARK)) {
        std::fs::remove_file(&path)?;
        tracing::info!(path = %path.display(), "Kanso no longer starts at login");
    }
    Ok(())
}

fn entry(program: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Kanso\n\
         Comment=Start Kanso at login, in the tray or in a terminal (Settings, Interface)\n\
         Exec={} --login\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n\
         {MARK}\n",
        quoted(&program.to_string_lossy())
    )
}

/// An `Exec` argument in double quotes, with what the desktop entry spec
/// has escaped inside them.
fn quoted(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_runs_this_program_at_login() {
        let text = entry(Path::new("/home/robin/.local/bin/kanso"));
        assert!(text.contains("Exec=\"/home/robin/.local/bin/kanso\" --login\n"));
        assert!(text.contains(MARK));
        assert_eq!(quoted("/opt/my $apps/kanso"), "\"/opt/my \\$apps/kanso\"");
    }
}
