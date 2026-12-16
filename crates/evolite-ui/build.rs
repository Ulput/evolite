//! The commit this build is from, for the journal and problem reports (`EVOLITE_COMMIT`);
//! `unknown` outside a git checkout. `demo_core`: the demo core is in this build — with
//! `dev-tools`, or without `real`, where it is the only core.
#![allow(
    clippy::print_stdout,
    reason = "a build script speaks to cargo on stdout"
)]

use std::path::PathBuf;

fn git(args: &[&str]) -> Option<String> {
    std::process::Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim_end().to_owned())
        .filter(|s| !s.is_empty() && !s.contains(['\n', '\r']))
}

fn git_path(name: &str) -> Option<PathBuf> {
    git(&["rev-parse", "--git-path", name]).map(PathBuf::from)
}

fn watch_revision() {
    // In a linked worktree HEAD is private, but the branch lives in the shared repository.
    // Cargo treats missing inputs as dirty on every build.
    if let Some(head) = git_path("HEAD").filter(|p| p.is_file()) {
        println!("cargo:rerun-if-changed={}", head.display());
        // With reftable, HEAD and refs/heads are placeholders. A linked checkout
        // has its own table for HEAD and shares the branch table with the main one.
        let local = head.with_file_name("reftable/tables.list");
        if local.is_file()
            && git(&["rev-parse", "--show-ref-format"]).as_deref() == Some("reftable")
        {
            println!("cargo:rerun-if-changed={}", local.display());
            if let Some(shared) = git(&["rev-parse", "--git-common-dir"])
                .map(|dir| PathBuf::from(dir).join("reftable/tables.list"))
                .filter(|p| *p != local && p.is_file())
            {
                println!("cargo:rerun-if-changed={}", shared.display());
            }
            return;
        }
    }
    let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]).and_then(|name| git_path(&name)) else {
        return; // Detached HEAD or no checkout.
    };
    // A commit on a packed branch creates a loose ref without touching packed-refs.
    // Watch its nearest existing parent until that first commit, even without reflogs.
    if !branch.is_file()
        && let Some(packed) = git_path("packed-refs").filter(|p| p.is_file())
    {
        println!("cargo:rerun-if-changed={}", packed.display());
    }
    if let Some(path) = branch.ancestors().find(|p| p.exists()) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn main() {
    // PROFILE reports "release" for both qa and release. OUT_DIR ends in
    // <profile>/build/<package-hash>/out, including cross-compilation.
    println!("cargo:rustc-check-cfg=cfg(qa_login)");
    if std::env::var_os("CARGO_FEATURE_DEV_TOOLS").is_some()
        && std::env::var_os("CARGO_FEATURE_REAL").is_some()
        && let Some(out) = std::env::var_os("OUT_DIR")
        && std::path::Path::new(&out)
            .ancestors()
            .nth(3)
            .and_then(|p| p.file_name())
            == Some("qa".as_ref())
    {
        println!("cargo:rustc-cfg=qa_login");
    }
    println!("cargo:rustc-check-cfg=cfg(demo_core)");
    if std::env::var_os("CARGO_FEATURE_DEV_TOOLS").is_some()
        || std::env::var_os("CARGO_FEATURE_REAL").is_none()
    {
        println!("cargo:rustc-cfg=demo_core");
    }
    watch_revision();
    let commit = git(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=EVOLITE_COMMIT={commit}");
    // The app icon in the executable (Windows only; elsewhere the window icon is enough).
    // Before `examples/app_icon.rs` has drawn the ICO there is nothing to embed.
    println!("cargo:rerun-if-changed=evolite.rc");
    println!("cargo:rerun-if-changed=assets/app/evolite-app.ico");
    #[cfg(windows)]
    if std::path::Path::new("assets/app/evolite-app.ico").exists() {
        embed_resource::compile_for(
            "evolite.rc",
            ["evolite", "evolite-renderer"],
            embed_resource::NONE,
        )
        .manifest_optional()
        .expect("the icon resource");
    }
}
