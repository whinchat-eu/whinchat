//! Whinchat, the Qt Quick front end.

mod bridge;
mod core;
#[cfg(test)]
mod ui_tests;

use std::path::PathBuf;
use std::sync::Arc;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};
#[cfg(all(debug_assertions, feature = "in-process"))]
use whinchat_backend_corp::CorpFactory;
#[cfg(all(debug_assertions, feature = "in-process"))]
use whinchat_backend_matrix::MatrixFactory;
#[cfg(all(debug_assertions, feature = "in-process"))]
use whinchat_backend_selfhosted::TalkFactory;
#[cfg(all(debug_assertions, feature = "in-process"))]
use whinchat_backend_teamserver::TeamserverFactory;
#[cfg(all(debug_assertions, feature = "in-process"))]
use whinchat_backend_telegram::TelegramFactory;
use whinchat_ipc::ProcessBackendFactory;
use whinchat_protocol::BackendFactory;

use crate::core::demo::DemoFactory;
use crate::core::notify::{Clock, NotificationSink, RecordingSink, SystemClock};
use crate::core::options::Options;
use crate::core::process::Control;
use crate::core::{CoreConfig, LocalPaths};

/// The real backends, by id: the one table. A further backend is one more
/// line here (and one in `registry` of `whinchat-host`).
const BACKENDS: &[&str] = &["corp", "talk", "matrix", "telegram", "teamserver"];

/// The factories of the backends and, by backend id, their supervisors.
type Registry = (Vec<Arc<dyn BackendFactory>>, Vec<(String, Control)>);

/// The backends in their own processes (`whinchat-host` at `host`), and their
/// supervisors. The interface process builds no backend of its own here, so it
/// holds no token. The hosts have no session bus: they ask this process for the
/// secrets of their own account (`store`, the direct keyring, opened on first
/// use) over the secret broker of `whinchat-ipc`.
fn process_registry(
    host: &std::path::Path,
    store: Arc<dyn whinchat_protocol::secrets::SecretStore>,
) -> Registry {
    let mut factories: Vec<Arc<dyn BackendFactory>> = Vec::new();
    let mut controls = Vec::new();
    for id in BACKENDS {
        let factory =
            Arc::new(ProcessBackendFactory::new(id, host).with_secret_store(store.clone()));
        controls.push(((*id).to_string(), factory.clone() as Control));
        factories.push(factory);
    }
    (factories, controls)
}

/// `whinchat-host` next to this executable, never found through `PATH`. Debug
/// builds also take the absolute path in `WHINCHAT_HOST` (a developer running
/// `cargo run` without installing).
fn host_executable(env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    let beside =
        ProcessBackendFactory::default_host_exe().unwrap_or_else(|| "whinchat-host".into());
    if cfg!(debug_assertions)
        && !beside.is_file()
        && let Some(p) = env("WHINCHAT_HOST").map(PathBuf::from)
        && p.is_absolute()
        && p.is_file()
    {
        return p;
    }
    beside
}

/// The backends inside this process, for debugging (`--in-process`): the old
/// single-process mode. Debug builds with the feature `in-process` only; a
/// release build links no backend and has no way to create one here.
#[cfg(all(debug_assertions, feature = "in-process"))]
fn in_process_registry() -> Vec<Arc<dyn BackendFactory>> {
    vec![
        Arc::new(CorpFactory),
        Arc::new(TalkFactory::new()),
        Arc::new(MatrixFactory::new()),
        Arc::new(TelegramFactory::new()),
        Arc::new(TeamserverFactory::new()),
    ]
}

#[cfg(not(all(debug_assertions, feature = "in-process")))]
fn in_process_registry() -> Vec<Arc<dyn BackendFactory>> {
    Vec::new()
}

