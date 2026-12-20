"""Plan a reliability run from reviewed inputs and check a separate execution record.

The caller supplies a unique run token per attempt and trusted revision, mode,
trigger and scope to both commands. Never derive them from the record. The plan
identifier binds this context and both reviewed files. It does not authenticate
the runner. A record inherits the plan context at root and group level. Each
group adds infrastructure, duration_ms, evidence (check name to boolean), and
status on each actual test occurrence. Report ignored tests, never child helpers
as substitutes for their parent. Pilot traces use ordered events from matrix.json.
See the in-memory fixture in test_verify.py for a complete producer example.
"""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import sys


HERE = Path(__file__).resolve().parent
MODES = {"pr": "pull_request", "nightly": "schedule", "release": "release"}
MUTATIONS = ("KILLED", "SURVIVED", "INVALID", "EQUIVALENT")
DEFECTS = ("OPEN", "FIXED", "VERIFIED")
CONTEXT = ("sha", "mode", "trigger", "run", "scope")
HARNESS = {"junction", "process_linux", "process_windows", "storage", "transport"}


def require(ok):
    if not ok:
        raise ValueError("invalid contract or record")


def unique_fields(pairs):
    result = dict(pairs)
    require(len(pairs) == len(result))
    return result


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8"), object_pairs_hook=unique_fields,
                      parse_constant=lambda _: require(False))


def natural(value):
    return type(value) is int and value >= 0


def records(value):
    require(isinstance(value, list) and all(isinstance(row, dict) for row in value))
    return value


def selected_areas(matrix, context, affected):
    areas = set(matrix["operations"]) | {"chain_changes"}
    if affected is None:
        return areas
    require(context["mode"] == "pr" and set(affected) == {"sha", "run", "areas"})
    require(all(affected[k] == context[k] for k in ("sha", "run")))
    flags = affected["areas"]
    require(isinstance(flags, dict) and set(flags) == areas)
    require(all(type(flag) is bool for flag in flags.values()))
    # An empty selection never shrinks the default plan.
    return {area for area in areas if flags[area]} or areas


def make_plan(registry, matrix, context, affected=None):
    require(registry["version"] == matrix["version"] == 1)
    require(set(context) == set(CONTEXT))
    require(re.fullmatch(r"[a-f0-9]{40}", context["sha"]))
    require(re.fullmatch(r"[A-Za-z0-9_-]{1,80}", context["run"]))
    mode = context["mode"]
    require(context["trigger"] in (MODES[mode], "dispatch"))
    areas = selected_areas(matrix, context, affected)
    baseline = registry["baseline"]
    required = registry["requirements"]
    require(set(baseline) == set(matrix["operations"]) | {"archive"})
    require(not baseline.keys() & required.keys() and registry["bindings"].keys() <= required.keys())
    require(context["scope"] in ("suite", "harness"))
    require(HARNESS <= required.keys())
    require(required["pilot_payment"]["pilot"] == "core_payment")
    require(required["proposal_local"]["pilot"] == "dao_proposal")
    require(required["proposal_network"]["reference"] == "spv")
    require(len({p["binary"] for p in registry["profiles"].values()}) == len(registry["profiles"]))
    groups = []
    for group in [*baseline, *required]:
        if context["scope"] == "harness" and group not in HARNESS:
            continue
        spec = required.get(group, {})
        if mode == "pr" and (spec.get("nightly_only") or
                             ("affected" in spec and areas.isdisjoint(spec["affected"]))):
            continue
        ref = spec.get("reference", "recording" if group == "archive" else "local")
        checks = registry["evidence"][ref] + spec.get("checks", [])
        if mode != "pr":
            checks += spec.get("full", [])
        platform = registry["platforms"][spec.get("platform", "linux")]
        tests = []
        binding = baseline.get(group, registry["bindings"].get(group, {}))
        for profile, names in binding.items():
            require(isinstance(names, list) and names)
            for name in names:
                require(re.fullmatch(r"\w+(?:::\w+)+", name))
                tests.append({**registry["profiles"][profile], "platform": platform, "name": name})
        groups.append({**context, "group": group, "platform": platform,
                       "reference": registry["references"][ref], "checks": checks,
                       "pilot": spec.get("pilot"), "tests": tests})
    plan = {"version": 1, **context, "workspace": registry["workspace"], "groups": groups,
            "limits_seconds": matrix["limits_seconds"], "areas": sorted(areas)}
    canonical = json.dumps([plan, matrix, registry], sort_keys=True, separators=(",", ":"))
    plan["plan_id"] = hashlib.sha256(canonical.encode("utf-8")).hexdigest()
    for group in groups:
        group["plan_id"] = plan["plan_id"]
    return plan


