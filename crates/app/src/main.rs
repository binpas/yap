#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(target_family = "wasm")]
fn main() {
    yap_app::start();
}

#[cfg(not(target_family = "wasm"))]
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => println!("yap {}", env!("CARGO_PKG_VERSION")),
        Some("--help") => println!("Usage: yap [--version]"),
        _ => yap_app::run(),
    }
}
