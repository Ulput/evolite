"""Validate a separately approved integration snapshot and individual mutation receipts."""

from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re


OUTCOMES = ("KILLED", "SURVIVED", "INVALID", "EQUIVALENT", "BLOCKED")
PHASES = ("original", "mutant", "clean")
# Reporting slots only. They authorize neither a catalog nor a test binding.
SLOTS = ("reserve", "amount", "preview", "unknown", "rights", "recovery")


def digest(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value) is not None


def label(value):
    return isinstance(value, str) and re.fullmatch("[a-z][a-z0-9_]{0,63}", value) is not None


def number(value):
    return type(value) is int and value >= 0


def current(expiry, now):
    return (isinstance(expiry, str) and expiry.endswith("Z")
            and datetime.fromisoformat(expiry[:-1] + "+00:00") > now)


def valid_entry(entry):
    if not isinstance(entry, dict) or not label(entry.get("id")):
        return False
    if not all(digest(entry.get(k)) for k in (
            "entry_sha256", "substitution_sha256", "diff_sha256", "assertion_sha256",
            "review_sha256", "dependencies_sha256", "operator_sha256")):
        return False
    if not (label(entry.get("reason")) and number(entry.get("mutation_version"))
            and entry["mutation_version"] > 0 and number(entry.get("panic_line"))
            and number(entry.get("panic_column")) and min(entry["panic_line"], entry["panic_column"]) > 0):
        return False
    test = entry.get("test")
    if (not isinstance(test, dict) or set(test) != {"name", "binary", "features", "platform"}
            or not all(isinstance(test[k], str) for k in ("name", "binary", "platform"))
            or not re.fullmatch(r"\w+(?:::\w+)+", test["name"])
            or not isinstance(test["features"], list)
            or not all(isinstance(f, str) for f in test["features"])
            or len(set(test["features"])) != len(test["features"])):
        return False
    return True


def snapshot(data, pin, sha, now):
    """Only the integration owner supplies this normalized, independently pinned input."""
    if (not digest(pin) or not isinstance(data, dict) or not number(data.get("schema_version"))
            or data["schema_version"] != 1 or data.get("target_sha") != sha
            or not current(data.get("expires_at"), now) or not digest(data.get("approval_evidence"))
            or not number(data.get("catalog_version")) or data["catalog_version"] < 1
            or not digest(data.get("catalog_sha256")) or not isinstance(data.get("open_defects"), list)):
        return None
    defects = dict.fromkeys(("OPEN", "FIXED", "VERIFIED"), 0)
    blocking = 0
    for item in data["open_defects"]:
        if (not isinstance(item, dict) or item.get("priority") not in ("P0", "P1", "P2", "P3")
                or item.get("state") not in ("OPEN", "FIXED")
                or item.get("impact") not in ("BLOCK", "EXCEPTION")):
            return None
        defects[item["state"]] += 1
        if item["impact"] == "BLOCK":
            blocking += 1
        elif not (digest(item.get("basis_sha256")) and current(item.get("expires_at"), now)):
            return None
    entries = data.get("mutations")
    if not isinstance(entries, list):
        entries = []
    if any(not isinstance(e, dict) or e.get("id") not in SLOTS for e in entries):
        entries = []
    ids = Counter(e["id"] for e in entries)
    by_id = {e["id"]: e for e in entries if valid_entry(e) and ids[e["id"]] == 1}
    entries = [by_id.get(slot) for slot in SLOTS]
    return {"manifest_sha256": pin, "catalog_version": data["catalog_version"],
            "catalog_sha256": data["catalog_sha256"], "defects": defects,
            "blocking_defects": blocking, "entries": entries}


def load(path, pin, sha, unique_fields):
    """The trusted caller provides the pin. Neither input comes from a test result."""
    if not path or not digest(pin):
        return None
    try:
        source = Path(path)
        if not source.is_absolute():
            return None
        source = source.resolve(strict=True)
        for checkout in (Path(__file__).resolve().parents[3], Path.cwd().resolve()):
            if source.is_relative_to(checkout):
                return None
        raw = source.read_bytes()
        if hashlib.sha256(raw).hexdigest() != pin:
            return None
        data = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields)
        return snapshot(data, pin, sha, datetime.now(timezone.utc))
    except (OSError, ValueError, TypeError, RecursionError, OverflowError):
        return None


def valid_phase(row, mutant):
    if not isinstance(row, dict):
        return False
    expected = {"source_delta": int(mutant), "listed": 1, "executed": 1, "ignored": 0}
    if not all(number(row.get(k)) and row[k] == v for k, v in expected.items()):
        return False
    if not (number(row.get("duration_ms")) and number(row.get("test_exit"))
            and digest(row.get("binary_sha256")) and digest(row.get("build_receipt_sha256"))):
        return False
    return ((row.get("status") == "PASS" and row["test_exit"] == 0)
            or (mutant and row.get("status") == "FAIL" and row["test_exit"] == 101))


