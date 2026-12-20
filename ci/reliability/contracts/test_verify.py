"""Offline contract controls. All future bindings exist only in these in-memory fixtures."""

from copy import deepcopy
from datetime import datetime, timezone
import hashlib
import json
import re
import sys
import unittest

import admission
import verify as gate


MATRIX = gate.read(gate.HERE / "matrix.json")
REGISTRY = gate.read(gate.HERE / "registry.json")
BASE = REGISTRY["source_revision"]
KEYS = (*gate.CONTEXT, "plan_id")


def context(mode="pr", scope="suite"):
    return dict(sha=BASE, mode=mode, trigger=gate.MODES[mode], run="synthetic_1", scope=scope)


def synthetic_registry():
    registry = deepcopy(REGISTRY)
    registry["workspace"]["resolution"] = "confirmed"
    pending = registry["requirements"]["payment_local"]["pending_declarations"]
    registry["bindings"]["payment_local"] = {"chain": list(pending["names"].values())}
    cases = MATRIX["pilot"]["dao_proposal"]["cases"]
    registry["bindings"]["proposal_local"] = {"chain": [case["parent"] for case in cases.values()]}
    for name in registry["requirements"]:
        if name != "mutations":
            registry["bindings"].setdefault(name, {"chain": ["fixture::" + name]})
        if "readiness" in registry["requirements"][name]:
            registry["requirements"][name]["readiness"] = "APPROVED"
    return registry


def make_traces(operation):
    pilot = MATRIX["pilot"]
    contract = pilot[operation]
    traces = {}
    for variant, case in contract["cases"].items():
        steps = list(pilot["steps"])
        calls = contract["path"].copy()
        if operation == "core_payment":
            steps.insert(8, "reuse_attempt")
            counts = {"payment": "paid"}
        else:
            end = {"saved_signed": 4, "broadcast_started": 5, "collateral_accepted": 6,
                   "collateral_confirmed": 7}.get(variant, 8)
            calls = calls[:end]
            if end in (4, 5, 7):
                steps = steps[:2] + ["local_barrier"] + steps[6:]
            cut = {4: "saved", 5: "begun", 6: "lost", 7: "paid", 8: "rpc"}[end]
            counts = {"collateral": "signed_only", "proposal": "unsubmitted"}
        if operation == "dao_proposal" or variant == "recovery_crash":
            steps.insert(steps.index("database_reopened"), "recovery_crash")
        events = []
        for step in steps:
            checks = list(pilot["evidence"][step])
            if step == "reserve_committed":
                checks.extend(contract.get("stores", []))
            if step == "reconciled":
                checks.extend(contract["proof"])
                checks.extend(case.get("proof", []))
            if step == "recovery_crash" and operation == "dao_proposal":
                checks.remove("before_final_commit")
                checks.append("before_local_comparison")
            event = {"event": step, "evidence": dict.fromkeys(checks, True)}
            if step in ("barrier_acknowledged", "local_barrier", "recovery_crash"):
                event["wait_ms"] = 30000
            if operation == "dao_proposal":
                if step in ("reserve_committed", "signed"):
                    event["counts"] = {kind: dict(zip(pilot["counter_order"], pilot["snapshots"][
                        state if step == "signed" else "unsubmitted"])) for kind, state in counts.items()}
                elif step in ("acceptance_committed", "local_barrier"):
                    event["frame"] = cut
                elif step in ("recovery_crash", "database_reopened"):
                    event["frame"] = "recovering"
                elif step in ("reconciled", "reopened_again"):
                    event["frame"] = "p2p" if step == "reconciled" else "stable"
            elif step in ("signed", "acceptance_committed", "recovery_crash", "database_reopened",
                          "reuse_attempt", "reconciled", "reopened_again"):
                state = "signed_only" if step == "signed" else counts["payment"]
                event["counts"] = {"payment": dict(zip(pilot["counter_order"], pilot["snapshots"][state]))}
            events.append(event)
        traces[variant] = {"path": calls, "events": events}
        if operation == "dao_proposal":
            frames = []
            for phase, fee, obj, attempts, payment in case["frames"]:
                checks = ["same_collateral_bytes", "same_proposal_bytes"]
                checks.extend(contract["frame_checks"].get(phase, []))
                frame = dict(phase=phase, attempts=attempts, payment=payment,
                             evidence=dict.fromkeys(checks, True))
                frame["counts"] = {k: dict(zip(pilot["counter_order"], pilot["snapshots"][v]))
                                   for k, v in (("collateral", fee), ("proposal", obj))}
                if phase in ("p2p", "stable"):
                    frame["publication"] = dict(submission_attempts=1, rpc_attempts=0, accepted=3,
                                                echoes=2, transport=1, confirmations=6)
                frames.append(frame)
            traces[variant].update(parent=case["parent"], frames=frames)
    return traces


def fingerprint(text):
    return hashlib.sha256(text.encode("ascii")).hexdigest()


def manifest():
    entries = []
    for slot in admission.SLOTS:
        test = dict(REGISTRY["profiles"]["chain"], platform=REGISTRY["platforms"]["linux"],
                    name="fixture::" + slot)
        entry = dict(id=slot, mutation_version=1, test=test, reason="expected_assertion",
                     panic_line=10, panic_column=4)
        for key in ("entry", "substitution", "diff", "assertion", "review", "dependencies", "operator"):
            entry[key + "_sha256"] = fingerprint(slot + key)
        entries.append(entry)
    return dict(schema_version=1, target_sha=BASE, expires_at="2030-01-01T00:00:00Z",
                approval_evidence=fingerprint("approval"), catalog_version=2,
                catalog_sha256=fingerprint("catalog"), open_defects=[], mutations=entries)


