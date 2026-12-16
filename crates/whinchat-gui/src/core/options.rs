//! Command-line options of the binary. Parsed by hand; Qt's own options
//! (`-platform ...`) pass through untouched.

use std::path::PathBuf;

use super::settings::{valid_language, valid_theme};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Two synthetic backends instead of the real one.
    pub demo: bool,
    /// Overrides the saved language for this run only.
    pub language: Option<String>,
    /// Overrides the saved theme for this run only.
    pub theme: Option<String>,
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
}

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
                "--lang" => {
                    let v = value("en or de")?;
                    if !valid_language(&v) {
                        return Err(format!("--lang: unknown language '{v}' (en, de)"));
                    }
                    o.language = Some(v);
                }
                "--theme" => {
                    let v = value("system, light or dark")?;
                    if !valid_theme(&v) {
                        return Err(format!(
                            "--theme: unknown theme '{v}' (system, light, dark)"
                        ));
                    }
                    o.theme = Some(v);
                }
                "--settings" => o.settings = Some(PathBuf::from(value("a path")?)),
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
    fn nothing_given_and_foreign_options_pass() {
        assert_eq!(parse(&[]).unwrap(), Options::default());
        assert_eq!(
            parse(&["-platform", "offscreen"]).unwrap(),
            Options::default()
        );
    }

    #[test]
    fn bad_values_are_errors() {
        assert!(parse(&["--lang", "fr"]).is_err());
        assert!(parse(&["--theme", "neon"]).is_err());
        assert!(parse(&["--lang"]).is_err());
        assert!(parse(&["--settings"]).is_err());
    }
}