/// Where each backend keeps what is stored for a profile, for
/// `deleteAllLocalData`: the config folder of a corporate profile, the
/// folder of a Talk or Matrix profile. The first account's profile (`""`) is the
/// backend's own config folder: signing out empties it, nothing removes it.
#[cfg(all(debug_assertions, feature = "in-process"))]
fn profile_dir() -> core::ProfileDir {
    let talk = TalkFactory::new();
    let matrix = MatrixFactory::new();
    let teamserver = TeamserverFactory::new();
    Arc::new(move |backend, profile| match backend {
        "corp" if !profile.is_empty() => whinchat_backend_corp::config::profile_dir(profile).ok(),
        "talk" => talk.profile_folder(profile),
        "matrix" => matrix.profile_folder(profile),
        "teamserver" => teamserver.profile_folder(profile),
        _ => None,
    })
}

/// Moves the profile folders of an older version to the layout with one folder
/// per profile (`whinchat_protocol::layout`). It must be done before a host of
/// Talk, Matrix or Telegram starts: the supervisor makes every start wait for it
/// (and tries it itself if this did not), so this runs beside the start of the
/// window; a backend running in this process (debug builds) needs it done first.
/// A failure leaves the old data as it was; it is shown like any backend error.
#[cfg(unix)]
fn migrate_folder_layout(wait: bool) {
    // The folders are read here, on the main thread: the other thread must not
    // read the environment while this one may still change it.
    let Some(bases) = whinchat_protocol::layout::Bases::from_env() else {
        return;
    };
    let run = move || {
        for e in whinchat_protocol::layout::ensure_all(&bases) {
            eprintln!("whinchat: {e}");
        }
    };
    if wait {
        run();
    } else {
        std::thread::spawn(run);
    }
}

/// Where a backend reads the files that go out by path, by (backend, profile): the
/// folders the backends name (`whinchat_protocol::paths`, the same functions the
/// backends use), so the interface copies a large file where the (sandboxed) host
/// may read it.
fn staging_resolver() -> core::StagingResolver {
    Arc::new(whinchat_protocol::paths::staging_path)
}

/// The decoder process for previews, when it is installed beside this program. In a demo
/// the backends draw their previews themselves and nothing is decoded.
fn image_decoder(demo: bool) -> Option<Arc<dyn core::decode::ImageDecoder>> {
    if demo {
        return Some(Arc::new(core::decode::Passthrough));
    }
    #[cfg(unix)]
    {
        let exe = whinchat_ipc::decoder::Decoder::default_exe().filter(|p| p.is_file());
        if exe.is_none() {
            eprintln!(
                "whinchat: whinchat-decoder is missing next to this program, so there are no previews"
            );
        }
        exe.map(|exe| {
            Arc::new(core::decode::ProcessDecoder(
                whinchat_ipc::decoder::Decoder::new(exe),
            )) as Arc<dyn core::decode::ImageDecoder>
        })
    }
    #[cfg(not(unix))]
    None
}

/// Link previews on click. The page is fetched in this process (a demo run uses canned pages and
/// never the network) and parsed by a decoder process of its own, beside this program; without it
/// every preview fails with "not available" (no parser runs in this process).
fn link_previews_config(
    demo: bool,
    paths: &core::LocalPaths,
) -> core::linkpreview::LinkPreviewsConfig {
    use core::linkpreview as lp;
    #[cfg(unix)]
    let parser: Arc<dyn lp::PreviewParser> =
        match whinchat_ipc::decoder::Decoder::default_exe().filter(|p| p.is_file()) {
            Some(exe) => Arc::new(lp::ProcessParser(whinchat_ipc::decoder::Decoder::new(exe))),
            None => Arc::new(lp::NoParser),
        };
    #[cfg(not(unix))]
    let parser: Arc<dyn lp::PreviewParser> = Arc::new(lp::NoParser);
    lp::LinkPreviewsConfig {
        settings: paths
            .settings
            .as_ref()
            .and_then(|p| p.parent())
            .map(|d| d.join(lp::SETTINGS_FILE)),
        fetch: if demo {
            Arc::new(lp::MockFetch::new())
        } else {
            Arc::new(lp::NetFetch::new())
        },
        parser,
    }
}

