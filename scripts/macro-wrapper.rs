//! Windows MSVC RUSTC_WRAPPER for builds with sccache.
//! Cargo invokes proc macros on the host even when building for another target.
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::{self, Command};

fn linker_flags(args: &[OsString]) -> &'static [&'static str] {
    if cfg!(all(windows, target_env = "msvc"))
        && (args.iter().any(|a| a == "--crate-type=proc-macro")
            || args
                .windows(2)
                .any(|w| w[0] == "--crate-type" && w[1] == "proc-macro"))
    {
        // A randomized PDB GUID changes the DLL digest and every downstream cache key.
        &["-Clink-arg=/DEBUG:NONE", "-Clink-arg=/Brepro"]
    } else {
        &[]
    }
}

// Do not change the path seen by build scripts or remap application sources.
// The same list of prefixes must reach sccache for every participating target.
fn generated_paths(
    args: &[OsString],
    package: &str,
    output: &Path,
    bases: &OsStr,
) -> Vec<OsString> {
    if package.is_empty() || package.starts_with("evolite-") || !output.ends_with("out") {
        return Vec::new();
    }
    let mut kinds = args.iter().enumerate().filter_map(|(i, arg)| {
        if arg == "--crate-type" {
            args.get(i + 1)?.to_str()
        } else {
            arg.to_str()?.strip_prefix("--crate-type=")
        }
    });
    if !matches!(kinds.next(), Some("lib" | "rlib" | "proc-macro")) || kinds.next().is_some() {
        return Vec::new();
    }
    let mut roots: Vec<_> = std::env::split_paths(bases)
        .filter(|root| {
            root.is_absolute()
                && root
                    .file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|s| s.starts_with("target-"))
                && root.to_str().is_some_and(|s| !s.contains('='))
        })
        .collect();
    roots.sort();
    roots.dedup();
    let Some(build) = output.ancestors().nth(2).filter(|p| p.ends_with("build")) else {
        return Vec::new();
    };
    let Some(suffix) = roots.iter().find_map(|r| build.strip_prefix(r).ok()) else {
        return Vec::new();
    };
    roots
        .iter()
        .map(|root| {
            let mut flag = OsString::from("--remap-path-prefix=");
            flag.push(root.join(suffix));
            flag.push("=cargo-generated");
            flag
        })
        .collect()
}

// Opt in only with the measured sccache backend. Never bypass custom wrappers.
fn direct_rustc(inner: &OsStr, args: &[OsString]) -> bool {
    matches!(inner.to_str(), Some("sccache" | "sccache.exe"))
        && args.iter().enumerate().any(|(i, arg)| {
            let kind = if arg == "--crate-type" {
                args.get(i + 1).and_then(|v| v.to_str())
            } else {
                arg.to_str().and_then(|v| v.strip_prefix("--crate-type="))
            };
            matches!(kind, Some("bin" | "proc-macro" | "cdylib"))
        })
}

fn main() -> std::io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let direct = cfg!(all(windows, target_env = "msvc"))
        && std::env::var_os("EVOLITE_DIRECT_UNCACHEABLE").as_deref() == Some(OsStr::new("1"));
    let mut command = match std::env::var_os("EVOLITE_INNER_WRAPPER") {
        Some(inner) if !inner.is_empty() && !(direct && direct_rustc(&inner, &args)) => {
            let mut cmd = Command::new(inner);
            cmd.args(&args);
            cmd
        }
        _ => {
            let (rustc, rest) = args
                .split_first()
                .ok_or_else(|| std::io::Error::other("missing rustc"))?;
            let mut cmd = Command::new(rustc);
            cmd.args(rest);
            cmd
        }
    };
    if cfg!(all(windows, target_env = "msvc"))
        && std::env::var_os("CARGO_PRIMARY_PACKAGE").is_none()
        && let (Ok(pkg), Some(output), Some(bases)) = (
            std::env::var("CARGO_PKG_NAME"),
            std::env::var_os("OUT_DIR"),
            std::env::var_os("SCCACHE_BASEDIRS"),
        )
    {
        command.args(generated_paths(&args, &pkg, Path::new(&output), &bases));
    }
    let status = command.args(linker_flags(&args)).status()?;
    process::exit(status.code().unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_only_known_sccache_exclusions() {
        for kind in ["bin", "cdylib", "proc-macro"] {
            let arg = [format!("--crate-type={kind}").into()];
            assert!(direct_rustc(OsStr::new("sccache"), &arg));
            assert!(!direct_rustc(OsStr::new("other"), &arg));
        }
        let sdk = [
            "--crate-type".into(),
            "cdylib".into(),
            "--crate-type=rlib".into(),
        ];
        assert!(direct_rustc(OsStr::new("sccache.exe"), &sdk));
        for kind in ["lib", "rlib", "staticlib", "dylib", ""] {
            let args = [
                "--crate-name".into(),
                "bin".into(),
                "--crate-type".into(),
                kind.into(),
            ];
            assert!(!direct_rustc(OsStr::new("sccache"), &args));
        }
    }

    #[test]
    fn same_flags_in_both_targets_only_for_generated_dependencies() {
        let root = std::env::temp_dir();
        let a = root.join("target-a");
        let b = root.join("target-b");
        let paths = std::env::join_paths([&b, &a, &b, &root]).expect("test target list");
        let generated = |dir: &Path| dir.join("debug/build/dependency-123/out");
        let flags = |dir: &Path, pkg: &str, kind: &str| {
            generated_paths(
                &["--crate-type".into(), kind.into()],
                pkg,
                &generated(dir),
                &paths,
            )
        };
        let first = flags(&a, "example", "proc-macro");
        assert_eq!(first.len(), 2);
        for (flag, base) in first.iter().zip([&a, &b]) {
            assert_eq!(
                flag,
                &OsString::from(format!(
                    "--remap-path-prefix={}=cargo-generated",
                    base.join("debug/build").display()
                ))
            );
        }
        assert_eq!(first, flags(&b, "example", "rlib"));
        assert!(flags(&a, "evolite-ui-kit", "lib").is_empty());
        assert!(flags(&root, "example", "lib").is_empty());
        for kind in ["cdylib", "cdylib,rlib", "bin", "dylib", "staticlib"] {
            assert!(flags(&a, "example", kind).is_empty());
        }
        let mixed = ["--crate-type=rlib".into(), "--crate-type=cdylib".into()];
        assert!(generated_paths(&mixed, "dash-sdk", &generated(&a), &paths).is_empty());
    }

    #[test]
    fn only_proc_macros_change() {
        for kind in ["bin", "lib", "cdylib", "dylib", "rlib", "staticlib"] {
            assert!(linker_flags(&["--crate-type".into(), kind.into()]).is_empty());
        }
        assert!(linker_flags(&["--crate-name".into(), "proc-macro".into()]).is_empty());
        #[cfg(all(windows, target_env = "msvc"))]
        for args in [
            vec!["--crate-type=proc-macro".into()],
            vec!["--crate-type".into(), "proc-macro".into()],
        ] {
            assert_eq!(
                linker_flags(&args),
                ["-Clink-arg=/DEBUG:NONE", "-Clink-arg=/Brepro"]
            );
        }
    }
}
