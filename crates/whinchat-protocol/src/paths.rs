//! Where the backends keep what they store, and which profile names they accept.
//!
//! These are plain path rules (no backend code runs): the front end names the
//! staging folder of a backend's profile without linking that backend, and the
//! backends use the same functions, so both always agree. The layout on disk is
//! part of the contract with existing installations; `tests` pins it for every
//! backend kind.
//!
//! | backend    | what                         | folder                                        |
//! |------------|------------------------------|-----------------------------------------------|
//! | `corp`     | config of a profile          | `<config>/whinchat[/profiles/<p>]`            |
//! | `corp`     | staging                      | `<config>/whinchat[/profiles/<p>]/staging`    |
//! | `talk`     | profile file                 | `<config>/whinchat/talk/<p>/profile.json`     |
//! | `talk`     | staging                      | `<config>/whinchat/talk/<p>/staging`          |
//! | `matrix`   | profile file                 | `<config>/whinchat/matrix/<p>/profile.json`   |
//! | `matrix`   | store and staging            | `<data>/whinchat/matrix/<p>`, `.../<p>/staging` |
//! | `teamserver` | profile file               | `<config>/whinchat/teamserver/<p>/profile.json` |
//! | `teamserver` | staging                    | `<config>/whinchat/teamserver/<p>/staging`    |
//! | `telegram` | marker                       | `<data>/whinchat/telegram/<p>/profile.json`   |
//! | `telegram` | database and staging         | `<data>/whinchat/telegram/<p>/db`, `.../staging` |
//!
//! Talk, Matrix and Telegram keep everything of one profile in one folder of its
//! own below the folder of the backend (`<backend>/<p>`), so the sandbox of a host
//! can give it exactly that folder and no other profile's (see `layout` for the
//! move from the shared layout of earlier versions).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;

/// The name of the folder of the app below the config, data and state folders.
pub const APP_DIR: &str = "whinchat";

/// The folder below a profile's folder that holds the files a front end
/// copies there before it sends them by path.
pub const STAGING_DIR: &str = "staging";

/// The file in a Talk, Matrix or Telegram profile's folder that says the profile
/// was signed in (the server address; no secret).
pub const PROFILE_FILE: &str = "profile.json";

/// The longest profile name accepted.
pub const MAX_PROFILE_LEN: usize = 64;

fn project() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", APP_DIR).inspect(|d| {
        refuse_real_profile(d.config_dir());
        refuse_real_profile(d.data_dir());
    })
}

/// Test builds never use the real profile: in them a `p` below `$HOME/.config`,
/// `$HOME/.local` or `$HOME/.cache` (the default XDG folders, whatever the XDG
/// variables say) panics, so a test that forgot to isolate them fails instead of
/// touching the user's data. On in this crate's tests and with the `test-guard`
/// feature, which every crate turns on for its tests (dev-dependencies); a normal
/// build does nothing here.
#[track_caller]
pub fn refuse_real_profile(p: &Path) {
    #[cfg(any(test, feature = "test-guard"))]
    assert!(
        !in_default_dirs(p, std::env::var_os("HOME").as_deref().map(Path::new)),
        "a test build must not use the real profile: {} (run tests with isolated XDG folders, \
         see scripts/lib/isolate.sh)",
        p.display()
    );
    #[cfg(not(any(test, feature = "test-guard")))]
    let _ = p;
}

/// Removes the test folder or file `path` when the test process exits, also after a failed
/// test (the test harness ends with `exit`): for paths that a static or a helper returning a
/// plain path holds, which no `Drop` reaches, and for folders that a task of the code under
/// test still writes to after their owner dropped them.
#[cfg(feature = "test-guard")]
pub fn remove_at_exit(path: PathBuf) -> PathBuf {
    use std::sync::{Mutex, Once, PoisonError};
    static PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static HOOK: Once = Once::new();
    extern "C" fn remove_all() {
        for p in PATHS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
        {
            let _ = fs::remove_dir_all(&p).or_else(|_| fs::remove_file(&p));
        }
    }
    // SAFETY: registers a plain function without arguments; it only touches the file system.
    HOOK.call_once(|| unsafe {
        libc::atexit(remove_all);
    });
    let mut paths = PATHS.lock().unwrap_or_else(PoisonError::into_inner);
    if !paths.contains(&path) {
        paths.push(path.clone());
    }
    path
}

/// Whether `p` lies below the default XDG folders of the absolute `home`.
#[cfg(any(test, feature = "test-guard"))]
fn in_default_dirs(p: &Path, home: Option<&Path>) -> bool {
    home.filter(|h| h.is_absolute()).is_some_and(|h| {
        [".config", ".local", ".cache"]
            .iter()
            .any(|d| p.starts_with(h.join(d)))
    })
}

