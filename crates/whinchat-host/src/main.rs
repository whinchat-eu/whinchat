//! `whinchat-host`: runs one backend for one account behind the IPC wire
//! protocol of `whinchat-ipc`.
//!
//! ```text
//! whinchat-host --backend <id> --profile <name> --fd <n> [--data-dir <path>] [--option k=v]...
//! whinchat-host --backend <id> --list-profiles
//! whinchat-host --backend <id> --profile <name> --remove-profile
//! ```
//!
//! The first form is what the supervisor starts: it serves the backend of
//! exactly this profile on the inherited socket `n` and reads no other
//! profile. The other two are one-shot operations of the factory.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use whinchat_protocol::BackendFactory;

/// The backends this host can run: one line per backend. Telegram follows here
/// when it exists.
fn registry(id: &str) -> Option<Box<dyn BackendFactory>> {
    match id {
        "corp" => Some(Box::new(whinchat_backend_corp::CorpFactory)),
        "talk" => Some(Box::new(whinchat_backend_selfhosted::TalkFactory::new())),
        "matrix" => Some(Box::new(whinchat_backend_matrix::MatrixFactory::new())),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Serve { fd: i32 },
    ListProfiles,
    RemoveProfile,
}

#[derive(Debug, PartialEq, Eq)]
struct Args {
    backend: String,
    profile: String,
    data_dir: Option<PathBuf>,
    options: BTreeMap<String, String>,
    mode: Mode,
}

/// A profile name is short and plain: no path can hide in it.
fn valid_profile(name: &str) -> bool {
    name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut it = args.into_iter();
    let (mut backend, mut profile, mut fd, mut data_dir) = (None, None, None, None);
    let mut options = BTreeMap::new();
    let (mut list, mut remove) = (false, false);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--backend" => backend = Some(value()?),
            "--profile" => profile = Some(value()?),
            "--fd" => fd = Some(value()?.parse::<i32>().map_err(|_| "--fd needs a number")?),
            "--data-dir" => data_dir = Some(PathBuf::from(value()?)),
            "--option" => {
                let kv = value()?;
                let (k, v) = kv.split_once('=').ok_or("--option needs key=value")?;
                options.insert(k.to_string(), v.to_string());
            }
            "--list-profiles" => list = true,
            "--remove-profile" => remove = true,
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    let backend = backend.ok_or("--backend is required")?;
    let profile = profile.unwrap_or_default();
    if !valid_profile(&profile) {
        return Err("not a profile name".into());
    }
    let mode = match (list, remove, fd) {
        (true, false, None) => Mode::ListProfiles,
        (false, true, None) => Mode::RemoveProfile,
        (false, false, Some(fd)) => Mode::Serve { fd },
        _ => {
            return Err("give --fd, or exactly one of --list-profiles and --remove-profile".into());
        }
    };
    Ok(Args {
        backend,
        profile,
        data_dir,
        options,
        mode,
    })
}

#[cfg(unix)]
fn main() -> ExitCode {
    // A panic message can carry data of the account; say only where.
    std::panic::set_hook(Box::new(|info| {
        let at = info
            .location()
            .map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        eprintln!("whinchat-host: internal error at {at}");
    }));
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse(raw.clone()) {
        Ok(a) => a,
        Err(why) => {
            eprintln!("whinchat-host: {why}");
            return ExitCode::from(2);
        }
    };
    if let Some(dir) = &args.data_dir {
        // The backends find their storage through the XDG variables; the
        // process starts again with them pointing into `dir`.
        let why = restart_in(dir, &raw);
        eprintln!("whinchat-host: cannot use the data directory: {why}");
        return ExitCode::from(2);
    }
    let Some(factory) = registry(&args.backend) else {
        eprintln!("whinchat-host: unknown backend");
        return ExitCode::from(2);
    };
    match args.mode {
        Mode::ListProfiles => {
            for p in factory.profiles() {
                println!("{p}");
            }
            ExitCode::SUCCESS
        }
        Mode::RemoveProfile => match factory.remove_profile(&args.profile) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("whinchat-host: cannot remove the profile ({:?})", e.kind());
                ExitCode::FAILURE
            }
        },
        Mode::Serve { fd } => serve(factory, &args, fd),
    }
}

#[cfg(not(unix))]
fn main() -> ExitCode {
    let _ = (registry, parse);
    eprintln!("whinchat-host: this platform is not supported");
    ExitCode::from(2)
}

/// Runs this program again with `--data-dir` removed and the XDG variables
/// set below it. Only returns on failure.
#[cfg(unix)]
fn restart_in(dir: &std::path::Path, raw: &[String]) -> std::io::Error {
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::process::CommandExt as _;
    let mut kept = Vec::new();
    let mut it = raw.iter();
    while let Some(a) = it.next() {
        if a == "--data-dir" {
            it.next();
        } else {
            kept.push(a.clone());
        }
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return e,
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(kept);
    for (var, sub) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_STATE_HOME", "state"),
    ] {
        let path = dir.join(sub);
        if let Err(e) = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)
        {
            return e;
        }
        cmd.env(var, path);
    }
    cmd.exec()
}

#[cfg(unix)]
fn serve(factory: Box<dyn BackendFactory>, args: &Args, fd: i32) -> ExitCode {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    else {
        return ExitCode::FAILURE;
    };
    runtime.block_on(async {
        // SAFETY: the supervisor gave this process the descriptor for this
        // one purpose; nothing else uses it, and it is taken over once.
        let std_stream = match unsafe { whinchat_ipc::fd::stream_from_inherited_fd(fd) } {
            Ok(s) => s,
            Err(e) => {
                eprintln!("whinchat-host: bad descriptor ({:?})", e.kind());
                return ExitCode::from(2);
            }
        };
        let Ok(stream) = tokio::net::UnixStream::from_std(std_stream) else {
            return ExitCode::FAILURE;
        };
        let backend = match factory.create_with(&args.profile, &args.options) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("whinchat-host: cannot create the backend ({:?})", e.kind());
                return ExitCode::FAILURE;
            }
        };
        let opts = whinchat_ipc::ServeOptions {
            profile: Some(args.profile.clone()),
            factory: Some(factory.into()),
            ..whinchat_ipc::ServeOptions::default()
        };
        match whinchat_ipc::serve_with(backend, stream, opts).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                // The text of a wire error names no content.
                eprintln!("whinchat-host: connection ended: {e}");
                ExitCode::FAILURE
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Args, String> {
        parse(s.split_whitespace().map(str::to_string))
    }

    #[test]
    fn parses_the_serve_form() {
        let a =
            args("--backend talk --profile acc-2 --fd 5 --option server=x --option y=1").unwrap();
        assert_eq!(a.mode, Mode::Serve { fd: 5 });
        assert_eq!(a.profile, "acc-2");
        assert_eq!(a.options.len(), 2);
    }

    #[test]
    fn refuses_what_does_not_fit() {
        assert!(args("--backend talk").is_err());
        assert!(args("--backend talk --profile ../x --fd 4").is_err());
        assert!(args("--backend talk --fd 4 --list-profiles").is_err());
        assert!(args("--backend talk --fd x").is_err());
        assert!(args("--bogus").is_err());
        assert_eq!(
            args("--backend corp --list-profiles").unwrap().mode,
            Mode::ListProfiles
        );
    }

    #[test]
    fn the_registry_knows_its_backends() {
        assert_eq!(registry("corp").unwrap().id(), "corp");
        assert_eq!(registry("talk").unwrap().id(), "talk");
        assert_eq!(registry("matrix").unwrap().id(), "matrix");
        assert!(registry("nope").is_none());
    }
}