def receipt(plan, entry):
    slot = entry["id"]
    trial = {k: plan[k] for k in (*KEYS, "catalog_sha256", "catalog_version", "manifest_sha256")}
    trial.update({k: entry[k] for k in ("id", "mutation_version", "substitution_sha256", "review_sha256")})
    trial.update(deepcopy(entry["test"]), execution_id="run_" + slot, group="mutations",
                 isolated=True, cleanup_verified=True)
    for phase in admission.PHASES:
        trial[phase] = dict(source_delta=int(phase == "mutant"), listed=1, executed=1, ignored=0,
                            test_exit=0, status="PASS", duration_ms=1,
                            binary_sha256=fingerprint(slot + phase),
                            build_receipt_sha256=fingerprint(slot + phase + "receipt"))
    trial["mutant"].update(status="FAIL", test_exit=101,
                           **{k: entry[k] for k in ("reason", "diff_sha256", "assertion_sha256",
                                                    "panic_line", "panic_column")})
    return trial


def survive(trial):
    mutant = trial["mutant"]
    mutant.update(status="PASS", test_exit=0)
    for k in ("reason", "assertion_sha256", "panic_line", "panic_column"):
        mutant.pop(k)


def fixture(mode="pr", scope="suite", registry=None, *, with_api=True, approved=True, data=None):
    registry = deepcopy(registry) if registry else synthetic_registry()
    api_tests = {}
    if with_api and "payment_local" in registry["bindings"]:
        for guard in ("global_guard", "specific_guard"):
            api_tests[guard] = dict(registry["profiles"]["real"], name="fixture::" + guard,
                                    platform=registry["platforms"]["linux"])
        registry["bindings"]["payment_local"]["real"] = [t["name"] for t in api_tests.values()]
    data = manifest() if data is None else data
    pin = fingerprint(json.dumps(data, sort_keys=True))
    now = datetime(2026, 1, 1, tzinfo=timezone.utc)
    snapshot = admission.snapshot(data, pin, BASE, now) if approved else None
    plan = gate.make_plan(registry, MATRIX, context(mode, scope), api_tests=api_tests, approval=snapshot)
    fact = {k: deepcopy(plan[k]) for k in (*KEYS, "version", "workspace")}
    fact.update(groups=[], duration_ms=900000, mutations=[], manifest_sha256=plan["manifest_sha256"])
    for group in plan["groups"]:
        record = {k: group[k] for k in (*KEYS, "group", "platform", "reference")}
        record.update(infrastructure="PASS", duration_ms=1, evidence=dict.fromkeys(group["checks"], True),
                      tests=[dict(deepcopy(t), status="PASS") for t in group["tests"]])
        if "rpc_ready" in group["checks"]:
            record["rpc_ready_ms"] = 120000
        if group["pilot"]:
            record["traces"] = make_traces(group["pilot"])
        if group["group"] == "payment_local":
            record.update(observation_origin="prepared", persistence_origin="wallet",
                          reopen_mode="graceful")
            control = {"real_funding": True, "distinct_inputs": True, "same_observation": True,
                       "held_selectable": False, "free_selectable": True, "gone_for_held_input": True}
            record["selection"] = {
                "unavailable": dict(control, coins_known=False, api={
                    "called": True, "error": "NotSynced", "before_signing": True}),
                "stale": dict(control, coins_known=True, api={
                    "called": True, "payment_path_reached": True, "distinct_inputs": True,
                    "same_observation": True, "free_selectable": True, "held_selectable": False}),
            }
        if group["group"] == "payment_network":
            record["reopen_mode"] = "forced"
        if group["group"] == "proposal_local":
            delivery = MATRIX["pilot"]["dao_proposal"]["delivery"]
            record["delivery"] = {k: dict.fromkeys(v, True) for k, v in delivery.items()}
        if group["group"] == "mutations" and snapshot:
            fact["mutations"] = [receipt(plan, entry) for entry in snapshot["entries"] if entry]
        fact["groups"].append(record)
    return plan, fact


def group(fact, name):
    return next(g for g in fact["groups"] if g["group"] == name)


def result(plan, fact):
    return gate.compare(plan, MATRIX, fact)


