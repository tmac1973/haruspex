//! `haruspex-server`: Haruspex with no window. It runs the same core and
//! services as the desktop app and serves the browser client over HTTPS, on
//! the port and with the access Settings → Remote control saved.
//!
//! ```text
//! haruspex-server [--config FILE] [--data-dir DIR] [--resources DIR] [--web DIR]
//!                 [--port N] [--bind-all] [--pair NAME [--admin]]
//!                 [--cert FILE --key FILE] [--trusted-proxy ADDR]...
//!                 [--metrics-token-file FILE]
//!                 [--notify-email-to ADDR [--notify-email-account ACCOUNT]]
//! haruspex-server audit [--since TIME] [--user NAME] [--limit N] [--json]
//! ```
//!
//! A config file (`--config`, else `/etc/haruspex-server/config.toml`) can
//! set any of those but `--pair`; the command line wins over it.
//!
//! `--pair NAME` adds a device and prints a link that pairs a browser with
//! it, valid for 10 minutes. With `--admin` the device has Settings, which on
//! a server makes it the administrator: there is no window to do that.

mod admin;
mod audit;
mod backup;
mod host;
mod metrics;
mod options;
mod settings_rpc;
mod tools;
mod user_export;
mod users;

use std::sync::Arc;

use haruspex_core::events::EventBus;
use haruspex_services::db::InstanceDb;
use haruspex_services::owner::api::{self, OwnerApi};
use haruspex_services::owner::clients::Scope;
use haruspex_services::sync_util::LockExt;
use host::{Server, ServerHost};
use options::Options;

fn main() {
    // Started by the server itself to run one sandboxed command or Python:
    // nothing else may start first (a new user namespace needs a single
    // thread).
    haruspex_services::command_sandbox::run_helper_if_asked();
    // Started from an npm script, it would hand that script's PATH and npm
    // config to every command it runs (see `drop_npm_launch_env`).
    haruspex_services::env_util::drop_npm_launch_env();
    let options = match Options::load(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n\n{}", options::USAGE);
            std::process::exit(2);
        }
    };
    if options.help {
        println!("{}", options::USAGE);
        return;
    }
    haruspex_services::app_log::init();
    // Before any secret is touched: the server's keychain entries are its own.
    haruspex_services::secrets::use_service(SECRET_SERVICE);
    if options.command != options::Command::Serve {
        if let Err(e) = one_off(&options) {
            log::error!("[server] {e}");
            eprintln!("haruspex-server: {e}");
            std::process::exit(1);
        }
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime");
    if let Err(e) = runtime.block_on(run(options)) {
        log::error!("[server] {e}");
        eprintln!("haruspex-server: {e}");
        std::process::exit(1);
    }
}

/// The system keychain service the server files its secrets under. Until it
/// had one of its own it shared the desktop app's, [`OLD_SECRET_SERVICE`],
/// and on a computer running both, a secret saved by one overwrote the
/// other's.
const SECRET_SERVICE: &str = "com.haruspex.server";
const OLD_SECRET_SERVICE: &str = "com.haruspex.app";

/// Point the secret store at `data`, and the first time, copy the secrets
/// the server saved under the desktop app's keychain service into its own.
fn init_secrets(data: &std::path::Path) {
    haruspex_services::secrets::init(data.to_path_buf());
    match haruspex_services::secrets::move_from_service(OLD_SECRET_SERVICE) {
        Ok(0) => {}
        Ok(n) => log::info!(
            "[server] Moved {n} saved secrets to the keychain service {SECRET_SERVICE}; \
             the copies under {OLD_SECRET_SERVICE} are left for the desktop app"
        ),
        Err(e) => log::warn!("[server] Could not move the saved secrets to {SECRET_SERVICE}: {e}"),
    }
}

/// `haruspex-server backup FILE`, `restore FILE`, the user commands and
/// `audit`. What changes the server goes in its audit log.
fn one_off(options: &Options) -> Result<(), String> {
    let data = options.folders()?.data;
    run_one_off(options, &data)?;
    let (action, target) = match &options.command {
        options::Command::AddUser(name) => ("user_add", Some(name.as_str())),
        options::Command::ResetPassword(name) => ("user_set_password", Some(name.as_str())),
        options::Command::SetDeploy { name, .. } => ("user_set_deploy", Some(name.as_str())),
        options::Command::DeleteUserData(id) => ("delete_user_data", Some(id.as_str())),
        options::Command::ExportUser { name, .. } => ("export_user", Some(name.as_str())),
        options::Command::ImportUser(_) => ("import_user", options.name.as_deref()),
        options::Command::Backup(_) => ("backup", None),
        options::Command::Restore(_) => ("restore", None),
        options::Command::Users | options::Command::Audit | options::Command::Serve => {
            return Ok(())
        }
    };
    audit::record_cli(&data, action, target);
    Ok(())
}

