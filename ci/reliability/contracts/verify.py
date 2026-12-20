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

import admission


HERE = Path(__file__).resolve().parent
MODES = {"pr": "pull_request", "nightly": "schedule", "release": "release"}
CONTEXT = ("sha", "mode", "trigger", "run", "scope")
PILOTS = {"core_payment": ("payment_local", "payment_network"),
          "dao_proposal": ("proposal_local", "proposal_network")}
PAYMENT_PROPERTIES = ("selection_guard", "global_guard", "specific_guard",
                      "recovery_history", "network_recovery")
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


class Plan(dict):
    """Keep admission evidence out of the public JSON projection."""

    approval = None


def make_plan(registry, matrix, context, affected=None, *, api_tests=None, approval=None):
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
    require(required["mutations"].get("nightly_only") is True
            and "affected" not in required["mutations"])
    for local, network in PILOTS.values():
        for name in (local, network):
            require(required[name]["readiness"] in ("APPROVED", "BLOCKED"))
    require(required["payment_network"]["pilot"] == "core_payment")
    require(required["payment_network"]["reference"] == "payment_spv")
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
        if group == "mutations":
            # Never grant authority to names or digests supplied by the target revision.
            binding = {}
            if approval and registry["workspace"]["resolution"] == "confirmed":
                for entry in approval["entries"]:
                    if not entry:
                        continue
                    test = entry["test"]
                    for profile in registry["profiles"].values():
                        if (test["platform"] == platform and test["binary"] == profile["binary"]
                                and sorted(test["features"]) == sorted(profile["features"])):
                            tests.append(test)
        for profile, names in binding.items():
            require(isinstance(names, list) and names)
            for name in names:
                require(re.fullmatch(r"\w+(?:::\w+)+", name))
                tests.append({**registry["profiles"][profile], "platform": platform, "name": name})
        groups.append({**context, "group": group, "platform": platform,
                       "reference": registry["references"][ref], "checks": checks,
                       "declaration": (registry["harness_revision"] if group in HARNESS else
                                       registry["source_revision"] if group in baseline else None),
                       "pilot": spec.get("pilot"), "tests": tests})
        if group == "payment_local" and api_tests:
            # Only independently bound API tests can support full-path assertions.
            require(set(api_tests) <= {"global_guard", "specific_guard"})
            require(len({identity(t) for t in api_tests.values()}) == len(api_tests))
            for test in api_tests.values():
                require(test["binary"] == "evolite-core:lib" and test["platform"] == platform)
                require(sum(identity(t) == identity(test) for t in tests) == 1)
            groups[-1]["api_tests"] = api_tests
        if "pending_declarations" in spec:
            groups[-1]["pending_declarations"] = spec["pending_declarations"]
    plan = Plan(version=1, **context, workspace=registry["workspace"], groups=groups,
                limits_seconds=matrix["limits_seconds"], areas=sorted(areas))
    plan.approval = approval
    for field in ("manifest_sha256", "catalog_version", "catalog_sha256"):
        plan[field] = approval[field] if approval else None
    if any(g["group"] == "mutations" for g in groups):
        entries = approval["entries"] if approval else [None] * len(admission.SLOTS)
        plan["mutation_slots"] = [
            {"slot": entry["id"], "version": entry["mutation_version"]} if entry
            else {"slot": admission.SLOTS[i], "version": None}
            for i, entry in enumerate(entries)
        ]
    plan["pilots"] = {
        op: {"local": required[local]["readiness"], "network": required[network]["readiness"],
             "coverage": "INCOMPLETE", "product": "UNKNOWN"}
        for op, (local, network) in PILOTS.items()
    }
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


def proposal_frames(pilot, case, rows):
    """Match cumulative journal snapshots separately from local broadcast attempts."""
    contract = pilot["dao_proposal"]
    frames = case["frames"]
    if not isinstance(rows, list) or len(rows) != len(frames):
        return False
    for row, (phase, fee, obj, attempts, payment) in zip(records(rows), frames):
        if (row.get("phase") != phase or row.get("payment") != payment
                or not natural(row.get("attempts")) or row["attempts"] != attempts):
            return False
        checks = ["same_collateral_bytes", "same_proposal_bytes"] + contract["frame_checks"].get(phase, [])
        if not proved(row.get("evidence"), checks):
            return False
        counts = {kind: dict(zip(pilot["counter_order"], pilot["snapshots"][state], strict=True))
                  for kind, state in (("collateral", fee), ("proposal", obj))}
        if not counters_match(row.get("counts"), counts):
            return False
        if phase in ("p2p", "stable"):
            publication = row.get("publication")
            if (publication != contract["publication"]
                    or not all(natural(n) for n in publication.values())):
                return False
        elif "publication" in row:
            return False
    return True


