"""Build a clean local Windows x64 release or compare two completed runs."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import time
import tomllib
import uuid

from repro_tools import find_tools, tool_env
from repro_report import ARCHIVE, ARCHIVE_SHA256, FILES, RESOURCE_FILES, SETUP, STUB, TARGET, validate_report
from repro_verify import compare, digest, inspect_files

REPO = Path(__file__).resolve().parents[1]
SEED = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()


def output(*args, cwd=REPO):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def require_hash(path, expected):
    if digest(path) != expected:
        raise ValueError(f"SHA-256 mismatch: {path.name}")


def inputs(repo, archive):
    if os.name != "nt":
        raise ValueError("requires Windows x64")
    if output("git", "status", "--porcelain", "--untracked-files=no", cwd=repo):
        raise ValueError("tracked files differ from HEAD")
    lock = repo / "Cargo.lock"
    toolchain = tomllib.loads((repo / "rust-toolchain.toml").read_text())["toolchain"]
    rust = toolchain["channel"] + "-" + TARGET
    tools = find_tools(rust)
    tool_env(tools)
    cl, rc, protoc = tools["cl.exe"], tools["rc.exe"], tools["protoc.exe"]
    require_hash(archive, ARCHIVE_SHA256)
    return {
        "commit": output("git", "rev-parse", "HEAD", cwd=repo),
        "epoch": output("git", "show", "-s", "--format=%ct", "HEAD", cwd=repo),
        "target": TARGET, "profile": "release",
        "ui_default_features": tomllib.loads(
            (repo / "crates/evolite-ui/Cargo.toml").read_text(encoding="utf-8")
        )["features"]["default"],
        "rust": rust, "protoc": output(protoc, "--version"),
        "msvc": cl.parents[3].name, "sdk": rc.parents[1].name,
        "tools": {k: digest(v) for k, v in tools.items()},
        "resources": {name: digest(repo / "crates" / name) for name in RESOURCE_FILES},
        "Cargo.lock": digest(lock), ARCHIVE: digest(archive),
    }


def seed_sources(repo, home):
    """Populate only source archives, registry metadata and bare Git objects."""
    registry = SEED / "registry"
    (cache,) = (registry / "cache").glob("index.crates.io-*")
    shutil.copytree(registry / "index" / cache.name, home / "registry/index" / cache.name)
    packages = home / "registry/cache" / cache.name
    packages.mkdir(parents=True)
    # Submodules of base-sdk and jsonschema-rs have their own Cargo Git databases.
    git_sources = {"sphlib", "json-schema-test-suite"}
    for package in tomllib.loads((repo / "Cargo.lock").read_text())["package"]:
        source = package.get("source", "")
        if source.startswith("git+"):
            url = source.split("#")[0].split("?")[0]
            git_sources.add(url.rsplit("/", 1)[-1].removesuffix(".git").lower())
        if source.startswith("registry+"):
            file = packages / f"{package['name']}-{package['version']}.crate"
            shutil.copyfile(cache / file.name, file)
            require_hash(file, package["checksum"])
    for db in (SEED / "git/db").iterdir():
        if db.is_dir() and db.name.rsplit("-", 1)[0] in git_sources:
            subprocess.run(["git", "clone", "--quiet", "--mirror", "--no-hardlinks",
                            db, home / "git/db" / db.name], check=True)


def materialize_includes(checkout):
    """Git on Windows can leave rust-bitcoin directory symlinks as plain files."""
    source = checkout / "include"
    if source.resolve() != source or not (source / "newtype.rs").is_file():
        raise ValueError("unexpected rust-bitcoin include directory")
    for path in checkout.glob("*/include"):
        if path.is_dir() and path.resolve() == source:
            continue
        if (path.resolve() != path or path.read_bytes() != b"../include"
                or path.with_suffix(".git-link").exists()):
            raise ValueError("unexpected rust-bitcoin include link")
        path.rename(path.with_suffix(".git-link"))
        shutil.copytree(source, path)


def build(root, archive):
    started = time.monotonic()
    info = inputs(REPO, archive)
    for parent in root.parents:
        if any((parent / ".cargo" / name).exists() for name in ("config", "config.toml")):
            raise ValueError("unexpected ancestor Cargo configuration")
    root.mkdir(parents=True, exist_ok=False)
    repo, home, target, temp = (root / d for d in ("src", "cargo", "target", "tmp"))
    temp.mkdir()
    target.mkdir()
    subprocess.run(["git", "init", "--quiet", repo], check=True)
    subprocess.run(["git", "fetch", "--quiet", "--no-tags", "--depth=1", REPO,
                    info["commit"]], cwd=repo, check=True)
    subprocess.run(["git", "checkout", "--quiet", "--detach", info["commit"]],
                   cwd=repo, check=True)
    if inputs(repo, archive) != info:
        raise ValueError("checkout does not match the recorded inputs")
    seed_sources(repo, home)
    shutil.copyfile(archive, target / ARCHIVE)
    require_hash(target / ARCHIVE, info[ARCHIVE])
    wrapper = root / "rustc-repro.exe"
    env = {k: v for k, v in os.environ.items() if k in {
        "SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "COMSPEC", "PATHEXT",
        "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMW6432", "PROGRAMDATA",
        "USERPROFILE", "APPDATA", "LOCALAPPDATA", "RUSTUP_HOME",
        "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS",
    }}
    tools = find_tools(info["rust"])
    if info["tools"] != {k: digest(v) for k, v in tools.items()}:
        raise ValueError("toolchain changed before build")
    env.update(tool_env(tools))
    env.update(CARGO_HOME=str(home), CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0",
               RUSTUP_TOOLCHAIN=info["rust"], SOURCE_DATE_EPOCH=info["epoch"],
               TEMP=str(temp), TMP=str(temp), EVOLITE_REPRO_ROOT=str(root),
               CARGO_NET_OFFLINE="true")
    with (root / "build.log").open("wb") as log:
        def run(*args, cwd=repo):
            subprocess.run(args, cwd=cwd, env=env, check=True, stdout=log,
                           stderr=subprocess.STDOUT)

        run(tools["cargo.exe"], "fetch", "--frozen", "--target", TARGET)
        (bitcoin,) = (home / "git/checkouts").glob("rust-bitcoin-*/7ba35c7")
        if output("git", "rev-parse", "HEAD", cwd=bitcoin) != "7ba35c7c1dd63892bfb9c9395bbd80e2ab5df516":
            raise ValueError("unexpected rust-bitcoin revision")
        materialize_includes(bitcoin)
        run(tools["rustc.exe"], "--edition=2024", "scripts/repro_wrapper.rs", "-o", wrapper)
        env["RUSTC_WRAPPER"] = str(wrapper)
        run(tools["cargo.exe"], "build", "--release", "--frozen", "--target", TARGET,
            "--target-dir", target, "-j", "2", "--bin", "evolite",
            "--bin", "evolite-renderer", "--bin", "evolite-setup")
        binaries = target / TARGET / "release"
        run(binaries / STUB, "--pack", SETUP, cwd=binaries)
        for name in FILES:
            shutil.copyfile(binaries / name, root / name)
        run(binaries / STUB, "--pack", "second.exe", cwd=binaries)
        require_hash(binaries / "second.exe", digest(root / SETUP))
    if inputs(repo, archive) != info:
        raise ValueError("inputs changed during the build")
    result = {"version": 1, "run": uuid.uuid4().hex, "inputs": info, "sha256": inspect_files(root),
              "seconds": round(time.monotonic() - started, 1),
              "repacked": "identical", "modified_copy": "rejected"}
    validate_report(result)
    (root / "report.json").write_text(json.dumps(result, indent=2) + "\n",
                                      encoding="utf-8", newline="\n")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for mode in ("audit", "build"):
        cmd = commands.add_parser(mode)
        cmd.add_argument("--archive", required=True, type=Path)
        if mode == "build":
            cmd.add_argument("--root", required=True, type=Path)
    cmd = commands.add_parser("compare")
    cmd.add_argument("left", type=Path)
    cmd.add_argument("right", type=Path)
    args = parser.parse_args()
    if args.action == "compare":
        result = compare(args.left, args.right)
    elif args.action == "audit":
        result = inputs(REPO, args.archive.resolve())
    else:
        result = build(args.root.resolve(), args.archive.resolve())
    print(json.dumps(result, indent=2))
