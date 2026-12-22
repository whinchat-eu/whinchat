//! Command-line options of the binary. Parsed by hand; Qt's own options
//! (`-platform ...`) pass through untouched.

use std::path::PathBuf;

use super::settings::{LANGUAGES, THEMES, normalize_accent, valid_language, valid_theme};
use super::ui::{FONT_SCALE_MAX, FONT_SCALE_MIN};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Three synthetic accounts instead of the real backends.
    pub demo: bool,
    /// Debug builds: the backends run inside this process (the old mode), for debugging.
    pub in_process: bool,
    /// With `--demo`: the process state the accounts show (`starting`, `running`,
    /// `restarting`, `failed`, `stopped`, or `mixed`).
    pub process: Option<String>,
    /// Overrides the saved language for this run only.
    pub language: Option<String>,
    /// Overrides the saved theme for this run only.
    pub theme: Option<String>,
    /// Overrides the saved accent colour (`#rrggbb`, or empty for the theme's own) for this run only.
    pub accent: Option<String>,
    /// Overrides the saved font scale (percent, 80 to 200) for this run only.
    pub font_scale: Option<u16>,
    /// Compact view for this run only.
    pub compact: bool,
    /// With `--screenshot`: split view with the n-th conversation in the second pane (this
    /// run only).
    pub split: Option<usize>,
    /// Settings file instead of the default.
    pub settings: Option<PathBuf>,
    /// Test hook: save a picture of the window to this file and quit.
    pub screenshot: Option<PathBuf>,
    /// With `--screenshot`: open the n-th conversation first (0 is the first).
    pub open: Option<usize>,
    /// With `--screenshot`: window size.
    pub size: Option<(u32, u32)>,
    /// With `--screenshot`: milliseconds to wait before the picture (default 1500).
    pub delay: Option<u32>,
    /// With `--screenshot`: start the in-app sign-in of this kind (`personal` or `work`).
    pub sign_in: Option<String>,
    /// With `--screenshot`: select the n-th area first (0 is the first).
    pub area: Option<usize>,
    /// With `--screenshot`: the account the view is about (0 is the first).
    pub account: Option<usize>,
    /// With `--screenshot`: the dialog or view to open, see the contract.
    pub view: Option<String>,
    /// `--version`: print the version and quit, before anything else runs.
    pub version: bool,
    /// `--help`: print the usage and quit, before anything else runs.
    pub help: bool,
}

/// What `--help` prints (and a bad option, on standard error).
pub const USAGE: &str = "usage: whinchat [--demo [--process <state>]] [--in-process (debug builds with the feature in-process)] [--lang en|de|fr] [--theme <name>] [--accent <#rrggbb>]
       [--font-scale <80-200>] [--compact] [--settings <file>]
       [--screenshot <png> [--open <n>] [--area <n>] [--account <n>] [--view <name>] [--split <n>]
        [--size <w>x<h>] [--delay <ms>] [--sign-in personal|work]]
       whinchat --version | --help";

/// The states `--process` knows (demo runs).
pub const PROCESS_STATES: &[&str] = &[
    "starting",
    "running",
    "restarting",
    "failed",
    "stopped",
    "mixed",
];

/// The views `--view` knows; QML opens them.
pub const VIEWS: &[&str] = &[
    "settings",
    "accounts",
    "accountSettings",
    "security",
    "dataSheet",
    "trafficLog",
    "addAccount",
    "backup",
    "privacy",
    "notifications",
    "crashReports",
    "quickSwitcher",
    "shortcutHelp",
    "chatWindow",
    "gallery",
    "viewer",
    // Calls (docs/calls.md): the ring of a demo call, a running demo call, the call list.
    "callRinging",
    "callActive",
    "callList",
];

