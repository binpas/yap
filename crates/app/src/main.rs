#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => println!("yap {}", env!("CARGO_PKG_VERSION")),
        Some("--help") => println!("Usage: yap [--version]"),
        _ => yap_app::run(),
    }
}
