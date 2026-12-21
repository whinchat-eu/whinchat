//! The translation engines the worker can drive. The worker's loop only knows the [`Engine`]
//! trait, so the protocol, the limits and the sandbox are tested with [`Fake`], a deterministic
//! engine, and the same loop runs the real one.
//!
//! The real engine is an installed program: Mozilla's `bergamot` (bergamot-translator, the
//! engine behind Firefox Translations), started once per request, text on its standard input,
//! translation on its standard output, the model's generated `config.yml` as argument
//! (see [`CommandEngine::bergamot`] and `docs/ai.md`). No C++ code is linked into Whinchat.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineError {
    /// The engine could not be started, ended with an error or wrote something unusable.
    Failed,
    Timeout,
    /// More output than the limit.
    TooLarge,
}

pub trait Engine {
    /// A short name for the "ready" frame.
    fn name(&self) -> &'static str;

    /// Translates `text` with the model in `model_dir` (id `model_id`).
    ///
    /// # Errors
    /// [`EngineError`].
    fn translate(
        &mut self,
        model_dir: &Path,
        model_id: &str,
        text: &str,
    ) -> Result<String, EngineError>;
}

/// A deterministic stand-in for tests and demos: `[<model id>] ` followed by the text in
/// upper case. It translates nothing.
pub struct Fake;

impl Engine for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn translate(
        &mut self,
        _dir: &Path,
        model_id: &str,
        text: &str,
    ) -> Result<String, EngineError> {
        Ok(format!("[{model_id}] {}", text.to_uppercase()))
    }
}

/// An installed program that reads the text on its standard input and writes the translation
/// on its standard output.
pub struct CommandEngine {
    pub program: PathBuf,
    /// Arguments; `{config}` becomes the path of the model's `config.yml`.
    pub args: Vec<String>,
    pub timeout: Duration,
    pub max_output: usize,
    /// Put the stricter system call filter of the engine on the child (the worker is
    /// single-threaded when it starts it; tests inside a multi-threaded test process leave
    /// this off).
    pub confine_child: bool,
}

impl CommandEngine {
    /// `bergamot --bergamot-mode native --model-config-paths <config>`: the command line of
    /// bergamot-translator's `bergamot` program. Its exact options differ between releases;
    /// they are in this one place (and `docs/ai.md` says to check them against the installed
    /// program).
    pub fn bergamot(program: PathBuf, timeout: Duration) -> Self {
        Self {
            program,
            args: [
                "--bergamot-mode",
                "native",
                "--model-config-paths",
                "{config}",
            ]
            .map(String::from)
            .to_vec(),
            timeout,
            max_output: crate::proto::MAX_RESPONSE_BYTES - 1024,
            confine_child: true,
        }
    }
}

impl Engine for CommandEngine {
    fn name(&self) -> &'static str {
        "bergamot"
    }

    fn translate(
        &mut self,
        model_dir: &Path,
        _id: &str,
        text: &str,
    ) -> Result<String, EngineError> {
        let config = model_dir.join("config.yml");
        let args: Vec<String> = self
            .args
            .iter()
            .map(|a| a.replace("{config}", &config.to_string_lossy()))
            .collect();
        let mut cmd = Command::new(&self.program);
        cmd.args(args)
            .env_clear()
            .current_dir(model_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let confine = self.confine_child;
            // SAFETY: between fork and exec in a single-threaded worker: `prctl` and the
            // filter installation (which allocates; no other thread can hold the allocator).
            unsafe {
                cmd.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if confine {
                        whinchat_sandbox::apply_seccomp_only(
                            &whinchat_sandbox::SyscallSet::TranslatorEngine,
                        )
                        .map_err(|e| std::io::Error::other(e.to_string()))?;
                    }
                    Ok(())
                });
            }
        }
        let mut child = cmd.spawn().map_err(|_| EngineError::Failed)?;
        let mut stdin = child.stdin.take().ok_or(EngineError::Failed)?;
        let mut stdout = child.stdout.take().ok_or(EngineError::Failed)?;
        let input = text.as_bytes().to_vec();
        // Both pipes run on their own threads: an engine that fills its output before it has
        // read all input would otherwise deadlock with us.
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let cap = self.max_output;
        let reader = std::thread::spawn(move || {
            let mut out = Vec::new();
            let n = (&mut stdout).take(cap as u64 + 1).read_to_end(&mut out);
            (n.is_ok(), out)
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if Instant::now() >= deadline => break None,
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break None,
            }
        };
        let timed_out = status.is_none();
        if timed_out {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = writer.join();
        let (read_ok, out) = reader.join().map_err(|_| EngineError::Failed)?;
        if timed_out {
            return Err(EngineError::Timeout);
        }
        // Before the status: an engine that writes too much dies of the closed pipe.
        if out.len() > self.max_output {
            return Err(EngineError::TooLarge);
        }
        if !status.is_some_and(|s| s.success()) || !read_ok {
            return Err(EngineError::Failed);
        }
        let mut s = String::from_utf8(out).map_err(|_| EngineError::Failed)?;
        while s.ends_with('\n') {
            s.pop();
        }
        Ok(s)
    }
}

