# Rebuilding the Windows x64 installer locally

This pilot checks two clean release builds of the same Git commit on one
Windows machine. It does not authenticate a publisher or test the published
installer. For release signatures see [the verification guide](verify.md).

Use a trusted checkout, Python 3.11+, Git with long paths enabled, and the
x86_64-pc-windows-msvc Rust toolchain from rust-toolchain.toml in rustup.
The pilot host has VS 2022 Build Tools (MSVC 14.44.35207), Windows SDK
10.0.26100.0 and protoc 36.2 on PATH. The script expects one matching MSVC
installation and SDK version. It records the tool hashes for comparison.
The SHA-256 pins for protoc.exe and tenderdash-v2.0.0-dev.2.zip in
scripts/repro_win64.py identify the local inputs. They do not establish
their provenance. The Tenderdash version comes from the locked
rs-tenderdash-abci build script. These versions differ from the downloads
declared in build.yml.

Prepare a trusted Cargo source mirror in CARGO_HOME (default ~/.cargo),
including the crates.io sparse index, all .crate archives in Cargo.lock,
the locked Git objects and submodule databases. Use two new short absolute
paths outside the checkout. The build process runs code from the checkout
and dependencies. Cargo operates in frozen mode. To prevent network access
by other programs, use an offline host.

~~~powershell
$archive = 'D:\inputs\tenderdash-v2.0.0-dev.2.zip'
python -B scripts/repro_win64.py audit --archive $archive
python -B scripts/test_repro_win64.py
python -B scripts/repro_win64.py build --archive $archive --root D:\runs\a
python -B scripts/repro_win64.py build --archive $archive --root D:\runs\b
python -B scripts/repro_win64.py compare D:\runs\a D:\runs\b
~~~

Each run checks out HEAD locally into a new directory, copies source inputs
and verifies the crate checksums. After offline resolution, the script
materializes the locked rust-bitcoin include directories when Windows Git
has checked out their symlinks as plain files. This only touches the new
source copy. The build uses its own Cargo home, temporary
directory and target. The pilot disables incremental compilation and omits
sccache. A compiler wrapper remaps paths and selects reproducible MSVC linker
options. The three release binaries use the workspace defaults, including
the real wallet. The installer packs them twice to check that the resulting
files match. Only the local setup program runs in pack mode.

Keep the four .exe files and report.json in each run directory. build.log
is for local diagnostics and may contain private paths. After a successful
run, src, tmp, target and cargo are disposable. No cleanup is automatic.
The comparison hashes the complete files again, parses the installer,
checks the stub and both payloads, and rejects a deliberately modified
copy in memory. Different inputs, missing files, duplicate runs, corruption
or any byte difference cause a nonzero exit. If a pair differs, compare
the recorded inputs and inspect the first differing offset in the original
files. Do not normalize the files after linking.

The pilot uses a different build recipe from the normal CI workflow.
A local match cannot be extended to another toolchain, machine, operating
system, commit, or signed release without a separate check.