/// Crash reports: the recorder that keeps local reports (only while the person switched it on),
/// and the service the settings page talks to. A demo run keeps its files in a private temporary
/// folder and never uploads.
fn crash_reports(
    demo: bool,
    paths: &core::LocalPaths,
    rt: &tokio::runtime::Handle,
    ring: whinchat_crashreport::LogRing,
) -> (
    Arc<whinchat_crashreport::Recorder>,
    Arc<core::crashreport::CrashService>,
) {
    use whinchat_crashreport::upload::{FakeUploader, HttpsUploader, Uploader};
    let env = whinchat_crashreport::Environment {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build_id: env!("WHINCHAT_BUILD_ID").to_string(),
        build_profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .to_string(),
        qt_version: String::new(),
    };
    let (dir, settings) = if demo {
        (
            std::env::temp_dir().join(format!("whinchat-demo-crash-{}", std::process::id())),
            None,
        )
    } else {
        (
            paths
                .drafts
                .as_deref()
                .and_then(|d| d.parent())
                .map_or_else(
                    || std::env::temp_dir().join("whinchat-crash-reports"),
                    |d| d.join(core::crashreport::REPORTS_DIR),
                ),
            paths
                .settings
                .as_deref()
                .and_then(|p| p.parent())
                .map(|d| d.join(whinchat_crashreport::config::FILE)),
        )
    };
    let recorder = whinchat_crashreport::Recorder::open(dir, settings, env, ring);
    let uploader: Arc<dyn Uploader> = if demo {
        Arc::new(FakeUploader::default())
    } else {
        Arc::new(HttpsUploader::new())
    };
    let service = core::crashreport::CrashService::new(
        recorder.clone(),
        uploader,
        rt,
        Arc::new(bridge::notify_change),
    );
    core::crashreport::install_global(&service);
    (recorder, service)
}