def identity(test):
    features = test["features"]
    require(isinstance(features, list) and all(isinstance(f, str) for f in features))
    require(len(set(features)) == len(features))
    require(all(isinstance(test[k], str) for k in ("binary", "platform", "name")))
    return test["binary"], test["platform"], tuple(sorted(features)), test["name"]


def proved(facts, checks):
    return (isinstance(facts, dict) and set(facts) == set(checks)
            and all(value is True for value in facts.values()))


def counters_match(actual, expected):
    return (actual == expected and all(natural(n) for row in actual.values() for n in row.values()))


def pilot_matches(matrix, operation, traces):
    """Match each independent scenario against its own cut and external journal."""
    pilot = matrix["pilot"]
    contract = pilot[operation]
    cases = contract["cases"]
    if not isinstance(traces, dict) or set(traces) != set(cases):
        return False
    for variant, case in cases.items():
        trace = traces[variant]
        if not isinstance(trace, dict) or set(trace) != {"path", "events"}:
            return False
        path = contract["path"]
        steps = pilot["steps"].copy()
        if "cut" in case:
            path = path[:path.index(case["cut"]) + 1]
            steps[2:6] = ["local_barrier"]
        elif variant == "collateral_accepted":
            path = path[:path.index("transmit_collateral") + 1]
        if trace.get("path") != path:
            return False
        if variant == "recovery_crash":
            steps.insert(steps.index("database_reopened"), "recovery_crash")
        if operation == "core_payment":
            steps.insert(steps.index("reconciled"), "reuse_attempt")
        rows = records(trace.get("events"))
        if [row.get("event") for row in rows] != steps:
            return False
        snapshots = pilot["snapshots"]
        kinds = ("payment",) if operation == "core_payment" else ("collateral", "proposal")
        expected = {k: dict(zip(pilot["counter_order"], snapshots[case[k]], strict=True))
                    for k in kinds}
        for row, event in zip(rows, steps):
            checks = pilot["evidence"][event]
            if event == "reserve_committed":
                checks = checks + contract.get("stores", [])
            if event == "reconciled":
                checks = checks + contract["proof"] + case.get("proof", [])
                if variant == "collateral_confirmed":
                    expected["proposal"] = dict(zip(pilot["counter_order"], snapshots["published"],
                                                    strict=True))
            if not proved(row.get("evidence"), checks):
                return False
            if "barrier_acknowledged" in (event, *checks):
                elapsed = row.get("wait_ms")
                if not natural(elapsed) or elapsed > 1000 * matrix["limits_seconds"]["barrier"]:
                    return False
            if event == "signed":
                signed = {}
                for kind in kinds:
                    state = "unsubmitted" if kind == "proposal" else "signed_only"
                    signed[kind] = dict(zip(pilot["counter_order"], snapshots[state], strict=True))
                if not counters_match(row.get("counts"), signed):
                    return False
            elif event in ("acceptance_committed", "local_barrier", "recovery_crash",
                         "database_reopened", "reuse_attempt", "reconciled", "reopened_again"):
                if not counters_match(row.get("counts"), expected):
                    return False
    return True


