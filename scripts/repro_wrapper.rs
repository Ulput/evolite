//! Apply remapping after Cargo has calculated crate identities. A path-dependent
//! RUSTFLAGS value would itself be a different build input in every checkout.
use std::process::{Command, ExitCode};

fn main() -> std::io::Result<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    let compiler = args
        .next()
        .ok_or_else(|| std::io::Error::other("missing rustc"))?;
    let root = std::env::var("EVOLITE_REPRO_ROOT")
        .map_err(|_| std::io::Error::other("missing build root"))?;
    let status = Command::new(compiler)
        .args(args)
        .arg(format!(r"--remap-path-prefix={root}=C:\evolite"))
        .arg(format!(
            "--remap-path-prefix={}=C:/evolite",
            root.replace('\\', "/")
        ))
        .args(["-Clink-arg=/DEBUG:NONE", "-Clink-arg=/Brepro"])
        .status()?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
