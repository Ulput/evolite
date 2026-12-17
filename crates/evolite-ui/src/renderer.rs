//! The renderer the app ships next to `evolite.exe`. It holds nothing but the worker: no
//! window code is linked in, so on Windows it runs with the window and graphics system calls
//! (Win32k) turned off, the kernel's largest attack surface for a sandboxed process. Without
//! it, the app falls back to starting itself with `--render-worker`, Win32k on.

#![allow(
    clippy::print_stdout,
    reason = "an entry point: `--version` for the release check"
)]

fn main() {
    // The release check runs every built file once: a library the system lacks stops it here.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("evolite-renderer {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    evolite_render::worker::run();
}
