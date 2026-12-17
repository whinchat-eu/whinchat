//! `whinchat-plugin-host` (EXPERIMENTAL): one plugin, one process. Reads framed requests on
//! standard input, answers on standard output (`whinchat_ipc::plugin`). It puts the sandbox
//! on itself before it reads the first byte and refuses to run when the system cannot
//! enforce it (exit status 3). See `docs/plugins.md` and `docs/sandbox.md`.

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::io::{BufReader, BufWriter};
    use std::process::ExitCode;

    use whinchat_plugin_host::runtime::Limits;
    use whinchat_plugin_host::service::{Exit, serve};

    std::panic::set_hook(Box::new(|info| {
        let at = info
            .location()
            .map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        eprintln!("whinchat-plugin-host: internal error at {at}");
    }));
    // Only standard input and output: a descriptor leaked by the parent would stay
    // readable and writable inside the sandbox.
    // SAFETY: first thing in `main`; nothing was opened and no thread exists yet.
    unsafe { whinchat_sandbox::close_inherited_fds(None) };
    // Nothing of the environment is needed (the developer switch excepted).
    // SAFETY: nothing else runs yet; the process is single-threaded.
    unsafe { whinchat_sandbox::scrub_env(&["WHINCHAT_SANDBOX"], &[]) };
    let report = match whinchat_sandbox::Profile::plugin_host().apply() {
        Ok(r) => r,
        Err(e) => {
            // Fail closed: no sandbox, no plugin.
            eprintln!("whinchat-plugin-host: {e}");
            return ExitCode::from(3);
        }
    };
    let input = BufReader::with_capacity(64 * 1024, std::io::stdin());
    let output = BufWriter::new(std::io::stdout());
    match serve(input, output, report, Limits::default()) {
        Exit::Closed => ExitCode::SUCCESS,
        Exit::Protocol(why) => {
            eprintln!("whinchat-plugin-host: protocol error ({why})");
            ExitCode::from(4)
        }
        Exit::Io(why) => {
            eprintln!("whinchat-plugin-host: {why}");
            ExitCode::from(4)
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("whinchat-plugin-host: Unix only");
    std::process::ExitCode::from(2)
}