// ---- profile names ----

/// A corporate profile's name: lower-case letters, digits, `-` and `_` only, at
/// most [`MAX_PROFILE_LEN`] long, and not a name Windows reserves for devices
/// (it names a folder, a keyring entry and files, so never a path). Upper
/// case is refused: file systems that ignore case (macOS, Windows) would
/// give `Foo` and `foo` one folder but two keyring entries.
#[must_use]
pub fn valid_profile_name(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= MAX_PROFILE_LEN
        && p.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !is_device_name(p)
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9` and `LPT1`..`LPT9`: names
/// Windows reserves, whatever their case (names here are lower case).
fn is_device_name(p: &str) -> bool {
    matches!(p, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|d| {
            p.strip_prefix(d)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        })
}

/// A Talk or Matrix profile's name: letters, digits, `-` and `_` (it names a file).
#[must_use]
pub fn valid_file_profile_name(p: &str) -> bool {
    !p.is_empty()
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ---- the folders of the backends ----

/// The corporate backend's config folder: `<config>/whinchat`.
#[must_use]
pub fn corp_base_dir() -> Option<PathBuf> {
    project().map(|d| d.config_dir().to_path_buf())
}

/// A corporate profile's folder below `base` (`""` is the first account's: `base`
/// itself). `None` for a name that is not a profile's, so nothing outside the
/// profiles folder is ever named.
#[must_use]
pub fn corp_profile_dir_in(base: &Path, profile: &str) -> Option<PathBuf> {
    if profile.is_empty() {
        Some(base.to_path_buf())
    } else {
        valid_profile_name(profile).then(|| base.join("profiles").join(profile))
    }
}

/// The folder where the Talk backend keeps its profile files: `<config>/whinchat/talk`.
#[must_use]
pub fn talk_dir() -> Option<PathBuf> {
    project().map(|d| d.config_dir().join("talk"))
}

/// The folder where the Mattermost backend (`teamserver`) keeps its profile files:
/// `<config>/whinchat/teamserver`.
#[must_use]
pub fn teamserver_dir() -> Option<PathBuf> {
    project().map(|d| d.config_dir().join("teamserver"))
}

/// The folder where the Matrix backend keeps its profile files: `<config>/whinchat/matrix`.
#[must_use]
pub fn matrix_dir() -> Option<PathBuf> {
    project().map(|d| d.config_dir().join("matrix"))
}

/// The parent of the Matrix stores of all profiles: `<data>/whinchat/matrix`.
#[must_use]
pub fn matrix_data_dir() -> Option<PathBuf> {
    project().map(|d| d.data_dir().join("matrix"))
}

/// The Telegram backend's root: `<data>/whinchat`.
#[must_use]
pub fn telegram_root() -> Option<PathBuf> {
    project().map(|d| d.data_dir().to_path_buf())
}

/// Deletes what is in a profile's folder, and the folder if the process may
/// (a host has rights below the folder, not on the folder itself). A link is
/// removed, never followed. Errors are not reported: what cannot go is left.
pub fn clear_profile_folder(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    let _ = fs::remove_dir_all(&p);
                }
                _ => {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

// ---- staging ----

/// The folder of one profile of Talk, Matrix or Telegram below the backend's
/// folder `dir`: `<dir>/<profile>`. `None` for a name that is not a profile's.
#[must_use]
pub fn file_profile_dir_in(dir: &Path, profile: &str) -> Option<PathBuf> {
    valid_file_profile_name(profile).then(|| dir.join(profile))
}

/// The staging folder of a Talk profile below the Talk folder `dir`:
/// `<dir>/<profile>/staging`. `None` for a name that is not a profile's.
#[must_use]
pub fn talk_staging_in(dir: &Path, profile: &str) -> Option<PathBuf> {
    file_profile_dir_in(dir, profile).map(|d| d.join(STAGING_DIR))
}

/// The staging folder of a `teamserver` profile below the backend's folder `dir`:
/// `<dir>/<profile>/staging`. `None` for a name that is not a profile's.
#[must_use]
pub fn teamserver_staging_in(dir: &Path, profile: &str) -> Option<PathBuf> {
    file_profile_dir_in(dir, profile).map(|d| d.join(STAGING_DIR))
}

/// The staging folder of a Matrix profile below the Matrix data folder `data`:
/// `<data>/<profile>/staging`. `None` for a name that is not a profile's.
#[must_use]
pub fn matrix_staging_in(data: &Path, profile: &str) -> Option<PathBuf> {
    file_profile_dir_in(data, profile).map(|d| d.join(STAGING_DIR))
}

/// The folder of the Telegram backend below the Telegram root `root`:
/// `<root>/telegram`.
#[must_use]
pub fn telegram_dir_in(root: &Path) -> PathBuf {
    root.join("telegram")
}

/// The staging folder of a Telegram profile below the Telegram root `root`:
/// `<root>/telegram/<profile>/staging`. `None` for a name that is not a profile's.
#[must_use]
pub fn telegram_staging_in(root: &Path, profile: &str) -> Option<PathBuf> {
    (profile.len() <= MAX_PROFILE_LEN)
        .then(|| file_profile_dir_in(&telegram_dir_in(root), profile))
        .flatten()
        .map(|d| d.join(STAGING_DIR))
}

/// The staging folder of `profile` of the backend `backend` (`corp`, `talk`,
/// `matrix`, `teamserver`, `telegram`; it need not exist), `None` for a backend without one or a name
/// that is not a profile's. A front end copies a file there before it sends it
/// by path, where the (sandboxed) host may read it.
#[must_use]
pub fn staging_path(backend: &str, profile: &str) -> Option<PathBuf> {
    match backend {
        "corp" => corp_profile_dir_in(&corp_base_dir()?, profile).map(|d| d.join(STAGING_DIR)),
        "talk" => talk_staging_in(&talk_dir()?, profile),
        "matrix" => matrix_staging_in(&matrix_data_dir()?, profile),
        "teamserver" => teamserver_staging_in(&teamserver_dir()?, profile),
        "telegram" => telegram_staging_in(&telegram_root()?, profile),
        _ => None,
    }
}

// ---- the state and runtime folders ----

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn var(env: Env, name: &str) -> Option<PathBuf> {
    env(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// `$XDG_STATE_HOME/whinchat`, else `~/.local/state/whinchat`. None without either:
/// The app never falls back to the shared temp folder for its state.
#[must_use]
pub fn state_dir() -> Option<PathBuf> {
    state_dir_from(&|n| std::env::var_os(n)).inspect(|d| refuse_real_profile(d))
}

/// `$XDG_RUNTIME_DIR/whinchat` (per-user, cleared at logout), else
/// `state_dir()/run`: never the shared temp folder.
#[must_use]
pub fn runtime_dir() -> Option<PathBuf> {
    runtime_dir_from(&|n| std::env::var_os(n)).inspect(|d| refuse_real_profile(d))
}

/// [`state_dir`] for an environment given as a function.
#[must_use]
pub fn state_dir_from(env: Env) -> Option<PathBuf> {
    var(env, "XDG_STATE_HOME")
        .or_else(|| var(env, "HOME").map(|h| h.join(".local").join("state")))
        .map(|b| b.join(APP_DIR))
}

/// [`runtime_dir`] for an environment given as a function.
#[must_use]
pub fn runtime_dir_from(env: Env) -> Option<PathBuf> {
    var(env, "XDG_RUNTIME_DIR")
        .map(|r| r.join(APP_DIR))
        .or_else(|| state_dir_from(env).map(|d| d.join("run")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `f` with the XDG folders of this process pointed at fixed names; the
    /// `directories` crate reads them at each call. One test only (the
    /// environment is process-wide, so every test that reads it lives in it).
    fn with_xdg<T>(f: impl FnOnce() -> T) -> T {
        let keys = ["XDG_CONFIG_HOME", "XDG_DATA_HOME"];
        let old: Vec<_> = keys.iter().map(std::env::var_os).collect();
        // SAFETY: the only test of this crate that touches these variables, and it
        // puts them back; no other thread of this test binary reads them.
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", "/x/config");
            std::env::set_var("XDG_DATA_HOME", "/x/data");
        }
        let r = f();
        for (k, v) in keys.iter().zip(old) {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
        r
    }

    #[test]
    fn the_default_folders_below_home_are_the_real_profile() {
        let h = Some(Path::new("/home/u"));
        for p in [
            "/home/u/.config",
            "/home/u/.config/whinchat",
            "/home/u/.local/share/whinchat/matrix",
            "/home/u/.local/state/whinchat",
            "/home/u/.cache/whinchat",
        ] {
            assert!(in_default_dirs(Path::new(p), h), "{p}");
        }
        for p in [
            "/home/u",
            "/home/u/scratch/c/whinchat",
            "/home/u/.configx/whinchat",
            "/tmp/x/.config/whinchat",
        ] {
            assert!(!in_default_dirs(Path::new(p), h), "{p}");
        }
        assert!(!in_default_dirs(Path::new("/home/u/.config"), None));
        assert!(!in_default_dirs(
            Path::new("rel/.config"),
            Some(Path::new("rel"))
        ));
    }

    #[test]
    #[should_panic(expected = "must not use the real profile")]
    fn a_test_build_refuses_the_real_profile() {
        let home = std::env::var_os("HOME").expect("HOME is set");
        refuse_real_profile(&Path::new(&home).join(".config").join(APP_DIR));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_paths_of_every_backend_kind_are_pinned() {
        let p = |s: &str| Some(PathBuf::from(s));
        with_xdg(|| {
            // corp: the first account's folder, a named profile's, and their staging.
            assert_eq!(corp_base_dir(), p("/x/config/whinchat"));
            assert_eq!(staging_path("corp", ""), p("/x/config/whinchat/staging"));
            assert_eq!(
                staging_path("corp", "work-2"),
                p("/x/config/whinchat/profiles/work-2/staging")
            );
            // talk
            assert_eq!(talk_dir(), p("/x/config/whinchat/talk"));
            assert_eq!(
                staging_path("talk", "Home_1"),
                p("/x/config/whinchat/talk/Home_1/staging")
            );
            // teamserver (Mattermost): like talk, in its own folder.
            assert_eq!(teamserver_dir(), p("/x/config/whinchat/teamserver"));
            assert_eq!(
                staging_path("teamserver", "Home_1"),
                p("/x/config/whinchat/teamserver/Home_1/staging")
            );
            // matrix: profile files in the config folder, stores and staging in the data folder.
            assert_eq!(matrix_dir(), p("/x/config/whinchat/matrix"));
            assert_eq!(matrix_data_dir(), p("/x/data/whinchat/matrix"));
            assert_eq!(
                staging_path("matrix", "Home_1"),
                p("/x/data/whinchat/matrix/Home_1/staging")
            );
            // telegram keeps its markers, databases and staging below the data folder.
            assert_eq!(telegram_root(), p("/x/data/whinchat"));
            assert_eq!(
                staging_path("telegram", "Home_1"),
                p("/x/data/whinchat/telegram/Home_1/staging")
            );
            assert_eq!(
                staging_path("telegram", &"a".repeat(MAX_PROFILE_LEN + 1)),
                None
            );
            assert_eq!(staging_path("unknown", "a"), None);
            // A name that is not a profile's names no path at all.
            for bad in ["..", "a/b", "A", "con", "a.b", "x\0"] {
                assert_eq!(staging_path("corp", bad), None, "{bad:?}");
            }
            for bad in ["", "..", "a/b", "a b", "a.b"] {
                assert_eq!(staging_path("talk", bad), None, "{bad:?}");
                assert_eq!(staging_path("teamserver", bad), None, "{bad:?}");
                assert_eq!(staging_path("matrix", bad), None, "{bad:?}");
                assert_eq!(staging_path("telegram", bad), None, "{bad:?}");
            }
        });
    }

    #[test]
    fn profile_names_follow_their_rules() {
        assert!(valid_profile_name("work_1-a"));
        assert!(valid_profile_name(&"a".repeat(MAX_PROFILE_LEN)));
        assert!(!valid_profile_name(&"a".repeat(MAX_PROFILE_LEN + 1)));
        assert!(!valid_profile_name("Work"));
        assert!(!valid_profile_name("com1"));
        assert!(valid_file_profile_name("Work_1"));
        assert!(!valid_file_profile_name(""));
    }

    #[test]
    fn the_state_and_runtime_folders_follow_xdg() {
        let none = |_: &str| None;
        assert_eq!(state_dir_from(&none), None);
        assert_eq!(runtime_dir_from(&none), None);
        let home = |n: &str| (n == "HOME").then(|| OsString::from("/h"));
        assert_eq!(
            state_dir_from(&home),
            Some(PathBuf::from("/h/.local/state/whinchat"))
        );
        assert_eq!(
            runtime_dir_from(&home),
            Some(PathBuf::from("/h/.local/state/whinchat/run"))
        );
        let xdg = |n: &str| match n {
            "XDG_STATE_HOME" => Some(OsString::from("/s")),
            "XDG_RUNTIME_DIR" => Some(OsString::from("/r")),
            _ => None,
        };
        assert_eq!(state_dir_from(&xdg), Some(PathBuf::from("/s/whinchat")));
        assert_eq!(runtime_dir_from(&xdg), Some(PathBuf::from("/r/whinchat")));
    }
}