def pilot_matches(matrix, operation, traces):
    """Match each independent scenario against its own cut and external journal."""
    pilot = matrix["pilot"]
    contract = pilot[operation]
    cases = contract["cases"]
    if not isinstance(traces, dict) or set(traces) != set(cases):
        return False
    proposal = operation == "dao_proposal"
    if proposal and len({case["parent"] for case in cases.values()}) != len(cases):
        return False
    for variant, case in cases.items():
        trace = traces[variant]
        fields = {"path", "events", "parent", "frames"} if proposal else {"path", "events"}
        if not isinstance(trace, dict) or set(trace) != fields:
            return False
        if proposal and (trace["parent"] != case["parent"]
                         or not proposal_frames(pilot, case, trace["frames"])):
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
        if proposal or variant == "recovery_crash":
            steps.insert(steps.index("database_reopened"), "recovery_crash")
        if operation == "core_payment":
            steps.insert(steps.index("reconciled"), "reuse_attempt")
        rows = records(trace.get("events"))
        if [row.get("event") for row in rows] != steps:
            return False
        snapshots = pilot["snapshots"]
        for row, event in zip(rows, steps):
            checks = pilot["evidence"][event]
            if event == "reserve_committed":
                checks = checks + contract.get("stores", [])
            if event == "reconciled":
                checks = checks + contract["proof"] + case.get("proof", [])
            if proposal and event == "recovery_crash":
                checks = ["before_local_comparison" if k == "before_final_commit" else k
                          for k in checks]
            if not proved(row.get("evidence"), checks):
                return False
            if "barrier_acknowledged" in (event, *checks):
                elapsed = row.get("wait_ms")
                if not natural(elapsed) or elapsed > 1000 * matrix["limits_seconds"]["barrier"]:
                    return False
            if proposal:
                # These events point at snapshots, never additional test executions.
                first_cut = {"saved_signed": "saved", "broadcast_started": "begun",
                             "collateral_accepted": "lost", "collateral_confirmed": "paid",
                             "proposal_accepted": "rpc"}[variant]
                frame = {"acceptance_committed": first_cut, "local_barrier": first_cut,
                         "recovery_crash": "recovering", "database_reopened": "recovering",
                         "reconciled": "p2p", "reopened_again": "stable"}.get(event)
                if row.get("frame") != frame:
                    return False
                if event in ("reserve_committed", "signed"):
                    fee = "signed_only" if event == "signed" else "unsubmitted"
                    expected = {k: dict(zip(pilot["counter_order"], snapshots[state], strict=True))
                                for k, state in (("collateral", fee), ("proposal", "unsubmitted"))}
                    if not counters_match(row.get("counts"), expected):
                        return False
                elif "counts" in row:
                    return False
            elif event in ("signed", "acceptance_committed", "recovery_crash", "database_reopened",
                           "reuse_attempt", "reconciled", "reopened_again"):
                state = "signed_only" if event == "signed" else case["payment"]
                expected = {"payment": dict(zip(pilot["counter_order"], snapshots[state], strict=True))}
                if not counters_match(row.get("counts"), expected):
                    return False
    return True


