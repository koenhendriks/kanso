//! Notification sounds: Kanso's own, built into the binary, and the user's,
//! in `sounds/` beside the config file or anywhere on disk. The first audio
//! player found plays them, so Kanso links no audio library.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub const DEFAULT: &str = "default";
pub const OFF: &str = "off";

/// Kanso's own sounds, by the name the config uses.
pub const BUNDLED: [(&str, &[u8]); 4] = [
    (DEFAULT, include_bytes!("../notifications/default.mp3")),
    ("pling", include_bytes!("../notifications/pling.mp3")),
    ("reverb", include_bytes!("../notifications/reverb.mp3")),
    ("wooiewoo", include_bytes!("../notifications/wooiewoo.mp3")),
];

/// Files in the user's `sounds/` that count as sounds.
const AUDIO: [&str; 6] = ["mp3", "ogg", "oga", "opus", "wav", "flac"];

/// In the order tried; each reads mp3, ogg and wav and takes a volume.
const PLAYERS: [&str; 4] = ["pw-play", "paplay", "mpv", "ffplay"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sounds {
    /// The user's own, played by file name without extension.
    pub user_dir: PathBuf,
    /// Where Kanso's are written for a player to read.
    pub cache_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Off,
    Bundled(&'static str),
    File(PathBuf),
}

impl Sounds {
    pub fn new(config_path: &Path, cache_dir: &Path) -> Self {
        Self {
            user_dir: user_dir(config_path),
            cache_dir: cache_dir.join("sounds"),
        }
    }

    /// What a setting's `value` plays: nothing for `off`, the file when it
    /// is a path, else the user's sound of that name before Kanso's (so a
    /// `default.mp3` of theirs replaces Kanso's default).
    pub fn resolve(&self, value: &str) -> Option<Source> {
        let value = value.trim();
        if value == OFF {
            return Some(Source::Off);
        }
        if value.contains('/') || value.starts_with('~') {
            return Some(Source::File(crate::config::expand_tilde(value)));
        }
        let value = if value.is_empty() { DEFAULT } else { value };
        if let Some(file) = self.user_file(value) {
            return Some(Source::File(file));
        }
        BUNDLED
            .iter()
            .find(|(name, _)| *name == value)
            .map(|(name, _)| Source::Bundled(name))
    }

    /// The user's sounds by name, sorted.
    pub fn user_names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.user_dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| is_audio(path))
            .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    fn user_file(&self, name: &str) -> Option<PathBuf> {
        AUDIO
            .iter()
            .map(|ext| self.user_dir.join(format!("{name}.{ext}")))
            .find(|path| path.is_file())
    }

    /// Plays `value` at `volume` (0 to 100) and waits for it to end, so it
    /// belongs on a blocking thread.
    pub fn play(&self, value: &str, volume: u8) -> Result<(), String> {
        let path = match self.resolve(value) {
            None => return Err(format!("no sound named {value:?}")),
            Some(Source::Off) => return Ok(()),
            Some(_) if volume == 0 => return Ok(()),
            Some(Source::File(path)) if !path.is_file() => {
                return Err(format!("{} is not a file", path.display()));
            }
            Some(Source::File(path)) => path,
            Some(Source::Bundled(name)) => self
                .written(name)
                .map_err(|err| format!("could not write the {name} sound: {err}"))?,
        };
        let player = player()
            .ok_or_else(|| format!("no player found to play sounds ({})", PLAYERS.join(", ")))?;
        let status = Command::new(player)
            .args(args(player, &path, volume))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|err| format!("{player}: {err}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{player} could not play {}", path.display()))
        }
    }

    /// Kanso's sound `name` as a file, written once.
    fn written(&self, name: &str) -> std::io::Result<PathBuf> {
        let bytes = BUNDLED
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(&[][..], |(_, bytes)| bytes);
        let path = self.cache_dir.join(format!("{name}.mp3"));
        let current = std::fs::metadata(&path).map(|m| m.len()).ok();
        if current != Some(bytes.len() as u64) {
            std::fs::create_dir_all(&self.cache_dir)?;
            std::fs::write(&path, bytes)?;
        }
        Ok(path)
    }
}

pub fn user_dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("sounds")
}

fn is_audio(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| AUDIO.contains(&ext.to_ascii_lowercase().as_str()))
}

/// The first player on the `PATH`, looked up once.
pub fn player() -> Option<&'static str> {
    static FOUND: OnceLock<Option<&'static str>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let path = std::env::var_os("PATH")?;
        PLAYERS
            .into_iter()
            .find(|player| std::env::split_paths(&path).any(|dir| dir.join(player).is_file()))
    })
}

/// Each player's own way of saying the volume.
fn args(player: &str, path: &Path, volume: u8) -> Vec<String> {
    let volume = volume.min(100);
    let file = path.display().to_string();
    match player {
        "pw-play" => vec![
            "--volume".into(),
            format!("{:.2}", f32::from(volume) / 100.0),
            file,
        ],
        "paplay" => vec![
            format!("--volume={}", u32::from(volume) * 65536 / 100),
            file,
        ],
        "mpv" => vec![
            "--no-video".into(),
            "--really-quiet".into(),
            format!("--volume={volume}"),
            file,
        ],
        _ => vec![
            "-nodisp".into(),
            "-autoexit".into(),
            "-loglevel".into(),
            "quiet".into(),
            "-volume".into(),
            volume.to_string(),
            file,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_users_sounds_before_kansos() {
        let dir = std::env::temp_dir().join(format!("kanso-sounds-{}", std::process::id()));
        let sounds = Sounds {
            user_dir: dir.join("sounds"),
            cache_dir: dir.join("cache"),
        };
        std::fs::create_dir_all(&sounds.user_dir).unwrap();
        std::fs::write(sounds.user_dir.join("ding.ogg"), b"").unwrap();
        std::fs::write(sounds.user_dir.join("pling.wav"), b"").unwrap();
        std::fs::write(sounds.user_dir.join("notes.txt"), b"").unwrap();

        assert_eq!(sounds.user_names(), ["ding", "pling"]);
        assert_eq!(sounds.resolve("off"), Some(Source::Off));
        assert_eq!(sounds.resolve(""), Some(Source::Bundled("default")));
        assert_eq!(sounds.resolve("reverb"), Some(Source::Bundled("reverb")));
        assert_eq!(
            sounds.resolve("pling"),
            Some(Source::File(sounds.user_dir.join("pling.wav"))),
            "theirs replaces Kanso's of the same name"
        );
        assert_eq!(
            sounds.resolve("/tmp/x.mp3"),
            Some(Source::File("/tmp/x.mp3".into()))
        );
        assert_eq!(sounds.resolve("nothing"), None);

        let written = sounds.written("default").unwrap();
        assert_eq!(std::fs::read(&written).unwrap(), BUNDLED[0].1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_player_gets_the_volume_its_way() {
        let path = Path::new("/s/a.mp3");
        assert_eq!(args("pw-play", path, 40), ["--volume", "0.40", "/s/a.mp3"]);
        assert_eq!(args("paplay", path, 50), ["--volume=32768", "/s/a.mp3"]);
        assert!(args("mpv", path, 70).contains(&"--volume=70".to_owned()));
        assert!(args("ffplay", path, 70).contains(&"70".to_owned()));
    }
}
