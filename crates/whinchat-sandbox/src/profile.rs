use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use crate::{Mode, SandboxError, SandboxReport};

/// What a profile lets the process do on the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetPolicy {
    /// No TCP connect and no TCP bind at all.
    None,
    /// TCP connect to these ports only (Landlock filters ports, not hosts: the
    /// host list is the guard's job); no TCP bind.
    ConnectPorts(Vec<u16>),
}

/// Which system call allow-list a profile uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyscallSet {
    /// The workload of a backend host (tokio, rustls; its secrets come from the interface), by
    /// backend id; unknown ids get the common list.
    Host(String),
    /// Reading and writing two pipes and computing: the decoder.
    Decoder,
    /// The media process: the decoder's pipes plus waiting for input with a timeout (`poll`)
    /// and the clock. No socket of any kind: its packets travel over the pipe and the
    /// interface owns every socket (`docs/calls-architecture.md`).
    Media,
    /// The plugin host: the decoder's pipes plus what a WebAssembly JIT needs
    /// (executable mappings, signal handlers for traps, a timer thread). Still no
    /// file, no socket, no new process.
    PluginHost,
    /// The translation worker, which starts one third-party engine program. Not an
    /// allow-list (the engine is code nobody here could trace): a deny-list of everything
    /// that reaches beyond the process (sockets, tracing, mounting, new privileges,
    /// namespaces, kernel interfaces). Files and programs are Landlock's job: only the
    /// model folder is readable, only the engine (and its dynamic loader) can be executed.
    Translator,
    /// The engine program the worker starts: the worker's list plus every way to signal
    /// another process (the worker, which only has to end its own child, keeps `kill`).
    TranslatorEngine,
}

/// What the profile of a host needs to know about its start.
#[derive(Clone, Debug, Default)]
pub struct HostSetup {
    /// The backend id (`corp`, `talk`, ...).
    pub backend: String,
    /// The server address the person typed (option `server`), if any.
    pub server: Option<String>,
    /// Further ports the backend may connect to (a stored profile's server).
    pub extra_ports: Vec<u16>,
    /// The profile this host serves. Empty is the corporate backend's first account,
    /// whose data lies in the base folder itself; the other backends have no
    /// such account (their one-shot listing uses `list_profiles`).
    pub profile: String,
    /// Files and folders (absolute, existing) the supervisor allows in
    /// addition: for the first account, which cannot get its base folder.
    pub extra_rw: Vec<PathBuf>,
    /// The one-shot listing of profiles: may list the names in the folder that holds
    /// them (`profiles/`, or `<backend>/` for Talk, Matrix and Telegram), and gets no
    /// other right.
    pub list_profiles: bool,
}

/// Everything a process allows itself.
#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    /// Directories with read and write access (the account's own).
    pub rw_dirs: Vec<PathBuf>,
    /// Read-only files and directories (system libraries, CA store, ...).
    pub ro_paths: Vec<PathBuf>,
    /// Single files with read and write access (`/dev/null`).
    pub rw_files: Vec<PathBuf>,
    /// Folders whose entries may be listed (names only, no file is readable).
    pub list_dirs: Vec<PathBuf>,
    /// Unix sockets the process may connect to (a local resolver; never the session bus).
    pub unix_sockets: Vec<PathBuf>,
    /// Programs that may be executed (Landlock `Execute`; everything else cannot be).
    pub exec_paths: Vec<PathBuf>,
    pub net: NetPolicy,
    /// Abstract unix sockets of other processes are out of reach.
    pub scope_abstract_unix: bool,
    pub syscalls: SyscallSet,
    /// `RLIMIT_NOFILE`, soft and hard.
    pub max_open_files: u64,
    /// `RLIMIT_AS`, soft only: a generous cap that keeps a runaway allocation
    /// from taking the machine; the filter denies raising it.
    pub address_space: u64,
}

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

