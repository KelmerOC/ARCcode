use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use arccode_core::{APP_VERSION, BINARY_NAME, UiEvent};
use arccode_runtime::engine::RuntimeEngine;
use arccode_storage::AppPaths;
use arccode_storage::db::StorageDb;
use arccode_storage::secrets::InMemorySecretStore;
use arccode_ui::app::ArcCodeApp;

#[allow(unsafe_code)]
fn init_default_iced_backend() {
    if std::env::var_os("ICED_BACKEND").is_none() {
        // SAFETY: invoked once at process startup before spawning any worker threads or iced runtime.
        unsafe {
            std::env::set_var("ICED_BACKEND", "tiny-skia");
        }
    }
}

fn main() -> iced::Result {
    init_default_iced_backend();

    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("{BINARY_NAME} {APP_VERSION}");
                return Ok(());
            }
            "--smoke-test" => {
                run_smoke_test();
                return Ok(());
            }
            _ => {}
        }
    }

    iced::application(ArcCodeApp::boot, ArcCodeApp::update, ArcCodeApp::view)
        .title(ArcCodeApp::title)
        .theme(ArcCodeApp::theme)
        .subscription(ArcCodeApp::subscription)
        .window_size((1180.0, 760.0))
        .centered()
        .run()
}

fn run_smoke_test() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_root: PathBuf =
        std::env::temp_dir().join(format!("arccode_smoke_{}_{}", std::process::id(), nanos));
    let paths = AppPaths::from_root(&temp_root);
    let db = StorageDb::open_in_memory().expect("open in-memory db");
    let secrets = Arc::new(InMemorySecretStore::default());
    let transport = Arc::new(arccode_runtime::providers::ReqwestLlmTransport::new());
    let mut engine = RuntimeEngine::with_components(paths, db, secrets, transport);

    let app = ArcCodeApp::new_with_saved_tabs(12);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(8);
    rt.block_on(async {
        engine
            .handle_command(arccode_ui::UiShellConfig::ping_command(), &ev_tx)
            .await;
    });
    let _ = ev_rx.try_recv();
    let _ = UiEvent::Ready {
        app_version: String::from(APP_VERSION),
    };

    println!(
        "{} {} smoke-test OK | catalog_models={} | saved_tabs={} | unbuilt_tabs={}",
        BINARY_NAME,
        APP_VERSION,
        engine.catalog().models.len(),
        app.tabs.len(),
        app.count_unbuilt_tabs()
    );
    let _ = std::fs::remove_dir_all(&temp_root);
}
