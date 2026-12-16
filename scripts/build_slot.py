"""Opt-in Windows MSVC build path for disposable, initially absent Cargo targets.

Use one context around the entire build and its immediate repeats. Wait for Cargo
before leaving. The directory lease is intentionally retained after failure:
verify that all children exited before manually retiring an abandoned slot.
For recovery, first stop using the slot and confirm there are no active
compilers or pending cache jobs. Inspect the lease and resolve its only entry
target-out against the original physical directory. If this is a junction to
that exact directory, remove only the junction with Path.rmdir(). Only an
empty ordinary lease directory may then be retired with Path.rmdir(). Do not
rebind, recurse into or remove unknown entries.
Never run incremental builds against the detached physical target: its absolute
dep-info refers to a transient path. Keep normal persistent targets separate.
"""

from contextlib import contextmanager
import os
from pathlib import Path
import re


def msvc_environment(env, alias):
    """Return a child environment without overriding custom archiver settings."""
    child = dict(env)
    if any(re.match(r"^(?:(?:HOST|TARGET)_)?AR(?:FLAGS)?(?:_|$)", k, re.I) for k in env):
        raise ValueError("Custom archiver not supported by this MSVC experiment")
    # cc-rs already passes -Brepro to cl.exe, but not to lib.exe.
    child["ARFLAGS_x86_64_pc_windows_msvc"] = "/Brepro"
    # MASM embeds a timestamp in each COFF object before lib.exe runs.
    # Keep both the leading and trailing user flag channels untouched.
    if not any(key.upper() in {"ML", "_ML_"} for key in env):
        child["ML"] = "/Brepro"
    child["SCCACHE_BASEDIRS"] = os.pathsep.join((env["SCCACHE_BASEDIRS"], str(alias)))
    child["EVOLITE_DIRECT_UNCACHEABLE"] = "1"
    return child


def _identity(path):
    stat = path.lstat()
    return stat.st_dev, stat.st_ino


@contextmanager
def _pin(directory):
    """Prevent unlink/rename of this entry while the compiler uses the path."""
    import _winapi

    # Open the reparse point itself. GENERIC_READ, share read and
    # write but not DELETE, OPEN_EXISTING, BACKUP_SEMANTICS | OPEN_REPARSE_POINT.
    handle = _winapi.CreateFile(str(directory), 0x80000000, 3, 0, 3, 0x02200000, 0)
    try:
        yield
    finally:
        _winapi.CloseHandle(handle)


@contextmanager
def empty_target(slot: Path, target: Path, env):
    """Exclusively bind slot/target-out to a newly created physical sibling."""
    if os.name != "nt":
        raise RuntimeError("The stable path experiment requires Windows")
    import _winapi

    for p in (slot, target):
        if not p.is_absolute() or not re.fullmatch(r"target-[a-zA-Z0-9_-]+", p.name):
            raise ValueError("Expected an absolute target-* directory")
    if slot.parent != target.parent or slot == target or slot.parent.resolve(strict=True) != slot.parent:
        raise ValueError("Expected two distinct siblings under a physical parent")
    registered = {Path(p) for p in env["SCCACHE_BASEDIRS"].split(os.pathsep)}
    if target not in registered or slot in registered:
        raise ValueError("Expected a registered target and a separate unused slot")
    alias = slot / "target-out"
    child = msvc_environment(env, alias)
    # mkdir is exclusive even if the existing path is a broken reparse point.
    slot.mkdir()
    lease = _identity(slot)
    try:
        target.mkdir()
    except OSError:
        if _identity(slot) == lease:
            slot.rmdir()
        raise
    physical = _identity(target)
    _winapi.CreateJunction(str(target), str(alias))
    link = _identity(alias)

    def verify():
        if (_identity(slot) != lease or _identity(alias) != link or _identity(target) != physical
                or not alias.is_junction() or alias.resolve(strict=True) != target
                or target.resolve(strict=True) != target):
            raise RuntimeError("Build slot identity changed, refusing cleanup")

    # Detach only on successful return. A surviving compiler may still write
    # through the original path after cancellation or an unexpected error.
    with _pin(slot), _pin(target):
        with _pin(alias):
            verify()
            if any(target.iterdir()) or any(alias.iterdir()):
                raise RuntimeError("Target populated before build")
            yield alias, child
        verify()
        # Windows rmdir on a junction removes only the directory entry.
        alias.rmdir()
    slot.rmdir()
