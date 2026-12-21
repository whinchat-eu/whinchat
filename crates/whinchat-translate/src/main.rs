//! `whinchat-translate`: translates text for the interface inside a sandbox with no network,
//! read-only access to the models folder, and the right to start exactly one program, the
//! engine. It reads framed requests on standard input and answers on standard output; see
//! `whinchat_translate::proto` and `docs/ai.md`.
//!
//! Arguments (from the interface, which is trusted): `--models <dir> --engine <absolute path>
//! [--timeout <seconds>] [--fake]`. It puts the sandbox on itself before it reads the first
//! byte and refuses to run when the system cannot enforce it.

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::io::{BufReader, BufWriter};
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::time::Duration;

    use whinchat_translate::engine::{CommandEngine, Engine};
    use whinchat_translate::proto::{MAX_RESPONSE_BYTES, Response, write_frame};

    std::panic::set_hook(Box::new(|info| {
        let at = info
            .location()
            .map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        eprintln!("whinchat-translate: internal error at {at}");
    }));
    // SAFETY: first thing in `main`; nothing was opened and no thread exists yet.
    unsafe { whinchat_sandbox::close_inherited_fds(None) };
    // SAFETY: nothing else runs yet; the process is single-threaded.
    unsafe { whinchat_sandbox::scrub_env(&["WHINCHAT_SANDBOX"], &[]) };

    let mut models: Option<PathBuf> = None;
    let mut engine: Option<PathBuf> = None;
    let mut timeout = 60u64;
    let mut fake = false;
    // Test builds only: another command line for the engine program (see the tests).
    let mut engine_args: Vec<String> = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--models") => models = args.next().map(PathBuf::from),
            Some("--engine") => engine = args.next().map(PathBuf::from),
            Some("--timeout") => {
                timeout = args
                    .next()
                    .and_then(|v| v.to_str().and_then(|s| s.parse().ok()))
                    .filter(|t| (1..=600).contains(t))
                    .unwrap_or(0);
            }
            Some("--fake") if cfg!(feature = "fake-engine") => fake = true,
            Some("--engine-arg") if cfg!(feature = "fake-engine") => {
                engine_args.extend(args.next().and_then(|v| v.into_string().ok()));
            }
            _ => {
                eprintln!("whinchat-translate: bad arguments");
                return ExitCode::from(2);
            }
        }
    }
    let (Some(models), Some(engine), true) = (
        models.filter(|m| m.is_absolute()),
        engine.filter(|e| e.is_absolute()),
        timeout != 0,
    ) else {
        eprintln!("whinchat-translate: bad arguments");
        return ExitCode::from(2);
    };
    let profile = whinchat_sandbox::Profile::translator(&models, &engine);
    let report = match profile.apply() {
        Ok(r) => r,
        Err(e) => {
            // Fail closed: no sandbox, no translation.
            eprintln!("whinchat-translate: {e}");
            return ExitCode::from(3);
        }
    };
    let mut engine: Box<dyn Engine> = if fake {
        #[cfg(feature = "fake-engine")]
        {
            Box::new(whinchat_translate::engine::Fake)
        }
        #[cfg(not(feature = "fake-engine"))]
        {
            return ExitCode::from(2);
        }
    } else {
        let mut e = CommandEngine::bergamot(engine, Duration::from_secs(timeout));
        if !engine_args.is_empty() {
            e.args = engine_args;
        }
        Box::new(e)
    };
    let mut input = BufReader::with_capacity(64 * 1024, std::io::stdin().lock());
    let mut output = BufWriter::new(std::io::stdout().lock());
    let ready = Response::Ready {
        sandbox: report,
        engine: engine.name().to_string(),
    };
    if write_frame(&mut output, &ready, MAX_RESPONSE_BYTES).is_err() {
        return ExitCode::from(4);
    }
    match whinchat_translate::worker::serve(&mut input, &mut output, &models, engine.as_mut()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("whinchat-translate: bad request stream ({e})");
            ExitCode::from(4)
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("whinchat-translate: Unix only");
    std::process::ExitCode::from(2)
}