class Inventory(unittest.TestCase):
    def test_baseline_names_resolve_to_test_declarations(self):
        # A declaration check only. Runtime discovery must still confirm each binary.
        root = gate.HERE.parents[2] / "crates"
        for binding in REGISTRY["baseline"].values():
            for profile, names in binding.items():
                crate = REGISTRY["profiles"][profile]["binary"].split(":")[0]
                for name in names:
                    with self.subTest(name=name):
                        *modules, function = name.split("::")
                        folder = root / crate / "src"
                        text = (folder / "lib.rs").read_text(encoding="utf-8")
                        for module in modules:
                            match = re.search(rf"\bmod {module}\s*([;{{])", text)
                            self.assertIsNotNone(match, module)
                            if match[1] == "{":
                                text = text[match.end():]
                            else:
                                folder /= module
                                path = folder.with_suffix(".rs")
                                if not path.exists():
                                    path = folder / "mod.rs"
                                text = path.read_text(encoding="utf-8")
                        self.assertRegex(text, rf"#\[(?:tokio::)?test(?:\([^]]*\))?\]\s+"
                                               rf"(?:async )?fn {function}\(")

    def test_operation_coverage(self):
        self.assertEqual(set(MATRIX["operations"]), set(
            "core_payment dao_proposal dao_vote pro_reg_tx pro_up shared_masternodes "
            "identity_asset_lock dpns tokens shielded_pool coinjoin".split()))
        for name, row in MATRIX["operations"].items():
            for field in ("durable", "oracle", "barriers", "expected_counts", "expect", "gap"):
                self.assertTrue(row[field], name)
            self.assertTrue(set(row["barriers"]) <= MATRIX["faults"].keys())
            self.assertTrue(REGISTRY["baseline"][name])
        self.assertEqual(len(MATRIX["pilot"]["steps"]), 10)
        self.assertEqual(len(MATRIX["pilot"]["counter_order"]), 10)

    def test_declared_parents_are_not_discovery_or_execution(self):
        plan = gate.make_plan(REGISTRY, MATRIX, context())
        self.assertEqual(plan["workspace"]["resolution"], "unconfirmed")
        counts = {"junction": 2, "process_linux": 9, "process_windows": 9,
                  "storage": 18, "transport": 23}
        for name, count in counts.items():
            entry = group(plan, name)
            self.assertEqual(entry["declaration"], REGISTRY["harness_revision"])
            self.assertRegex(entry["declaration"], r"^[a-f0-9]{40}$")
            names = {t["name"] for t in entry["tests"]}
            self.assertEqual(len(names), count)
            self.assertTrue(all(n.startswith("reliability::") and not n.endswith("_child")
                                for n in names))
        self.assertEqual(REGISTRY["bindings"]["process_linux"], REGISTRY["bindings"]["process_windows"])
        for operation, (local, network) in gate.PILOTS.items():
            self.assertEqual(plan["pilots"][operation],
                             dict(local="APPROVED", network="BLOCKED",
                                  product="UNKNOWN", coverage="INCOMPLETE"))
            self.assertFalse(group(plan, local)["tests"])
            self.assertFalse(group(plan, network)["tests"])

    def test_pending_payment_declarations_are_not_runnable_bindings(self):
        plan = gate.make_plan(REGISTRY, MATRIX, context())
        local = group(plan, "payment_local")
        self.assertFalse(local["tests"])
        pending = local["pending_declarations"]
        self.assertEqual(pending["binary"], "evolite-chain:lib")
        self.assertEqual(set(pending["names"]), {"unavailable", "stale", "history"})
        self.assertEqual(len(set(pending["names"].values())), 3)
        self.assertNotIn("payment_local", REGISTRY["bindings"])

    def test_unbound_groups_never_pass(self):
        plan, fact = fixture(registry=REGISTRY)
        group(fact, "payment_network")["tests"] = deepcopy(group(fact, "archive")["tests"])
        report = result(plan, fact)
        self.assertIn("payment_network.unbound", report["blocked"])
        self.assertIn("unconfirmed_features", report["blocked"])
        self.assertEqual(report["coverage"], "INCOMPLETE")

    def test_complete_impact_map_required(self):
        ctx = context()
        areas = gate.selected_areas(MATRIX, ctx, None)
        flags = dict.fromkeys(areas, False)
        impact = dict(sha=BASE, run=ctx["run"], areas=flags)
        for bad in ({}, {"unknown": True}, {**flags, "other": False}, {**flags, "dpns": 0}):
            with self.assertRaises(ValueError):
                gate.make_plan(REGISTRY, MATRIX, ctx, dict(impact, areas=bad))
        for bad in (dict(impact, run="old"), dict(impact, sha="a" * 40)):
            with self.assertRaises(ValueError):
                gate.make_plan(REGISTRY, MATRIX, ctx, bad)
        self.assertEqual(gate.make_plan(REGISTRY, MATRIX, ctx, impact),
                         gate.make_plan(REGISTRY, MATRIX, ctx))
        flags["dao_vote"] = True
        selected = gate.make_plan(REGISTRY, MATRIX, ctx, impact)
        names = {g["group"] for g in selected["groups"]}
        self.assertTrue({"dip3", "governance", "voting", "node", "archive"} <= names)
        self.assertNotIn("shares", names)
        with self.assertRaises(ValueError):
            gate.make_plan(REGISTRY, MATRIX, context("nightly"), impact)

    def test_dispatch_does_not_replace_mode(self):
        for mode in gate.MODES:
            plan = gate.make_plan(REGISTRY, MATRIX, dict(context(mode), trigger="dispatch"))
            self.assertEqual(plan["mode"], mode)
            self.assertEqual("mutations" in {g["group"] for g in plan["groups"]}, mode != "pr")
        with self.assertRaises(ValueError):
            gate.make_plan(REGISTRY, MATRIX, dict(context(), trigger="schedule"))

    def test_duplicate_json_fields_rejected(self):
        with self.assertRaises(ValueError):
            json.loads('{"tests":[],"tests":[]}', object_pairs_hook=gate.unique_fields)


