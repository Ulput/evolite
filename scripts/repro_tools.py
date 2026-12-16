"""Select the tools used for the Windows x64 pilot and construct a clean PATH."""
import os
from pathlib import Path
import shutil
import subprocess

from repro_report import PROTOC_SHA256, REQUIRED, TARGET
from repro_verify import digest

OPTIONAL = ("cmake.exe", "nasm.exe", "clang.exe", "clang-cl.exe", "perl.exe")


def find_tools(rust):
    rustup = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    toolroot = rustup / "toolchains" / rust
    program_files = Path(os.environ["ProgramFiles(x86)"])
    vs = Path(subprocess.check_output(
        [program_files / "Microsoft Visual Studio/Installer/vswhere.exe",
         "-latest", "-products", "*", "-requires",
         "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"],
        text=True).strip())
    # Refuse to guess between multiple versions on the verification host.
    (cl,) = (vs / "VC/Tools/MSVC").glob("*/bin/Hostx64/x64/cl.exe")
    (rc,) = (program_files / "Windows Kits/10/bin").glob("*/x64/rc.exe")
    paths = [toolroot / "bin" / name for name in ("cargo.exe", "rustc.exe")]
    paths += [toolroot / "lib/rustlib" / TARGET / "bin/rust-lld.exe", cl, rc]
    paths += [cl.with_name(name) for name in ("lib.exe", "link.exe", "ml64.exe")]
    for name in ("git.exe", "protoc.exe"):
        found = shutil.which(name)
        if not found:
            raise FileNotFoundError(name)
        paths.append(Path(found).resolve(strict=True))
    tools = {p.name.lower(): p for p in paths}
    if digest(tools["protoc.exe"]) != PROTOC_SHA256:
        raise ValueError("unexpected protoc executable")
    return tools


def tool_env(tools):
    """Use only the selected tool directories and the Windows system directory."""
    system = Path(os.environ["SYSTEMROOT"]) / "System32"
    path = os.pathsep.join(map(str, dict.fromkeys([p.parent for p in tools.values()] + [system])))
    for name in REQUIRED:
        resolved = shutil.which(name, path=path)
        if not resolved or not tools[name].samefile(resolved):
            raise ValueError(f"unexpected executable in build PATH: {name}")
    for name in OPTIONAL:
        if shutil.which(name, path=path):
            raise ValueError(f"untracked optional tool in build PATH: {name}")
    msvc = tools["cl.exe"].parents[3]
    rc = tools["rc.exe"]
    sdk, version = rc.parents[3], rc.parents[1].name
    includes = [msvc / "include"]
    includes.extend(sdk / "Include" / version / name for name in
                    ("ucrt", "shared", "um", "winrt", "cppwinrt"))
    libs = [msvc / "lib/x64", sdk / "Lib" / version / "ucrt/x64",
            sdk / "Lib" / version / "um/x64"]
    if not all(p.is_dir() for p in includes + libs):
        raise ValueError("incomplete Windows SDK or MSVC")
    return {
        "PATH": path, "INCLUDE": os.pathsep.join(map(str, includes)),
        "LIB": os.pathsep.join(map(str, libs)), "RUSTC": str(tools["rustc.exe"]),
        "CC_x86_64_pc_windows_msvc": str(tools["cl.exe"]),
        "CXX_x86_64_pc_windows_msvc": str(tools["cl.exe"]),
        "AR_x86_64_pc_windows_msvc": str(tools["lib.exe"]),
        "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER": str(tools["rust-lld.exe"]),
        "PROTOC": str(tools["protoc.exe"]), "RC": str(rc),
    }