def summarize_reviews(fact, expected, outcomes, problems):
    # A runner must provide the three observations from one isolated mutation.
    mutations = Counter(dict.fromkeys(MUTATIONS, 0))
    defects = Counter(dict.fromkeys(DEFECTS, 0))
    for state in fact["defects"]:
        require(state in DEFECTS)
        defects[state] += 1
    selected = Counter(identity(t) for t in expected.get("mutations", {}).get("tests", []))
    seen = Counter()
    for trial in records(fact["mutations"]):
        key = identity(trial["test"])
        seen[key] += 1
        status = "INVALID"
        if (outcomes.get("mutations") == "PASS" and seen[key] <= selected[key]
                and trial.get("isolated") is True
                and trial.get("original") == trial.get("clean") == "PASS"):
            if trial.get("mutant") == "FAIL" and trial.get("expected_failure") is True:
                status = "KILLED"
            elif trial.get("mutant") == "PASS":
                status = "EQUIVALENT" if trial.get("reviewed_equivalent") is True else "SURVIVED"
        mutations[status] += 1
    if seen != selected or mutations["INVALID"]:
        problems.append("invalid_mutation_evidence")
        if "mutations" in outcomes and outcomes["mutations"] == "PASS":
            outcomes["mutations"] = "INVALID"
    return mutations, defects