class Comparison(unittest.TestCase):
    def setUp(self):
        self.plan, self.fact = fixture()

    def incomplete(self, fact, reason):
        report = result(self.plan, fact)
        self.assertEqual((report["coverage"], report["product"]), ("INCOMPLETE", "UNKNOWN"))
        self.assertIn(reason, report["problems"] + report["blocked"])

    def test_missing_group_and_clean_repeat(self):
        for mode in gate.MODES:
            plan, clean = fixture(mode)
            self.assertEqual(result(plan, clean)["product"], "PASS")
            bad = deepcopy(clean)
            bad["groups"].remove(group(bad, "node"))
            self.assertIn("node.missing_or_duplicate", result(plan, bad)["problems"])
            self.assertEqual(result(plan, clean)["coverage"], "COMPLETE")

    def test_zero_duplicate_substitution_ignore_and_invented_name(self):
        for change in ("empty", "duplicate", "ignore", "invented"):
            fact = deepcopy(self.fact)
            tests = group(fact, "archive")["tests"]
            if change == "empty":
                tests.clear()
            elif change == "duplicate":
                tests[1] = tests[0]
            elif change == "ignore":
                tests[0]["status"] = "IGNORED"
            else:
                tests[0]["name"] = "fixture::child"
            self.incomplete(fact, "archive.test_mismatch")
        self.fact["groups"].clear()
        self.incomplete(self.fact, "group_mismatch")

    def test_ignored_child_cannot_replace_parent(self):
        parent = group(self.fact, "process_windows")
        parent["tests"][0]["status"] = "IGNORED"
        parent["tests"].append(dict(parent["tests"][0], name="fixture::child", status="PASS"))
        self.incomplete(self.fact, "process_windows.ignored")

    def test_multiplicity_and_feature_order(self):
        registry = synthetic_registry()
        registry["bindings"]["junction"]["chain"] *= 2
        plan, fact = fixture(registry=registry)
        tests = group(fact, "junction")["tests"]
        tests[0]["features"].reverse()
        self.assertEqual(result(plan, fact)["coverage"], "COMPLETE")
        tests.pop()
        self.assertEqual(result(plan, fact)["missing"], 1)

    def test_binary_platform_and_features(self):
        for field, wrong in (("binary", "other:lib"), ("platform", REGISTRY["platforms"]["linux"]),
                             ("features", ["pool"])):
            fact = deepcopy(self.fact)
            group(fact, "process_windows")["tests"][0][field] = wrong
            self.incomplete(fact, "process_windows.test_mismatch")
        self.fact["workspace"]["requested_features"] = ["dev-tools"]
        self.incomplete(self.fact, "workspace_mismatch")

    def test_plan_content_sha_mode_and_replay(self):
        for field, wrong in (("sha", "a" * 40), ("mode", "nightly"), ("run", "previous"),
                             ("plan_id", "old"), ("trigger", "dispatch")):
            self.incomplete(dict(self.fact, **{field: wrong}), "run_mismatch")
            fact = deepcopy(self.fact)
            group(fact, "archive")[field] = wrong
            self.incomplete(fact, "archive.context")
        changed = deepcopy(MATRIX)
        changed["operations"]["tokens"]["gap"] += " changed"
        other = gate.make_plan(synthetic_registry(), changed, context())
        self.assertNotEqual(other["plan_id"], self.plan["plan_id"])
        self.assertIn("run_mismatch", result(other, self.fact)["problems"])

    def test_reference_evidence_and_infrastructure(self):
        for field, value, reason in (("reference", None, "reference"),
                                     ("reference", REGISTRY["references"]["recording"], "reference"),
                                     ("evidence", {}, "evidence"),
                                     ("infrastructure", "FAIL", "infrastructure"),
                                     ("infrastructure", "BLOCKED", "unavailable")):
            fact = deepcopy(self.fact)
            group(fact, "node")[field] = value
            self.incomplete(fact, "node." + reason)
        group(self.fact, "platform_current")["reference"] = REGISTRY["references"]["sdk14"]
        self.incomplete(self.fact, "platform_current.reference")

    def test_timeouts(self):
        self.incomplete(dict(self.fact, duration_ms=900001), "pr_timeout")
        group(self.fact, "node")["rpc_ready_ms"] += 1
        self.incomplete(self.fact, "node.rpc_timeout")
        plan, fact = fixture("nightly")
        group(fact, "archive")["duration_ms"] = 3600001
        self.assertIn("archive.duration", result(plan, fact)["problems"])

    def test_harness_success_is_not_product_success(self):
        plan, fact = fixture(scope="harness")
        report = result(plan, fact)
        self.assertEqual((report["harness"], report["product"], report["coverage"]),
                         ("PASS", "UNKNOWN", "INCOMPLETE"))
        self.incomplete(fact, "run_mismatch")

    def test_harness_failure_in_full_suite(self):
        for name in gate.HARNESS:
            with self.subTest(group=name):
                fact = deepcopy(self.fact)
                group(fact, name)["tests"][0]["status"] = "FAIL"
                report = result(self.plan, fact)
                self.assertEqual((report["harness"], report["product"], report["coverage"]),
                                 ("FAIL", "UNKNOWN", "INCOMPLETE"))
                for summary in report["pilots"].values():
                    self.assertEqual(summary["product"], "UNKNOWN")

    def test_product_and_defect_outcomes(self):
        group(self.fact, "tokens")["tests"][0]["status"] = "FAIL"
        report = result(self.plan, self.fact)
        self.assertEqual((report["harness"], report["product"], report["coverage"]),
                         ("PASS", "FAIL", "COMPLETE"))
        group(self.fact, "tokens")["tests"][0]["status"] = "PASS"
        for state, expected in (("OPEN", "FAIL"), ("FIXED", "UNKNOWN")):
            data = manifest()
            data["open_defects"] = [dict(state=state, priority="P0", impact="BLOCK")]
            plan, fact = fixture(data=data)
            fact["defects"] = ["VERIFIED"]
            self.assertEqual(result(plan, fact)["product"], expected)

    def test_mutation_requires_expected_failure_and_clean_repeat(self):
        plan, fact = fixture("nightly")
        self.assertEqual(result(plan, fact)["mutations"]["KILLED"], 6)
        for phase, key, value in (("mutant", "reason", "another_failure"),
                                  ("mutant", "diff_sha256", fingerprint("different")),
                                  ("mutant", "status", "TIMEOUT"), ("clean", "status", "FAIL"),
                                  ("original", "executed", 0), ("mutant", "test_exit", 1),
                                  ("mutant", "panic_line", 11), ("mutant", "ignored", 1)):
            altered = deepcopy(fact)
            trial = altered["mutations"][0]
            trial["expected_failure"] = True
            trial[phase][key] = value
            report = result(plan, altered)
            self.assertEqual(report["mutations"]["INVALID"], 1)
            self.assertEqual(report["mutations"]["KILLED"], 5)
            self.assertEqual(report["coverage"], "INCOMPLETE")

    def test_missing_mutation_test_is_invalid_even_with_claimed_kill(self):
        plan, fact = fixture("nightly")
        group(fact, "mutations")["tests"].clear()
        report = result(plan, fact)
        self.assertEqual(report["mutations"]["KILLED"], 0)
        self.assertEqual(report["mutations"]["INVALID"], 6)

    def test_missing_admission_cannot_be_replaced_by_target_claims(self):
        for data in (dict(manifest(), target_sha="a" * 40), dict(manifest(), open_defects=None),
                     dict(manifest(), approval_evidence=True),
                     dict(manifest(), expires_at="2025-01-01T00:00:00Z")):
            plan, fact = fixture("release", data=data)
            fact["defects"] = []
            report = result(plan, fact)
            self.assertIn("missing_admission", report["blocked"])
            self.assertEqual(report["mutations"]["BLOCKED"], 6)
            self.assertIsNone(report["defects"])
        plan, fact = fixture("nightly", approved=False)
        self.assertFalse(group(plan, "mutations")["tests"])
        self.assertTrue(all(d["original"] == "NOT_RUN" for d in result(plan, fact)["mutation_details"]))
        plan, fact = fixture("release")
        self.assertEqual(result(plan, fact)["product"], "PASS")
        self.assertEqual(result(plan, fact)["defects"]["OPEN"], 0)

    def test_target_cannot_pin_its_own_admission_or_mutations(self):
        path = gate.HERE / "registry.json"
        pin = hashlib.sha256(path.read_bytes()).hexdigest()
        self.assertIsNone(admission.load(str(path), pin, BASE, gate.unique_fields))
        registry = synthetic_registry()
        registry["bindings"]["mutations"] = deepcopy(registry["baseline"]["archive"])
        plan, fact = fixture("nightly", registry=registry, approved=False)
        self.assertFalse(group(plan, "mutations")["tests"])
        self.assertEqual(result(plan, fact)["mutations"]["BLOCKED"], 6)
        trusted, clean = fixture("nightly")
        clean["manifest_sha256"] = fingerprint("different_manifest")
        self.assertIn("admission_mismatch", result(trusted, clean)["problems"])

    def test_expired_exception_and_missing_catalog_entry_block_admission(self):
        data = manifest()
        data["open_defects"] = [dict(state="OPEN", impact="EXCEPTION", priority="P1",
                                     basis_sha256=fingerprint("basis"), expires_at="2025-01-01T00:00:00Z")]
        plan, fact = fixture("release", data=data)
        self.assertIn("missing_admission", result(plan, fact)["blocked"])
        data["open_defects"] = []
        data["mutations"].pop()
        plan, fact = fixture("release", data=data)
        report = result(plan, fact)
        self.assertEqual(report["mutations"]["BLOCKED"], 1)
        self.assertEqual(report["mutations"]["KILLED"], 5)
        self.assertEqual(report["coverage"], "INCOMPLETE")

    def test_absent_phase_environment_preserves_other_results(self):
        plan, fact = fixture("nightly")
        fact["mutations"].pop()
        survive(fact["mutations"][0])
        report = result(plan, fact)
        self.assertEqual(report["mutations"]["SURVIVED"], 1)
        self.assertEqual(report["mutations"]["BLOCKED"], 1)
        self.assertEqual(report["mutation_details"][-1]["mutant"], "NOT_RUN")

    def test_mutation_phase_identity_and_artifact_reuse(self):
        plan, fact = fixture("release")
        for field in ("sha", "run", "plan_id", "catalog_sha256", "review_sha256",
                      "manifest_sha256", "substitution_sha256", "name", "binary", "features"):
            altered = deepcopy(fact)
            altered["mutations"][0][field] = "wrong"
            self.assertEqual(result(plan, altered)["mutations"]["INVALID"], 1)
        first, second = fact["mutations"][:2]
        first["mutant"]["binary_sha256"] = second["mutant"]["binary_sha256"]
        self.assertEqual(result(plan, fact)["mutations"]["INVALID"], 2)

    def test_equivalence_is_bound_to_the_independent_decision(self):
        data = manifest()
        entry = data["mutations"][0]
        decision = {k: entry[k] for k in ("id", "mutation_version", "substitution_sha256",
                                          "diff_sha256", "assertion_sha256")}
        decision.update(sha=BASE, valid_for_run=context()["run"], catalog_sha256=data["catalog_sha256"],
                        basis_code="same_behavior", review_version=1, decision_sha256=fingerprint("decision"),
                        review_ref_digest=fingerprint("review"), rationale_ref_digest=fingerprint("basis"))
        entry["equivalence"] = decision
        for run, expected in ((context()["run"], "EQUIVALENT"), ("old_attempt", "SURVIVED")):
            decision["valid_for_run"] = run
            plan, fact = fixture("nightly", data=data)
            trial = fact["mutations"][0]
            survive(trial)
            trial["reviewed_equivalent"] = True
            report = result(plan, fact)
            self.assertEqual(report["mutations"][expected], 1)
            self.assertEqual(report["mutations"]["KILLED"], 5)

    def test_pilot_order_and_crash_points_are_mandatory(self):
        for name in ("payment_network", "proposal_local"):
            traces = group(self.fact, name)["traces"]
            for variant, trace in traces.items():
                with self.subTest(group=name, case=variant):
                    fact = deepcopy(self.fact)
                    del group(fact, name)["traces"][variant]
                    self.incomplete(fact, name + ".pilot")
                    events = trace["events"]
                    events[0], events[1] = events[1], events[0]
                    self.incomplete(self.fact, name + ".pilot")
                    events[0], events[1] = events[1], events[0]
            variant = "recovery_crash" if name == "payment_network" else "proposal_accepted"
            key = "before_final_commit" if name == "payment_network" else "before_local_comparison"
            cut = traces[variant]["events"][7]
            cut["evidence"][key] = False
            self.incomplete(self.fact, name + ".pilot")
            cut["evidence"][key] = True

    def test_no_counter_can_mask_another(self):
        for name, kind in (("payment_network", "payment"), ("proposal_local", "collateral"),
                           ("proposal_local", "proposal")):
            traces = group(self.fact, name)["traces"]
            rows = (traces["recovery_crash"]["events"] if name == "payment_network"
                    else traces["proposal_accepted"]["frames"])
            journal = rows[-1]["counts"][kind]
            for counter in journal:
                with self.subTest(group=name, kind=kind, counter=counter):
                    journal[counter] += 1
                    self.incomplete(self.fact, name + ".pilot")
                    journal[counter] -= 1

    def test_real_selection_late_confirmation_and_bounded_barrier(self):
        trace = group(self.fact, "payment_network")["traces"]["lost_reply"]
        for index, key in ((8, "real_funding_path"), (8, "original_inputs_requested"),
                           (8, "source_unavailable_or_stale"), (9, "late_confirmation_after_uncertainty")):
            evidence = trace["events"][index]["evidence"]
            evidence[key] = False
            self.incomplete(self.fact, "payment_network.pilot")
            evidence[key] = True
        trace["events"][5]["wait_ms"] += 1
        self.incomplete(self.fact, "payment_network.pilot")
        trace["events"][5]["wait_ms"] -= 1
        trace["path"].remove("broadcast_finalized_transaction")
        self.incomplete(self.fact, "payment_network.pilot")

    def test_local_payment_and_proposal_cannot_override_network_readiness(self):
        registry = synthetic_registry()
        for local, network in gate.PILOTS.values():
            registry["requirements"][network]["readiness"] = "BLOCKED"
        plan, fact = fixture(registry=registry)
        report = result(plan, fact)
        for op in gate.PILOTS:
            summary = report["pilots"][op]
            self.assertEqual((summary["local_result"], summary["network_result"]),
                             ("PASS", "BLOCKED"))
            self.assertEqual((summary["coverage"], summary["product"]), ("INCOMPLETE", "UNKNOWN"))
        self.assertEqual(report["product"], "UNKNOWN")

    def test_selection_below_sync_gate_is_independent_of_api_and_network(self):
        local = group(self.fact, "payment_local")
        for row in local["selection"].values():
            row["coins_known"] = False
            del row["api"]
        self.fact["groups"].remove(group(self.fact, "payment_network"))
        report = result(self.plan, self.fact)
        self.assertEqual(report["group_results"]["payment_local"], "PASS")
        observed = report["payment_selection"]
        self.assertIs(observed["coins_known"], False)
        self.assertEqual(observed["selection_guard"], "PASS")
        self.assertEqual(observed["recovery_history"], "PASS")
        self.assertEqual(observed["global_guard"], "UNKNOWN")
        self.assertEqual(observed["specific_guard"], "UNKNOWN")
        self.assertEqual(observed["network_recovery"], "NOT_RUN")
        self.assertEqual(observed["observation_origin"], "prepared")
        self.assertEqual(observed["persistence_origin"], "wallet")
        self.assertEqual(observed["reopen_mode"], "graceful")
        rows = {r["source"]: r for r in report["payment_observations"]}
        self.assertEqual(rows["late"]["recovery_history"], "PASS")
        self.assertEqual(rows["stale"]["selection_guard"], "PASS")
        self.assertEqual(rows["stale"]["global_guard"], "UNKNOWN")
        self.assertEqual(rows["network"]["network_recovery"], "NOT_RUN")
        self.assertEqual(rows["network"]["reopen_mode"], "unknown")
        self.assertEqual(report["pilots"]["core_payment"]["coverage"], "INCOMPLETE")
        self.assertEqual(report["product"], "UNKNOWN")

    def test_three_local_tests_cannot_attest_to_the_api(self):
        plan, fact = fixture(with_api=False)
        local = group(fact, "payment_local")
        self.assertEqual(len(local["tests"]), 3)
        self.assertTrue(all(t["binary"] == "evolite-chain:lib" for t in local["tests"]))
        self.assertTrue(all(row["api"]["called"] for row in local["selection"].values()))
        report = result(plan, fact)
        self.assertEqual(report["group_results"]["payment_local"], "PASS")
        for guard in ("global_guard", "specific_guard"):
            self.assertEqual(report["payment_selection"][guard], "UNKNOWN")
        self.assertEqual(report["pilots"]["core_payment"]["coverage"], "INCOMPLETE")

    def test_input_reuse_needs_persisted_obligation_and_initial_controls(self):
        for field in ("both_inputs_initially_fund", "persisted_outgoing_operation",
                      "observation_origin", "persistence_origin"):
            fact = deepcopy(self.fact)
            local = group(fact, "payment_local")
            local["selection"]["unavailable"].update(held_selectable=True, gone_for_held_input=False)
            local["tests"][0]["status"] = "FAIL"
            del (local if field.endswith("_origin") else local["evidence"])[field]
            report = result(self.plan, fact)
            self.assertEqual(report["payment_selection"]["selection_guard"], "UNKNOWN")
            self.assertEqual(report["product"], "UNKNOWN")

    def test_expired_evidence_cannot_pass_or_hide_an_independent_failure(self):
        for duration in (900001, -1, True):
            fact = deepcopy(self.fact)
            group(fact, "payment_local")["duration_ms"] = duration
            report = result(self.plan, fact)
            self.assertEqual(report["payment_selection"]["selection_guard"], "UNKNOWN")
            self.assertEqual(report["payment_selection"]["recovery_history"], "UNKNOWN")
        group(self.fact, "payment_network")["duration_ms"] = 900001
        group(self.fact, "payment_local")["selection"]["unavailable"]["held_selectable"] = True
        report = result(self.plan, self.fact)
        self.assertNotEqual(report["payment_selection"]["network_recovery"], "PASS")
        self.assertEqual(report["product"], "FAIL")

    def test_history_infrastructure_failure_is_not_a_payment_failure(self):
        local = group(self.fact, "payment_local")
        local["tests"][2]["status"] = "FAIL"
        for state in ("FAIL", "BLOCKED", "PASS"):
            local["infrastructure"] = state
            report = result(self.plan, self.fact)
            self.assertEqual(report["payment_selection"]["recovery_history"], "UNKNOWN")
            self.assertEqual(report["product"], "UNKNOWN")

    def test_api_guards_need_direct_observations(self):
        for source, field, value, guard in (
                ("unavailable", "called", False, "global_guard"),
                ("unavailable", "before_signing", False, "global_guard"),
                ("unavailable", "error", "Other", "global_guard"),
                ("stale", "called", False, "specific_guard"),
                ("stale", "payment_path_reached", False, "specific_guard"),
                ("stale", "same_observation", False, "specific_guard"),
                ("stale", "free_selectable", False, "specific_guard")):
            fact = deepcopy(self.fact)
            row = group(fact, "payment_local")["selection"][source]
            row["api"][field] = value
            report = result(self.plan, fact)
            self.assertEqual(report["payment_selection"][guard], "UNKNOWN")
            self.assertEqual(report["payment_selection"]["selection_guard"], "PASS")
            self.assertEqual(report["group_results"]["payment_local"], "PASS")
            self.incomplete(fact, "core_payment." + guard)
        group(self.fact, "payment_local")["selection"]["stale"]["coins_known"] = False
        self.incomplete(self.fact, "core_payment.specific_guard")

    def test_selection_needs_exact_rejection_and_free_control(self):
        for field in ("distinct_inputs", "same_observation", "real_funding",
                      "free_selectable", "gone_for_held_input"):
            fact = deepcopy(self.fact)
            group(fact, "payment_local")["selection"]["stale"][field] = False
            self.incomplete(fact, "payment_local.local_evidence")
            self.assertEqual(result(self.plan, fact)["payment_selection"]["selection_guard"], "UNKNOWN")
        for field, value in (("observation_origin", None), ("persistence_origin", "prepared"),
                             ("reopen_mode", "unspecified")):
            fact = deepcopy(self.fact)
            group(fact, "payment_local")[field] = value
            self.incomplete(fact, "payment_local.local_evidence")

    def test_recovery_history_and_forced_reopen_are_independent(self):
        local = group(self.fact, "payment_local")
        del local["evidence"]["correct_balance"]
        report = result(self.plan, self.fact)
        self.assertEqual(report["payment_selection"]["selection_guard"], "PASS")
        self.assertEqual(report["payment_selection"]["recovery_history"], "UNKNOWN")
        self.assertEqual(report["payment_selection"]["network_recovery"], "PASS")
        group(self.fact, "payment_network")["reopen_mode"] = "graceful"
        self.incomplete(self.fact, "payment_network.forced_reopen")

    def test_selectable_held_input_survives_missing_siblings(self):
        local = group(self.fact, "payment_local")
        row = local["selection"]["unavailable"]
        row.update(held_selectable=True, gone_for_held_input=False)
        self.assertIs(row["coins_known"], False)
        self.fact["groups"].remove(group(self.fact, "payment_network"))
        del local["selection"]["stale"]
        del local["evidence"]["correct_balance"]
        local["tests"].pop(2)
        for status in ("PASS", "FAIL"):
            local["tests"][0]["status"] = status
            report = result(self.plan, self.fact)
            self.assertEqual(report["payment_selection"]["selection_guard"], "FAIL")
            self.assertEqual(report["group_results"]["payment_local"], "FAIL")
            self.assertEqual(report["pilots"]["core_payment"]["product"], "FAIL")
            self.assertEqual((report["product"], report["coverage"]), ("FAIL", "INCOMPLETE"))
        local["run"] = "old_attempt"
        self.assertEqual(result(self.plan, self.fact)["product"], "UNKNOWN")

    def test_survivor_is_visible_beside_an_invalid_trial(self):
        plan, fact = fixture("nightly")
        survive(fact["mutations"][0])
        fact["mutations"][0]["reviewed_equivalent"] = True
        fact["mutations"][1]["mutant"]["status"] = "TIMEOUT"
        group(fact, "mutations")["tests"].pop(1)
        report = result(plan, fact)
        self.assertEqual(report["mutations"]["SURVIVED"], 1)
        self.assertEqual(report["mutations"]["INVALID"], 1)
        self.assertEqual(report["mutations"]["KILLED"], 4)
        self.assertEqual(report["coverage"], "INCOMPLETE")

    def test_local_proposal_cannot_replace_network(self):
        for state in ("blocked", "omitted", "regtest", "partial"):
            fact = deepcopy(self.fact)
            network = group(fact, "proposal_network")
            if state == "blocked":
                network.update(infrastructure="BLOCKED", tests=[], evidence={})
            elif state == "omitted":
                fact["groups"].remove(network)
            elif state == "regtest":
                network["reference"] = REGISTRY["references"]["core"]
            else:
                del network["evidence"]["local_mempool_changed"]
            report = result(self.plan, fact)
            self.assertEqual(report["group_results"]["proposal_local"], "PASS")
            self.assertEqual(report["group_results"]["proposal_network"],
                             "NOT_RUN" if state == "omitted" else "BLOCKED")
            self.assertEqual((report["product"], report["coverage"]), ("UNKNOWN", "INCOMPLETE"))

    def test_delivery_outcomes_cannot_be_substituted(self):
        local = group(self.fact, "proposal_local")
        for state in ("Rejected", "MaybeSent", "Suppress"):
            evidence = local["delivery"].pop(state)
            self.incomplete(self.fact, "proposal_local.delivery")
            local["delivery"][state] = evidence
        local["delivery"]["MaybeSent"] = local["delivery"]["Rejected"]
        self.incomplete(self.fact, "proposal_local.delivery")
        fact = deepcopy(self.fact)
        group(fact, "proposal_local")["traces"]["proposal_accepted"]["events"][4][
            "evidence"]["no_client_error_before_kill"] = False
        self.incomplete(fact, "proposal_local.pilot")

    def test_proposal_stores_and_independent_payment(self):
        traces = group(self.fact, "proposal_local")["traces"]
        self.assertEqual(set(traces), {"saved_signed", "broadcast_started", "collateral_accepted",
                                       "collateral_confirmed", "proposal_accepted"})
        self.assertEqual(len({trace["parent"] for trace in traces.values()}), 5)
        trace = traces["collateral_confirmed"]["events"]
        for store in ("wallet_store", "governance_store", "separate_receiver_journals"):
            trace[0]["evidence"][store] = False
            self.incomplete(self.fact, "proposal_local.pilot")
            trace[0]["evidence"][store] = True
        traces["collateral_confirmed"]["frames"][-1]["counts"]["collateral"]["effects"] = 2
        self.incomplete(self.fact, "proposal_local.pilot")

    def test_proposal_fanout_and_recovery_per_parent(self):
        for name, trace in group(self.fact, "proposal_local")["traces"].items():
            frames = trace["frames"]
            self.assertEqual([f["phase"] for f in frames[-3:]], ["recovering", "p2p", "stable"])
            expected = 4 if name == "proposal_accepted" else 3
            for frame in frames[-2:]:
                counts = frame["counts"]["proposal"]
                self.assertEqual((counts["transmissions"], counts["acceptances"]), (expected, expected))
                self.assertEqual((counts["unique_objects"], counts["effects"]), (1, 0))
            for field in ("transmissions", "acceptances", "unique_objects"):
                frames[-2]["counts"]["proposal"][field] -= 1
                self.incomplete(self.fact, "proposal_local.pilot")
                frames[-2]["counts"]["proposal"][field] += 1
            interrupted = frames.pop(-3)
            self.incomplete(self.fact, "proposal_local.pilot")
            frames.insert(len(frames) - 2, interrupted)
            events = trace["events"]
            crash = next(e for e in events if e["event"] == "recovery_crash")
            events.remove(crash)
            self.incomplete(self.fact, "proposal_local.pilot")
            events.insert(len(events) - 3, crash)

    def test_retry_cannot_replace_bytes_or_sign_again(self):
        for name, attempts in (("saved_signed", 1), ("broadcast_started", 2)):
            frames = group(self.fact, "proposal_local")["traces"][name]["frames"]
            retry = frames[-4]
            self.assertEqual((retry["phase"], retry["attempts"]), ("retry", attempts))
            self.assertEqual(frames[0]["counts"]["collateral"]["transmissions"], 0)
            self.assertEqual(retry["counts"]["collateral"]["transmissions"], 1)
            for key in ("same_proposal_bytes", "same_collateral_bytes", "fresh_reconciliation"):
                retry["evidence"][key] = False
                self.incomplete(self.fact, "proposal_local.pilot")
                retry["evidence"][key] = True
            retry["counts"]["collateral"]["signer_entered"] += 1
            self.incomplete(self.fact, "proposal_local.pilot")
            retry["counts"]["collateral"]["signer_entered"] -= 1

    def test_rpc_loss_and_distinct_parent_executions(self):
        traces = group(self.fact, "proposal_local")["traces"]
        rpc = traces["proposal_accepted"]
        self.assertEqual(rpc["frames"][-3]["counts"]["proposal"]["transmissions"], 1)
        rpc["frames"][-2]["publication"]["rpc_attempts"] = 1
        self.incomplete(self.fact, "proposal_local.pilot")
        rpc["frames"][-2]["publication"]["rpc_attempts"] = 0
        rpc["parent"] = traces["saved_signed"]["parent"]
        self.incomplete(self.fact, "proposal_local.pilot")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--probe"]:
        mode, action = sys.argv[2:]
        plan, fact = fixture(mode)
        if action == "omit":
            fact["groups"].remove(group(fact, "node"))
        elif action != "clean":
            raise ValueError("expected clean or omit")
        report = result(plan, fact)
        print(json.dumps({"synthetic": True, **report}, sort_keys=True))
        sys.exit(int(report["coverage"] != "COMPLETE"))
    unittest.main()