const SYSTEM_READ: &[&str] = &[
    "/usr",
    "/lib",
    "/lib64",
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/pki",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/host.conf",
    "/etc/gai.conf",
    "/etc/localtime",
    "/etc/ld.so.cache",
    "/etc/machine-id",
    "/var/lib/dbus/machine-id",
    "/run/systemd/resolve",
    "/proc/self",
    "/sys/devices/system/cpu",
    "/sys/fs/cgroup",
    "/dev/urandom",
    "/dev/random",
];

/// Where `NSS` may keep a local resolver's socket (systemd-resolved).
const SYSTEM_SOCKETS: &[&str] = &["/run/systemd/resolve/io.systemd.Resolve"];

impl Profile {
    /// The profile of the host of `setup.backend`: the account's own folders
    /// (`<XDG dir>/whinchat` for config, data, cache, state and runtime, which
    /// the function creates with mode 0700), the system's read-only files, the
    /// local resolver's socket (not the session bus: the host gets its secrets
    /// from the interface), and TCP to 443, the port of the server the person
    /// named and the ports of a configured proxy.
    ///
    /// # Errors
    /// A folder cannot be created.
    pub fn for_host(setup: &HostSetup, env: Env) -> io::Result<Self> {
        let home = env("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        let (mut rw_dirs, mut rw_files, mut list_dirs) = (Vec::new(), Vec::new(), Vec::new());
        for (var, below_home) in [
            ("XDG_CONFIG_HOME", ".config"),
            ("XDG_DATA_HOME", ".local/share"),
            ("XDG_CACHE_HOME", ".cache"),
            ("XDG_STATE_HOME", ".local/state"),
            ("XDG_RUNTIME_DIR", ""),
        ] {
            let base = env(var)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    (!below_home.is_empty())
                        .then(|| home.as_ref().map(|h| h.join(below_home)))
                        .flatten()
                });
            if let Some(base) = base.filter(|b| b.is_absolute()) {
                let dir = base.join("whinchat");
                private_dir(&dir)?;
                own_folders(&dir, setup, &mut rw_dirs, &mut rw_files, &mut list_dirs)?;
            }
        }
        rw_files.push(PathBuf::from("/dev/null"));
        for extra in setup.extra_rw.iter().filter(|p| p.is_absolute()) {
            if extra.is_dir() {
                rw_dirs.push(extra.clone());
            } else {
                rw_files.push(extra.clone());
            }
        }
        let mut ports = vec![443, 53];
        ports.extend(setup.server.as_deref().and_then(port_of_url));
        ports.extend(&setup.extra_ports);
        for var in [
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
        ] {
            ports.extend(env(var).and_then(|v| port_of_url(&v.to_string_lossy())));
        }
        ports.sort_unstable();
        ports.dedup();

        // Only the local resolver's socket. Not the session bus (its Secret
        // Service would give a compromised host every secret of the user's
        // keyring, and other services a way out of the sandbox).
        let unix_sockets: Vec<PathBuf> = SYSTEM_SOCKETS.iter().map(PathBuf::from).collect();

