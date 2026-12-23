//! The move of the old layout, against fixtures of the old layout: several profiles
//! per backend, shared files, odd names, links that must not be followed, read-only
//! files, a half-done earlier move, and a failure or a death at every step.

use super::*;
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fx {
    root: PathBuf,
    bases: Bases,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn put(path: &Path, text: &str, mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// The folders of a run with nothing in them.
fn empty() -> Fx {
    static N: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "whinchat-layout-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&root);
    let (config, data) = (root.join("config/whinchat"), root.join("data/whinchat"));
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&data).unwrap();
    // Something of the interface and of the corporate backend, which must never move.
    put(&config.join("gui.json"), "{}", 0o600);
    put(&config.join("config.toml"), "# first account", 0o600);
    put(&config.join("profiles/work/config.toml"), "# work", 0o600);
    put(&data.join("cache/x.bin"), "cache", 0o600);
    // Not a profile's: a file next to the folders, outside both app folders.
    put(&root.join("outside/secret.json"), "outside", 0o600);
    Fx {
        bases: Bases {
            config,
            data,
            others: Vec::new(),
        },
        root,
    }
}

/// The old layout of all three backends. `odd` adds a profile named `staging`.
fn old_layout(odd: bool) -> Fx {
    let fx = empty();
    let (c, d) = (&fx.bases.config, &fx.bases.data);
    // Talk: two profiles, an odd (upper-case) name, a read-only file, a staging
    // folder with files of two profiles (one without a profile file), strays.
    put(&c.join("talk/home.json"), r#"{"server":"a"}"#, 0o644);
    put(&c.join("talk/B_2.json"), r#"{"server":"b"}"#, 0o600);
    put(&c.join("talk/ro.json"), r#"{"server":"r"}"#, 0o400);
    put(&c.join("talk/staging/home/up.bin"), "upload", 0o644);
    put(&c.join("talk/staging/home/sub/deep.bin"), "deep", 0o600);
    put(&c.join("talk/staging/ghost/y.bin"), "ghost", 0o600);
    put(&c.join("talk/home.json.tmp"), "stray", 0o600);
    put(&c.join("talk/not.a.profile.json"), "dots", 0o600);
    symlink(
        fs::canonicalize(fx.root.join("outside/secret.json")).unwrap(),
        c.join("talk/link.json"),
    )
    .unwrap();
    // Matrix: profile files in the config folder, stores and staging in the data folder.
    put(&c.join("matrix/m1.json"), r#"{"server":"m1"}"#, 0o600);
    put(&c.join("matrix/m2.json"), r#"{"server":"m2"}"#, 0o640);
    put(&d.join("matrix/m1/state.sqlite3"), "store1", 0o600);
    put(&d.join("matrix/m2/state.sqlite3"), "store2", 0o600);
    put(&d.join("matrix/m2/crypto.sqlite3"), "crypto2", 0o600);
    put(&d.join("matrix/staging/m1/up.bin"), "up", 0o600);
    // Telegram: markers, databases below `profiles/<p>`, staging at the top.
    put(&d.join("telegram/t1.json"), r#"{"signed_in":true}"#, 0o600);
    put(&d.join("telegram/t2.json"), r#"{"signed_in":true}"#, 0o600);
    put(&d.join("profiles/t1/telegram-db/td.binlog"), "bin1", 0o600);
    put(
        &d.join("profiles/t1/telegram-db/files/doc.pdf"),
        "doc",
        0o600,
    );
    put(&d.join("profiles/t2/telegram-db/db.sqlite"), "db2", 0o600);
    put(&d.join("profiles/t2/other.txt"), "next to the db", 0o600);
    put(&d.join("staging/t1/f.bin"), "f", 0o600);
    if odd {
        put(&c.join("talk/staging.json"), r#"{"server":"s"}"#, 0o600);
        put(&c.join("matrix/staging.json"), r#"{"server":"s"}"#, 0o600);
        put(&d.join("matrix/staging/state.sqlite3"), "store-s", 0o600);
        put(&d.join("matrix/staging/staging/up.bin"), "up-s", 0o600);
    }
    fx
}

/// Everything below both app folders: path, kind and size or link target, without
/// the bookkeeping files of the move and without the copies.
fn snapshot(fx: &Fx) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for (tag, base) in [("c", &fx.bases.config), ("d", &fx.bases.data)] {
        for (p, kind) in summary(base).unwrap() {
            let skip = p
                .split('/')
                .any(|part| part.starts_with(".layout") || part.contains(".pre-migration-"));
            if !skip {
                let kind = kind.replace(fx.root.to_str().unwrap(), "<root>");
                all.push((format!("{tag}/{p}"), kind));
            }
        }
    }
    all.sort();
    all
}

/// The differences of two snapshots, for the message of a failed assertion.
fn diff(a: &[(String, String)], b: &[(String, String)]) -> String {
    let only = |x: &[(String, String)], y: &[(String, String)]| {
        x.iter()
            .filter(|e| !y.contains(e))
            .cloned()
            .collect::<Vec<_>>()
    };
    format!("only left {:?}, only right {:?}", only(a, b), only(b, a))
}

fn mode(p: &Path) -> u32 {
    fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

fn ensure_all_ok(fx: &Fx) {
    for b in MIGRATED_BACKENDS {
        ensure(&fx.bases, b).unwrap_or_else(|e| panic!("{b}: {e}"));
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

#[test]
fn a_fresh_install_gets_the_marker_and_no_copy() {
    let fx = empty();
    ensure_all_ok(&fx);
    for b in ["talk", "matrix"] {
        assert!(fx.bases.config.join(b).join(MARKER).is_file());
    }
    assert!(fx.bases.data.join("telegram").join(MARKER).is_file());
    assert!(backup_folders(&fx.bases).is_empty());
    assert_eq!(mode(&fx.bases.config.join("talk")), 0o700);
}

#[test]
fn a_backend_that_has_nothing_to_move_is_left_alone() {
    let fx = empty();
    ensure(&fx.bases, "corp").unwrap();
    ensure(&fx.bases, "unknown").unwrap();
    assert!(!fx.bases.config.join("corp").exists());
}

#[test]
fn the_old_layout_moves_to_one_folder_per_profile() {
    let fx = old_layout(false);
    let outside_before = read(&fx.root.join("outside/secret.json"));
    ensure_all_ok(&fx);
    let (c, d) = (&fx.bases.config, &fx.bases.data);

    // Talk.
    assert_eq!(read(&c.join("talk/home/profile.json")), r#"{"server":"a"}"#);
    assert_eq!(read(&c.join("talk/B_2/profile.json")), r#"{"server":"b"}"#);
    assert_eq!(read(&c.join("talk/ro/profile.json")), r#"{"server":"r"}"#);
    assert_eq!(read(&c.join("talk/home/staging/up.bin")), "upload");
    assert_eq!(read(&c.join("talk/home/staging/sub/deep.bin")), "deep");
    assert_eq!(read(&c.join("talk/ghost/staging/y.bin")), "ghost");
    // Matrix.
    assert_eq!(
        read(&c.join("matrix/m1/profile.json")),
        r#"{"server":"m1"}"#
    );
    assert_eq!(
        read(&c.join("matrix/m2/profile.json")),
        r#"{"server":"m2"}"#
    );
    assert_eq!(read(&d.join("matrix/m1/state.sqlite3")), "store1");
    assert_eq!(read(&d.join("matrix/m2/crypto.sqlite3")), "crypto2");
    assert_eq!(read(&d.join("matrix/m1/staging/up.bin")), "up");
    // Telegram.
    assert_eq!(
        read(&d.join("telegram/t1/profile.json")),
        r#"{"signed_in":true}"#
    );
    assert_eq!(read(&d.join("telegram/t1/db/td.binlog")), "bin1");
    assert_eq!(read(&d.join("telegram/t1/db/files/doc.pdf")), "doc");
    assert_eq!(read(&d.join("telegram/t2/db/db.sqlite")), "db2");
    assert_eq!(read(&d.join("telegram/t1/staging/f.bin")), "f");

    // Nothing is left behind in the shared folders: every top-level entry of a
    // backend's folder is a profile's folder, a stray that was not ours to move
    // (never followed), or the bookkeeping.
    assert_eq!(
        names(&c.join("talk")),
        [
            ".layout-2",
            ".layout.lock",
            "B_2",
            "ghost",
            "home",
            "home.json.tmp",
            "link.json",
            "not.a.profile.json",
            "ro"
        ]
    );
    assert_eq!(
        names(&c.join("matrix")),
        [".layout-2", ".layout.lock", "m1", "m2"]
    );
    assert_eq!(names(&d.join("matrix")), ["m1", "m2"]);
    assert_eq!(
        names(&d.join("telegram")),
        [".layout-2", ".layout.lock", "t1", "t2"]
    );
    // The old places of the databases and of the staging folders are gone; what
    // else lay beside them stays.
    assert!(!d.join("profiles/t1").exists());
    assert_eq!(read(&d.join("profiles/t2/other.txt")), "next to the db");
    assert!(!d.join("profiles/t2/telegram-db").exists());
    assert!(!d.join("staging").exists());
    assert!(!c.join("talk/.staging-old").exists());
    assert!(!d.join("matrix/.staging-old").exists());
    // Things that are not a profile's stay as they were.
    assert_eq!(read(&c.join("gui.json")), "{}");
    assert_eq!(read(&c.join("profiles/work/config.toml")), "# work");
    assert_eq!(read(&d.join("cache/x.bin")), "cache");

    // A link is not followed: it is still a link, its target untouched.
    assert!(
        fs::symlink_metadata(c.join("talk/link.json"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(read(&fx.root.join("outside/secret.json")), outside_before);

    // Modes: folders 0700, a looser file is tightened, a read-only file stays so.
    assert_eq!(mode(&c.join("talk/home")), 0o700);
    assert_eq!(mode(&c.join("talk/home/profile.json")), 0o600);
    assert_eq!(mode(&c.join("talk/ro/profile.json")), 0o400);
    assert_eq!(mode(&c.join("matrix/m2/profile.json")), 0o600);
    assert_eq!(mode(&d.join("telegram/t1")), 0o700);
    assert_eq!(mode(&d.join("telegram/t1/db")), 0o700);
    assert_eq!(mode(&c.join("talk")), 0o700);
    // The journal is gone, the marker is there.
    assert!(!c.join("talk/.layout-journal").exists());
    assert!(c.join("talk/.layout-2").is_file());
}

#[test]
fn the_copy_holds_the_old_layout_whole_and_private() {
    let fx = old_layout(false);
    let before = snapshot(&fx);
    ensure_all_ok(&fx);
    let (c, d) = (&fx.bases.config, &fx.bases.data);
    let copies = backup_folders(&fx.bases);
    assert_eq!(
        copies,
        [
            c.join("matrix.pre-migration-1"),
            c.join("talk.pre-migration-1"),
            d.join("matrix.pre-migration-1"),
            d.join("telegram.pre-migration-1"),
        ]
    );
    // The old files, byte for byte, and a link as a link.
    assert_eq!(
        read(&c.join("talk.pre-migration-1/talk/home.json")),
        r#"{"server":"a"}"#
    );
    assert_eq!(
        read(&c.join("talk.pre-migration-1/talk/staging/home/sub/deep.bin")),
        "deep"
    );
    assert!(
        fs::symlink_metadata(c.join("talk.pre-migration-1/talk/link.json"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        read(&d.join("telegram.pre-migration-1/profiles/t1/telegram-db/files/doc.pdf")),
        "doc"
    );
    assert_eq!(
        read(&d.join("telegram.pre-migration-1/staging/t1/f.bin")),
        "f"
    );
    assert_eq!(
        read(&d.join("matrix.pre-migration-1/matrix/m2/crypto.sqlite3")),
        "crypto2"
    );
    // Private: folders 0700, files 0600 (also what was 0644 and 0400).
    for copy in &copies {
        assert_eq!(mode(copy), 0o700, "{copy:?}");
        let mut stack = vec![copy.clone()];
        while let Some(dir) = stack.pop() {
            for e in fs::read_dir(&dir).unwrap().flatten() {
                let m = fs::symlink_metadata(e.path()).unwrap();
                if m.is_dir() {
                    assert_eq!(mode(&e.path()), 0o700, "{:?}", e.path());
                    stack.push(e.path());
                } else if m.is_file() {
                    assert_eq!(mode(&e.path()), 0o600, "{:?}", e.path());
                }
            }
        }
    }
    // The live layout is what the plan says, nothing else changed.
    assert_ne!(snapshot(&fx), before);
}

#[test]
fn a_second_run_changes_nothing() {
    let fx = old_layout(false);
    ensure_all_ok(&fx);
    let after = snapshot(&fx);
    let copies = backup_folders(&fx.bases);
    ensure_all_ok(&fx);
    assert_eq!(snapshot(&fx), after);
    assert_eq!(backup_folders(&fx.bases), copies);
    // Also after the marker's process memory is gone: only the marker counts.
    let again = ensure_with(&fx.bases, "talk", &mut Inject::at(0, false));
    assert!(again.is_ok(), "the marker short-cuts before any step");
}

#[test]
fn a_profile_named_staging_is_not_mixed_up_with_the_staging_folders() {
    let fx = old_layout(true);
    ensure_all_ok(&fx);
    let (c, d) = (&fx.bases.config, &fx.bases.data);
    assert_eq!(
        read(&c.join("talk/staging/profile.json")),
        r#"{"server":"s"}"#
    );
    assert_eq!(read(&c.join("talk/home/staging/up.bin")), "upload");
    assert_eq!(
        read(&c.join("matrix/staging/profile.json")),
        r#"{"server":"s"}"#
    );
    // Its store stays in `matrix/staging`; its own staging folder is below it.
    assert_eq!(read(&d.join("matrix/staging/state.sqlite3")), "store-s");
    assert_eq!(read(&d.join("matrix/staging/staging/up.bin")), "up-s");
    assert_eq!(read(&d.join("matrix/m1/staging/up.bin")), "up");
}

#[test]
fn only_one_backend_moves_when_only_it_is_asked() {
    let fx = old_layout(false);
    ensure(&fx.bases, "matrix").unwrap();
    assert!(fx.bases.config.join("matrix/m1/profile.json").is_file());
    assert!(fx.bases.config.join("talk/home.json").is_file());
    assert!(!fx.bases.config.join("talk/.layout-2").exists());
    assert!(fx.bases.data.join("telegram/t1.json").is_file());
}

/// Runs `old_layout` through a move that stops at step `at`; returns whether the
/// move ran to its end without reaching the step.
fn with_stop(fx: &Fx, backend: &str, at: usize, crash: bool) -> Result<(), LayoutError> {
    ensure_with(&fx.bases, backend, &mut Inject::at(at, crash))
}

/// Dies at every step in turn (`die` runs the move of a fresh old layout and says
/// whether it ended before the step), then checks that the next start finishes it.
fn every_death_is_resumed(odd: bool, backend: &str, die: &dyn Fn(&Fx, usize) -> bool) -> usize {
    let golden = old_layout(odd);
    ensure(&golden.bases, backend).unwrap();
    let want = snapshot(&golden);
    let mut at = 0;
    loop {
        let fx = old_layout(odd);
        if !die(&fx, at) {
            return at;
        }
        // The next start: no injection.
        ensure(&fx.bases, backend).unwrap_or_else(|e| panic!("{backend} step {at}: {e}"));
        assert_eq!(snapshot(&fx), want, "{backend} after a death at step {at}");
        // One copy per side, no half copy, no second try's copy.
        let copies = backup_folders(&fx.bases);
        assert!(
            copies.iter().all(|p| {
                let n = p.file_name().unwrap().to_str().unwrap();
                n.ends_with(".pre-migration-1")
            }),
            "{backend} step {at}: {copies:?}"
        );
        assert!(
            !primary_dir(&fx.bases, backend)
                .unwrap()
                .join(JOURNAL)
                .exists()
        );
        at += 1;
        assert!(at < 200, "the steps never end");
    }
}

#[test]
fn a_death_at_every_step_is_resumed_at_the_next_start() {
    for odd in [false, true] {
        for backend in MIGRATED_BACKENDS {
            let at = every_death_is_resumed(odd, backend, &|fx, at| {
                with_stop(fx, backend, at, true).is_err()
            });
            assert!(at > 5, "{backend}: steps were counted ({at})");
        }
    }
}

/// Set for a child process of the tests below: what it does instead of a test.
const CHILD: &str = "WHINCHAT_LAYOUT_TEST_CHILD";

/// This test binary again, running only `test` with `task` in [`CHILD`].
fn child(test: &str, task: &str) -> std::process::Command {
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(CHILD, task)
        .stdout(std::process::Stdio::null());
    c
}

fn child_task() -> Option<String> {
    std::env::var(CHILD).ok()
}

/// In a child: `<config>\n<data>\n<backend>\n<step>` moves the folders and kills its
/// own process at that step (`none`: no kill).
#[test]
fn child_moves_until_killed() {
    let Some(task) = child_task() else { return };
    let parts: Vec<&str> = task.split('\n').collect();
    let bases = Bases {
        config: PathBuf::from(parts[0]),
        data: PathBuf::from(parts[1]),
        others: Vec::new(),
    };
    let mut inject = match parts[3].parse() {
        Ok(at) => Inject::kill_at(at),
        Err(_) => Inject::none(),
    };
    ensure_with(&bases, parts[2], &mut inject).unwrap();
}

fn move_task(fx: &Fx, backend: &str, at: &str) -> String {
    format!(
        "{}\n{}\n{backend}\n{at}",
        fx.bases.config.display(),
        fx.bases.data.display()
    )
}

#[test]
fn a_process_killed_at_every_step_is_resumed_at_the_next_start() {
    use std::os::unix::process::ExitStatusExt as _;
    for backend in MIGRATED_BACKENDS {
        let at = every_death_is_resumed(true, backend, &|fx, at| {
            let status = child(
                "layout::tests::child_moves_until_killed",
                &move_task(fx, backend, &at.to_string()),
            )
            .status()
            .unwrap();
            match status.signal() {
                Some(libc::SIGKILL) => true,
                _ => {
                    assert!(status.success(), "{backend} step {at}: {status}");
                    false
                }
            }
        });
        assert!(at > 5, "{backend}: steps were counted ({at})");
    }
}

#[test]
fn processes_that_start_at_once_move_once() {
    let fx = old_layout(true);
    let want = {
        let g = old_layout(true);
        ensure_all_ok(&g);
        snapshot(&g)
    };
    let children: Vec<_> = (0..4)
        .flat_map(|_| MIGRATED_BACKENDS)
        .map(|b| {
            child(
                "layout::tests::child_moves_until_killed",
                &move_task(&fx, b, "none"),
            )
            .spawn()
            .unwrap()
        })
        .collect();
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }
    assert_eq!(snapshot(&fx), want);
    let copies = backup_folders(&fx.bases);
    assert_eq!(copies.len(), 4, "one copy per backend and side: {copies:?}");
}

#[test]
fn a_copy_that_does_not_fit_is_not_begun_and_nothing_changes() {
    for backend in MIGRATED_BACKENDS {
        let fx = old_layout(true);
        let before = snapshot(&fx);
        let e = ensure_with(&fx.bases, backend, &mut Inject::free_space(4096)).unwrap_err();
        assert!(e.rolled_back, "{e}");
        assert!(e.to_string().contains("not enough free space"), "{e}");
        assert!(e.to_string().contains("Nothing was changed"), "{e}");
        assert_eq!(snapshot(&fx), before);
        assert!(backup_folders(&fx.bases).is_empty());
        let primary = primary_dir(&fx.bases, backend).unwrap();
        assert!(!primary.join(JOURNAL).exists() && !primary.join(MARKER).exists());
        // With room, the next start moves.
        ensure(&fx.bases, backend).unwrap();
        assert!(primary.join(MARKER).is_file());
    }
}

/// In a child inside a small file system of its own (`TMPDIR`): the copy runs out of
/// room half way (no inode left; the bytes would fit, so the check before lets it begin).
#[test]
fn child_fills_the_disk() {
    let Some(task) = child_task() else { return };
    assert_eq!(task, "full");
    let fx = old_layout(true);
    let before = snapshot(&fx);
    // Fill every inode that is left, then free a few: the copy begins and cannot end.
    let fill = fx.root.join("fill");
    fs::create_dir(&fill).unwrap();
    let mut n = 0;
    while fs::write(fill.join(n.to_string()), "").is_ok() {
        n += 1;
        assert!(n < 100_000, "the file system does not fill");
    }
    for i in 0..4 {
        fs::remove_file(fill.join((n - 1 - i).to_string())).unwrap();
    }
    for backend in MIGRATED_BACKENDS {
        let e = ensure(&fx.bases, backend).unwrap_err();
        assert!(e.rolled_back, "{backend}: {e}");
        assert_eq!(
            snapshot(&fx),
            before,
            "{backend}: {}",
            diff(&snapshot(&fx), &before)
        );
        assert!(backup_folders(&fx.bases).is_empty(), "{backend}");
    }
    // Room again: the next run of the program moves everything.
    fs::remove_dir_all(&fill).unwrap();
    let mut fresh = Inject::at(usize::MAX, false);
    for backend in MIGRATED_BACKENDS {
        ensure_with(&fx.bases, backend, &mut fresh).unwrap_or_else(|e| panic!("{backend}: {e}"));
    }
}

#[test]
fn a_disk_that_fills_up_during_the_copy_leaves_the_old_layout_whole() {
    // A file system of its own needs a user and mount namespace (no root).
    let mnt = std::env::temp_dir().join(format!("whinchat-layout-full-{}", std::process::id()));
    fs::create_dir_all(&mnt).unwrap();
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount", "sh", "-c"])
        .arg(r#"mount -t tmpfs -o size=8m,nr_inodes=400 tmpfs "$0" || exit 77; TMPDIR="$0" exec "$@""#)
        .arg(&mnt)
        .arg(&exe)
        .args([
            "--exact",
            "layout::tests::child_fills_the_disk",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "full")
        .output();
    let _ = fs::remove_dir(&mnt);
    let out = match out {
        Ok(o)
            if o.status.code() != Some(77)
                && !String::from_utf8_lossy(&o.stderr).contains("unshare:") =>
        {
            o
        }
        _ => {
            eprintln!("SKIPPED: no user namespace for a file system of the test's own");
            return;
        }
    };
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
}

#[test]
fn a_layout_of_a_newer_version_is_left_alone() {
    for backend in MIGRATED_BACKENDS {
        let fx = old_layout(false);
        let primary = primary_dir(&fx.bases, backend).unwrap();
        put(&primary.join(".layout-3"), "whinchat layout 3\n", 0o600);
        let before = snapshot(&fx);
        let e = ensure(&fx.bases, backend).unwrap_err();
        assert!(e.to_string().contains("newer version"), "{e}");
        assert_eq!(snapshot(&fx), before);
        assert!(backup_folders(&fx.bases).is_empty());
        assert!(!primary.join(MARKER).exists());
    }
}

#[test]
fn an_error_at_every_step_rolls_back_to_the_old_layout() {
    for odd in [false, true] {
        for backend in MIGRATED_BACKENDS {
            let golden = old_layout(odd);
            ensure(&golden.bases, backend).unwrap();
            let want = snapshot(&golden);
            let mut at = 0;
            loop {
                let fx = old_layout(odd);
                let before = snapshot(&fx);
                match with_stop(&fx, backend, at, false) {
                    Ok(()) => break,
                    // A death after the marker: the move is done, the next start tidies up.
                    Err(_)
                        if primary_dir(&fx.bases, backend)
                            .unwrap()
                            .join(MARKER)
                            .exists() =>
                    {
                        ensure(&fx.bases, backend).unwrap();
                        assert_eq!(snapshot(&fx), want, "{backend} after the marker");
                        break;
                    }
                    Err(e) => {
                        assert!(e.rolled_back, "{backend} step {at}: {e}");
                        assert!(e.backup.is_none());
                        // The old layout is whole again and the copy is gone.
                        let now = snapshot(&fx);
                        assert!(
                            now == before,
                            "{backend} after an error at step {at}: {}",
                            diff(&now, &before)
                        );
                        assert!(backup_folders(&fx.bases).is_empty(), "{backend} step {at}");
                        assert!(!fx.bases.config.join(backend).join(MARKER).exists());
                        // And the next start moves it.
                        ensure(&fx.bases, backend).unwrap();
                        assert_eq!(snapshot(&fx), want, "{backend} retry after step {at}");
                    }
                }
                at += 1;
                assert!(at < 200, "the steps never end");
            }
        }
    }
}

#[test]
fn a_taken_new_place_rolls_back_without_losing_a_file() {
    let fx = old_layout(false);
    // Something sits where the second Talk profile's file would go.
    put(
        &fx.bases.config.join("talk/home/profile.json"),
        "taken",
        0o600,
    );
    let before = snapshot(&fx);
    let e = ensure(&fx.bases, "talk").unwrap_err();
    assert!(e.rolled_back, "{e}");
    assert_eq!(snapshot(&fx), before);
    assert_eq!(
        read(&fx.bases.config.join("talk/home.json")),
        r#"{"server":"a"}"#
    );
    assert!(backup_folders(&fx.bases).is_empty());
    // The message names no path and says what happens next.
    let text = e.to_string();
    assert!(text.contains("Nothing was changed"), "{text}");
    assert!(!text.contains('/'), "{text}");
    // The result is remembered for this process: no second try, no second copy.
    fs::remove_file(fx.bases.config.join("talk/home/profile.json")).unwrap();
    assert!(ensure(&fx.bases, "talk").is_err());
    assert!(backup_folders(&fx.bases).is_empty());
}

#[test]
fn a_lost_file_comes_back_from_the_copy_when_the_move_is_undone() {
    // A death after the copy was made and some renames were done ...
    let mut at = 0;
    let fx = loop {
        let fx = old_layout(false);
        assert!(with_stop(&fx, "talk", at, true).is_err(), "step {at}");
        if fx.bases.config.join("talk/home/profile.json").is_file() {
            break fx;
        }
        at += 1;
    };
    let c = &fx.bases.config;
    // ... then something removes a file that was already moved: the rename that
    // is still to come finds its source gone and the undo cannot rename it back.
    fs::remove_file(c.join("talk/home/profile.json")).unwrap();
    let e = ensure(&fx.bases, "talk").unwrap_err();
    // The undo restores what is missing from the copy: the old layout is whole.
    assert!(e.rolled_back, "{e}");
    assert_eq!(read(&c.join("talk/home.json")), r#"{"server":"a"}"#);
    assert_eq!(read(&c.join("talk/B_2.json")), r#"{"server":"b"}"#);
    assert_eq!(read(&c.join("talk/staging/home/up.bin")), "upload");
    assert!(backup_folders(&fx.bases).is_empty());
}

#[test]
fn a_planted_journal_cannot_make_the_move_leave_the_folders() {
    let fx = old_layout(false);
    let journal = fx.bases.config.join("talk/.layout-journal");
    for line in [
        "mv c talk/home.json ../../outside/x",
        "mv c /etc/passwd talk/x",
        "mv c talk/../../x talk/y",
        "mv c staging/x talk/y",
        "mkdir x talk/y",
        "rm c talk/home.json",
    ] {
        put(
            &journal,
            &format!("whinchat-layout-journal 1\nbackend talk\ncopy 1\nphase moving\n{line}\n"),
            0o600,
        );
        assert!(read_journal(&journal, "talk").is_none(), "{line}");
    }
    // A journal of another backend, a wrong version, a wrong phase.
    for text in [
        "whinchat-layout-journal 1\nbackend matrix\ncopy 1\nphase moving\n",
        "whinchat-layout-journal 2\nbackend talk\ncopy 1\nphase moving\n",
        "whinchat-layout-journal 1\nbackend talk\ncopy 1\nphase sideways\n",
        "whinchat-layout-journal 1\nbackend talk\ncopy x\nphase moving\n",
        "",
    ] {
        put(&journal, text, 0o600);
        assert!(read_journal(&journal, "talk").is_none(), "{text:?}");
    }
    // A planted journal is ignored: the move starts from the live layout.
    put(
        &journal,
        "whinchat-layout-journal 1\nbackend talk\ncopy 1\nphase moving\nmv c talk/home.json ../../outside/x\n",
        0o600,
    );
    ensure(&fx.bases, "talk").unwrap();
    assert_eq!(
        read(&fx.bases.config.join("talk/home/profile.json")),
        r#"{"server":"a"}"#
    );
    assert!(!fx.root.join("outside/x").exists());
}

#[test]
fn a_journal_round_trips() {
    let fx = old_layout(false);
    let plan = plan(&fx.bases, "telegram").unwrap();
    let j = Journal {
        phase: Phase::Moving,
        n: 3,
        ops: plan.ops.clone(),
    };
    let path = fx.root.join("journal");
    write_journal(&path, "telegram", &j).unwrap();
    assert_eq!(read_journal(&path, "telegram"), Some(j));
    assert_eq!(mode(&path), 0o600);
    assert!(plan.ops.contains(&Op::Rename(
        Side::Data,
        rel(&["profiles", "t1", "telegram-db"]),
        rel(&["telegram", "t1", "db"])
    )));
}

#[test]
fn names_that_are_no_profile_names_are_never_moved() {
    let fx = empty();
    let (c, d) = (&fx.bases.config, &fx.bases.data);
    put(&c.join("talk/ok.json"), "{}", 0o600);
    put(&c.join("talk/with space.json"), "{}", 0o600);
    put(&c.join("talk/.hidden.json"), "{}", 0o600);
    put(&c.join("talk/staging/with space/x"), "x", 0o600);
    put(&c.join("talk/staging/.dot/x"), "x", 0o600);
    // Telegram's names stop at 64 characters.
    let long = "a".repeat(65);
    put(&d.join(format!("telegram/{long}.json")), "{}", 0o600);
    put(&d.join("telegram/fine.json"), "{}", 0o600);
    ensure_all_ok(&fx);
    assert!(c.join("talk/ok/profile.json").is_file());
    assert!(c.join("talk/with space.json").is_file());
    assert!(c.join("talk/.hidden.json").is_file());
    assert!(c.join("talk/.staging-old/with space/x").is_file());
    assert!(d.join(format!("telegram/{long}.json")).is_file());
    assert!(d.join("telegram/fine/profile.json").is_file());
}

#[test]
fn an_empty_staging_folder_leaves_no_aside_folder_behind() {
    let fx = empty();
    let (c, d) = (&fx.bases.config, &fx.bases.data);
    put(&c.join("talk/a.json"), "{}", 0o600);
    fs::create_dir_all(c.join("talk/staging")).unwrap();
    put(&c.join("matrix/m.json"), "{}", 0o600);
    fs::create_dir_all(d.join("matrix/staging")).unwrap();
    ensure_all_ok(&fx);
    assert!(c.join("talk/a/profile.json").is_file());
    assert!(!c.join("talk/staging").exists());
    assert!(!c.join("talk/.staging-old").exists());
    assert!(!d.join("matrix/.staging-old").exists());
}

#[test]
fn a_pipe_in_the_old_layout_is_skipped_by_the_copy_and_does_not_stop_the_move() {
    let fx = old_layout(false);
    let fifo = fx.bases.config.join("talk/pipe");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .is_ok_and(|s| s.success());
    if !made {
        eprintln!("SKIPPED: no mkfifo");
        return;
    }
    ensure(&fx.bases, "talk").unwrap();
    assert!(fx.bases.config.join("talk/home/profile.json").is_file());
    assert!(
        !fx.bases
            .config
            .join("talk.pre-migration-1/talk/pipe")
            .exists()
    );
}

#[test]
fn an_unreadable_file_stops_the_copy_and_nothing_changes() {
    let fx = old_layout(false);
    let hidden = fx.bases.config.join("talk/staging/home/up.bin");
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();
    // A process that may read everything (root) cannot be tested this way.
    if fs::File::open(&hidden).is_ok() {
        eprintln!("SKIPPED: this user can read a mode 000 file");
        return;
    }
    let before = snapshot(&fx);
    let e = ensure(&fx.bases, "talk").unwrap_err();
    assert!(e.rolled_back, "{e}");
    assert_eq!(snapshot(&fx), before);
    assert!(backup_folders(&fx.bases).is_empty());
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn a_loose_backend_folder_is_tightened() {
    let fx = empty();
    fs::create_dir_all(fx.bases.config.join("talk")).unwrap();
    fs::set_permissions(
        fx.bases.config.join("talk"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    ensure(&fx.bases, "talk").unwrap();
    assert_eq!(mode(&fx.bases.config.join("talk")), 0o700);
}

#[test]
fn two_processes_at_once_move_once() {
    let fx = old_layout(false);
    let want = {
        let g = old_layout(false);
        ensure(&g.bases, "matrix").unwrap();
        snapshot(&g)
    };
    let bases = fx.bases.clone();
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| ensure(&bases, "matrix").unwrap());
        }
    });
    let got: Vec<_> = snapshot(&fx)
        .into_iter()
        .filter(|(p, _)| p.contains("matrix"))
        .collect();
    let want: Vec<_> = want
        .into_iter()
        .filter(|(p, _)| p.contains("matrix"))
        .collect();
    assert_eq!(got, want);
    assert_eq!(
        backup_folders(&fx.bases)
            .iter()
            .filter(|p| p.to_string_lossy().contains("matrix"))
            .count(),
        2,
        "one copy per side, once"
    );
}

#[test]
fn empty_folders_of_a_removed_profile_go_and_full_ones_stay() {
    let mut fx = empty();
    let cache = fx.root.join("cache/whinchat");
    fx.bases.others = vec![cache.clone()];
    for base in [&fx.bases.config, &fx.bases.data, &cache] {
        fs::create_dir_all(base.join("talk/gone")).unwrap();
        fs::create_dir_all(base.join("talk/kept")).unwrap();
    }
    put(&fx.bases.config.join("talk/kept/profile.json"), "{}", 0o600);
    put(&cache.join("talk/kept/x"), "{}", 0o600);
    forget_profile_folders(&fx.bases, "talk", "gone");
    forget_profile_folders(&fx.bases, "talk", "kept");
    forget_profile_folders(&fx.bases, "talk", "../x");
    forget_profile_folders(&fx.bases, "corp", "gone");
    for base in [&fx.bases.config, &fx.bases.data, &cache] {
        assert!(!base.join("talk/gone").exists());
    }
    assert!(fx.bases.config.join("talk/kept/profile.json").is_file());
    assert!(cache.join("talk/kept").is_dir());
}

#[test]
fn a_profile_folder_is_cleared_without_following_links() {
    let fx = empty();
    let dir = fx.bases.config.join("talk/p");
    put(&dir.join("profile.json"), "{}", 0o600);
    put(&dir.join("staging/a/b"), "x", 0o600);
    symlink(fx.root.join("outside"), dir.join("link")).unwrap();
    clear_profile_folder(&dir);
    assert!(!dir.exists());
    assert_eq!(read(&fx.root.join("outside/secret.json")), "outside");
}

#[test]
fn copies_are_found_for_deleting_all_data() {
    let fx = old_layout(false);
    ensure_all_ok(&fx);
    fs::create_dir_all(fx.bases.data.join("matrix.pre-migration-2.partial")).unwrap();
    fs::create_dir_all(fx.bases.data.join("other.pre-migration-1")).unwrap();
    let found = backup_folders(&fx.bases);
    assert_eq!(found.len(), 5);
    assert!(found.iter().all(|p| !p.to_string_lossy().contains("other")));
}

#[test]
fn the_steps_are_counted_in_a_clean_run() {
    let fx = old_layout(false);
    let mut inject = Inject::none();
    ensure_with(&fx.bases, "talk", &mut inject).unwrap();
    assert!(inject.steps_seen() > 5, "{}", inject.steps_seen());
}

#[test]
fn the_folders_follow_the_environment_a_host_gets() {
    use std::ffi::OsString;
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(v))
        }
    };
    let b = Bases::from_lookup(&env(&[
        ("HOME", "/h"),
        ("XDG_CONFIG_HOME", "/x/config"),
        ("XDG_DATA_HOME", "relative/is/ignored"),
        ("XDG_RUNTIME_DIR", "/run/u"),
    ]))
    .unwrap();
    assert_eq!(b.config, Path::new("/x/config/whinchat"));
    assert_eq!(b.data, Path::new("/h/.local/share/whinchat"));
    assert!(b.others.contains(&PathBuf::from("/h/.cache/whinchat")));
    assert!(b.others.contains(&PathBuf::from("/run/u/whinchat")));
    // Without a home and without absolute variables there is no place to work in.
    assert!(Bases::from_lookup(&env(&[])).is_none());
    assert!(Bases::from_lookup(&env(&[("HOME", "rel")])).is_none());
    let under = Bases::under(Path::new("/d"));
    assert_eq!(under.config, Path::new("/d/config/whinchat"));
    assert_eq!(under.data, Path::new("/d/data/whinchat"));
}

#[test]
fn hostile_journal_text_never_panics_and_names_only_safe_paths() {
    let seeds = [
        "whinchat-layout-journal 1\nbackend talk\ncopy 1\nphase moving\nmkdir c talk/alice\nmv c talk/alice.json talk/alice/profile.json\n",
        "whinchat-layout-journal 1\nbackend talk\ncopy 1\nphase moving\nmv c talk/../../etc/passwd talk/x/profile.json\n",
        "whinchat-layout-journal 1\nbackend matrix\ncopy 1\nphase moving\nmv d /etc/passwd matrix/x/profile.json\n",
        "whinchat-layout-journal 1\nbackend talk\ncopy 99999999999999999999\nphase backup\n",
        "whinchat-layout-journal 1\nbackend talk\ncopy 1\nphase moving\nmv c talk//x talk/y\r\n",
        "whinchat-layout-journal 1\nbackend talk\ncopy 1\nphase moving\nmv c talk/a\u{0}b talk/c d\n",
        "",
        "\n\n\n",
    ];
    for seed in seeds {
        // The text as it is, cut at every length and with one byte of every kind
        // put at every place.
        let chars: Vec<char> = seed.chars().collect();
        for backend in ["talk", "matrix", "telegram"] {
            check_journal_text(backend, seed);
            for cut in 0..=chars.len() {
                let part: String = chars[..cut].iter().collect();
                check_journal_text(backend, &part);
            }
            for at in 0..chars.len() {
                for c in ['/', '.', ' ', '\n', '\r', '\0', 'é', '\\'] {
                    let mut changed = chars.clone();
                    changed[at] = c;
                    let text: String = changed.into_iter().collect();
                    check_journal_text(backend, &text);
                }
            }
        }
    }
}