def payment_selection(matrix, group, statuses):
    """Keep local observations distinct from results at the payment API."""
    contract = matrix["pilot"]["core_payment"]["local_selection"]
    observation = group.get("observation_origin")
    persistence = group.get("persistence_origin")
    mode = group.get("reopen_mode")
    report = {
        "observation_origin": observation if observation == contract["observation_origin"] else None,
        "persistence_origin": persistence if persistence == contract["persistence_origin"] else None,
        "reopen_mode": mode if mode in contract["reopen_modes"] else None,
        "coins_known": None, "selection_guard": "UNKNOWN", "global_guard": "UNKNOWN",
        "specific_guard": "UNKNOWN", "recovery_history": "UNKNOWN", "network_recovery": "NOT_RUN",
    }
    if not all(report[k] for k in ("observation_origin", "persistence_origin", "reopen_mode")):
        return report
    evidence = group.get("evidence")
    if not isinstance(evidence, dict):
        evidence = {}
    local_checks = ("both_inputs_initially_fund", "persisted_outgoing_operation",
                    "no_injected_reservation", "no_reservation_token")
    history_checks = ("late_original_detected", "second_open_stable", "one_outgoing_operation",
                      "one_change_output", "correct_balance")
    if statuses.get("history") == "PASS" and all(evidence.get(k) is True for k in history_checks):
        report["recovery_history"] = "PASS"
    elif (statuses.get("history") == "FAIL" and evidence.get("late_original_detected") is True
          and evidence.get("second_open_stable") is True
          and any(evidence.get(k) is False for k in ("one_outgoing_operation", "one_change_output",
                                                     "correct_balance"))):
        report["recovery_history"] = "FAIL"

    observations = group.get("selection")
    if not isinstance(observations, dict):
        observations = {}
    rows = []
    for source in contract["sources"]:
        row = observations.get(source)
        if not isinstance(row, dict) or source not in statuses:
            row = {}
        known = row.get("coins_known")
        result = {"coins_known": known if type(known) is bool else None,
                  "selection_guard": "UNKNOWN", "global_guard": "UNKNOWN", "specific_guard": "UNKNOWN"}
        passed = statuses.get(source) == "PASS"
        if (all(evidence.get(k) is True for k in local_checks)
                and all(row.get(k) is True for k in ("real_funding", "distinct_inputs",
                                                     "same_observation", "free_selectable"))):
            if row.get("held_selectable") is True:
                result["selection_guard"] = "FAIL"
            elif (passed and row.get("held_selectable") is False
                  and row.get("gone_for_held_input") is True):
                result["selection_guard"] = "PASS"

        # Selector observations do not imply that the API was reached.
        api = row.get("api")
        if isinstance(api, dict) and api.get("called") is True:
            if (known is False and statuses.get("global_guard") == "PASS"
                    and api.get("before_signing") is True and api.get("error") == "NotSynced"):
                result["global_guard"] = "PASS"
            if known is True and "specific_guard" in statuses and all(api.get(k) is True for k in (
                    "payment_path_reached", "distinct_inputs", "same_observation", "free_selectable")):
                if api.get("held_selectable") is True:
                    result["specific_guard"] = "FAIL"
                elif statuses["specific_guard"] == "PASS" and api.get("held_selectable") is False:
                    result["specific_guard"] = "PASS"
        report[source] = result
        rows.append(result)
    if all(r["coins_known"] is rows[0]["coins_known"] for r in rows):
        report["coins_known"] = rows[0]["coins_known"]
    for key in ("selection_guard", "global_guard", "specific_guard"):
        values = {r[key] for r in rows}
        if "FAIL" in values:
            report[key] = "FAIL"
        elif values == {"PASS"} or (key != "selection_guard" and "PASS" in values):
            report[key] = "PASS"
    return report


def payment_observations(selection):
    """Emit per-source results without attributing network evidence to a local reopen."""
    rows = []
    for source in ("unavailable", "stale", "late", "network"):
        row = dict.fromkeys(PAYMENT_PROPERTIES, "NOT_RUN")
        row.update(source=source, coins_known=None, observation_origin="unknown",
                   persistence_origin="unknown", reopen_mode="unknown")
        if source == "network":
            row["network_recovery"] = selection["network_recovery"]
            if row["network_recovery"] in ("PASS", "FAIL"):
                row.update(observation_origin="native", persistence_origin="wallet",
                           reopen_mode="forced")
        else:
            for field in ("observation_origin", "persistence_origin", "reopen_mode"):
                row[field] = selection[field] or "unknown"
            if source == "late":
                row["recovery_history"] = selection["recovery_history"]
            elif source in selection:
                row.update(selection[source])
        rows.append(row)
    return rows