impl Options {
    /// `args` without the program name.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut o = Self::default();
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
                _ => (arg, None),
            };
            let mut value = |what: &str| {
                inline
                    .clone()
                    .or_else(|| it.next())
                    .ok_or_else(|| format!("{name} needs {what}"))
            };
            match name.as_str() {
                "--demo" => o.demo = true,
                "--version" | "-V" => o.version = true,
                "--help" | "-h" => o.help = true,
                "--in-process" if cfg!(all(debug_assertions, feature = "in-process")) => {
                    o.in_process = true;
                }
                "--process" => {
                    let v = value("a process state")?;
                    if !PROCESS_STATES.contains(&v.as_str()) {
                        return Err(format!(
                            "--process: unknown state '{v}' ({})",
                            PROCESS_STATES.join(", ")
                        ));
                    }
                    o.process = Some(v);
                }
                "--lang" => {
                    let v = value("a language")?;
                    if !valid_language(&v) {
                        return Err(format!(
                            "--lang: unknown language '{v}' ({})",
                            LANGUAGES.join(", ")
                        ));
                    }
                    o.language = Some(v);
                }
                "--theme" => {
                    let v = value("a theme")?;
                    if !valid_theme(&v) {
                        return Err(format!(
                            "--theme: unknown theme '{v}' ({})",
                            THEMES.join(", ")
                        ));
                    }
                    o.theme = Some(v);
                }
                "--accent" => {
                    let v = value("a colour like #3a6593")?;
                    o.accent = Some(
                        normalize_accent(&v)
                            .ok_or_else(|| format!("--accent: '{v}' is not a #rrggbb colour"))?,
                    );
                }
                "--font-scale" => {
                    let v = value("a percentage (80 to 200)")?;
                    o.font_scale = Some(
                        v.trim_end_matches('%')
                            .parse::<u16>()
                            .ok()
                            .filter(|n| (FONT_SCALE_MIN..=FONT_SCALE_MAX).contains(n))
                            .ok_or_else(|| {
                                format!("--font-scale: '{v}' is not a percentage from 80 to 200")
                            })?,
                    );
                }
                "--compact" => o.compact = true,
                "--split" => {
                    let v = value("a number")?;
                    o.split = Some(
                        v.parse()
                            .map_err(|_| format!("--split: '{v}' is not a number"))?,
                    );
                }
                // Absolute: the wipe only accepts absolute paths.
                "--settings" => {
                    let p = value("a path")?;
                    o.settings =
                        Some(std::path::absolute(&p).map_err(|e| format!("--settings: {p}: {e}"))?);
                }
                "--screenshot" => o.screenshot = Some(PathBuf::from(value("a path")?)),
                "--open" => {
                    let v = value("a number")?;
                    o.open = Some(
                        v.parse()
                            .map_err(|_| format!("--open: '{v}' is not a number"))?,
                    );
                }
                "--sign-in" => {
                    let v = value("personal or work")?;
                    if v != "personal" && v != "work" {
                        return Err(format!("--sign-in: unknown kind '{v}' (personal, work)"));
                    }
                    o.sign_in = Some(v);
                }
                "--area" => {
                    let v = value("a number")?;
                    o.area = Some(
                        v.parse()
                            .map_err(|_| format!("--area: '{v}' is not a number"))?,
                    );
                }
                "--account" => {
                    let v = value("a number")?;
                    o.account = Some(
                        v.parse()
                            .map_err(|_| format!("--account: '{v}' is not a number"))?,
                    );
                }
                "--view" => {
                    let v = value("a view name")?;
                    let page = v.strip_prefix("settings:").is_some_and(|p| {
                        !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase())
                    });
                    if !VIEWS.contains(&v.as_str()) && !page {
                        return Err(format!("--view: unknown view '{v}' ({})", VIEWS.join(", ")));
                    }
                    o.view = Some(v);
                }
                "--delay" => {
                    let v = value("milliseconds")?;
                    o.delay = Some(
                        v.parse()
                            .map_err(|_| format!("--delay: '{v}' is not a number"))?,
                    );
                }
                "--size" => {
                    let v = value("WIDTHxHEIGHT")?;
                    let size = v
                        .split_once('x')
                        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                    o.size =
                        Some(size.ok_or_else(|| format!("--size: '{v}' is not WIDTHxHEIGHT"))?);
                }
                _ => {}
            }
        }
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(ToString::to_string))
    }

    #[test]
    fn all_options() {
        let o = parse(&[
            "--demo",
            "--lang",
            "de",
            "--theme=dark",
            "--settings",
            "/x/y.json",
        ])
        .unwrap();
        assert!(o.demo);
        assert_eq!(o.language.as_deref(), Some("de"));
        assert_eq!(o.theme.as_deref(), Some("dark"));
        assert_eq!(o.settings, Some("/x/y.json".into()));
    }

    #[test]
    fn new_themes_languages_and_accent() {
        let o = parse(&[
            "--lang=fr",
            "--theme",
            "high-contrast-dark",
            "--accent",
            "C2570C",
        ])
        .unwrap();
        assert_eq!(o.language.as_deref(), Some("fr"));
        assert_eq!(o.theme.as_deref(), Some("high-contrast-dark"));
        assert_eq!(o.accent.as_deref(), Some("#c2570c"));
        for t in [
            "system",
            "light",
            "dark",
            "solarized-light",
            "solarized-dark",
            "high-contrast-light",
        ] {
            assert!(parse(&["--theme", t]).is_ok(), "{t}");
        }
        assert!(parse(&["--theme", "high-contrast"]).is_err());
        assert_eq!(parse(&["--accent="]).unwrap().accent.as_deref(), Some(""));
    }

    #[test]
    fn a_relative_settings_path_becomes_absolute() {
        let p = parse(&["--settings", "x/y.json"])
            .unwrap()
            .settings
            .unwrap();
        assert!(p.is_absolute() && p.ends_with("x/y.json"));
    }

    #[test]
    fn screenshot_selectors() {
        let o = parse(&["--area", "1", "--account=2", "--view", "dataSheet"]).unwrap();
        assert_eq!((o.area, o.account), (Some(1), Some(2)));
        assert_eq!(o.view.as_deref(), Some("dataSheet"));
        assert!(parse(&["--view", "nope"]).is_err());
        assert_eq!(
            parse(&["--view", "settings:pgp"]).unwrap().view.as_deref(),
            Some("settings:pgp")
        );
        assert!(
            parse(&["--view", "settings:"]).is_err() && parse(&["--view", "settings:A"]).is_err()
        );
        assert!(parse(&["--area", "x"]).is_err());
    }

    #[test]
    fn display_options() {
        let o = parse(&["--font-scale", "140%", "--compact", "--split=1"]).unwrap();
        assert_eq!(
            (o.font_scale, o.compact, o.split),
            (Some(140), true, Some(1))
        );
        assert_eq!(parse(&["--font-scale=80"]).unwrap().font_scale, Some(80));
        for bad in ["79", "201", "big", ""] {
            assert!(parse(&["--font-scale", bad]).is_err(), "{bad}");
        }
        assert!(parse(&["--split", "x"]).is_err());
        assert!(
            parse(&["--view", "quickSwitcher"]).is_ok()
                && parse(&["--view=shortcutHelp"]).is_ok()
                && parse(&["--view=chatWindow"]).is_ok()
        );
    }

    #[test]
    fn nothing_given_and_foreign_options_pass() {
        assert_eq!(parse(&[]).unwrap(), Options::default());
        assert_eq!(
            parse(&["-platform", "offscreen"]).unwrap(),
            Options::default()
        );
    }

    #[test]
    fn version_and_help_are_known() {
        let o = parse(&["--version"]).unwrap();
        assert!(o.version && !o.help);
        assert!(parse(&["-V"]).unwrap().version);
        assert!(parse(&["--help"]).unwrap().help && parse(&["-h"]).unwrap().help);
    }

    #[test]
    fn bad_values_are_errors() {
        assert!(parse(&["--lang", "xx"]).is_err());
        assert!(parse(&["--accent", "orange"]).is_err());
        assert!(parse(&["--theme", "neon"]).is_err());
        assert!(parse(&["--lang"]).is_err());
        assert!(parse(&["--settings"]).is_err());
    }
}
