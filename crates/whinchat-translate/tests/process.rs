//! The worker as a real process, with the sandbox on (skipped where the kernel has none): the
//! protocol, the fake engine, the client, and what a hostile engine cannot do.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use whinchat_translate::proto::{
    FrameError, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, Refusal, Request, Response, read_frame,
    write_frame,
};
use whinchat_translate::{TranslateError, Worker, WorkerConfig};

const EXE: &str = env!("CARGO_BIN_EXE_whinchat-translate");

fn sandbox_available() -> bool {
    whinchat_sandbox::landlock_abi() >= 1 && whinchat_sandbox::seccomp_available()
}

fn models() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let m = d.path().join("en-de-1.0");
    std::fs::create_dir(&m).unwrap();
    std::fs::write(m.join("config.yml"), "relative-paths: true\n").unwrap();
    d
}

fn cfg(models: &Path, engine: &str, fake: bool) -> WorkerConfig {
    WorkerConfig {
        exe: PathBuf::from(EXE),
        models: models.to_path_buf(),
        engine: PathBuf::from(engine),
        engine_timeout_secs: 20,
        fake,
    }
}

#[tokio::test]
async fn the_worker_translates_with_the_fake_engine_inside_the_sandbox() {
    if !sandbox_available() {
        eprintln!("no sandbox on this kernel: skipped");
        return;
    }
    let d = models();
    let w = Worker::new(cfg(d.path(), "/nonexistent/engine", true));
    assert_eq!(
        w.translate("en-de-1.0", "Hello there").await.unwrap(),
        "[en-de-1.0] HELLO THERE"
    );
    let (report, engine) = w.status().await.unwrap();
    assert_eq!(engine, "fake");
    assert_eq!(report.profile, "translator");
    assert!(report.fs_rules && report.hardened, "{report:?}");
    assert!(
        report.net_ports.is_empty(),
        "no TCP port at all: {report:?}"
    );
    assert_eq!(report.seccomp, whinchat_sandbox::SeccompState::Kill);
    // Refusals keep the worker; bad arguments never reach it.
    assert_eq!(
        w.translate("en-fr-1.0", "Hello").await,
        Err(TranslateError::Refused(Refusal::NoModel))
    );
    assert_eq!(
        w.translate("../etc", "Hello").await,
        Err(TranslateError::BadArgument)
    );
    assert_eq!(
        w.translate("en-de-1.0", "  ").await,
        Err(TranslateError::BadArgument)
    );
    assert_eq!(
        w.translate("en-de-1.0", &"x".repeat(70_000)).await,
        Err(TranslateError::BadArgument)
    );
    assert_eq!(
        w.translate("en-de-1.0", "Again").await.unwrap(),
        "[en-de-1.0] AGAIN"
    );
    // A killed worker is replaced on the next call.
    w.shutdown().await;
    assert_eq!(
        w.translate("en-de-1.0", "New").await.unwrap(),
        "[en-de-1.0] NEW"
    );
}

#[tokio::test]
async fn a_model_folder_that_is_a_link_is_not_followed() {
    if !sandbox_available() {
        return;
    }
    let d = models();
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), d.path().join("evil")).unwrap();
        let w = Worker::new(cfg(d.path(), "/nonexistent/engine", true));
        assert_eq!(
            w.translate("evil", "Hello").await,
            Err(TranslateError::Refused(Refusal::NoModel))
        );
    }
}

#[tokio::test]
async fn a_worker_that_cannot_start_is_unavailable() {
    let d = models();
    let mut c = cfg(d.path(), "/nonexistent/engine", true);
    c.exe = PathBuf::from("/nonexistent/whinchat-translate");
    assert_eq!(
        Worker::new(c).translate("en-de-1.0", "Hello").await,
        Err(TranslateError::Unavailable)
    );
}

