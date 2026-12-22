//! `whinchat-host`: runs one backend for one account behind the IPC wire
//! protocol of `whinchat-ipc`.
//!
//! ```text
//! whinchat-host --backend <id> --profile <name> --fd <n> [--secret-fd <n>] [--data-dir <path>] [--option k=v]... [--allow-rw <path>]...
//! whinchat-host --backend <id> --list-profiles
//! whinchat-host --backend <id> --profile <name> --remove-profile [--secret-fd <n>]
//! ```
//!
//! `--secret-fd` is the channel to the interface's secret broker: the host has
//! no session bus and gets (and stores) its secrets there, for its own account
//! only (`whinchat_ipc::secrets`). Without it a backend keeps secrets in memory.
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
        "telegram" => Some(Box::new(whinchat_backend_telegram::TelegramFactory::new())),
        "teamserver" => Some(Box::new(
            whinchat_backend_teamserver::TeamserverFactory::new(),
        )),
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
    /// Extra files and folders the supervisor allows (`--allow-rw`).
    allow_rw: Vec<PathBuf>,
    /// The secret channel to the interface.
    secret_fd: Option<i32>,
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
    let mut secret_fd = None;
    let mut options = BTreeMap::new();
    let mut allow_rw = Vec::new();
    let (mut list, mut remove) = (false, false);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--backend" => backend = Some(value()?),
            "--profile" => profile = Some(value()?),
            "--fd" => fd = Some(value()?.parse::<i32>().map_err(|_| "--fd needs a number")?),
            "--secret-fd" => {
                secret_fd = Some(
                    value()?
                        .parse::<i32>()
                        .map_err(|_| "--secret-fd needs a number")?,
                );
            }
            "--data-dir" => data_dir = Some(PathBuf::from(value()?)),
            "--option" => {
                let kv = value()?;
                let (k, v) = kv.split_once('=').ok_or("--option needs key=value")?;
                options.insert(k.to_string(), v.to_string());
            }
            "--allow-rw" => {
                let p = PathBuf::from(value()?);
                if !p.is_absolute() || p.components().any(|c| c.as_os_str() == "..") {
                    return Err("--allow-rw needs an absolute path".into());
                }
                allow_rw.push(p);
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
    if secret_fd.is_some_and(|n| n < 3) || secret_fd.is_some() && secret_fd == fd {
        return Err("--secret-fd needs a descriptor of its own".into());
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
        allow_rw,
        secret_fd,
        mode,
    })
}

/// What the process keeps of its environment: the storage, the locale, the
/// proxies and the developer switches (`WHINCHAT_*`). Not the session bus
/// address: the sandbox allows no connection to the bus, and the keyring is
/// the interface's (`--secret-fd`).
const ENV_KEEP: &[&str] = &[
    "HOME",
    "LANG",
    "LC_ALL",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
];

/// Puts the sandbox of this backend on the process, before it reads anything
/// untrusted or starts a second thread.
#[cfg(unix)]
fn sandbox(args: &Args) -> Result<whinchat_sandbox::SandboxReport, String> {
    // SAFETY: `main` is single-threaded here (nothing was started yet).
    unsafe { whinchat_sandbox::scrub_env(ENV_KEEP, &["XDG_", "LC_", "WHINCHAT_"]) };
    let mut extra_ports = Vec::new();
    match args.backend.as_str() {
        "talk" => extra_ports.extend(whinchat_backend_selfhosted::stored_server_port(
            &args.profile,
        )),
        "matrix" => extra_ports.extend(whinchat_backend_matrix::stored_server_port(&args.profile)),
        "teamserver" => {
            extra_ports.extend(whinchat_backend_teamserver::stored_server_port(
                &args.profile,
            ));
        }
        _ => {}
    }
    // The proxy of the network settings is the one more place this host connects to.
    extra_ports.extend(whinchat_tls::netconf::NetConf::from_options(&args.options).proxy_port());
    let setup = whinchat_sandbox::HostSetup {
        backend: args.backend.clone(),
        server: args.options.get(whinchat_protocol::option::SERVER).cloned(),
        extra_ports,
        profile: args.profile.clone(),
        extra_rw: args.allow_rw.clone(),
        list_profiles: args.mode == Mode::ListProfiles,
    };
    let mut profile = whinchat_sandbox::Profile::for_host(&setup, &|n| std::env::var_os(n))
        .map_err(|e| format!("cannot prepare the sandbox ({:?})", e.kind()))?;
    if !matches!(args.mode, Mode::Serve { .. }) {
        // The one-shot forms never use the network.
        profile.net = whinchat_sandbox::NetPolicy::None;
    }
    profile.apply().map_err(|e| e.to_string())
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
    // Nothing but the socket the supervisor gave us: a leaked descriptor of the
    // parent would stay usable inside the sandbox.
    let mut keep: Vec<i32> = args.secret_fd.into_iter().collect();
    if let Mode::Serve { fd } = args.mode {
        keep.push(fd);
    }
    // SAFETY: first thing after reading the arguments; nothing was opened and
    // no thread exists yet.
    unsafe { whinchat_sandbox::close_inherited_fds_except(&keep) };
    if let Some(dir) = &args.data_dir {
        // The backends find their storage through the XDG variables; the
        // process starts again with them pointing into `dir`.
        let why = restart_in(dir, &raw);
        eprintln!("whinchat-host: cannot use the data directory: {why}");
        return ExitCode::from(2);
    }
    let report = match sandbox(&args) {
        Ok(r) => r,
        Err(why) => {
            // Fail closed: no sandbox, no backend.
            eprintln!("whinchat-host: {why}");
            return ExitCode::from(3);
        }
    };
    eprintln!("whinchat-host: {}", report.summary());
    install_secret_store(args.secret_fd);
    if matches!(args.mode, Mode::Serve { .. }) {
        apply_network_settings(&args.options);
    }
    let Some(factory) = registry(&args.backend) else {
        eprintln!("whinchat-host: unknown backend");
        return ExitCode::from(2);
    };
    // TDLib opens its own sockets and ignores the proxy variables: it gets the proxy of the
    // network settings as a request of its own (fail closed, see `telegram_proxy`).
    let factory: Box<dyn BackendFactory> =
        if args.backend == "telegram" && matches!(args.mode, Mode::Serve { .. }) {
            Box::new(
                whinchat_backend_telegram::TelegramFactory::new()
                    .with_proxy(telegram_proxy(&args.options)),
            )
        } else {
            factory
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
        Mode::Serve { fd } => serve(factory, &args, fd, report),
    }
}