fn run_one_off(options: &Options, data: &std::path::Path) -> Result<(), String> {
    let data = data.to_path_buf();
    match &options.command {
        options::Command::Audit => {
            let since = options
                .since
                .as_deref()
                .map(|t| audit::parse_since(t, chrono::Utc::now()))
                .transpose()?;
            let q = haruspex_core::db::AuditQuery {
                since,
                who: options.user.clone(),
                limit: options.limit,
            };
            println!("{}", audit::list(&data, &q, options.json)?);
        }
        options::Command::AddUser(name) => {
            std::fs::create_dir_all(&data)
                .map_err(|e| format!("Can't create {}: {e}", data.display()))?;
            println!(
                "{}",
                users::add(&data, name, options.admin, options.password_file.as_deref())?
            );
        }
        options::Command::ResetPassword(name) => println!(
            "{}",
            users::reset_password(&data, name, options.password_file.as_deref())?
        ),
        options::Command::SetDeploy { name, may_deploy } => {
            println!("{}", users::set_deploy(&data, name, *may_deploy)?);
        }
        options::Command::Users => println!("{}", users::list(&data)?),
        options::Command::DeleteUserData(id) => {
            init_secrets(&data);
            println!("{}", users::delete_left(&data, id)?);
        }
        options::Command::Backup(file) => {
            let pass = backup::passphrase(options.passphrase_file.as_deref(), true)?;
            if pass.is_some() {
                init_secrets(&data);
            }
            let r = match (options.encrypt, pass.as_deref()) {
                (true, Some(p)) => backup::backup_encrypted(&data, file, options.with_models, p)?,
                (true, None) => {
                    return Err(
                        "--encrypt needs a passphrase: give one with --passphrase-file, \
                         HARUSPEX_BACKUP_PASSPHRASE or at the prompt."
                            .into(),
                    )
                }
                (false, p) => backup::backup(&data, file, options.with_models, p)?,
            };
            println!(
                "Backed up {} to {} ({:.1} MB).",
                data.display(),
                r.file.display(),
                r.bytes as f64 / 1e6
            );
            match r.manifest.secrets {
                Some(n) => println!("{n} saved secrets are in it, encrypted with your passphrase."),
                None => println!("Saved secrets were left out: no passphrase."),
            }
            if options.encrypt {
                println!("The whole backup is encrypted with it: restore needs it too.");
            }
            println!("Left out: {}", r.manifest.left_out.join(", "));
        }
        options::Command::Restore(file) => {
            let pass = backup::passphrase(options.passphrase_file.as_deref(), false)?;
            let r = backup::restore(&data, file, pass.as_deref())?;
            println!(
                "Restored the backup from {} (Haruspex {}) into {}.",
                r.manifest.created_at,
                r.manifest.app_version,
                data.display()
            );
            match (r.manifest.secrets, r.secrets) {
                (_, Some(n)) => println!("{n} saved secrets restored."),
                (Some(n), None) => println!(
                    "The backup has {n} saved secrets; without the passphrase they were left out. \
                     Restore again with it, or enter them in Settings."
                ),
                (None, None) => {
                    println!("The backup has no saved secrets: enter them in Settings.")
                }
            }
            if let Some(prev) = r.previous {
                println!("What it replaced is in {}.", prev.display());
            }
        }
        options::Command::ExportUser { name, file } => {
            let pass = backup::passphrase(options.passphrase_file.as_deref(), true)?;
            let secrets = match &pass {
                Some(_) => {
                    haruspex_services::secrets::init(data.clone());
                    let id = user_export::user_id(&data, name)?;
                    Some(haruspex_services::secrets::export_prefixed(&format!(
                        "u:{id}:"
                    ))?)
                }
                None => None,
            };
            let r = user_export::export(&data, name, file, secrets.as_ref().zip(pass.as_deref()))?;
            println!(
                "Exported {} to {} ({:.1} MB).",
                r.manifest.name,
                file.display(),
                r.bytes as f64 / 1e6
            );
            match r.manifest.secrets {
                Some(n) => println!("{n} saved secrets are in it, encrypted with your passphrase."),
                None => println!("Their saved secrets were left out: no passphrase."),
            }
        }
        options::Command::ImportUser(file) => {
            let pass = backup::passphrase(options.passphrase_file.as_deref(), false)?;
            let r = user_export::import(
                &data,
                file,
                options.name.as_deref(),
                |who| users::password(options.password_file.as_deref(), who),
                options.admin,
                pass.as_deref(),
            )?;
            println!(
                "Added {}{}, with their data. They have no shell and no folders beyond their own: \
                 set those in Settings → Users.",
                r.name,
                if r.admin { ", an admin" } else { "" }
            );
            if let Some(n) = r.secrets {
                println!("{n} saved secrets imported.");
            }
        }
        options::Command::Serve => {}
    }
    Ok(())
}