/// The EXPERIMENTAL plugins: the folder the person puts them in, the state of the switch and the
/// permissions, and the plugin host program beside this one (without it the page says so).
fn plugins_config(paths: &core::LocalPaths) -> Option<core::plugins::PluginsConfig> {
    #[cfg(unix)]
    {
        let (plugin_dir, state_dir) = (paths.plugin_dir.clone()?, paths.plugin_state.clone()?);
        let host_exe = whinchat_ipc::plugin::PluginProcess::default_exe().filter(|p| p.is_file());
        Some(core::plugins::PluginsConfig {
            plugin_dir,
            state_dir,
            host_exe,
            fetch: Arc::new(core::plugins::HttpsFetch::new()),
            process: whinchat_ipc::plugin::PluginConfig::default(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = paths;
        None
    }
}

/// Seconds the local time is ahead of UTC, as Qt knows it.
fn local_offset() -> i32 {
    cxx_qt_lib::QDateTime::current_date_time().offset_from_utc()
}

/// The system clock with the zone rules of Qt: the offset of the local zone at any moment,
/// so a daylight saving change between now and a scheduled time is accounted for.
struct ZoneClock(SystemClock);

impl Clock for ZoneClock {
    fn now_ms(&self) -> i64 {
        self.0.now_ms()
    }

    fn utc_offset_secs(&self) -> i32 {
        self.0.utc_offset_secs()
    }

    fn utc_offset_at(&self, ms: i64) -> i32 {
        let zone = cxx_qt_lib::QTimeZone::system_time_zone();
        cxx_qt_lib::QDateTime::from_msecs_since_epoch(ms, &zone).offset_from_utc()
    }
}

/// Where notifications go: the desktop, or in the demo a list that the settings page shows.
fn notification_sink(demo: bool, rt: &tokio::runtime::Handle) -> Arc<dyn NotificationSink> {
    if demo {
        return Arc::new(RecordingSink::default());
    }
    #[cfg(target_os = "linux")]
    return Arc::new(core::desktop::DbusSink::start(rt));
    #[cfg(not(target_os = "linux"))]
    {
        let _ = rt;
        Arc::new(crate::core::notify::NullSink)
    }
}

/// The tray icon: the desktop's (also in a demo; it shows the demo's unread number).
fn tray_icon(rt: &tokio::runtime::Handle) -> Option<Arc<dyn core::tray::TrayHost>> {
    #[cfg(target_os = "linux")]
    return Some(Arc::new(core::sni::SniTray::start(
        rt,
        core::sni::Bus::Session,
    )));
    #[cfg(not(target_os = "linux"))]
    {
        let _ = rt;
        None
    }
}

fn local_paths(options: &Options, in_process: bool) -> LocalPaths {
    if options.demo {
        // Nothing of a demo run is stored; a settings file only on request.
        return LocalPaths {
            settings: options.settings.clone(),
            roots: options
                .settings
                .iter()
                .filter_map(|p| p.parent().map(PathBuf::from))
                .collect(),
            ..LocalPaths::default()
        };
    }
    let env = |name: &str| std::env::var(name).ok();
    #[cfg_attr(not(all(debug_assertions, feature = "in-process")), allow(unused_mut))]
    let mut paths = match &options.settings {
        // Another settings file: its directory is the only place Whinchat
        // writes to and deletes from; `isolate_environment` moved the
        // backends there too.
        Some(path) => LocalPaths::beside(path.clone(), Vec::new()).with_app_dirs(&env),
        None => LocalPaths::standard(&env),
    };
    // In process mode the host removes what it stored for a profile, through the wire.
    #[cfg(all(debug_assertions, feature = "in-process"))]
    if in_process {
        paths.profile_dir = Some(profile_dir());
    }
    let _ = in_process;
    paths
}

/// The XDG variables for a run with its own settings file: the config, data,
/// cache and state directories of everything Whinchat does lie beside that
/// file, so the profiles and sign-ins of a normal run are neither read nor
/// deleted.
fn isolated_environment(settings: &std::path::Path) -> Vec<(&'static str, PathBuf)> {
    let dir = settings
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_STATE_HOME", "state"),
    ]
    .map(|(name, sub)| (name, dir.join("xdg").join(sub)))
    .into()
}

/// No core file of this process: it holds keys, MLS state and plaintext. Only the soft limit (what
/// the kernel and systemd-coredump read), so programs it starts can still raise theirs. Not
/// `PR_SET_DUMPABLE=0`: that makes `/proc/<pid>/root` unreadable for the desktop portal, which then
/// refuses this process outside Flatpak (docs/sandbox.md, "The interface process").
#[cfg(unix)]
fn no_core_files() {
    // SAFETY: getrlimit and setrlimit on a local struct.
    unsafe {
        let mut core = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_CORE, &raw mut core) == 0 {
            core.rlim_cur = 0;
            let _ = libc::setrlimit(libc::RLIMIT_CORE, &raw const core);
        }
    }
}

fn main() {
    // Debug builds keep the limit of the shell, so a developer can still get a core file.
    #[cfg(unix)]
    if !cfg!(debug_assertions) {
        no_core_files();
    }
    core::perfmark::mark("main", 0);
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("whinchat: {e}");
            eprintln!("{}", core::options::USAGE);
            std::process::exit(2);
        }
    };
    // Both quit at once: no profile, no Qt, no window.
    if options.help {
        println!("{}", core::options::USAGE);
        return;
    }
    if options.version {
        println!(
            "whinchat {} ({})",
            env!("CARGO_PKG_VERSION"),
            env!("WHINCHAT_BUILD_ID")
        );
        return;
    }
    // The demo has no sound devices: its voice messages play and record nothing.
    if options.demo {
        bridge::media::use_fake_audio(true);
    }
    if !options.demo
        && let Some(settings) = &options.settings
    {
        for (name, path) in isolated_environment(settings) {
            // SAFETY: nothing else runs yet (no runtime, no Qt, no other thread).
            unsafe { std::env::set_var(name, path) };
        }
    }
    // The tail of the (already scrubbed) log is kept in memory for a crash report; it is written
    // nowhere unless the person switched crash reports on and something crashed.
    let log_ring = whinchat_crashreport::LogRing::new();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("WHINCHAT_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(whinchat_redact::Scrubbed(log_ring.tee(std::io::stderr)))
        .init();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("the async runtime starts");
    let env = |name: &str| std::env::var(name).ok();
    // The old single-process mode is for developers: debug builds only.
    let in_process = cfg!(all(debug_assertions, feature = "in-process"))
        && !options.demo
        && (options.in_process || env("WHINCHAT_IN_PROCESS").is_some_and(|v| v == "1"));
    let paths = local_paths(&options, in_process);
    // One program per profile, and never one that is older than the files: both end here, before
    // anything of the profile is moved, read into the window or written.
    let _instance = if options.demo {
        None
    } else {
        match core::profilecheck::lock_instance(&paths) {
            Ok(lock) => lock,
            Err(text) => {
                eprintln!("whinchat: {text}");
                std::process::exit(1);
            }
        }
    };
    if !options.demo
        && let Some(file) = core::profilecheck::newer_file(&paths)
    {
        eprintln!("whinchat: {}", core::profilecheck::newer_text(&file));
        std::process::exit(1);
    }
    #[cfg(unix)]
    if !options.demo {
        migrate_folder_layout(in_process);
    }
    let (factories, controls, initial_store): (Vec<Arc<dyn BackendFactory>>, _, _) = if options.demo
    {
        // `WHINCHAT_DEMO_CALL=audio|video`: the first demo account rings once, a few seconds
        // after the start (the synthetic media engine carries the call).
        match env("WHINCHAT_DEMO_CALL").as_deref() {
            Some("audio") => core::demo::script_incoming_call(
                std::time::Duration::from_secs(4),
                whinchat_protocol::CallKind::Audio,
            ),
            Some("video") => core::demo::script_incoming_call(
                std::time::Duration::from_secs(4),
                whinchat_protocol::CallKind::Video,
            ),
            // A picture of the ring (`--view callRinging`) needs one.
            _ if options.view.as_deref() == Some("callRinging") => {
                core::demo::script_incoming_call(
                    std::time::Duration::from_secs(1),
                    if core::demo::audio_only_demo() {
                        whinchat_protocol::CallKind::Audio
                    } else {
                        whinchat_protocol::CallKind::Video
                    },
                );
            }
            _ => {}
        }
        (
            vec![Arc::new(DemoFactory)],
            Vec::new(),
            Some(DemoFactory::seed()),
        )
    } else if in_process {
        // The backends run in this process: they use the direct keyring.
        #[cfg(all(debug_assertions, feature = "in-process"))]
        whinchat_keyring::DirectStore::install();
        (in_process_registry(), Vec::new(), None)
    } else {
        let host = host_executable(&env);
        if !host.is_file() {
            eprintln!(
                "whinchat: the backend program whinchat-host is missing next to this program"
            );
        }
        let (factories, controls) =
            process_registry(&host, Arc::new(whinchat_keyring::DirectStore::new()));
        (factories, controls, None)
    };
    // The message cache keeps its keys in the OS keyring only; without one (or with
    // `WHINCHAT_NO_KEYRING`) there is no cache.
    let key_store =
        (!options.demo && std::env::var_os("WHINCHAT_NO_KEYRING").is_none()).then(|| {
            // Two profiles share the desktop keyring but not the instance lock.
            let settings = options.settings.as_deref();
            Arc::new(core::cache::SystemKeyStore::new(settings)) as Arc<dyn core::cache::KeyStore>
        });
    // The organisation's policy (the demo has none, so screenshots stay the same). Loaded before
    // the crash recorder starts, so a forbidden report is never written, not even by an early panic.
    let policy = if options.demo {
        whinchat_policy::PolicyView::none()
    } else {
        whinchat_policy::load_default()
    };
    let (recorder, crash_service) = crash_reports(options.demo, &paths, rt.handle(), log_ring);
    recorder.set_policy_locked(!policy.crash_reports_allowed());
    whinchat_crashreport::recorder::install_panic_hook(recorder.clone(), "gui");
    // A marker of the previous run that was not removed means that run ended unclean (only
    // looked at, and only written, while crash reports are on).
    recorder.start_run();
    let core = core::Core::start(
        rt.handle(),
        CoreConfig {
            factories,
            paths: paths.clone(),
            language_override: options.language,
            theme_override: options.theme,
            accent_override: options.accent,
            font_scale_override: options.font_scale,
            compact_override: options.compact.then_some(true),
            split_override: options.split.map(|_| true),
            initial_store,
            // The demo never asks; a real run asks only after the person switched it on.
            release_provider: (!options.demo)
                .then(|| Arc::new(core::update::Github) as Arc<dyn core::update::ReleaseProvider>),
            app_version: None,
            key_store,
            notify_sink: Some(notification_sink(options.demo, rt.handle())),
            clock: Some(Arc::new(ZoneClock(SystemClock {
                offset: local_offset,
            })) as Arc<dyn Clock>),
            tray: tray_icon(rt.handle()),
            controls,
            demo_process: options.demo.then(|| options.process.clone()).flatten(),
            staging: (!options.demo).then(staging_resolver),
            decoder: image_decoder(options.demo),
            plugins: (!options.demo).then(|| plugins_config(&paths)).flatten(),
            // The keyring holds the proxy credentials (a real run only).
            secrets: (!options.demo && !in_process).then(|| {
                Arc::new(whinchat_keyring::DirectStore::new())
                    as Arc<dyn whinchat_protocol::secrets::SecretStore>
            }),
            policy,
            // Key lookups and the GnuPG agent: only in a real run, and only on the person's request.
            pgp: (!options.demo).then(core::pgp::Wiring::system),
            link_previews: Some(link_previews_config(options.demo, &paths)),
            crash_reports: Some(crash_service),
            ai: None,
            calls: core::calls::CallsConfig {
                // The demo connects calls through the synthetic engine (no device, no network);
                // a real run uses the sandboxed program next to this one, if it is there.
                media: core::calls::MediaMode::for_run(
                    options.demo,
                    whinchat_media::client::default_exe(),
                ),
                // Real microphones, speakers and cameras only in a real run; the demo and the
                // fake-audio switch use the synthetic ones (a tone, a test pattern).
                devices: if options.demo || std::env::var_os("WHINCHAT_FAKE_AUDIO").is_some() {
                    core::devices::DevicesConfig::default()
                } else {
                    core::devices::DevicesConfig {
                        factory: bridge::devices::qt_factory(),
                    }
                },
                // A changed network restarts ICE at once (a real run only: the demo has none).
                net_watch: (!options.demo).then(core::netwatch::system),
                ..core::calls::CallsConfig::default()
            },
        },
        Arc::new(bridge::notify_change),
    );
    // The real-time calendar mirroring runs by itself only in a real run, and only for
    // pairs the person switched on.
    if !options.demo {
        core.start_calendar_scheduler();
    }
    bridge::install_core(core.clone());
    // `WHINCHAT_DEMO_MLS=1`: a demo chat with an active MLS session (docs/mls.md).
    if options.demo && env("WHINCHAT_DEMO_MLS").is_some() {
        let core = core.clone();
        rt.spawn(async move {
            // Waits for the open conversation's history, at most ten seconds.
            for _ in 0..100 {
                if core.mls_demo_ready() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            core.mls_seed_demo();
        });
    }
    if options.demo && options.view.as_deref() == Some("callList") {
        let core = core.clone();
        rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            core.calls_seed_demo_log();
        });
    }
    if options.screenshot.is_some() || options.ui_report {
        let (width, height) = options.size.unwrap_or((1040, 680));
        bridge::app::install_screenshot(
            serde_json::json!({
                "path": options.screenshot, "open": options.open, "width": width, "height": height,
                "chatAccount": options.chat.as_ref().map(|c| c.0),
                "chatConv": options.chat.as_ref().map(|c| c.1.as_str()),
                "draft": options.draft, "report": options.ui_report,
                "delay": options.delay.unwrap_or(1500),
                "signIn": options.sign_in,
                "area": options.area, "account": options.account, "split": options.split,
                "view": options.view.unwrap_or_default(),
            })
            .to_string(),
        );
    }

    bridge::app::init_web_view();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    // A window that cannot be built (a Qt older than 6.5, a missing QML module) ends the
    // program with a message; without this it would run on with no window at all.
    let no_window = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    if let Some(mut engine) = engine.as_mut() {
        let flag = no_window.clone();
        engine
            .as_mut()
            .on_object_created(move |_, object, _| {
                if object.is_null() {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            })
            .release();
        engine.load(&QUrl::from("qrc:/qt/qml/eu/whinchat/app/qml/Main.qml"));
        core::perfmark::mark("qml-loaded", 0);
    }
    if no_window.load(std::sync::atomic::Ordering::SeqCst) {
        eprintln!(
            "whinchat: the window could not be built (see the QML errors above); \
             it needs Qt 6.5 or newer, this is Qt {}",
            core::support::qt_version()
        );
        core.shutdown();
        drop(engine);
        drop(app);
        recorder.clean_shutdown();
        std::process::exit(1);
    }
    let Some(code) = app.as_mut().map(|app| app.exec()) else {
        return;
    };
    core.shutdown();
    // `exit` runs Qt's global destructors: Qt's own threads must be gone by then. The engine
    // owns the image loader thread (a quit while a picture loaded crashed in it), the
    // application waits for Qt's thread pool.
    drop(engine);
    drop(app);
    if cfg!(debug_assertions) {
        qt_threads_left_at_exit();
    }
    recorder.clean_shutdown();
    std::process::exit(code);
}

