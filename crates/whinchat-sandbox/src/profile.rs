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
    /// The workload of a backend host (tokio, rustls, keyring over D-Bus), by
    /// backend id; unknown ids get the common list.
    Host(String),
    /// Reading and writing two pipes and computing: the decoder.
    Decoder,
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
    /// Unix sockets the process may connect to (the session bus).
    pub unix_sockets: Vec<PathBuf>,
    pub net: NetPolicy,
    /// Abstract unix sockets of other processes are out of reach (the host
    /// must keep them when the session bus has an abstract address).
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
    /// session bus socket, and TCP to 443, the port of the server the person
    /// named and the ports of a configured proxy.
    ///
    /// # Errors
    /// A folder cannot be created.
    pub fn for_host(setup: &HostSetup, env: Env) -> io::Result<Self> {
        let home = env("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        let mut rw_dirs = Vec::new();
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
                rw_dirs.push(dir);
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

        let mut unix_sockets: Vec<PathBuf> = SYSTEM_SOCKETS.iter().map(PathBuf::from).collect();
        let bus = env("DBUS_SESSION_BUS_ADDRESS")
            .map_or_else(String::new, |a| a.to_string_lossy().into_owned());
        unix_sockets.extend(bus_socket_paths(&bus));
        if let (true, Some(run)) = (bus.is_empty(), env("XDG_RUNTIME_DIR")) {
            unix_sockets.push(Path::new(&run).join("bus"));
        }
        // An abstract address cannot be named in a file rule; its scope stays
        // open then.
        let abstract_bus = bus.contains("unix:abstract=");

        Ok(Self {
            name: setup.backend.clone(),
            rw_dirs,
            ro_paths: SYSTEM_READ.iter().map(PathBuf::from).collect(),
            rw_files: vec![PathBuf::from("/dev/null")],
            unix_sockets,
            net: NetPolicy::ConnectPorts(ports),
            scope_abstract_unix: !abstract_bus,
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
            unix_sockets: Vec::new(),
            net: NetPolicy::None,
            scope_abstract_unix: true,
            syscalls: SyscallSet::Decoder,
            max_open_files: 16,
            address_space: 2 << 30,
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

fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// The socket paths in a D-Bus address (`unix:path=/run/user/1000/bus,guid=..`;
/// several addresses are separated by `;`).
#[must_use]
pub fn bus_socket_paths(address: &str) -> Vec<PathBuf> {
    address
        .split(';')
        .filter_map(|a| a.strip_prefix("unix:"))
        .flat_map(|rest| rest.split(','))
        .filter_map(|kv| kv.strip_prefix("path="))
        .filter(|p| p.starts_with('/'))
        .map(PathBuf::from)
        .collect()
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

    #[test]
    fn bus_paths() {
        assert_eq!(
            bus_socket_paths("unix:path=/run/user/1000/bus,guid=ab;unix:path=/x"),
            [PathBuf::from("/run/user/1000/bus"), PathBuf::from("/x")]
        );
        assert!(bus_socket_paths("unix:abstract=/tmp/dbus-x").is_empty());
        assert!(bus_socket_paths("unix:path=relative").is_empty());
        assert!(bus_socket_paths("").is_empty());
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
                backend: "talk".into(),
                server: Some("https://cloud.example.invalid:8443".into()),
                extra_ports: vec![9000],
            },
            &env,
        )
        .unwrap();
        assert_eq!(p.rw_dirs.len(), 4);
        assert!(
            p.rw_dirs
                .iter()
                .all(|d| d.ends_with("whinchat") && d.is_dir())
        );
        assert_eq!(
            p.net,
            NetPolicy::ConnectPorts(vec![53, 443, 3128, 8443, 9000])
        );
        assert!(p.unix_sockets.contains(&PathBuf::from("/run/user/7/bus")));
        assert!(p.scope_abstract_unix);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_abstract_bus_keeps_the_abstract_scope_open() {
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
        assert!(!p.scope_abstract_unix);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_decoder_has_no_rights_at_all() {
        let d = Profile::decoder();
        assert!(d.rw_dirs.is_empty() && d.ro_paths.is_empty() && d.unix_sockets.is_empty());
        assert_eq!(d.net, NetPolicy::None);
    }
}