        Ok(Self {
            name: setup.backend.clone(),
            rw_dirs,
            ro_paths: SYSTEM_READ.iter().map(PathBuf::from).collect(),
            rw_files,
            list_dirs,
            unix_sockets,
            exec_paths: Vec::new(),
            net: NetPolicy::ConnectPorts(ports),
            scope_abstract_unix: true,
            syscalls: SyscallSet::Host(setup.backend.clone()),
            max_open_files: 4096,
            address_space: 16 << 30,
        })
    }

    /// The decoder: no file, no socket, no network. It only reads its standard
    /// input and writes its standard output, which it already holds.
    #[must_use]
    pub fn decoder() -> Self {
        Self {
            name: "decoder".into(),
            rw_dirs: Vec::new(),
            ro_paths: Vec::new(),
            rw_files: Vec::new(),
            list_dirs: Vec::new(),
            unix_sockets: Vec::new(),
            exec_paths: Vec::new(),
            net: NetPolicy::None,
            scope_abstract_unix: true,
            syscalls: SyscallSet::Decoder,
            max_open_files: 16,
            // The decoded picture is at most 256 MiB, the request 32 MiB (twice while it is
            // read), the thumbnail steps a few hundred MiB more; the rest is code and stacks.
            address_space: 1 << 30,
        }
    }

    /// The media process (`whinchat-media`, voice and video calls): like the decoder it has no
    /// file, no socket, no network and no new process; it reads commands and media frames on
    /// standard input and writes events and frames on standard output. The address-space cap
    /// leaves room for a few video frames and an encoder.
    #[must_use]
    pub fn media() -> Self {
        Self {
            name: "media".into(),
            syscalls: SyscallSet::Media,
            max_open_files: 16,
            address_space: 2 << 30,
            ..Self::decoder()
        }
    }

    /// The plugin host (`whinchat-plugin-host`): no file (the module arrives on the
    /// pipe), no socket, no network, no new process; its `http_get` is a request
    /// over the pipe that the interface answers. The address-space cap leaves room
    /// for the compiler and the instance (16 MiB of linear memory).
    #[must_use]
    pub fn plugin_host() -> Self {
        Self {
            name: "plugin-host".into(),
            syscalls: SyscallSet::PluginHost,
            address_space: 4 << 30,
            ..Self::decoder()
        }
    }

    /// The translation worker: reads the models folder (read-only, nothing else of the user's
    /// data), the system's libraries, and may execute exactly the engine program and the
    /// dynamic loader it needs; no write anywhere (`/dev/null` excepted), no network (no TCP
    /// at all; the filter also refuses every socket), no other program.
    #[must_use]
    pub fn translator(models: &Path, engine: &Path) -> Self {
        let mut exec = vec![engine.to_path_buf()];
        // The dynamic loader is opened with the right to execute when the engine starts.
        for loader in [
            "/lib64/ld-linux-x86-64.so.2",
            "/lib/ld-linux-aarch64.so.1",
            "/lib/ld-linux.so.2",
            "/lib/ld-musl-x86_64.so.1",
            "/lib/ld-musl-aarch64.so.1",
        ] {
            if let Ok(real) = std::fs::canonicalize(loader) {
                exec.push(real);
            }
        }
        let mut ro: Vec<PathBuf> = [
            "/usr",
            "/lib",
            "/lib64",
            "/etc/ld.so.cache",
            "/proc/self",
            "/sys/devices/system/cpu",
            "/dev/urandom",
            "/dev/random",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        ro.push(models.to_path_buf());
        Self {
            name: "translator".into(),
            ro_paths: ro,
            rw_files: vec![PathBuf::from("/dev/null")],
            exec_paths: exec,
            syscalls: SyscallSet::Translator,
            max_open_files: 64,
            // Marian reserves its workspace and maps the model: generous, but a cap.
            address_space: 8 << 30,
            ..Self::decoder()
        }
    }

    /// Applies the profile to this process, in the mode the environment asks
    /// for ([`crate::mode_from_env`]). Call it before the process starts a
    /// second thread and before it reads anything untrusted.
    ///
    /// # Errors
    /// [`SandboxError`] when the system cannot enforce what the mode demands.
    pub fn apply(&self) -> Result<SandboxReport, SandboxError> {
        self.apply_in(crate::mode_from_env())
    }

    /// [`Self::apply`] in an explicit mode.
    ///
    /// # Errors
    /// See [`Self::apply`].
    pub fn apply_in(&self, mode: Mode) -> Result<SandboxReport, SandboxError> {
        #[cfg(target_os = "linux")]
        {
            crate::linux::apply(self, mode)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = mode;
            Ok(SandboxReport::none(&self.name))
        }
    }
}

/// The backends whose profiles each have a folder of their own below the
/// backend's folder (`<dir>/<backend>/<profile>`), not below `profiles/`.
pub const PER_PROFILE_BACKENDS: [&str; 4] = ["talk", "matrix", "telegram", "teamserver"];

