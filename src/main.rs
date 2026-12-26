#![windows_subsystem = "windows"]
#[cfg(unix)]
mod app;
#[cfg(windows)]
mod dialog;
#[cfg(windows)]
mod draw;
#[cfg(windows)]
mod ui;

fn main() {
    #[cfg(windows)]
    ui::run();
    #[cfg(unix)]
    app::run();
}