async fn run(options: Options) -> Result<(), String> {
    let started = std::time::Instant::now();
    let folders = options.folders()?;
    for dir in [&folders.data, &folders.cache] {
        std::fs::create_dir_all(dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    }
    // Held while the server runs, so a restore can't change the data under it.
    let _lock = backup::lock(&folders.data)?;
    let (server, owner) = build(folders).await?;
    let owner = Arc::new(owner);
    let _ = server.owner_api.set(Arc::downgrade(&owner));
    let _ = server.cli_owner.set(options.cli_owner());
    let host = ServerHost(server.clone());
    let notifier = tools::notifier(
        &server.core.scopes,
        options.notify_email_to.as_deref(),
        options.notify_email_account.as_deref(),
    )?;
    tools::wire(&host, notifier);

    if let (Some(cert), Some(key)) = (&options.cert, &options.key) {
        owner.use_certificate_files(cert.clone(), key.clone());
    }
    if !options.trusted_proxies.is_empty() {
        owner.set_trusted_proxies(options.trusted_proxies.clone());
    }
    if let Some(file) = &options.metrics_token_file {
        let source = Arc::new(metrics::ServerMetrics {
            server: server.clone(),
            started,
        });
        let m = haruspex_services::owner::metrics::Metrics::from_token_file(file, source)?;
        owner.set_metrics(Arc::new(m));
        log::info!("[server] metrics at /api/v1/metrics");
    }
    owner.set_preview(server.preview.clone());
    // Sign in with Google is retired (#1605); an old config still starts.
    if options.google_client.is_some() {
        log::warn!(
            "[server] --google-client does nothing now: Sign in with Google is retired. \
             Remove it; Google comes through the Google Workspace card in Settings → MCP servers."
        );
    }
    let config = options::owner_config(&server.db, &options);
    *owner.wanted_owner.lock_or_recover() = Some(config);
    // Guest chat as Settings → Guest chat saved it, on the port and network
    // the server already serves: behind a reverse proxy on loopback, turning
    // it on mustn't open the port to every network.
    owner.set_guest_opens_network(false);
    if let Some(config) = haruspex_services::owner::guest::saved_config(&server.db).await {
        haruspex_services::owner::guest::want(&owner, Some(config))?;
        log::info!("[server] guest chat is on");
    }
    let status = api::reconcile(&owner, &host).await?;
    log::info!(
        "[server] serving on https://{}:{}/",
        status.address.as_deref().unwrap_or("127.0.0.1"),
        status.port.unwrap_or_default()
    );
    if let Some(fingerprint) = &status.fingerprint {
        log::info!("[server] certificate SHA-256 {fingerprint}");
    }
    if let Some(name) = &options.pair {
        if server.db.has_users()? {
            return Err(
                "This server has users: sign in with a name and password, and add \
                 devices in Settings → Remote control."
                    .into(),
            );
        }
        let scopes: &[Scope] = if options.admin {
            &Scope::ALL
        } else {
            &[Scope::Read, Scope::Drive, Scope::Approve]
        };
        let created = api::create_client(&owner, name, scopes, None)?;
        println!(
            "Open https://{}:{}/#pair={} within 10 minutes to pair a browser as \"{name}\".",
            status
                .hostname
                .as_deref()
                .or(status.address.as_deref())
                .unwrap_or("127.0.0.1"),
            status.port.unwrap_or_default(),
            created.pair_code
        );
    }

    // llama-server as Settings → Inference has it, in the background: a
    // model load can take a minute, and a browser can watch it start.
    {
        let host = host.clone();
        tokio::spawn(async move {
            let s = &host.0;
            let llama_host: haruspex_services::server::Host = Arc::new(host.clone());
            if let Err(e) =
                haruspex_services::server::restart_from_settings(&llama_host, &s.llama, &s.db).await
            {
                log::warn!("[server] llama-server not started: {e}");
            }
        });
    }

    wait_for_stop().await;
    log::info!("[server] stopping");
    owner.shutdown().await;
    let s = &server;
    s.mcp.stop_all().await;
    // Background commands never outlive the server, and their ending then
    // is no news to give anyone.
    s.bg_watch.stop();
    // What ends while the server stops waits in the registry for its next start.
    s.task_notices.stop();
    s.auto_fix.stop();
    s.code_bg.stop_all().await;
    s.email_watch.stop_all();
    // Before the video whisper-server: an event being logged holds a lease
    // on it.
    s.cameras.stop_all().await;
    let _ = s.llama.stop().await;
    s.speech_to_text.stop().await;
    s.pocket_tts.stop().await;
    let _ = s.video_whisper.0.stop().await;
    let _ = s.koko.stop().await;
    s.image_engine.stop().await;
    s.web.session.shutdown().await;
    Ok(())
}

/// Ctrl-C, or SIGTERM from a service manager.
async fn wait_for_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let Ok(mut term) = signal(SignalKind::terminate()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// The server's own folders, which an unattended command may not name.
fn own_dirs(folders: &host::Folders) -> Vec<haruspex_services::command_run::OwnDir> {
    use haruspex_services::command_run::OwnDir;
    vec![
        OwnDir {
            path: Some(folders.data.clone()),
            label: "data directory",
            only_if_ours: false,
        },
        OwnDir {
            path: Some(folders.cache.clone()),
            label: "cache directory",
            only_if_ours: false,
        },
        OwnDir {
            path: folders.resources.clone(),
            label: "install directory",
            only_if_ours: true,
        },
    ]
}

/// `run_python`'s runner, confined as the desktop app confines it: in the
/// operating system's sandbox (`command_sandbox`), with Python and its
/// packages under the cache folder, and the server's own data hidden.
fn python_runner(
    folders: &host::Folders,
) -> Arc<dyn haruspex_core::tools::native::python::PythonSandboxRunner> {
    use haruspex_core::tools::native::python::{
        discover_uv_binary, PythonSandboxConfig, UvPythonSandboxRunner,
    };
    let mut config = PythonSandboxConfig::in_dir(&folders.cache.join("python"));
    config.uv_path = haruspex_services::runtimes::uv_path()
        .ok()
        .or_else(discover_uv_binary);
    let own = vec![folders.data.clone()];
    haruspex_services::command_sandbox::set_hidden_folders(own.clone());
    config.command_wrapper = Some(Arc::new(
        haruspex_services::command_sandbox::OsPythonCommandWrapper::new(own),
    ));
    Arc::new(UvPythonSandboxRunner::new(config))
}

/// The database, core, its turn services and job runner, and every service
/// the host commands reach, as the desktop app's setup builds them, less the
/// window.
async fn build(folders: host::Folders) -> Result<(Arc<Server>, OwnerApi), String> {
    let data = folders.data.clone();
    haruspex_services::app_log::log_panics_in(&data);
    let moving = data.clone();
    tokio::task::spawn_blocking(move || init_secrets(&moving))
        .await
        .map_err(|e| format!("The secret store's setup failed: {e}"))?;
    let db = InstanceDb::open(&data.join("haruspex.db"))
        .map_err(|e| format!("Failed to initialize database: {e}"))?;
    if let Err(e) = haruspex_core::settings::seed_music_models(&db) {
        log::warn!("[settings] seeding the music models: {e}");
    }
    // With users, each has `users/<id>/` of their own: the first start with
    // them moves what is here to the first admin.
    let user_files = if haruspex_core::user_files::prepare(&db, &data)? {
        // Each user works in their own folder, `--workspaces`/<name>.
        let workspaces = haruspex_core::workspaces::Workspaces::new(&folders.workspaces);
        workspaces.prepare(&db)?;
        haruspex_core::scope::UserFilesMode::PerUser {
            workspaces: Some(folders.workspaces.clone()),
            // The skills Haruspex ships go into each user's `skills/`.
            prepare: Some(Arc::new(|paths: &haruspex_core::scope::UserPaths| {
                haruspex_services::skills::seed_shipped_in(&paths.root)
            })),
        }
    } else {
        // The skills Haruspex ships go into `<data>/skills`, as the app puts them.
        haruspex_services::skills::seed_shipped_in(&data);
        haruspex_core::scope::UserFilesMode::Shared
    };
    for kind in [
        haruspex_services::orphans::MCP,
        haruspex_services::orphans::SIDECARS,
        haruspex_services::video::tasks::ORPHAN_KIND,
    ] {
        haruspex_services::orphans::sweep_in(&data, kind);
    }
    let events = EventBus::default();
    let models = Arc::new(haruspex_services::models::ModelManager::new_in(
        &data,
        events.clone(),
    ));
    let redactor = haruspex_core::secrets::SecretRedactor::new();
    haruspex_services::secrets::attach_core_redactor(redactor.clone());
    let web = haruspex_services::proxy::WebHandles::new(
        Arc::new(db.clone()),
        &tokio::runtime::Handle::current(),
    );
    let core = haruspex_core::HaruspexCore::new(haruspex_core::HaruspexCoreConfig {
        db: Arc::new(db.clone()),
        models_dir: models.models_dir().to_path_buf(),
        events: events.clone(),
        queue: Arc::new(haruspex_core::inference_queue::InferenceQueue::new()),
        secrets: Arc::new(haruspex_services::secrets::AppSecretStore),
        redactor,
        screen: Arc::new(haruspex_core::tools::delegates::NoopScreenCaptureService),
        keep_awake: Arc::new(haruspex_core::keep_awake::NoopKeepAwakeGuard),
        python: Some(python_runner(&folders)),
        web_research: Some(Arc::new(
            haruspex_services::proxy::ProxyWebResearchService::new(
                db.clone(),
                web.clone(),
                Arc::new(|_| {}),
            ),
        )),
        email: Some(Arc::new(
            haruspex_services::email::service::ImapEmailService {
                alert_sender: Some(haruspex_services::camera::commands::camera_alert_send_headless),
            },
        )),
        tools: None,
        user_files,
    })
    .with_work_folder(&folders.workspaces);
    let core = Arc::new(core);
    {
        // The email and calendar accounts from before there were users go to
        // the first admin. The secret store blocks; keep it off the runtime's
        // threads.
        let core = core.clone();
        let data = data.clone();
        tokio::task::spawn_blocking(move || {
            let Some(admin) = haruspex_core::user_files::first_admin(&data)? else {
                return Ok(());
            };
            let admin_db = core.scopes.get(Some(&admin))?.db;
            haruspex_core::settings::personal::give_accounts(
                &core.db,
                &admin,
                &admin_db,
                &*core.secrets,
            )
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    {
        // Each user's old Trash and unused files, as the app clears them at
        // its start. Waited for: nothing may be saving a file meanwhile.
        let scopes = core.scopes.clone();
        let cleared = tokio::task::spawn_blocking(move || {
            let now = haruspex_core::time_util::now_ms();
            for scope in scopes.all() {
                haruspex_services::housekeeping::run(&scope.db, &scope.paths.root, now);
            }
        })
        .await;
        if let Err(e) = cleared {
            log::warn!("startup housekeeping failed: {e}");
        }
    }
    haruspex_services::app_toolchest::targets::hide_saved_tokens(&core.scopes, &data).await;
    haruspex_core::jobs::recover_orphan_runs(&core.scopes);
    let jobs = Arc::new(haruspex_core::jobs::JobRunner::new(core.clone()));
    let scheduler = Arc::new(haruspex_core::jobs::JobScheduler::new(
        core.clone(),
        jobs.clone(),
    ));
    scheduler.start();
    {
        let core = core.clone();
        tokio::spawn(async move { core.forget_python_sessions(Vec::new()).await });
    }
    let roots: Vec<std::path::PathBuf> = folders.resources.iter().cloned().collect();
    haruspex_services::fs_tools::init_pdfium(&roots);
    haruspex_services::fs_tools::scratch::init(&folders.cache);
    let tasks = {
        let bus = events.clone();
        haruspex_services::tasks::BackgroundTasks::new(
            Some(core.scopes.clone()),
            Arc::new(move |user, t| {
                if let Ok(task) = serde_json::to_value(t) {
                    bus.for_user(user)
                        .publish(haruspex_core::events::CoreEvent::TaskChanged { task });
                }
            }),
            // A window's own tasks are the only ones told to stop this way.
            Arc::new(|_| {}),
        )
    };
    let registry = |kind| haruspex_services::orphans::registry_path_in(&data, kind).ok();
    // `run_command` and Code's background processes: kill what a crash
    // left running, then hold the registry for this run.
    let code_bg = {
        use haruspex_services::command_run::background::{self, CodeBgManager};
        let log_dir = folders.cache.join("code-bg");
        let registry = registry(background::ORPHAN_KIND);
        background::sweep_orphans(&log_dir, registry.as_deref());
        CodeBgManager::new(log_dir, registry)
    };
    let code = Arc::new(haruspex_core::code::CodeTurnService::new(core.clone()));
    // With no window, the server keeps a watch's promise itself: the turn
    // that tells the session its command has ended.
    let bg_watch = {
        use haruspex_services::host_tools::command_watch::{BgWatcher, CoreNoticeTurns};
        BgWatcher::new(
            Arc::new(code_bg.clone()),
            Arc::new(CoreNoticeTurns {
                code: code.clone(),
                core: core.clone(),
                gate_shell: true,
            }),
        )
    };
    bg_watch.start();
    let chat = Arc::new(haruspex_core::chat::ChatTurnService::new(core.clone()));
    // And a background task's: the turn that tells its chat or session how
    // it ended, which no device takes.
    let task_notices = {
        use haruspex_services::host_tools::command_watch::CoreNoticeTurns;
        use haruspex_services::host_tools::task_notices::{CoreOwnerTurns, TaskNoticer};
        TaskNoticer::new(
            tasks.clone(),
            Arc::new(CoreOwnerTurns {
                chat: chat.clone(),
                code: CoreNoticeTurns {
                    code: code.clone(),
                    core: core.clone(),
                    gate_shell: true,
                },
            }),
            // A task saved with no policy runs no commands here.
            Default::default(),
        )
    };
    task_notices.start();
    core.tools.set_command_host(Arc::new(
        haruspex_services::host_tools::command::OsCommandHost::new(
            db.clone(),
            code_bg.clone(),
            own_dirs(&folders),
            haruspex_services::env_util::home_dir(),
            bg_watch.sink(),
        ),
    ));
    let mcp = haruspex_services::mcp::McpSupervisor::new(registry(haruspex_services::orphans::MCP));
    // With no window, Auto-fix runs a session's fix turn here too, when the
    // PR watcher holds a failed check, a conflict or a comment for it.
    let pr_watcher = Arc::new(haruspex_services::code::github_pr::watch::PrWatcher::default());
    let pr_factory = haruspex_services::code::github_pr::pr_api_factory(mcp.clone());
    let auto_fix = {
        use haruspex_services::code::github_pr::fixer::AutoFixer;
        use haruspex_services::host_tools::command_watch::CoreNoticeTurns;
        let notifier = core.clone();
        AutoFixer::new(
            core.scopes.clone(),
            pr_factory.clone(),
            Arc::new(CoreNoticeTurns {
                code: code.clone(),
                core: core.clone(),
                gate_shell: true,
            }),
            pr_watcher.clone(),
            Arc::new(move |title: &str, body: &str| notifier.notify(title, body)),
        )
    };
    let server = Arc::new(Server {
        chat,
        code,
        shell: Arc::new(haruspex_core::shell::ShellTurnService::new(core.clone())),
        auth: haruspex_core::http_api::AuthConfig::new(),
        llama: haruspex_services::server::LlamaServer::new(),
        image_engine: Arc::new(haruspex_services::image_engine::ImageEngine::new()),
        speech_to_text: haruspex_services::stt::SpeechToText::new(),
        pocket_tts: haruspex_services::pocket_tts::PocketTts::new(),
        video_whisper: haruspex_services::whisper::WhisperServer::video(),
        koko: Arc::new(haruspex_services::tts::KokoServer::new()),
        mcp: mcp.clone(),
        mcp_bridge: haruspex_services::mcp::core_bridge::SupervisorMcpBridge::new(mcp),
        mcp_installer: haruspex_services::mcp::McpInstaller::new(),
        video_tasks: haruspex_services::video::tasks::VideoTasks::new(registry(
            haruspex_services::video::tasks::ORPHAN_KIND,
        )),
        tasks,
        // No window closes a preview here: a session's address lasts a day
        // unused.
        preview: haruspex_services::preview::PreviewServer::default()
            .with_idle_limit(std::time::Duration::from_secs(24 * 60 * 60)),
        code_bg,
        bg_watch,
        task_notices,
        pr_watcher,
        pr_factory,
        auto_fix,
        terminals: haruspex_services::shell::ShellManager::new(),
        email_watch: Default::default(),
        cameras: Default::default(),
        web,
        models,
        jobs,
        core,
        events,
        db: db.clone(),
        folders,
        owner_api: Default::default(),
        cli_owner: Default::default(),
    });
    // No window here: a device with Settings administers the server.
    server.auth.set_settings_administers(true);
    Ok((server, OwnerApi::from_db(db)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server hands core what the app does: its host tools, the
    /// models job's judge and `run_command`'s host.
    #[tokio::test(flavor = "multi_thread")]
    async fn core_gets_the_host_tools_and_run_command() {
        let dir = tempfile::tempdir().unwrap();
        let folders = host::Folders {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
            resources: None,
            web: None,
            workspaces: dir.path().join("workspaces"),
        };
        std::fs::create_dir_all(&folders.data).unwrap();
        std::fs::create_dir_all(&folders.cache).unwrap();
        let (server, _owner) = build(folders).await.unwrap();
        let tools = &server.core.tools;
        assert!(tools.command_host().is_some());
        assert!(!tools.has_tool("fs_read_pdf"));
        let notifier = tools::notifier(&server.core.scopes, None, None).unwrap();
        tools::wire(&ServerHost(server.clone()), notifier);
        for name in [
            "fs_read_pdf",
            "fs_download_url",
            "command_output",
            "task_status",
            "check_3d",
        ] {
            assert!(tools.has_tool(name), "{name} is missing");
        }
        // The MCP servers' tools reach turns too.
        assert!(tools.mcp_bridge().is_some());
        // The interactive shell tools get their terminals.
        assert!(tools.shell_pty_executor().is_some());
        // Code sessions and jobs get their worktrees.
        assert!(server.core.job_worktree_host().is_some());
        assert!(server.core.subtask_worktree_host().is_some());
        // Its data folder is out of an unattended command's reach.
        let targets = tools.command_host().unwrap().protected_targets();
        let data = server.folders.data.to_string_lossy().into_owned();
        assert!(targets.paths.iter().any(|p| p.path.starts_with(&data)));
        server.code_bg.stop_all().await;
    }

    /// With no users, folder pickers open in the work folder, not in the
    /// service's home, which is its data folder.
    #[tokio::test(flavor = "multi_thread")]
    async fn with_no_users_folder_pickers_open_in_the_work_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folders = host::Folders {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
            resources: None,
            web: None,
            workspaces: dir.path().join("workspaces"),
        };
        std::fs::create_dir_all(&folders.data).unwrap();
        std::fs::create_dir_all(&folders.cache).unwrap();
        let work = folders.workspaces.clone();
        let (server, _owner) = build(folders).await.unwrap();
        // Not there: the picker falls back to the home folder.
        assert_eq!(server.core.own_folder(None).unwrap(), None);
        std::fs::create_dir(&work).unwrap();
        assert_eq!(server.core.own_folder(None).unwrap(), Some(work));
        server.code_bg.stop_all().await;
    }

    /// Deploying goes by the person, and a device of an admin's that doesn't
    /// administer the server gets what it got before.
    #[tokio::test(flavor = "multi_thread")]
    async fn deploying_asks_who_the_caller_is() {
        use haruspex_core::http_api::{HostRpc, HostRpcCaller};
        let dir = tempfile::tempdir().unwrap();
        let folders = host::Folders {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
            resources: None,
            web: None,
            workspaces: dir.path().join("workspaces"),
        };
        std::fs::create_dir_all(&folders.data).unwrap();
        std::fs::create_dir_all(&folders.cache).unwrap();
        let (server, _owner) = build(folders).await.unwrap();
        let ann = server.db.create_user("ann", "h", true, 1).unwrap().id;
        let bob = server.db.create_user("bob", "h", false, 2).unwrap().id;
        let rpc =
            haruspex_services::owner::host_rpc::EnvHostRpc(Arc::new(ServerHost(server.clone())));
        let refusal = |cmd: &'static str, user: &str, admin: bool| {
            let caller = HostRpcCaller {
                user_id: Some(user.into()),
                admin,
                folder: None,
            };
            let args = serde_json::json!({ "id": "x", "url": "http://127.0.0.1:9" });
            let answer = rpc.call(cmd, args, caller);
            async move { answer.await.unwrap_err() }
        };
        let may_not = haruspex_services::app_toolchest::access::NOT_PERMITTED;
        let not_connected = "Connect App Toolchest in Settings";
        for cmd in ["deploy_templates", "app_toolchest_status"] {
            assert_eq!(refusal(cmd, &bob, false).await, may_not);
            assert!(refusal(cmd, &ann, false).await.starts_with("Only an admin"));
        }
        assert!(refusal("deploy_templates", &ann, true)
            .await
            .starts_with(not_connected));
        let patch = haruspex_core::db::UserPatch {
            may_deploy: Some(true),
            ..Default::default()
        };
        server.db.update_user(&bob, &patch).unwrap();
        for cmd in ["deploy_templates", "app_toolchest_status"] {
            assert!(refusal(cmd, &bob, false).await.starts_with(not_connected));
        }
        // Looking for servers on the network stays the admins'.
        let probe = refusal("app_toolchest_probe", &bob, false).await;
        assert!(probe.starts_with("Only an admin"));
        server.code_bg.stop_all().await;
    }

    /// An administrator turns guest chat on and off, and the server stays
    /// on the network it was on: loopback here, as behind a reverse proxy.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_admin_turns_guest_chat_on_without_opening_the_network() {
        let dir = tempfile::tempdir().unwrap();
        let folders = host::Folders {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
            resources: None,
            web: None,
            workspaces: dir.path().join("workspaces"),
        };
        std::fs::create_dir_all(&folders.data).unwrap();
        std::fs::create_dir_all(&folders.cache).unwrap();
        let (server, owner) = build(folders).await.unwrap();
        let owner = Arc::new(owner);
        let _ = server.owner_api.set(Arc::downgrade(&owner));
        let host = ServerHost(server.clone());
        owner.set_guest_opens_network(false);
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        *owner.wanted_owner.lock().unwrap() = Some(api::OwnerApiConfig {
            enabled: true,
            port,
            bind_all: false,
            access: Default::default(),
        });
        api::reconcile(&owner, &host).await.unwrap();
        let call = |cmd: &'static str, args: serde_json::Value| {
            let (host, owner) = (host.clone(), owner.clone());
            async move { admin::guest_call(&host, &owner, cmd, args).await }
        };

        let off = call("remote_status", serde_json::json!({})).await.unwrap();
        assert_eq!(off["running"], false);
        let blank = serde_json::json!({ "config": { "token": " " } });
        assert!(call("remote_start", blank).await.is_err());

        let config = serde_json::json!({ "config": { "token": "a-link-token" } });
        let on = call("remote_start", config).await.unwrap();
        assert_eq!(on["running"], true);
        assert_eq!(on["port"], port);
        assert_eq!(on["bindAll"], false, "guest chat opened the network");
        assert!(server.auth.guests().enabled());
        let sessions = call("remote_sessions", serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(sessions, serde_json::json!([]));
        call(
            "remote_disconnect",
            serde_json::json!({ "sessionId": "nobody" }),
        )
        .await
        .unwrap();
        let qr = call(
            "remote_link_qr",
            serde_json::json!({ "text": "https://x/?invite=t" }),
        )
        .await
        .unwrap();
        assert!(qr["size"].as_u64().unwrap() >= 21);

        // A new link address changes the certificate: the answer comes
        // first, and the server restarts with it just after.
        let before = api::status(&owner).fingerprint.unwrap();
        let named = serde_json::json!({ "config": {
            "token": "a-link-token",
            "access": {
                "mode": "tokens",
                "trustedHosts": [],
                "extraHost": "chat.example.com",
                "trustedSettings": false
            }
        } });
        let answer = call("remote_start", named).await.unwrap();
        assert_eq!(answer["running"], true);
        assert_eq!(answer["port"], port);
        let mut after = before.clone();
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if let Some(f) = api::status(&owner).fingerprint {
                after = f;
            }
            if after != before {
                break;
            }
        }
        assert_ne!(after, before, "the server never took the new name");
        let on = call("remote_status", serde_json::json!({})).await.unwrap();
        assert_eq!(on["running"], true);
        assert_eq!(on["bindAll"], false);

        let off = call("remote_stop", serde_json::json!({})).await.unwrap();
        assert_eq!(off["running"], false);
        // Dropping the name restarts it too, just after, with guest chat
        // off.
        let mut restarted = false;
        for _ in 0..100 {
            if !server.auth.guests().enabled() && api::status(&owner).running {
                restarted = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(restarted, "the server never restarted without the name");
        // Remote control still serves.
        assert!(api::status(&owner).running);
        owner.shutdown().await;
        server.code_bg.stop_all().await;
    }

    /// Every user's Trash is emptied at the start, by the 30 days the guide
    /// gives it, from their own file.
    #[tokio::test(flavor = "multi_thread")]
    async fn each_users_old_trash_goes_at_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let folders = host::Folders {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
            resources: None,
            web: None,
            workspaces: dir.path().join("workspaces"),
        };
        std::fs::create_dir_all(&folders.data).unwrap();
        std::fs::create_dir_all(&folders.cache).unwrap();
        let db = InstanceDb::open(&folders.data.join("haruspex.db")).unwrap();
        let users = [
            db.create_user("ann", "h", true, 1).unwrap().id,
            db.create_user("bob", "h", false, 2).unwrap().id,
        ];
        haruspex_core::user_files::prepare(&db, &folders.data).unwrap();
        drop(db);
        let day = 24 * 60 * 60 * 1000;
        let now = haruspex_core::time_util::now_ms();
        for id in &users {
            let root = haruspex_core::user_files::user_dir(&folders.data, id).unwrap();
            let path = root.join(haruspex_core::user_files::USER_DB);
            let user = haruspex_core::db::UserDb::open(&path).unwrap();
            for (title, days) in [("old", 40), ("recent", 5)] {
                let nb = user.notebook_create(title, &[]).unwrap();
                user.notebook_set_deleted(&nb.id, true).unwrap();
                rusqlite::Connection::open(&path)
                    .unwrap()
                    .execute(
                        "UPDATE notebooks SET deleted_at = ?1 WHERE id = ?2",
                        rusqlite::params![now - days * day, nb.id],
                    )
                    .unwrap();
            }
        }

        let (server, _owner) = build(folders).await.unwrap();
        for id in &users {
            let trash = server.core.scopes.get(Some(id)).unwrap().db;
            let trash = trash.notebook_trash_list().unwrap().notebooks;
            let titles: Vec<_> = trash.iter().map(|n| n.title.as_str()).collect();
            assert_eq!(titles, ["recent"], "{id}");
        }
        server.code_bg.stop_all().await;
    }
}