/// Top-level entries of the app's folder that belong to other accounts or to the
/// interface: the corporate backend's first account never gets them (the folders of
/// the other backends and of the other corporate accounts, the interface's own
/// settings, cache and drafts). A copy of an old layout (`<backend>.pre-migration-<n>`)
/// is out too (see `whinchat_protocol::layout`). The test `core::tests::sandboxlist` of
/// `whinchat-gui` checks this list against every file name the interface uses.
const NOT_THE_FIRST_ACCOUNTS: &[&str] = &[
    "profiles",
    "talk",
    "matrix",
    "telegram",
    "teamserver",
    "cache",
    "drafts.bin",
    "scheduled.bin",
    "scheduled",
    "rules.json",
    "rules.json.rejected",
    "plugins",
    "plugin-state",
    "models",
    "ai.json",
    "ai-models.json",
    "contacts.bin",
    "quick.bin",
    "pgp-keys.bin",
    "mls-state.bin",
    "privacy.json",
    "link-previews.json",
    "crash-reports.json",
    "crash-reports",
    "running.marker",
    "netconf.json",
    "trust",
    "gui.json",
    "gui-accounts.json",
    "traffic.jsonl",
    "settings-backup.json",
    "update-state.json",
    "rotate-keys-on-next-start",
    "devices.json",
    "mentions-seen.json",
    // The lock of the running interface: a host that took it would keep the program from starting.
    ".instance.lock",
];

fn not_for_the_first_account(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return true;
    };
    // A half-written file (`<name>.<pid>-<n>.tmp`): this host cannot create top-level
    // entries, so it is the interface's, and the rename would hand over the real file.
    if Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tmp"))
    {
        return true;
    }
    // A set-aside copy of a file belongs to the same owner.
    let mut base = name;
    while let Some(rest) = [".unreadable", ".rejected", ".bak", ".new"]
        .iter()
        .find_map(|s| base.strip_suffix(s))
        // `<name>.unreadable-2`, `<name>.rejected-2`, ...: the further copies of a file set aside.
        .or_else(|| {
            [".unreadable-", ".rejected-"].iter().find_map(|s| {
                base.rsplit_once(s)
                    .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    .map(|(b, _)| b)
            })
        })
    {
        base = rest;
    }
    // What Qt writes into the app folders by itself (`<cache>/whinchat/qmlcache`, compiled
    // code the interface loads again; the pipeline and shader caches; `QtWebEngine`).
    let lower = name.to_ascii_lowercase();
    NOT_THE_FIRST_ACCOUNTS.contains(&base)
        || NOT_THE_FIRST_ACCOUNTS.contains(&name)
        || lower.starts_with("qt")
        || lower.starts_with("qml")
        || name.contains(".pre-migration-")
        || name.starts_with(".layout")
}

/// What of the app's folder `dir` (`<XDG dir>/whinchat`) this host may use.
///
/// A profile of Talk, Matrix or Telegram lives in `dir/<backend>/<profile>`: its
/// host gets that one folder, no other profile's and not the backend's folder.
/// A profile of the corporate backend lives in `dir/profiles/<name>`, the same
/// way. Landlock rules add up and cannot exclude a subfolder, so a rule on a
/// folder that holds other profiles' folders would give all of them.
///
/// Only the corporate backend has a first account (empty profile name), whose
/// data lies in `dir` itself, next to the folders of everything else. Its host
/// gets the entries that exist in `dir` now except those of
/// [`NOT_THE_FIRST_ACCOUNTS`], not `dir` itself, so it cannot read or write another
/// account. The price: it cannot create new top-level entries (the supervisor lists
/// those with `--allow-rw`; see `docs/sandbox.md`). The one-shot listing of profiles
/// gets no write right at all, only the names in the folder that holds the profiles.
fn own_folders(
    dir: &Path,
    setup: &HostSetup,
    rw_dirs: &mut Vec<PathBuf>,
    rw_files: &mut Vec<PathBuf>,
    list_dirs: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let per_profile = PER_PROFILE_BACKENDS.contains(&setup.backend.as_str());
    if setup.list_profiles {
        let folder = if per_profile {
            dir.join(&setup.backend)
        } else {
            dir.join("profiles")
        };
        if folder.is_dir() {
            list_dirs.push(folder);
        }
        return Ok(());
    }
    if !setup.profile.is_empty() {
        // The name becomes a folder name: nothing else than a plain name.
        if !setup
            .profile
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a profile name",
            ));
        }
        let own = if per_profile {
            dir.join(&setup.backend).join(&setup.profile)
        } else {
            dir.join("profiles").join(&setup.profile)
        };
        private_dir(&own)?;
        rw_dirs.push(own);
        return Ok(());
    }
    if per_profile {
        // These backends have no first account: nothing to give.
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)?.flatten() {
        if not_for_the_first_account(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        // A link would lead out of `dir` (and Landlock follows it).
        match entry.file_type() {
            Ok(t) if t.is_dir() => rw_dirs.push(path),
            Ok(t) if t.is_file() => rw_files.push(path),
            _ => {}
        }
    }
    Ok(())
}

fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// The port of a server or proxy address as a person types it: with or without
/// a scheme, with a user part or an IPv6 literal. `None` when the address has
/// no port and no known default.
#[must_use]
pub fn port_of_url(s: &str) -> Option<u16> {
    let s = s.trim();
    let (scheme, rest) = s.split_once("://").map_or(("https", s), |(a, b)| (a, b));
    let authority = rest.split(['/', '?', '#']).next()?;
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let port = if let Some(v6) = hostport.strip_prefix('[') {
        v6.split_once("]:").map(|(_, p)| p)
    } else {
        hostport.rsplit_once(':').map(|(_, p)| p)
    };
    match port {
        Some(p) => p.parse().ok().filter(|p| *p != 0),
        None => match scheme.to_ascii_lowercase().as_str() {
            "https" | "wss" => Some(443),
            "http" | "ws" => Some(80),
            "socks5" | "socks5h" | "socks4" | "socks4a" | "socks" => Some(1080),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_of_addresses() {
        assert_eq!(port_of_url("https://cloud.example.invalid"), Some(443));
        assert_eq!(port_of_url("cloud.example.invalid"), Some(443));
        assert_eq!(port_of_url("cloud.example.invalid:8443/nc"), Some(8443));
        assert_eq!(port_of_url("http://10.0.0.1"), Some(80));
        assert_eq!(port_of_url("http://u:p@proxy.invalid:3128"), Some(3128));
        assert_eq!(port_of_url("https://[::1]:9443/x"), Some(9443));
        assert_eq!(port_of_url("https://[::1]/x"), Some(443));
        assert_eq!(port_of_url("socks5://127.0.0.1"), Some(1080));
        assert_eq!(port_of_url("ftp://x"), None);
        assert_eq!(port_of_url("host:0"), None);
        assert_eq!(port_of_url("host:99999"), None);
        assert_eq!(port_of_url(""), Some(443));
    }

    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let v: Vec<(String, String)> = vars
            .iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect();
        move |k| {
            v.iter()
                .find(|(a, _)| a == k)
                .map(|(_, b)| OsString::from(b))
        }
    }

    /// A proxy set in Whinchat (not in the environment) reaches the profile through
    /// `extra_ports`. The ports are plain Landlock net rules (ABI 4 and later), so this
    /// does not depend on anything newer than the CI kernel has.
    #[test]
    fn a_proxy_port_from_the_settings_is_allowed_without_any_environment() {
        let env = env_of(&[]);
        let p = Profile::for_host(
            &HostSetup {
                backend: "matrix".into(),
                server: Some("https://matrix.example.invalid".into()),
                extra_ports: vec![3128],
                profile: "acc1".into(),
                ..HostSetup::default()
            },
            &env,
        )
        .unwrap();
        assert_eq!(p.net, NetPolicy::ConnectPorts(vec![53, 443, 3128]));
        // Without the setting the port is not there.
        let q = Profile::for_host(
            &HostSetup {
                backend: "matrix".into(),
                server: Some("https://matrix.example.invalid".into()),
                profile: "acc1".into(),
                ..HostSetup::default()
            },
            &env,
        )
        .unwrap();
        assert_eq!(q.net, NetPolicy::ConnectPorts(vec![53, 443]));
    }

    #[test]
    fn host_profile_collects_the_accounts_own_folders_and_ports() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-profile-{}", std::process::id()));
        let t = tmp.to_str().unwrap();
        let dirs = ["c", "d", "k", "s"].map(|d| format!("{t}/{d}"));
        let env = env_of(&[
            ("XDG_CONFIG_HOME", &dirs[0]),
            ("XDG_DATA_HOME", &dirs[1]),
            ("XDG_CACHE_HOME", &dirs[2]),
            ("XDG_STATE_HOME", &dirs[3]),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/7/bus"),
            ("https_proxy", "http://proxy.invalid:3128"),
        ]);
        let p = Profile::for_host(
            &HostSetup {
                backend: "corp".into(),
                server: Some("https://cloud.example.invalid:8443".into()),
                extra_ports: vec![9000],
                profile: "acc1".into(),
                ..HostSetup::default()
            },
            &env,
        )
        .unwrap();
        assert_eq!(p.rw_dirs.len(), 4);
        assert!(
            p.rw_dirs
                .iter()
                .all(|d| d.ends_with("whinchat/profiles/acc1") && d.is_dir()),
            "{:?}",
            p.rw_dirs
        );
        assert_eq!(
            p.net,
            NetPolicy::ConnectPorts(vec![53, 443, 3128, 8443, 9000])
        );
        // The session bus is not on the list, whatever the environment says.
        assert!(
            p.unix_sockets
                .iter()
                .all(|s| !s.to_string_lossy().contains("/bus")),
            "{:?}",
            p.unix_sockets
        );
        assert_eq!(p.unix_sockets, [PathBuf::from(SYSTEM_SOCKETS[0])]);
        assert!(p.scope_abstract_unix);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_first_account_never_gets_the_folder_of_the_others() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let base = tmp.join("whinchat");
        std::fs::create_dir_all(base.join("profiles/other")).unwrap();
        std::fs::create_dir_all(base.join("cache-dir")).unwrap();
        std::fs::write(base.join("config.json"), "{}").unwrap();
        // What belongs to other backends and to the interface, and the copies of an
        // old layout, stay out of the first account's reach.
        for d in [
            "talk/p",
            "matrix/p",
            "telegram/p",
            "cache",
            "talk.pre-migration-1",
            ".layout-x",
        ] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        for f in [
            "drafts.bin",
            "gui.json",
            "traffic.jsonl",
            "scheduled.bin",
            "rules.json",
            "contacts.bin",
            "quick.bin",
            "pgp-keys.bin",
            "privacy.json",
            "link-previews.json",
            "crash-reports.json",
            "netconf.json",
            "running.marker",
            "pgp-keys.bin.unreadable",
            "contacts.bin.tmp",
            "gui-accounts.json.unreadable-2",
            "rules.json.rejected-2",
            ".instance.lock",
            "mls-state.bin",
            "mls-state.bin.unreadable",
        ] {
            std::fs::write(base.join(f), "x").unwrap();
        }
        for d in ["scheduled", "crash-reports", "trust"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let env = env_of(&[("XDG_DATA_HOME", tmp.to_str().unwrap())]);
        let setup = HostSetup {
            backend: "corp".into(),
            profile: String::new(),
            ..HostSetup::default()
        };
        let p = Profile::for_host(&setup, &env).unwrap();
        assert!(!p.rw_dirs.contains(&base), "{:?}", p.rw_dirs);
        assert!(p.rw_dirs.contains(&base.join("cache-dir")));
        assert!(p.rw_files.contains(&base.join("config.json")));
        for name in [
            "talk",
            "matrix",
            "telegram",
            "cache",
            "talk.pre-migration-1",
            ".layout-x",
        ] {
            assert!(!p.rw_dirs.contains(&base.join(name)), "{name}");
        }
        for name in [
            "drafts.bin",
            "gui.json",
            "traffic.jsonl",
            "scheduled.bin",
            "rules.json",
            "contacts.bin",
            "quick.bin",
            "pgp-keys.bin",
            "privacy.json",
            "link-previews.json",
            "crash-reports.json",
            "netconf.json",
            "running.marker",
            "pgp-keys.bin.unreadable",
            "contacts.bin.tmp",
            "gui-accounts.json.unreadable-2",
            "rules.json.rejected-2",
            ".instance.lock",
            "mls-state.bin",
            "mls-state.bin.unreadable",
        ] {
            assert!(!p.rw_files.contains(&base.join(name)), "{name}");
        }
        for name in ["scheduled", "crash-reports", "trust"] {
            assert!(!p.rw_dirs.contains(&base.join(name)), "{name}");
        }
        assert!(
            ![&p.rw_dirs, &p.rw_files]
                .iter()
                .flat_map(|v| v.iter())
                .any(|x| x.starts_with(base.join("profiles"))),
            "{p:?}"
        );
        // The supervisor's explicit list is added.
        let with = HostSetup {
            extra_rw: vec![base.join("cache-dir")],
            ..setup.clone()
        };
        assert!(Profile::for_host(&with, &env).unwrap().rw_dirs.len() >= 2);
        // A named profile gets its own folder below `profiles/` and nothing else.
        let named = HostSetup {
            profile: "mine".into(),
            ..setup
        };
        let p = Profile::for_host(&named, &env).unwrap();
        assert_eq!(p.rw_dirs, [base.join("profiles/mine")]);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_profile_of_the_file_backends_gets_its_own_folder_and_no_sibling() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let t = tmp.to_str().unwrap();
        let bases = ["c", "d", "k", "s"].map(|d| format!("{t}/{d}"));
        let env = env_of(&[
            ("XDG_CONFIG_HOME", &bases[0]),
            ("XDG_DATA_HOME", &bases[1]),
            ("XDG_CACHE_HOME", &bases[2]),
            ("XDG_STATE_HOME", &bases[3]),
        ]);
        for backend in PER_PROFILE_BACKENDS {
            // The folders of two profiles of the same backend, one of them with data.
            for b in &bases {
                let app = Path::new(b).join("whinchat").join(backend);
                std::fs::create_dir_all(app.join("other")).unwrap();
                std::fs::write(app.join("other/secret"), "x").unwrap();
                std::fs::write(app.join("old-style.json"), "x").unwrap();
            }
            let setup = HostSetup {
                backend: backend.into(),
                profile: "mine".into(),
                ..HostSetup::default()
            };
            let p = Profile::for_host(&setup, &env).unwrap();
            let want: Vec<PathBuf> = bases
                .iter()
                .map(|b| Path::new(b).join("whinchat").join(backend).join("mine"))
                .collect();
            assert_eq!(p.rw_dirs, want, "{backend}");
            assert!(p.rw_dirs.iter().all(|d| d.is_dir()), "{backend}");
            assert!(p.rw_files.iter().all(|f| f == Path::new("/dev/null")));
            assert!(p.list_dirs.is_empty());
            // Neither the backend's folder nor the shared `profiles/` is given, so
            // no sibling's folder is reachable.
            for d in &p.rw_dirs {
                assert!(!d.ends_with(backend), "{d:?}");
                assert!(!d.starts_with(d.parent().unwrap().join("other")));
            }
            assert!(
                !p.rw_dirs
                    .iter()
                    .any(|d| d.components().any(|c| c.as_os_str() == "profiles")),
                "{backend}: no profiles/ folder"
            );
        }
        // A corporate profile stays below `profiles/`.
        let corp = HostSetup {
            backend: "corp".into(),
            profile: "mine".into(),
            ..HostSetup::default()
        };
        let p = Profile::for_host(&corp, &env).unwrap();
        assert!(
            p.rw_dirs
                .iter()
                .all(|d| d.ends_with("whinchat/profiles/mine"))
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_file_backends_have_no_first_account() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-nofirst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let base = tmp.join("whinchat");
        std::fs::create_dir_all(base.join("talk/p")).unwrap();
        std::fs::write(base.join("top.txt"), "x").unwrap();
        let env = env_of(&[("XDG_DATA_HOME", tmp.to_str().unwrap())]);
        for backend in PER_PROFILE_BACKENDS {
            let setup = HostSetup {
                backend: backend.into(),
                ..HostSetup::default()
            };
            let p = Profile::for_host(&setup, &env).unwrap();
            assert!(p.rw_dirs.is_empty(), "{backend}: {:?}", p.rw_dirs);
            assert_eq!(p.rw_files, [PathBuf::from("/dev/null")], "{backend}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_one_shot_listing_may_list_names_and_nothing_else() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let base = tmp.join("whinchat");
        for d in ["profiles/a", "talk/p", "matrix", "telegram"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("config.toml"), "x").unwrap();
        let env = env_of(&[("XDG_DATA_HOME", tmp.to_str().unwrap())]);
        for (backend, folder) in [
            ("corp", "profiles"),
            ("talk", "talk"),
            ("matrix", "matrix"),
            ("telegram", "telegram"),
        ] {
            let setup = HostSetup {
                backend: backend.into(),
                list_profiles: true,
                ..HostSetup::default()
            };
            let p = Profile::for_host(&setup, &env).unwrap();
            assert_eq!(p.list_dirs, [base.join(folder)], "{backend}");
            assert!(p.rw_dirs.is_empty(), "{backend}: {:?}", p.rw_dirs);
            assert_eq!(p.rw_files, [PathBuf::from("/dev/null")], "{backend}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_profile_name_that_is_a_path_is_refused() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-badname-{}", std::process::id()));
        let env = env_of(&[("XDG_DATA_HOME", tmp.to_str().unwrap())]);
        for backend in ["corp", "talk"] {
            for bad in ["../x", "a/b", "a.b", "a b", "\0"] {
                let setup = HostSetup {
                    backend: backend.into(),
                    profile: bad.into(),
                    ..HostSetup::default()
                };
                assert!(Profile::for_host(&setup, &env).is_err(), "{backend} {bad}");
            }
        }
        assert!(!tmp.join("x").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_abstract_bus_address_changes_nothing() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-abs-{}", std::process::id()));
        let env = env_of(&[
            ("XDG_DATA_HOME", tmp.to_str().unwrap()),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:abstract=/tmp/dbus-x"),
        ]);
        let p = Profile::for_host(
            &HostSetup {
                backend: "corp".into(),
                ..HostSetup::default()
            },
            &env,
        )
        .unwrap();
        // The abstract scope is always on: no abstract socket of another process.
        assert!(p.scope_abstract_unix);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_plugin_host_has_no_rights_at_all() {
        let d = Profile::plugin_host();
        assert!(d.rw_dirs.is_empty() && d.ro_paths.is_empty() && d.unix_sockets.is_empty());
        assert!(d.rw_files.is_empty() && d.list_dirs.is_empty());
        assert_eq!(d.net, NetPolicy::None);
        assert_eq!(d.syscalls, SyscallSet::PluginHost);
    }

    #[test]
    fn the_media_process_has_no_file_socket_or_network_right() {
        let m = Profile::media();
        assert_eq!(m.name, "media");
        assert!(m.rw_dirs.is_empty() && m.ro_paths.is_empty() && m.unix_sockets.is_empty());
        assert!(m.rw_files.is_empty() && m.list_dirs.is_empty() && m.exec_paths.is_empty());
        assert_eq!(m.net, NetPolicy::None);
        assert!(m.scope_abstract_unix);
        assert_eq!(m.syscalls, SyscallSet::Media);
    }

    #[test]
    fn the_decoder_has_no_rights_at_all() {
        let d = Profile::decoder();
        assert!(d.rw_dirs.is_empty() && d.ro_paths.is_empty() && d.unix_sockets.is_empty());
        assert_eq!(d.net, NetPolicy::None);
    }
}