/// The own CAs and the proxy of the network settings (`whinchat_tls::netconf`) for
/// every client this process builds from now on: the roots are added to the system's,
/// the proxy goes into the environment the HTTP clients read. The credentials come from
/// the secret store, never from the command line.
#[cfg(unix)]
fn apply_network_settings(options: &BTreeMap<String, String>) {
    use whinchat_tls::netconf::{NetConf, PROXY_SECRET_KEY, ProxyMode};
    let net = NetConf::from_options(options);
    whinchat_tls::netconf::set_extra_roots(net.extra_roots.clone());
    let credentials = matches!(net.proxy, ProxyMode::Manual { auth: true, .. })
        .then(|| {
            whinchat_protocol::secrets::Entry::open(PROXY_SECRET_KEY)
                .and_then(|e| e.get().ok().flatten())
                .map(whinchat_protocol::secrets::SecretValue::into_string)
        })
        .flatten();
    // The paths of a backend that route themselves (the signaling WebSocket of calls) read the
    // settings here, `require_proxy` included; the libraries read the environment below.
    whinchat_tls::route::set_process(&net, credentials.clone());
    whinchat_tls::route::set_deny_hosts(
        options
            .get(whinchat_tls::netconf::OPT_DENY_HOSTS)
            .map_or_else(Vec::new, |v| v.split(',').map(str::to_string).collect()),
    );
    for (name, value) in net.env(credentials.as_deref()) {
        // SAFETY: still single-threaded here (the runtime starts after this).
        unsafe {
            match value {
                Some(v) => std::env::set_var(name, v),
                None => std::env::remove_var(name),
            }
        }
    }
}

/// What the network settings mean for Telegram's library: `Direct`, an HTTP proxy, or
/// `Blocked` (a broken setting, an `https` proxy `TDLib` cannot speak to, or a policy that
/// requires a proxy while none applies): then no client is started.
#[cfg(unix)]
fn telegram_proxy(options: &BTreeMap<String, String>) -> whinchat_backend_telegram::ProxyPolicy {
    use whinchat_backend_telegram::{ProxyPolicy, Secret};
    use whinchat_tls::netconf::{NetConf, PROXY_SECRET_KEY};
    let credentials = whinchat_protocol::secrets::Entry::open(PROXY_SECRET_KEY)
        .and_then(|e| e.get().ok().flatten())
        .map(whinchat_protocol::secrets::SecretValue::into_string);
    let env = |name: &str| std::env::var(name).ok();
    match NetConf::from_options(options).transport_proxy(credentials.as_deref(), &env) {
        Ok(None) => ProxyPolicy::Direct,
        Ok(Some(target)) => match target.host_port() {
            Some((host, port)) => ProxyPolicy::Http {
                host,
                port,
                credentials: target.credentials.map(|(u, p)| (u, Secret::new(p))),
            },
            None => ProxyPolicy::Blocked,
        },
        Err(_) => ProxyPolicy::Blocked,
    }
}

