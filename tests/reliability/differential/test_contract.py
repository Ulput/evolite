"""Offline contract controls. These tests never produce node evidence."""

import base64
import hashlib
import json
from decimal import Decimal
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
try:
    import core_probe as probe
finally:
    sys.path.pop(0)


class Contract(unittest.TestCase):
    def test_exact_duffs(self):
        self.assertEqual(probe.duffs(Decimal("0.00000001")), 1)
        self.assertEqual(probe.duffs(Decimal("1.23456789")), 123456789)
        for value in (True, 1.0, "1", -1, Decimal("1.000000001"), Decimal("NaN")):
            with self.assertRaises(probe.Mismatch):
                probe.duffs(value)

    def test_rejection_requires_specific_node_error(self):
        reason = "bad-txns-inputs-duplicate"
        for error, failure in ((None, probe.Mismatch), (TimeoutError(), TimeoutError),
                               (probe.Rejection(-26, "other"), probe.Mismatch),
                               (probe.Rejection(-25, reason), probe.Mismatch)):
            with self.assertRaises(failure):
                probe.submit(Mock(side_effect=error), b"")
            with self.assertRaises(failure):
                probe.rejected(Mock(side_effect=error), ("sendrawtransaction", ""), -26, reason)
        probe.rejected(Mock(side_effect=probe.Rejection(-26, reason)),
                       ("sendrawtransaction", ""), -26, reason)
        self.assertFalse(probe.submit(Mock(side_effect=probe.Rejection(-26, reason)), b""))
        self.assertTrue(probe.submit(Mock(return_value=probe.digest(b"")[::-1].hex()), b""))
        with self.assertRaises(probe.Mismatch):
            probe.rejected(Mock(return_value="Voted successfully"), ("voteraw",),
                           -32603, "Failure to verify vote.")

    def test_private_projection_and_stale_or_altered_response(self):
        payload = (HERE / "payment.json").read_bytes().rstrip()
        attempt, request = json.loads(payload)
        raw = bytes(request["raw"])
        self.assertEqual(probe.duplicate_input(raw), bytes(request["bad"]))
        tx = hashlib.sha256(hashlib.sha256(raw).digest()).digest()[::-1].hex()
        decoded = [tx, 3, 0, bytes(range(32))[::-1].hex(), 4, 4294967295,
                   [[12345678, [81]], [7654322, [82]]]]
        self.assertEqual(request["selected"], [list(range(32)), 4])
        case = probe.Probe(request, [[decoded, 20001000, 1000, 1], [True, False]])
        self.assertEqual(case.encode(attempt), payload)
        line = b"projection=" + probe.compact([
            80, 222, 174, 158, 91, 192, 63, 38, 215, 30, 179, 144, 117, 177, 90, 171, 21, 189,
            17, 163, 0, 100, 131, 231, 228, 145, 202, 214, 75, 197, 238, 177,
        ])
        case.verify_projection(attempt, 0, line)
        with self.assertRaises(probe.SelectionOnly):
            case.verify(attempt, 0, line)
        for run, code, output in (("other", 0, line), (attempt, 1, line),
                                  (attempt, 0, b""), (attempt, 0, line[:-1]),
                                  (attempt, 0, line + b"\n" + line)):
            with self.assertRaises(probe.Mismatch):
                case.verify(run, code, output)
        changed = probe.Probe(request, [[decoded, 20001000, 1001, 1], [True, False]])
        with self.assertRaises(probe.Mismatch):
            changed.verify(attempt, 0, line)
        substituted = dict(request, selected=[list(range(32)), 5])
        with self.assertRaises(probe.Mismatch):
            probe.Probe(substituted, case.expected).verify(attempt, 0, line)
        case.verify_projection(attempt, 0, line)

    def test_node_rejection_cannot_mask_wallet_accepting_duplicate(self):
        attempt, body = json.loads((HERE / "payment.json").read_bytes())
        request = dict(body)
        del request["kind"]
        raw, bad = bytes(request["raw"]), bytes(request["bad"])
        refused = probe.Rejection(-26, "bad-txns-inputs-duplicate")
        accepted = probe.digest(raw)[::-1].hex()
        rpc = Mock(side_effect=[refused, accepted])
        duplicate = probe.submit(rpc, bad)
        original = probe.submit(rpc, raw)
        self.assertEqual([original, duplicate], [True, False])
        observed = [[accepted, 3, 0, bytes(range(32))[::-1].hex(), 4, 4294967295,
                     [[12345678, [81]], [7654322, [82]]]], 20001000, 1000, 1]
        with patch.object(probe, "spend", return_value=(request, observed, [original, duplicate])):
            case = probe.payment(rpc)
        self.assertEqual(case.expected, [observed, [True, False]])
        for decisions in ([True, True], [False, False]):
            projection = probe.compact([observed, decisions])
            receipt = hashlib.sha256(case.encode(attempt) + b"\n" + projection).digest()
            with self.assertRaises(probe.Mismatch):
                case.verify(attempt, 0, b"projection=" + probe.compact(list(receipt)))

    def test_object_hash_uses_hex_and_legacy_null_input(self):
        self.assertEqual(list(probe.proposal_hash(b'{"type":1}', 1800000000)), [
            224, 6, 223, 44, 248, 177, 223, 132, 80, 240, 156, 166, 140, 190, 195, 64,
            54, 72, 57, 135, 171, 32, 235, 71, 1, 35, 211, 55, 112, 175, 243, 35,
        ])
        self.assertEqual(probe.vector(bytes(253))[:3], b"\xfd\xfd\0")

    def test_missing_voter_and_wrong_network_block_before_submission(self):
        with patch.object(probe, "tip", return_value={"blocks": 1, "bestblockhash": "tip"}):
            with self.assertRaises(probe.Unavailable):
                probe.members(Mock(side_effect=[[], [], "tip"]))
        for chain in ("test", "main"):
            rpc = Mock(side_effect=[{"chain": chain}, {}])
            with self.assertRaises(probe.Mismatch):
                probe.payment(rpc)
            self.assertEqual(rpc.call_count, 2)

    @staticmethod
    def member(slot):
        return dict(proTxHash=bytes([slot] * 32).hex(), collateralHash=bytes([slot + 8] * 32).hex(),
                    collateralIndex=3, state=dict(votingAddress="X" * 34), type="Regular")

    @staticmethod
    def snapshot(valid, registered):
        rpc = Mock(side_effect=[valid, registered, "tip"])
        with patch.object(probe, "tip", return_value={"blocks": 1, "bestblockhash": "tip"}):
            return probe.members(rpc)

    def test_registered_only_change_blocks_vote_but_reordering_is_stable(self):
        a, b, c = map(self.member, (1, 2, 3))
        pair = self.snapshot([a, b], [a, b, c])
        self.assertEqual(pair, self.snapshot([b, a], [c, b, a]))
        before = self.snapshot([a], [a, b])
        after = self.snapshot([a], [a, c])
        self.assertNotEqual(before[0], after[0])
        self.assertEqual(before[1], after[1])
        rpc = Mock()
        with patch.object(probe, "members", return_value=after):
            with self.assertRaises(probe.Mismatch):
                probe.voting(rpc, c["proTxHash"], before, a["proTxHash"])
        rpc.assert_not_called()

    def test_invalid_registered_identity_or_duplicate_collateral_is_rejected(self):
        a, b = map(self.member, (1, 2))
        for invalid in (dict(b, proTxHash="bad"), dict(b, collateralHash="bad"),
                        dict(b, collateralIndex=True), dict(b, proTxHash=a["proTxHash"]),
                        dict(b, collateralHash=a["collateralHash"]),
                        dict(b, state=dict(votingAddress="!"))):
            with self.assertRaises(probe.Mismatch):
                self.snapshot([a], [a, invalid])
        with self.assertRaises(probe.Mismatch):
            self.snapshot([dict(a, collateralIndex=4)], [a, b])

    def test_only_prepared_valid_owned_voter_can_sign(self):
        a, b, c = map(self.member, (1, 2, 3))
        b["state"]["votingAddress"] = "Y" * 34
        before = self.snapshot([a, b], [a, b, c])
        address = b["state"]["votingAddress"]
        rpc = Mock(return_value=dict(address=address, ismine=False))
        with patch.object(probe, "members", return_value=before):
            for unavailable in (None, c["proTxHash"]):
                with self.assertRaises(probe.Unavailable):
                    probe.voting(rpc, c["proTxHash"], before, unavailable)
            rpc.assert_not_called()
            with self.assertRaises(probe.Unavailable):
                probe.voting(rpc, c["proTxHash"], before, b["proTxHash"])
            rpc.assert_called_once_with("getaddressinfo", address)
            denied = Mock(side_effect=[dict(address=address, ismine=True,
                                            scriptPubKey="76a914" + "00" * 20 + "88ac"),
                                       {"CreationTime": 42}, probe.Rejection(-4, "unavailable")])
            with self.assertRaises(probe.Unavailable):
                probe.voting(denied, c["proTxHash"], before, b["proTxHash"])
            self.assertEqual(denied.call_args.args[:2], ("signmessage", address))

    def test_vote_requires_effect_after_success_and_none_after_rejection(self):
        # The scripted transport exercises the observer, never signature validity.
        parent, tx, vote = (bytes([i] * 32).hex() for i in range(1, 4))
        prepared = bytes([4] * 32).hex()
        valid = ((prepared, tx, 3, "", "Regular"),)
        voters = (valid, valid)
        for premature, missing, drift in ((False, False, False), (True, False, False),
                                          (False, True, False), (False, False, True)):
            outcomes = []

            def rpc(method, *args):
                present = (len(outcomes) == 1 and premature) or (len(outcomes) == 2 and not missing)
                if method == "signmessage":
                    return base64.b64encode(bytes(65)).decode()
                if method == "voteraw":
                    outcomes.append(args[4])
                    if args[4] == "no":
                        raise probe.Rejection(-32603, "Failure to verify vote.")
                    return "Voted successfully"
                self.assertEqual(method, "gobject")
                if args[0] == "getcurrentvotes":
                    return {vote: f"{tx}-3:42:yes:funding:1"} if present else {}
                return dict(Hash=parent, fLocalValidity=True, CreationTime=42, FundingResult=dict(
                    YesCount=int(present), NoCount=0, AbstainCount=0, AbsoluteYesCount=int(present)))

            after = (valid + probe.roster([self.member(5)]), valid) if drift else voters
            with patch.object(probe, "members", side_effect=[voters, after]), \
                    patch.object(probe, "owned", return_value=bytes(25)):
                if premature or missing or drift:
                    with self.assertRaises(probe.Mismatch):
                        probe.voting(rpc, parent, voters, prepared)
                else:
                    case = probe.voting(rpc, parent, voters, prepared)
                    self.assertEqual(outcomes, ["no", "yes"])
                    different = [i for i, (a, b) in enumerate(zip(
                        case.request["bad"], case.request["raw"], strict=True)) if a != b]
                    self.assertEqual(different, [68])


if __name__ == "__main__":
    unittest.main()