/// Where an installed `bergamot` program is: the folders of `path` (the usual `PATH`) and the
/// well-known ones, an absolute, regular, executable file that is not writable by others.
pub fn find_bergamot(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = path.map_or_default(|p| std::env::split_paths(p).collect());
    dirs.extend(
        [
            "/usr/bin",
            "/usr/local/bin",
            "/opt/bergamot/bin",
            "/app/bin",
        ]
        .map(PathBuf::from),
    );
    if let Some(h) = home {
        dirs.push(h.join(".local/bin"));
    }
    dirs.into_iter()
        .filter(|d| d.is_absolute())
        .map(|d| d.join("bergamot"))
        .find_map(|p| usable(&p))
}

fn usable(p: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(p).ok()?;
    let meta = std::fs::metadata(&real).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o111 == 0 || mode & 0o022 != 0 {
            return None;
        }
    }
    meta.is_file().then_some(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fake_engine_is_deterministic() {
        let mut e = Fake;
        let a = e
            .translate(Path::new("/x"), "en-de-1.0", "Hello world")
            .unwrap();
        assert_eq!(a, "[en-de-1.0] HELLO WORLD");
        assert_eq!(
            a,
            e.translate(Path::new("/y"), "en-de-1.0", "Hello world")
                .unwrap()
        );
    }

    fn sh(script: &str, timeout_ms: u64, max: usize) -> CommandEngine {
        CommandEngine {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            timeout: Duration::from_millis(timeout_ms),
            max_output: max,
            confine_child: false,
        }
    }

    #[test]
    fn the_command_engine_feeds_stdin_and_reads_stdout() {
        let d = tempfile::tempdir().unwrap();
        let mut e = sh("tr a-z A-Z", 5000, 1000);
        assert_eq!(
            e.translate(d.path(), "m", "hello\nworld\n").unwrap(),
            "HELLO\nWORLD"
        );
        // The model's config path is substituted and the environment is empty.
        let mut e = sh("echo \"$0 $1 [${HOME:-nohome}]\"", 5000, 1000);
        e.args = vec![
            "-c".into(),
            "echo \"$0 [${HOME:-nohome}]\"".into(),
            "{config}".into(),
        ];
        let out = e.translate(d.path(), "m", "x").unwrap();
        assert_eq!(
            out,
            format!("{} [nohome]", d.path().join("config.yml").display())
        );
    }

    #[test]
    fn a_failing_slow_or_chatty_engine_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            sh("exit 3", 5000, 100).translate(d.path(), "m", "x"),
            Err(EngineError::Failed)
        );
        assert_eq!(
            sh("sleep 30", 300, 100).translate(d.path(), "m", "x"),
            Err(EngineError::Timeout)
        );
        assert_eq!(
            sh("head -c 100000 /dev/zero | tr '\\0' a", 5000, 1000).translate(d.path(), "m", "x"),
            Err(EngineError::TooLarge)
        );
        assert_eq!(
            sh("printf '\\377\\376'", 5000, 100).translate(d.path(), "m", "x"),
            Err(EngineError::Failed)
        );
        let mut missing = sh("", 100, 100);
        missing.program = PathBuf::from("/nonexistent/bergamot");
        assert_eq!(
            missing.translate(d.path(), "m", "x"),
            Err(EngineError::Failed)
        );
        // Big input with an engine that answers before it reads: no deadlock.
        let big = "x".repeat(300_000);
        assert_eq!(
            sh("echo ok; sleep 0.1", 5000, 100)
                .translate(d.path(), "m", &big)
                .unwrap(),
            "ok"
        );
    }

    #[test]
    fn find_bergamot_wants_a_plain_executable() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("bergamot");
        // (A real `bergamot` elsewhere on this machine does not count.)
        let here =
            || find_bergamot(Some(d.path().as_os_str()), None).filter(|p| p.starts_with(d.path()));
        assert_eq!(here(), None);
        std::fs::write(&bin, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(here(), Some(std::fs::canonicalize(&bin).unwrap()));
            // Writable by others: refused. Not executable: refused.
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o757)).unwrap();
            assert_eq!(here(), None);
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(here(), None);
        }
    }
}
