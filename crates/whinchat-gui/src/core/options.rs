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