def pilot_results(plan, outcomes, selection):
    results = {}
    harness_ok = all(outcomes.get(name) == "PASS" for name in HARNESS)
    for operation, (local, network) in PILOTS.items():
        summary = dict(plan["pilots"][operation])
        summary["local_result"] = outcomes.get(local, "NOT_RUN")
        summary["network_result"] = outcomes.get(network, "NOT_RUN")
        states = (summary["local_result"], summary["network_result"])
        if operation == "core_payment":
            states += tuple(selection[k] for k in PAYMENT_PROPERTIES)
        if harness_ok and all(state in ("PASS", "FAIL") for state in states):
            summary["coverage"] = "COMPLETE"
            summary["product"] = "PASS"
        if "FAIL" in states:
            summary["product"] = "FAIL"
        results[operation] = summary
    return results


def compare(plan, matrix, fact):
    require(isinstance(fact, dict))
    require(type(fact["version"]) is int and fact["version"] == 1)
    require(natural(fact["duration_ms"]))
    approval = plan.approval
    defects = approval["defects"] if approval else None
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
    if not approval:
        blocked.append("missing_admission")
    elif fact.get("manifest_sha256") != plan["manifest_sha256"]:
        problems.append("admission_mismatch")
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
    selection = payment_selection(matrix, {}, {})
    network_recovery = "NOT_RUN"
    mutation_runs = Counter()
    mutation_available = False
    unavailable_levels = {group for op, pair in PILOTS.items()
                          for level, group in zip(("local", "network"), pair)
                          if plan["pilots"][op][level] == "BLOCKED"}
    by_group = {g["group"]: g for g in groups}
    for name, spec in expected.items():
        before = len(problems), len(blocked), failures
        wanted = Counter(map(identity, spec["tests"]))
        if name in unavailable_levels:
            blocked.append(name + ".not_ready")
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
        trusted_group = (trusted_run and len(problems) == before[0] and len(blocked) == before[1]
                         and plan["workspace"]["resolution"] == "confirmed")
        if not proved(group.get("evidence"), spec["checks"]):
            blocked.append(name + ".evidence")
        elapsed = group.get("duration_ms")
        limit = {"nightly": limits["nightly_section"], "pr": limits["pr_after_build"]}.get(plan["mode"])
        if not natural(elapsed) or (limit is not None and elapsed > limit * 1000):
            problems.append(name + ".duration")
            trusted_group = False
        if "rpc_ready" in spec["checks"]:
            rpc_ms = group.get("rpc_ready_ms")
            if not natural(rpc_ms) or rpc_ms > limits["rpc_ready"] * 1000:
                problems.append(name + ".rpc_timeout")
        if spec["pilot"] and group.get("infrastructure") == "PASS" and name not in unavailable_levels:
            if not pilot_matches(matrix, spec["pilot"], group.get("traces")):
                problems.append(name + ".pilot")
            if name == "proposal_local":
                parents = Counter(t["name"] for t in spec["tests"])
                if any(parents[case["parent"]] != 1
                       for case in matrix["pilot"]["dao_proposal"]["cases"].values()):
                    problems.append(name + ".parents")
                required = matrix["pilot"]["dao_proposal"]["delivery"]
                delivery = group.get("delivery")
                if (not isinstance(delivery, dict) or set(delivery) != set(required)
                        or not all(proved(delivery[k], v) for k, v in required.items())):
                    problems.append(name + ".delivery")
        actual = Counter()
        passed = Counter()
        for test in records(group["tests"]):
            require(set(test) == {"binary", "platform", "features", "name", "status"})
            status = test["status"]
            if status in ("PASS", "FAIL"):
                key = identity(test)
                actual[key] += 1
                if status == "PASS":
                    passed[key] += 1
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
        if name == "mutations" and trusted_group and len(blocked) == before[1]:
            mutation_available = True
            mutation_runs = Counter({k: passed[k] for k in wanted if actual[k] == wanted[k]})
        if not trusted_run or len(problems) != before[0]:
            outcomes[name] = "INVALID"
        elif len(blocked) != before[1] or "unconfirmed_features" in blocked:
            outcomes[name] = "BLOCKED"
        else:
            outcomes[name] = "FAIL" if failures != before[2] else "PASS"
        if name == "payment_local" and trusted_group:
            # One missing sibling must not erase a verified failure in a different case.
            declared = spec["pending_declarations"]
            cases = declared["names"]
            statuses = {case: "PASS" if passed[key] else "FAIL"
                        for case, test_name in cases.items() for key in wanted
                        if key[0] == declared["binary"] and key[-1] == test_name
                        and actual[key] == wanted[key] == 1}
            for guard, test in spec.get("api_tests", {}).items():
                key = identity(test)
                if actual[key] == wanted[key] == 1:
                    statuses[guard] = "PASS" if passed[key] else "FAIL"
            selection = payment_selection(matrix, group, statuses)
            local = (selection["selection_guard"], selection["recovery_history"])
            if "FAIL" in local:
                outcomes[name] = "FAIL"
            elif outcomes[name] == "FAIL":
                problems.append(name + ".unclassified_failure")
                outcomes[name] = "INVALID"
            elif outcomes[name] == "PASS" and "UNKNOWN" in local:
                blocked.append(name + ".local_evidence")
                outcomes[name] = "BLOCKED"
        if name == "payment_network" and trusted_group:
            if group.get("reopen_mode") != "forced":
                blocked.append(name + ".forced_reopen")
                if outcomes[name] == "PASS":
                    outcomes[name] = "BLOCKED"
            if outcomes[name] in ("PASS", "FAIL"):
                network_recovery = outcomes[name]
            else:
                network_recovery = "UNKNOWN"

    selection["network_recovery"] = network_recovery
    if plan["scope"] == "suite":
        for key in PAYMENT_PROPERTIES:
            if selection[key] not in ("PASS", "FAIL"):
                blocked.append("core_payment." + key)
    pilots = pilot_results(plan, outcomes, selection)
    trials = fact.get("mutations", [])
    require(isinstance(trials, list))
    mutations, details, unexpected = admission.summarize(
        plan, trials, approval, mutation_runs, identity, mutation_available)
    if mutations["BLOCKED"]:
        blocked.append("mutation_admission_or_execution")
        if outcomes.get("mutations") == "PASS":
            outcomes["mutations"] = "BLOCKED"
    if mutations["SURVIVED"] and outcomes.get("mutations") == "PASS":
        outcomes["mutations"] = "FAIL"
    if mutations["INVALID"] or unexpected:
        problems.append("invalid_mutation_evidence")
        if "mutations" in outcomes:
            outcomes["mutations"] = "INVALID"
    complete = not (problems or blocked)
    harness = "FAIL" if problems else "BLOCKED" if blocked else "PASS"
    product = "UNKNOWN"
    if plan["scope"] == "harness":
        complete = False
    elif any(p["product"] == "FAIL" for p in pilots.values()):
        product = "FAIL"
    elif complete:
        if failures or any(v == "FAIL" for k, v in outcomes.items() if k != "mutations"):
            product = "FAIL"
        elif not approval["blocking_defects"]:
            product = "PASS"
        elif defects["OPEN"]:
            product = "FAIL"
    return {**{k: plan[k] for k in (*CONTEXT, "plan_id")}, "version": 1, "harness": harness,
            "workspace": plan["workspace"], "group_results": outcomes,
            "pilots": pilots, "payment_selection": selection,
            "payment_observations": payment_observations(selection),
            "platforms": sorted({g["platform"] for g in expected.values()}),
            "required_references": sorted({g["reference"] for g in expected.values()}),
            "product": product, "coverage": "COMPLETE" if complete else "INCOMPLETE",
            "duration_ms": fact["duration_ms"], "mutations": mutations, "defects": defects,
            "mutation_details": details, "manifest_sha256": plan["manifest_sha256"],
            "catalog_version": plan["catalog_version"], "catalog_sha256": plan["catalog_sha256"],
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
    parser.add_argument("--admission", help="External reviewed integration manifest")
    parser.add_argument("--admission-sha256", help="Independent pin supplied by the trusted organizer")
    args = parser.parse_args()
    try:
        require(bool(args.record) == (args.command == "check"))
        matrix = read(HERE / "matrix.json")
        affected = read(args.affected) if args.affected is not None else None
        require(args.affected is None or isinstance(affected, dict))
        approval = admission.load(args.admission, args.admission_sha256, args.sha, unique_fields)
        plan = make_plan(read(HERE / "registry.json"), matrix,
                         {k: getattr(args, k) for k in CONTEXT}, affected, approval=approval)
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