/// Raw frames to the process: hostile input ends the worker without a panic or a hang.
#[test]
fn hostile_frames_end_the_worker_cleanly() {
    if !sandbox_available() {
        return;
    }
    let d = models();
    let run = |input: &[u8]| {
        let mut child = Command::new(EXE)
            .args(["--models"])
            .arg(d.path())
            .args(["--engine", "/nonexistent/engine", "--fake"])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let _ = stdin.write_all(input);
        drop(stdin);
        let mut out = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        let status = child.wait().unwrap();
        (status, out)
    };
    // The first frame is always "ready".
    let (status, out) = run(b"");
    assert!(status.success());
    let ready: Option<Response> = read_frame(&mut &out[..], MAX_RESPONSE_BYTES).unwrap();
    assert!(matches!(ready, Some(Response::Ready { .. })));
    for bad in [
        &[0u8, 0, 0, 0][..],
        &[0xff, 0xff, 0xff, 0xff],
        &[0, 0, 0, 5, b'{', b'n', b'o', b'}', b'!'],
        &[0, 0, 0, 9, b'{'],
        &[0, 1, 0, 0],
    ] {
        let (status, _) = run(bad);
        assert_eq!(status.code(), Some(4), "{bad:?}");
    }
    // A request frame with a valid shape but a hostile model name is refused, not fatal.
    let mut one = Vec::new();
    write_frame(
        &mut one,
        &Request::Translate {
            id: 1,
            model: "../..".into(),
            text: "x".into(),
        },
        MAX_REQUEST_BYTES,
    )
    .unwrap();
    let (status, out) = run(&one);
    assert!(status.success());
    let mut r = &out[..];
    let _ready: Response = read_frame(&mut r, MAX_RESPONSE_BYTES).unwrap().unwrap();
    assert_eq!(
        read_frame::<Response, _>(&mut r, MAX_RESPONSE_BYTES),
        Ok(Some(Response::Refused {
            id: 1,
            why: Refusal::BadRequest
        }))
    );
}

/// What an engine that runs hostile code cannot do. The engine here is a Python program (when
/// there is one in `/usr/bin`) started by the sandboxed worker exactly like the real engine; it
/// reports what it could do.
#[tokio::test]
async fn an_engine_cannot_reach_the_network_other_files_or_other_programs() {
    let python = "/usr/bin/python3";
    if !sandbox_available() || !Path::new(python).exists() {
        eprintln!("no sandbox or no python3: skipped");
        return;
    }
    let d = models();
    // Something outside the models folder that a hostile engine would like to read or write.
    let secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(secret.path(), b"secret").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let script = format!(
        r#"
import os, socket, subprocess, sys
sys.stdin.read()
out = []
def probe(name, f):
    try:
        f()
        out.append(name + "=OPEN")
    except OSError:
        out.append(name + "=blocked")
def tcp():
    s = socket.socket(); s.settimeout(2); s.connect(("127.0.0.1", {port}))
def udp():
    socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
def unix():
    socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
def read_other():
    open({secret:?}, "rb").read()
def read_etc():
    open("/etc/passwd", "rb").read()
def write_models():
    open("evil.txt", "w").write("x")
def write_tmp():
    open("/tmp/whinchat-translate-escape", "w").write("x")
def run_program():
    subprocess.run(["/usr/bin/id"], capture_output=True, check=True)
def kill_other():
    os.kill(os.getppid(), 0)
def kill_init():
    os.kill(1, 0)
probe("tcp", tcp); probe("udp", udp); probe("unix", unix)
probe("read_other", read_other); probe("read_etc", read_etc)
probe("write_models", write_models); probe("write_tmp", write_tmp)
probe("run_program", run_program); probe("kill_parent", kill_other); probe("kill_init", kill_init)
# What must work: reading the model's own folder.
print(open("config.yml").read().strip().replace("\n", " "))
print(" ".join(out))
"#,
        secret = secret.path().to_string_lossy()
    );
    let mut c = cfg(d.path(), python, false);
    c.engine_timeout_secs = 30;
    let w = Worker::new(c);
    // The test-only `--engine-arg` flag is passed through the environment-free command line:
    // the worker is started by hand here.
    drop(w);
    let mut child = Command::new(EXE)
        .arg("--models")
        .arg(d.path())
        .args(["--engine", python, "--timeout", "30"])
        .args(["--engine-arg", "-I", "--engine-arg", "-c", "--engine-arg"])
        .arg(&script)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let ready: Response = read_frame(&mut stdout, MAX_RESPONSE_BYTES)
        .unwrap()
        .unwrap();
    assert!(matches!(ready, Response::Ready { .. }), "{ready:?}");
    write_frame(
        &mut stdin,
        &Request::Translate {
            id: 1,
            model: "en-de-1.0".into(),
            text: "probe".into(),
        },
        MAX_REQUEST_BYTES,
    )
    .unwrap();
    let answer: Result<Option<Response>, FrameError> = read_frame(&mut stdout, MAX_RESPONSE_BYTES);
    drop(stdin);
    let status = child.wait().unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let Ok(Some(Response::Translated { text, .. })) = answer else {
        panic!("no translation: {answer:?} status {status:?} stderr {err}");
    };
    assert!(
        text.contains("relative-paths: true"),
        "the model folder is readable: {text}"
    );
    for probe in [
        "tcp",
        "udp",
        "unix",
        "read_other",
        "read_etc",
        "write_models",
        "write_tmp",
        "run_program",
        "kill_parent",
        "kill_init",
    ] {
        assert!(
            text.contains(&format!("{probe}=blocked")),
            "{probe}: {text}"
        );
    }
    // Nobody connected to the local listener.
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
    let _ = Duration::from_secs(0);
}
