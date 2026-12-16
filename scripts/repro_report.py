"""Versioned input and output contract for the Windows x64 pilot."""
import math
import re

TARGET = "x86_64-pc-windows-msvc"
ARCHIVE = "tenderdash-v2.0.0-dev.2.zip"
ARCHIVE_SHA256 = "c5e934687395386460ec681f1332fa67da2fa520b760193c109e13baccc379c2"
PROTOC_SHA256 = "5a1b5350308309c9729ce4484a798981f281c10909144c4bdefd6a37688e4b1f"
REQUIRED = ("cargo.exe", "rustc.exe", "rust-lld.exe", "cl.exe", "lib.exe", "link.exe",
            "ml64.exe", "rc.exe", "protoc.exe", "git.exe")
RESOURCE_FILES = ("evolite-ui/assets/app/evolite-app.ico", "evolite-ui/evolite.rc",
                  "evolite-setup/setup.rc", "evolite-setup/setup.manifest")
APP, RENDERER, STUB = ("evolite.exe", "evolite-renderer.exe", "evolite-setup.exe")
SETUP = "evolite-setup-windows-x86_64.exe"
FILES = (APP, RENDERER, STUB, SETUP)


def matches(value, pattern):
    return isinstance(value, str) and re.fullmatch(pattern, value) is not None


def hashes(mapping, names):
    return (isinstance(mapping, dict) and set(mapping) == set(names)
            and all(matches(v, r"[a-f0-9]{64}") for v in mapping.values()))


def validate_report(report):
    if not isinstance(report, dict):
        raise ValueError("invalid report")
    seconds = report.get("seconds")
    if not (type(report.get("version")) is int and report["version"] == 1
            and matches(report.get("run"), r"[a-f0-9]{32}")
            and type(seconds) in (float, int) and 0 < seconds < math.inf
            and report.get("repacked") == "identical"
            and report.get("modified_copy") == "rejected"
            and hashes(report.get("sha256"), FILES)):
        raise ValueError("invalid build evidence")
    spec = report.get("inputs")
    if not (isinstance(spec, dict)
            and matches(spec.get("commit"), r"[a-f0-9]{40}")
            and matches(spec.get("epoch"), r"[1-9][0-9]*")
            and spec.get("target") == TARGET and spec.get("profile") == "release"
            and spec.get("ui_default_features") == ["real", "pool"]
            and matches(spec.get("rust"), r"\d+\.\d+\.\d+-" + TARGET)
            and spec.get("protoc") == "libprotoc 36.2"
            and matches(spec.get("msvc"), r"\d+\.\d+\.\d+")
            and matches(spec.get("sdk"), r"\d+\.\d+\.\d+\.\d+")
            and hashes(spec.get("tools"), REQUIRED)
            and spec["tools"]["protoc.exe"] == PROTOC_SHA256
            and hashes(spec.get("resources"), RESOURCE_FILES)
            and matches(spec.get("Cargo.lock"), r"[a-f0-9]{64}")
            and spec.get(ARCHIVE) == ARCHIVE_SHA256):
        raise ValueError("invalid build inputs")