/// The line a debug build writes when Qt's threads outlive the teardown.
const QT_THREADS_AT_EXIT: &str = "WHINCHAT-QT-THREADS-AT-EXIT ";

/// Debug builds: says which of Qt's threads still run when the program exits (a test looks for it).
fn qt_threads_left_at_exit() {
    const QT_THREADS: [&str; 4] = [
        "QQuickPixmapRea",
        "QQmlThread",
        "Thread (pooled)",
        "QSGRenderThread",
    ];
    let left = || -> Vec<String> {
        std::fs::read_dir("/proc/self/task")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|t| std::fs::read_to_string(t.path().join("comm")).ok())
            .map(|name| name.trim_end().to_string())
            .filter(|name| QT_THREADS.contains(&name.as_str()))
            .collect()
    };
    // A joined thread can stay listed for a moment while it leaves (after Qt's own code ended).
    for _ in 0..20 {
        if left().is_empty() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    eprintln!("{QT_THREADS_AT_EXIT}{:?}", left());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process that ran `no_core_files` has a soft core limit of 0, read from outside through
    /// `/proc/<pid>/limits`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_that_forbids_core_files_has_a_core_limit_of_zero() {
        use std::io::{BufRead, Write};
        const CHILD: &str = "WHINCHAT_TEST_NO_CORE_CHILD";
        let name = "tests::a_process_that_forbids_core_files_has_a_core_limit_of_zero";
        if std::env::var_os(CHILD).is_some() {
            // From the highest limit allowed (a runner may start with 0 already).
            // SAFETY: getrlimit and setrlimit on a local struct.
            unsafe {
                let mut core = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                libc::getrlimit(libc::RLIMIT_CORE, &raw mut core);
                core.rlim_cur = core.rlim_max;
                libc::setrlimit(libc::RLIMIT_CORE, &raw const core);
            }
            no_core_files();
            println!("ready");
            std::io::stdout().flush().unwrap();
            let _ = std::io::stdin().read_line(&mut String::new());
            return;
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("ready") {
            line.clear();
            assert!(
                out.read_line(&mut line).unwrap() > 0,
                "the child ended early"
            );
        }
        let limits = std::fs::read_to_string(format!("/proc/{}/limits", child.id())).unwrap();
        drop(child.stdin.take());
        let _ = child.wait();
        let row = limits
            .lines()
            .find(|l| l.starts_with("Max core file size"))
            .unwrap();
        let soft = row.split_whitespace().nth(4).unwrap();
        assert_eq!(soft, "0", "{row}");
    }

    #[cfg(all(debug_assertions, feature = "in-process"))]
    #[test]
    fn the_profile_folders_are_the_backends_own_and_never_the_first_accounts() {
        let dir = profile_dir();
        assert!(dir("corp", "").is_none());
        assert!(dir("corp", "../x").is_none());
        assert!(dir("corp", "acct-1").is_some_and(|p| p.ends_with("profiles/acct-1")));
        assert!(dir("talk", "acct-1").is_some_and(|p| p.ends_with("talk/acct-1")));
        assert!(dir("talk", "../x").is_none() && dir("talk", "").is_none());
        assert!(dir("other", "acct-1").is_none());
    }

    #[test]
    fn a_run_with_its_own_settings_file_keeps_everything_beside_it() {
        let env = isolated_environment(std::path::Path::new("/t/run/gui.json"));
        assert_eq!(env.len(), 4);
        assert!(env.iter().all(|(_, p)| p.starts_with("/t/run/xdg")));
        let var = |name: &str| {
            env.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, p)| p.to_string_lossy().into_owned())
        };
        let paths = LocalPaths::beside("/t/run/gui.json".into(), Vec::new()).with_app_dirs(&var);
        assert!(
            paths.roots.iter().all(|r| r.starts_with("/t/run")),
            "{:?}",
            paths.roots
        );
        assert_eq!(
            paths.contents,
            ["/t/run/xdg/cache/whinchat"].map(PathBuf::from)
        );
    }

    #[test]
    fn all_backends_are_registered_as_processes_with_a_supervisor_each() {
        let (factories, controls) = process_registry(
            std::path::Path::new("/nonexistent/host"),
            Arc::new(whinchat_protocol::secrets::MemoryStore::default()),
        );
        let ids: Vec<_> = factories.iter().map(|f| f.id()).collect();
        assert_eq!(ids, BACKENDS);
        let control_ids: Vec<_> = controls.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(control_ids, BACKENDS);
    }

    #[cfg(all(debug_assertions, feature = "in-process"))]
    #[test]
    fn the_in_process_table_has_the_same_backends() {
        let ids: Vec<_> = in_process_registry().iter().map(|f| f.id()).collect();
        assert_eq!(ids, BACKENDS);
    }

    #[test]
    fn the_host_is_found_next_to_the_program_and_never_through_the_path() {
        let beside = host_executable(&|_| None);
        assert!(
            beside.is_absolute() && beside.ends_with("whinchat-host"),
            "{beside:?}"
        );
        // A variable pointing at a file that does not exist changes nothing.
        let same = host_executable(&|_| Some("/nonexistent/whinchat-host".into()));
        assert_eq!(beside, same);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_debug_build_takes_the_host_from_the_environment_only_when_none_is_beside() {
        let exe = std::env::current_exe().unwrap();
        let named = host_executable(&|n| (n == "WHINCHAT_HOST").then(|| exe.display().to_string()));
        if !ProcessBackendFactory::default_host_exe().is_some_and(|p| p.is_file()) {
            assert_eq!(named, exe);
        }
        // A relative path is refused.
        let rel = host_executable(&|_| Some("whinchat-host".into()));
        assert!(rel.is_absolute());
    }
}