/// Gives the backends the secret store of this process: the broker client on
/// the channel the supervisor passed, or none (they keep secrets in memory).
#[cfg(unix)]
fn install_secret_store(fd: Option<i32>) {
    let store = fd.and_then(|fd| {
        // SAFETY: the supervisor gave this process the descriptor for this one
        // purpose (`--secret-fd`); nothing else uses it, and it is taken over
        // once.
        match unsafe { whinchat_ipc::fd::stream_from_inherited_fd(fd) } {
            Ok(stream) => {
                let client: std::sync::Arc<dyn whinchat_protocol::secrets::SecretStore> =
                    std::sync::Arc::new(whinchat_ipc::secrets::BrokerClient::new(stream));
                Some(client)
            }
            Err(e) => {
                eprintln!("whinchat-host: bad secret descriptor ({:?})", e.kind());
                None
            }
        }
    });
    whinchat_protocol::secrets::install(store);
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
fn serve(
    factory: Box<dyn BackendFactory>,
    args: &Args,
    fd: i32,
    report: whinchat_sandbox::SandboxReport,
) -> ExitCode {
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
            sandbox: report,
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
    fn the_secret_channel_is_a_descriptor_of_its_own() {
        let a = args("--backend talk --profile p --fd 5 --secret-fd 6").unwrap();
        assert_eq!(a.secret_fd, Some(6));
        assert_eq!(args("--backend talk --fd 5").unwrap().secret_fd, None);
        assert!(args("--backend talk --profile p --fd 5 --secret-fd 5").is_err());
        assert!(args("--backend talk --profile p --fd 5 --secret-fd 1").is_err());
        assert!(args("--backend talk --profile p --fd 5 --secret-fd x").is_err());
        let r = args("--backend talk --profile p --remove-profile --secret-fd 4").unwrap();
        assert_eq!((r.mode, r.secret_fd), (Mode::RemoveProfile, Some(4)));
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
    fn telegram_gets_the_proxy_of_the_settings_and_never_a_silent_direct_connection() {
        use whinchat_backend_telegram::ProxyPolicy;
        let opts = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        assert!(matches!(
            telegram_proxy(&opts(&[("proxy", "direct")])),
            ProxyPolicy::Direct
        ));
        match telegram_proxy(&opts(&[("proxy", "http://proxy.example.invalid:3128")])) {
            ProxyPolicy::Http {
                host,
                port,
                credentials,
            } => {
                assert_eq!((host.as_str(), port), ("proxy.example.invalid", 3128));
                assert!(credentials.is_none());
            }
            other => panic!("expected an HTTP proxy, got {other:?}"),
        }
        // An IPv6 address goes to the library without its brackets.
        match telegram_proxy(&opts(&[("proxy", "http://[::1]:3128")])) {
            ProxyPolicy::Http { host, port, .. } => {
                assert_eq!((host.as_str(), port), ("::1", 3128));
            }
            other => panic!("expected an HTTP proxy, got {other:?}"),
        }
        // TDLib cannot speak TLS to its proxy; a policy that needs a proxy cannot be met
        // by "direct"; a broken setting blocks.
        for o in [
            opts(&[("proxy", "https://proxy.example.invalid:3128")]),
            opts(&[("proxy", "direct"), ("require_proxy", "true")]),
            opts(&[("proxy", "not a url")]),
        ] {
            assert!(matches!(telegram_proxy(&o), ProxyPolicy::Blocked), "{o:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_network_options_reach_the_connections_a_host_makes_itself() {
        // (The proxy stays at its default, so no variable of the environment is touched.)
        let opts = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        apply_network_settings(&opts(&[
            ("require_proxy", "true"),
            ("deny_hosts", "hpb.example.invalid,*.zone.example.invalid"),
        ]));
        assert!(whinchat_tls::route::process().0.require_proxy);
        assert!(whinchat_tls::route::host_denied("hpb.example.invalid"));
        assert!(whinchat_tls::route::host_denied("a.zone.example.invalid"));
        assert!(!whinchat_tls::route::host_denied("zone.example.invalid"));
        // A host that starts without them has none.
        apply_network_settings(&opts(&[]));
        assert!(!whinchat_tls::route::process().0.require_proxy);
        assert!(!whinchat_tls::route::host_denied("hpb.example.invalid"));
    }

    #[test]
    fn the_registry_knows_its_backends() {
        assert_eq!(registry("corp").unwrap().id(), "corp");
        assert_eq!(registry("talk").unwrap().id(), "talk");
        assert_eq!(registry("matrix").unwrap().id(), "matrix");
        assert_eq!(registry("telegram").unwrap().id(), "telegram");
        assert_eq!(registry("teamserver").unwrap().id(), "teamserver");
        assert!(registry("nope").is_none());
    }
}