def compare(plan, matrix, fact):
    require(isinstance(fact, dict))
    require(type(fact["version"]) is int and fact["version"] == 1)
    require(natural(fact["duration_ms"]) and isinstance(fact["defects"], list))
    problems = []
    blocked = []
    failures = 0
    harness_failures = 0
    executed = 0
    ignored = 0
    missing = 0
    extra = 0
    expected = {g["group"]: g for g in plan["groups"]}
    groups = records(fact["groups"])
    supplied = Counter(g["group"] for g in groups)
    if any(fact.get(k) != plan[k] for k in (*CONTEXT, "plan_id")):
        problems.append("run_mismatch")
    if plan["workspace"]["resolution"] != "confirmed":
        blocked.append("unconfirmed_features")
    if fact.get("workspace") != plan["workspace"] or fact["workspace"]["defaults"] is not True:
        problems.append("workspace_mismatch")
    limits = plan["limits_seconds"]
    if plan["mode"] == "pr" and fact["duration_ms"] > limits["pr_after_build"] * 1000:
        problems.append("pr_timeout")
    trusted_run = not problems
    if supplied != Counter(expected.keys()):
        problems.append("group_mismatch")
    outcomes = {}
    by_group = {g["group"]: g for g in groups}
    for name, spec in expected.items():
        before = len(problems), len(blocked), failures
        wanted = Counter(map(identity, spec["tests"]))
        if not wanted:
            blocked.append(name + ".unbound")
        if supplied[name] != 1:
            outcomes[name] = "NOT_RUN" if not supplied[name] else "INVALID"
            missing += wanted.total()
            problems.append(name + ".missing_or_duplicate")
            continue
        group = by_group[name]
        if any(group.get(k) != spec[k] for k in (*CONTEXT, "platform", "plan_id")):
            problems.append(name + ".context")
        if group.get("reference") != spec["reference"]:
            blocked.append(name + ".reference")
        if group.get("infrastructure") != "PASS":
            if group.get("infrastructure") == "BLOCKED":
                blocked.append(name + ".unavailable")
            else:
                problems.append(name + ".infrastructure")
        if not proved(group.get("evidence"), spec["checks"]):
            blocked.append(name + ".evidence")
        elapsed = group.get("duration_ms")
        if not natural(elapsed) or (plan["mode"] == "nightly" and
                                    elapsed > limits["nightly_section"] * 1000):
            problems.append(name + ".duration")
        if "rpc_ready" in spec["checks"]:
            rpc_ms = group.get("rpc_ready_ms")
            if not natural(rpc_ms) or rpc_ms > limits["rpc_ready"] * 1000:
                problems.append(name + ".rpc_timeout")
        if spec["pilot"] and group.get("infrastructure") == "PASS":
            if not pilot_matches(matrix, spec["pilot"], group.get("traces")):
                problems.append(name + ".pilot")
            if name == "proposal_local":
                required = matrix["pilot"]["dao_proposal"]["delivery"]
                delivery = group.get("delivery")
                if (not isinstance(delivery, dict) or set(delivery) != set(required)
                        or not all(proved(delivery[k], v) for k, v in required.items())):
                    problems.append(name + ".delivery")
        actual = Counter()
        for test in records(group["tests"]):
            require(set(test) == {"binary", "platform", "features", "name", "status"})
            status = test["status"]
            if status in ("PASS", "FAIL"):
                actual[identity(test)] += 1
                executed += 1
                if status == "FAIL":
                    failures += 1
                    if name in HARNESS:
                        harness_failures += 1
                        problems.append(name + ".harness_failure")
            elif status == "IGNORED":
                ignored += 1
                problems.append(name + ".ignored")
            else:
                problems.append(name + ".execution_error")
        missing += (wanted - actual).total()
        extra += (actual - wanted).total()
        unavailable = group.get("infrastructure") == "BLOCKED" and not group["tests"]
        if wanted != actual and not unavailable:
            problems.append(name + ".test_mismatch")
        if not trusted_run or len(problems) != before[0]:
            outcomes[name] = "INVALID"
        elif len(blocked) != before[1] or "unconfirmed_features" in blocked:
            outcomes[name] = "BLOCKED"
        else:
            outcomes[name] = "FAIL" if failures != before[2] else "PASS"
    mutations, defects = summarize_reviews(fact, expected, outcomes, problems)
    complete = not (problems or blocked)
    harness = "FAIL" if problems else "BLOCKED" if blocked else "PASS"
    product = "UNKNOWN"
    if plan["scope"] == "harness":
        complete = False
    elif complete:
        if failures or defects["OPEN"]:
            product = "FAIL"
        elif not defects["FIXED"]:
            product = "PASS"
    return {**{k: plan[k] for k in (*CONTEXT, "plan_id")}, "version": 1, "harness": harness,
            "workspace": plan["workspace"], "group_results": outcomes,
            "platforms": sorted({g["platform"] for g in expected.values()}),
            "required_references": sorted({g["reference"] for g in expected.values()}),
            "product": product, "coverage": "COMPLETE" if complete else "INCOMPLETE",
            "duration_ms": fact["duration_ms"], "mutations": mutations, "defects": defects,
            "planned": sum(len(g["tests"]) for g in expected.values()),
            "executed": executed, "failed": failures, "harness_failed": harness_failures,
            "ignored": ignored,
            "missing": missing, "unexpected": extra, "planned_groups": len(expected),
            "reported_groups": len(groups), "problems": sorted(set(problems)), "blocked": blocked}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("plan", "check"))
    parser.add_argument("record", nargs="?")
    parser.add_argument("--sha", required=True)
    parser.add_argument("--mode", choices=MODES, required=True)
    parser.add_argument("--trigger", choices=(*MODES.values(), "dispatch"), required=True)
    parser.add_argument("--run", required=True)
    parser.add_argument("--scope", choices=("suite", "harness"), default="suite")
    parser.add_argument("--affected", help="Trusted complete impact map for this PR run")
    args = parser.parse_args()
    try:
        require(bool(args.record) == (args.command == "check"))
        matrix = read(HERE / "matrix.json")
        affected = read(args.affected) if args.affected is not None else None
        require(args.affected is None or isinstance(affected, dict))
        plan = make_plan(read(HERE / "registry.json"), matrix,
                         {k: getattr(args, k) for k in CONTEXT}, affected)
        if args.command == "plan":
            print(json.dumps(plan, sort_keys=True))
            return 0
        result = compare(plan, matrix, read(args.record))
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        print(json.dumps({"harness": "FAIL", "product": "UNKNOWN", "coverage": "INCOMPLETE",
                          "problems": ["invalid_input"]}))
        return 2
    print(json.dumps(result, sort_keys=True))
    if args.scope == "harness":
        return int(result["harness"] != "PASS")
    return int(result["product"] != "PASS" or result["mutations"]["SURVIVED"] > 0)


if __name__ == "__main__":
    sys.exit(main())
