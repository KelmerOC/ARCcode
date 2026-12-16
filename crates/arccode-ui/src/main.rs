use arccode_core::{APP_NAME, BINARY_NAME, CURRENT_SCHEMA_VERSION};
use arccode_ui::UiShellConfig;

fn main() {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next()
        && (arg == "--version" || arg == "-V")
    {
        println!("{BINARY_NAME} 0.0.0-foundation");
        return;
    }

    let cfg = UiShellConfig::default();
    println!(
        "{} ({}) foundation skeleton — schema v{}",
        cfg.title, APP_NAME, CURRENT_SCHEMA_VERSION
    );
}