def equivalent(decision, entry, plan):
    if not isinstance(decision, dict):
        return False
    bound = {"sha": plan["sha"], "valid_for_run": plan["run"],
             "catalog_sha256": plan["catalog_sha256"],
             **{k: entry[k] for k in ("id", "mutation_version", "substitution_sha256",
                                     "diff_sha256", "assertion_sha256")}}
    return (all(decision.get(k) == v for k, v in bound.items())
            and number(decision.get("mutation_version"))
            and number(decision.get("review_version")) and decision["review_version"] > 0
            and label(decision.get("basis_code"))
            and all(digest(decision.get(k)) for k in ("decision_sha256", "review_ref_digest",
                                                       "rationale_ref_digest")))


def classify(plan, entry, trial):
    binding = {k: plan[k] for k in ("sha", "mode", "trigger", "scope", "run", "plan_id",
                                     "catalog_version", "catalog_sha256", "manifest_sha256")}
    binding.update({k: entry[k] for k in ("id", "mutation_version", "substitution_sha256",
                                         "review_sha256")})
    binding.update(entry["test"], group="mutations")
    if (not all(trial.get(k) == v for k, v in binding.items())
            or not number(trial.get("mutation_version")) or not number(trial.get("catalog_version"))
            or trial.get("isolated") is not True or trial.get("cleanup_verified") is not True
            or not isinstance(trial.get("execution_id"), str)
            or not re.fullmatch("[A-Za-z0-9_-]{1,80}", trial["execution_id"])):
        return "INVALID"
    if not all(valid_phase(trial.get(k), k == "mutant") for k in PHASES):
        return "INVALID"
    mutant = trial["mutant"]
    if (mutant.get("diff_sha256") != entry["diff_sha256"]
            or mutant["binary_sha256"] in {trial[k]["binary_sha256"] for k in ("original", "clean")}):
        return "INVALID"
    if mutant["status"] == "FAIL":
        fields = ("reason", "assertion_sha256", "panic_line", "panic_column")
        if (not number(mutant.get("panic_line")) or not number(mutant.get("panic_column"))
                or any(mutant.get(k) != entry[k] for k in fields)):
            return "INVALID"
        return "KILLED"
    if any(field in mutant for field in ("reason", "assertion_sha256", "panic_line", "panic_column")):
        return "INVALID"
    if equivalent(entry.get("equivalence"), entry, plan):
        return "EQUIVALENT"
    return "SURVIVED"


def detail(slot, status, entry, trial=None):
    item = {"slot": slot, "result": status, "mutation_version": entry["mutation_version"] if entry else 1,
            "reason_verified": status == "KILLED", "review_verified": status == "EQUIVALENT",
            "basis": None}
    if status == "EQUIVALENT":
        decision = entry["equivalence"]
        item["basis"] = {k: decision[k] for k in ("basis_code", "review_version",
                                                  "review_ref_digest", "rationale_ref_digest")}
        item["basis"].update(catalog_digest=decision["catalog_sha256"],
                             decision_digest=decision["decision_sha256"],
                             **{k: entry[k] for k in ("diff_sha256", "assertion_sha256",
                                                      "substitution_sha256")})
    for phase in PHASES:
        row = trial.get(phase) if trial else None
        value = row.get("status") if isinstance(row, dict) else None
        item[phase] = value if value in ("PASS", "FAIL", "BLOCKED", "INVALID") else "NOT_RUN"
    return item


def summarize(plan, trials, approved, executed, identity, available):
    """Return one result per trusted slot. Missing or extra rows cannot shrink the plan."""
    counts = dict.fromkeys(OUTCOMES, 0)
    if not any(group["group"] == "mutations" for group in plan["groups"]):
        return counts, [], bool(trials)
    entries = approved["entries"] if approved else [None] * len(SLOTS)
    bound = {identity(t) for g in plan["groups"] if g["group"] == "mutations" for t in g["tests"]}
    rows = [t for t in trials if isinstance(t, dict) and label(t.get("id"))]
    unexpected = len(rows) != len(trials) or any(t["id"] not in SLOTS for t in rows)
    # Reject reuse of an isolated execution, mutant artifact or build receipt.
    def uses(row):
        mutant = row.get("mutant")
        if isinstance(row.get("execution_id"), str):
            yield ("execution", row["execution_id"])
        if isinstance(mutant, dict) and digest(mutant.get("binary_sha256")):
            yield ("binary", mutant["binary_sha256"])
        for phase in PHASES:
            value = row.get(phase)
            if isinstance(value, dict) and digest(value.get("build_receipt_sha256")):
                yield ("receipt", value["build_receipt_sha256"])

    used = Counter(key for row in rows for key in uses(row))
    details = []
    for slot, entry in zip(SLOTS, entries, strict=True):
        matches = [t for t in rows if t["id"] == slot]
        trial = matches[0] if len(matches) == 1 else None
        if not entry or not available or not matches or identity(entry["test"]) not in bound:
            status = "BLOCKED"
        elif not trial or not executed[identity(entry["test"])] or any(used[k] != 1 for k in uses(trial)):
            status = "INVALID"
        else:
            status = classify(plan, entry, trial)
        counts[status] += 1
        details.append(detail(slot, status, entry, None if status == "BLOCKED" else trial))
    return counts, details, unexpected
