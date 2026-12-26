#![windows_subsystem = "windows"]
#[cfg(unix)]
mod app;
#[cfg(windows)]
mod dialog;
#[cfg(windows)]
mod draw;
#[cfg(windows)]
mod ui;

const HELP: &str = concat!(
    "RustyDisk ", env!("CARGO_PKG_VERSION"), "\n", env!("CARGO_PKG_DESCRIPTION"), "\n\n",
    "Usage: rustydisk\n\nOpens the RustyDisk window and asks for administrator rights.\n\n",
    "  -h, --help     Show this help\n  -V, --version  Show the version"
);

fn main() {
    // Before anything else, so that asking needs no rights and changes nothing.
    match std::env::args().nth(1).as_deref() {
        Some("--help" | "-h") => return println!("{HELP}"),
        Some("--version" | "-V") => return println!("rustydisk {}", env!("CARGO_PKG_VERSION")),
        _ => {}
    }
    #[cfg(windows)]
    ui::run();
    #[cfg(unix)]
    app::run();
}
