"""Offline guards for the provider probe. These do not count as a regtest run."""

import importlib.util
import json
from pathlib import Path
import unittest
from unittest.mock import Mock


SPEC = importlib.util.spec_from_file_location("special_probe", Path(__file__).with_name("regtest.py"))
probe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(probe)


def observation(rpc):
    # Exercise individual guards without constructing or authorizing a live session.
    checker = object.__new__(probe.Probe)
    checker.anchor = "origin"
    checker.rpc = rpc
    checker.snapshot = Mock(return_value=(12, [], {}))
    checker.counts = dict.fromkeys(probe.REGULAR_COUNTS, 0)
    return checker


class ProviderContract(unittest.TestCase):
    def test_limit_to_isolated_regtest(self):
        for chain, enabled in (("test", False), ("main", False), ("regtest", True)):
            rpc = Mock(side_effect=[{"chain": chain, "blocks": 501},
                                    {"version": 240007, "networkactive": enabled}])
            with self.assertRaises(probe.CheckFailed):
                probe.run(rpc, Mock())
            self.assertLessEqual(rpc.call_count, 2)

    def test_shared_profile_must_activate_both_rules_without_ehf(self):
        active = {"ehf": False, "status": "active", "status_next": "active"}
        for change in ({"ehf": True}, {"status": "started"}, {"status_next": "locked_in"}):
            first = {"type": "bip9", "active": True, "bip9": active}
            second = dict(first, bip9={**active, **change})
            rpc = Mock(side_effect=[{"chain": "regtest", "blocks": 501, "bestblockhash": "tip"},
                                    {"version": 240007, "networkactive": False, "connections": 0},
                                    [], {"hash": "tip", "deployments": {"v24": first,
                                                                        "evo_shares": second}}])
            with self.assertRaisesRegex(probe.CheckFailed, "field mismatch"):
                probe.check_isolation(rpc, shared=True)

    def test_adapter_exception_is_sanitized(self):
        error = RuntimeError("arbitrary node response")
        error.code = -32601
        with self.assertRaises(probe.CheckFailed) as raised:
            probe.run(Mock(side_effect=error), Mock())
        self.assertNotIn(str(error), str(raised.exception))
        self.assertIsNone(raised.exception.__context__)

    def test_transport_and_authorization_failures_propagate(self):
        for error in (TimeoutError(), RuntimeError(), PermissionError()):
            with self.assertRaises(type(error)) as raised:
                probe.run(Mock(side_effect=error), Mock())
            self.assertIs(error, raised.exception)

    def test_unavailable_node_is_not_a_rejection(self):
        stop = RuntimeError()
        checker = observation(Mock(side_effect=stop))
        with self.assertRaises(RuntimeError) as raised:
            checker.reject_rpc("revoke")
        self.assertIs(raised.exception, stop)

    def test_native_registration_does_not_require_active_ehf(self):
        rpc = Mock(side_effect=[
            {"chain": "regtest", "blocks": 501, "bestblockhash": "tip"},
            {"version": 240007, "networkactive": False, "connections": 0}, [],
            {"hash": "tip", "deployments": {name: {"bip9": {"ehf": True}, "active": False}
                                             for name in ("v24", "evo_shares")}},
        ])
        self.assertEqual(probe.check_isolation(rpc, shared=False), "tip")

    def test_unrelated_rpc_error_or_acceptance_cannot_pass_as_refusal(self):
        for code in (-28, -32601, 0, -8):
            failure = RuntimeError()
            failure.code = code
            checker = observation(Mock(side_effect=failure if code else None))
            if code == -8:
                checker.reject_rpc("revoke")
                self.assertEqual(checker.counts["rpc_refused"], 1)
            else:
                with self.assertRaises(probe.CheckFailed):
                    checker.reject_rpc("revoke")
                self.assertEqual(checker.counts["rpc_refused"], 0)

    def test_refused_transaction_must_preserve_mempool_and_sml(self):
        checker = observation(Mock(return_value=[{"allowed": False, "reject-reason": "bad-protx-sig"}]))
        checker.snapshot.side_effect = [(12, [], {}), (12, ["pending"], {})]
        with self.assertRaisesRegex(probe.CheckFailed, "changed node state"):
            checker.reject_tx("test", "bad-protx-sig")

    def test_wrong_consensus_failure_is_not_an_authorization_control(self):
        for response in ({"allowed": False, "reject-reason": "missing-inputs"}, {"allowed": True}):
            checker = observation(Mock(return_value=[response]))
            with self.assertRaisesRegex(probe.CheckFailed, "wrong consensus refusal"):
                checker.reject_tx("test", "bad-protx-shares-sig")

    def test_input_commitment_matches_shared_update_fixture(self):
        case = json.loads((probe.FIXTURES / "shared_update.json").read_bytes())["cases"][0]
        tx = bytes.fromhex(case["tx"])
        self.assertEqual(tx[:5], bytes([3, 0, 11, 0, 1]))
        vin = {"txid": tx[5:37][::-1].hex(), "vout": int.from_bytes(tx[37:41], "little")}
        self.assertTrue(probe.inputs_hash([vin]) == case["inputs_hash"])
        self.assertTrue(probe.inputs_hash([dict(vin, vout=vin["vout"] + 1)]) != case["inputs_hash"])
        self.assertTrue(bytes.fromhex(probe.clear_signature(case["tx"])) == tx[:-65] + bytes(65))

    def test_malformed_signature_mutation_must_fail(self):
        with self.assertRaisesRegex(probe.CheckFailed, "layout"):
            probe.clear_signature("00" * 70)

    def test_same_total_changed_owner_or_order_fails(self):
        shares = [{"amount": 500, "ownerAddress": x} for x in ("first", "second")]
        for actual in (shares[::-1], [shares[0]] * 2, shares[:1]):
            with self.assertRaises(probe.CheckFailed):
                probe.check_shares(actual, shares)

    def test_provider_info_cannot_replace_missing_or_divergent_sml(self):
        for entries in ([], [{"proRegTxHash": "entry", "isValid": False}],
                        [{"proRegTxHash": "entry", "isValid": True, "votingAddress": "other"}]):
            responses = [502, ["entry"], ["entry"], "tip",
                         {"baseBlockHash": "origin", "blockHash": "tip", "mnList": entries,
                          "deletedMNs": []}, {"value": 1000},
                         {"proTxHash": "entry", "collateralHash": "entry", "collateralIndex": 0,
                          "state": {"votingAddress": "expected"}}]
            checker = observation(Mock(side_effect=responses))
            with self.assertRaises(probe.CheckFailed):
                checker.observe("entry", 0)
            self.assertEqual(checker.counts["sml"], 0)

    def test_dissolution_requires_deletion_and_spent_collateral(self):
        for deletions, coin in (([], None), (["entry"], {"value": 1000})):
            checker = observation(Mock(side_effect=[
                502, [], [], "previous", "tip", {"baseBlockHash": "previous", "blockHash": "tip",
                                                  "mnList": [], "deletedMNs": deletions}, coin]))
            with self.assertRaises(probe.CheckFailed):
                checker.observe("entry", 0, valid=False, deleted=True)


if __name__ == "__main__":
    unittest.main()
