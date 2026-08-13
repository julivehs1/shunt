//! Preferences that outlive a run.
//!
//! One file, in the platform's config directory, holding the handful of choices
//! that are about the program rather than about a capture. Everything else —
//! supply voltage, mode, trigger — belongs to the device or the measurement and
//! is deliberately *not* restored, because a stored 5 V that reappears silently
//! at the next launch is a hazard, not a convenience.
//!
//! The format is `key = value`, one per line, `#` for comments. Unknown keys are
//! kept out of the way rather than treated as errors, so a file written by a
//! newer build still loads here, and a corrupt one costs the defaults rather
//! than the launch.

use std::path::PathBuf;

use crate::style::Appearance;
use crate::trace::Trace;

/// The stored settings, and the defaults a missing file falls back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefs {
    pub appearance: Appearance,
    /// How much of the capture stays in memory.
    pub retention: Retention,
    pub show_logic: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            appearance: Appearance::Dark,
            retention: Retention::DEFAULT,
            show_logic: true,
        }
    }
}

impl Prefs {
    /// Read the stored preferences, falling back to the defaults for anything
    /// missing, unreadable or unparseable.
    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Write the preferences back, creating the directory on the way.
    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or("no config directory")?;

        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, self.render()).map_err(|e| e.to_string())
    }

    /// Retained buckets, which is what the trace is actually sized in.
    pub fn capacity(&self) -> usize {
        self.retention.capacity()
    }

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();

            match key.trim() {
                "appearance" => {
                    if let Some(appearance) = Appearance::from_key(value) {
                        prefs.appearance = appearance;
                    }
                }
                // Snapped to an offered step rather than taken verbatim: the
                // control that shows this can only display one of them, and a
                // setting the settings window cannot show is a setting nobody
                // can change back.
                "retention_s" => {
                    if let Ok(seconds) = value.parse() {
                        prefs.retention = Retention::nearest(seconds);
                    }
                }
                "show_logic" => {
                    if let Ok(show) = value.parse() {
                        prefs.show_logic = show;
                    }
                }
                _ => {}
            }
        }

        prefs
    }

    fn render(&self) -> String {
        format!(
            "# shunt settings\n\
             appearance = {}\n\
             retention_s = {}\n\
             show_logic = {}\n",
            self.appearance.key(),
            self.retention.seconds(),
            self.show_logic,
        )
    }
}

/// Where the settings live. Shown in the settings window, so the file is
/// findable without this comment.
pub fn path() -> Option<PathBuf> {
    config_root().map(|root| root.join("shunt").join("settings.conf"))
}

#[cfg(target_os = "windows")]
fn config_root() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

#[cfg(target_os = "macos")]
fn config_root() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn config_root() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
}

/// How long a window of capture the trace keeps.
///
/// A closed set rather than a free number: the cost of a wrong value is memory,
/// and the useful range spans three orders of magnitude, which is exactly the
/// shape a free-entry field handles worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention(u32);

impl Retention {
    pub const ALL: [Retention; 5] = [
        Retention(10),
        Retention(30),
        Retention(60),
        Retention(300),
        Retention(900),
    ];

    /// 30 s — the window the plot was designed around.
    pub const DEFAULT: Retention = Retention(30);

    pub fn seconds(self) -> u32 {
        self.0
    }

    /// Buckets needed to cover the window.
    pub fn capacity(self) -> usize {
        (self.0 as f64 / Trace::bucket_duration_s()).round() as usize
    }

    /// The offered step closest to a stored value.
    ///
    /// `ALL` is a non-empty constant, so `min_by_key` cannot actually come back
    /// empty — but a fallback costs nothing and an `expect` in a settings loader
    /// is a panic on the launch path, guarding a condition that would have to be
    /// introduced by editing the array directly above it.
    fn nearest(seconds: u32) -> Self {
        Self::ALL
            .iter()
            .min_by_key(|step| step.0.abs_diff(seconds))
            .copied()
            .unwrap_or(Self::DEFAULT)
    }
}

impl std::fmt::Display for Retention {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            s if s < 60 => write!(f, "{s} seconds"),
            60 => f.write_str("1 minute"),
            s => write!(f, "{} minutes", s / 60),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_survive_a_round_trip() {
        let prefs = Prefs::default();
        assert_eq!(Prefs::parse(&prefs.render()), prefs);
    }

    #[test]
    fn non_defaults_survive_a_round_trip() {
        let prefs = Prefs {
            appearance: Appearance::Light,
            retention: Retention(900),
            show_logic: false,
        };
        assert_eq!(Prefs::parse(&prefs.render()), prefs);
    }

    #[test]
    fn unknown_keys_and_comments_are_ignored() {
        let prefs = Prefs::parse(
            "# written by a later build\n\
             appearance = light\n\
             \n\
             telemetry_colour = mauve\n",
        );
        assert_eq!(prefs.appearance, Appearance::Light);
        assert_eq!(prefs.retention, Retention::DEFAULT);
    }

    #[test]
    fn a_bad_value_costs_only_its_own_setting() {
        let prefs = Prefs::parse("appearance = chartreuse\nshow_logic = false\n");
        assert_eq!(prefs.appearance, Prefs::default().appearance);
        assert!(!prefs.show_logic);
    }

    #[test]
    fn garbage_loads_as_the_defaults() {
        assert_eq!(
            Prefs::parse("\u{0}\u{1}not a config file"),
            Prefs::default()
        );
    }

    #[test]
    fn a_retention_off_the_scale_snaps_to_an_offered_step() {
        assert_eq!(Prefs::parse("retention_s = 45\n").retention, Retention(30));
        assert_eq!(
            Prefs::parse("retention_s = 4000000\n").retention,
            Retention(900)
        );
    }

    #[test]
    fn retention_covers_the_window_it_names() {
        // 1 ms buckets: 30 s is 30 000 of them.
        assert_eq!(Retention(30).capacity(), 30_000);
    }
}
