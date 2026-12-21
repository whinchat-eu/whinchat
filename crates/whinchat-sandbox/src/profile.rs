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
    /// The plugin host: the decoder's pipes plus what a WebAssembly JIT needs
    /// (executable mappings, signal handlers for traps, a timer thread). Still no
    /// file, no socket, no new process.
    PluginHost,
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
    /// The profile this host serves; empty is the first account, whose data
    /// lies in the base folder itself.
    pub profile: String,
    /// Files and folders (absolute, existing) the supervisor allows in
    /// addition: for the first account, which cannot get its base folder.
    pub extra_rw: Vec<PathBuf>,
    /// The one-shot listing of profiles: may list the names in `profiles/`.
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
            net: NetPolicy::None,
            scope_abstract_unix: true,
            syscalls: SyscallSet::Decoder,
            max_open_files: 16,
            address_space: 2 << 30,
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

/// What of the app's folder `dir` (`<XDG dir>/whinchat`) this host may use.
///
/// A named profile lives in `dir/profiles/<name>`; the first account's data
/// lies in `dir` itself, next to the `profiles/` folder of all others.
/// Landlock rules add up and cannot exclude a subfolder, so the first account
/// gets the entries that exist in `dir` now, except `profiles`, and not `dir`
/// itself: it cannot read or write another account. The price: it cannot
/// create new top-level entries (the supervisor lists those with
/// `--allow-rw`; see `docs/sandbox.md`).
fn own_folders(
    dir: &Path,
    setup: &HostSetup,
    rw_dirs: &mut Vec<PathBuf>,
    rw_files: &mut Vec<PathBuf>,
    list_dirs: &mut Vec<PathBuf>,
) -> io::Result<()> {
    if setup.list_profiles {
        let profiles = dir.join("profiles");
        if profiles.is_dir() {
            list_dirs.push(profiles);
        }
    }
    if !setup.profile.is_empty() {
        let own = dir.join("profiles").join(&setup.profile);
        private_dir(&own)?;
        rw_dirs.push(own);
        // Talk, Matrix and Telegram keep one small file per profile in a shared
        // folder of their own (`talk`, `matrix`, `telegram`); Matrix's data folder
        // (the SDK's encrypted store, one folder per profile) is the same name
        // below the data dir. Telegram's database lies in the profile's own folder.
        if matches!(setup.backend.as_str(), "talk" | "matrix" | "telegram") {
            let shared = dir.join(&setup.backend);
            private_dir(&shared)?;
            rw_dirs.push(shared);
        }
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)?.flatten() {
        if entry.file_name() == "profiles" {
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
    fn telegram_gets_its_profile_folder_and_its_shared_folder_only() {
        let tmp = std::env::temp_dir().join(format!("whinchat-sbx-tg-{}", std::process::id()));
        let env = env_of(&[("XDG_DATA_HOME", tmp.to_str().unwrap())]);
        let base = tmp.join("whinchat");
        let setup = |backend: &str| HostSetup {
            backend: backend.into(),
            profile: "acct-1".into(),
            ..HostSetup::default()
        };
        let p = Profile::for_host(&setup("telegram"), &env).unwrap();
        assert_eq!(
            p.rw_dirs,
            [base.join("profiles/acct-1"), base.join("telegram")]
        );
        // Another backend does not get it.
        let p = Profile::for_host(&setup("corp"), &env).unwrap();
        assert_eq!(p.rw_dirs, [base.join("profiles/acct-1")]);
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
    fn the_decoder_has_no_rights_at_all() {
        let d = Profile::decoder();
        assert!(d.rw_dirs.is_empty() && d.ro_paths.is_empty() && d.unix_sockets.is_empty());
        assert_eq!(d.net, NetPolicy::None);
    }
}
