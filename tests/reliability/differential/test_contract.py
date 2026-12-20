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
        args = ("sendrawtransaction", "")
        reason = "bad-txns-inputs-duplicate"
        for error, failure in ((None, probe.Mismatch), (TimeoutError(), TimeoutError),
                               (probe.Rejection(-26, "other"), probe.Mismatch),
                               (probe.Rejection(-25, reason), probe.Mismatch)):
            with self.assertRaises(failure):
                probe.rejected(Mock(side_effect=error), args, -26, reason)
        probe.rejected(Mock(side_effect=probe.Rejection(-26, reason)), args, -26, reason)

    def test_private_projection_and_stale_or_altered_response(self):
        payload = (HERE / "payment.json").read_bytes().rstrip()
        attempt, request = json.loads(payload)
        raw = bytes(request["raw"])
        self.assertEqual(probe.duplicate_input(raw), bytes(request["bad"]))
        tx = hashlib.sha256(hashlib.sha256(raw).digest()).digest()[::-1].hex()
        decoded = [tx, 3, 0, bytes(range(32))[::-1].hex(), 4, 4294967295,
                   [[12345678, [81]], [7654322, [82]]]]
        case = probe.Probe(request, [[decoded, 20001000, 1000, 1], False])
        self.assertEqual(case.encode(attempt), payload)
        line = b"projection=" + probe.compact([
            51, 53, 14, 185, 24, 81, 208, 3, 3, 13, 183, 176, 133, 98, 109, 223, 238, 78,
            240, 38, 80, 163, 242, 4, 252, 45, 123, 74, 229, 177, 196, 76,
        ])
        case.verify(attempt, 0, line)
        for run, code, output in (("other", 0, line), (attempt, 1, line),
                                  (attempt, 0, b""), (attempt, 0, line[:-1]),
                                  (attempt, 0, line + b"\n" + line)):
            with self.assertRaises(probe.Mismatch):
                case.verify(run, code, output)
        changed = probe.Probe(request, [[decoded, 20001000, 1001, 1], False])
        with self.assertRaises(probe.Mismatch):
            changed.verify(attempt, 0, line)
        case.verify(attempt, 0, line)

    def test_object_hash_uses_hex_and_legacy_null_input(self):
        self.assertEqual(list(probe.proposal_hash(b'{"type":1}', 1800000000)), [
            224, 6, 223, 44, 248, 177, 223, 132, 80, 240, 156, 166, 140, 190, 195, 64,
            54, 72, 57, 135, 171, 32, 235, 71, 1, 35, 211, 55, 112, 175, 243, 35,
        ])
        self.assertEqual(probe.vector(bytes(253))[:3], b"\xfd\xfd\0")

    def test_missing_voter_and_wrong_network_block_before_submission(self):
        with patch.object(probe, "tip", return_value={"blocks": 1}):
            with self.assertRaises(probe.Unavailable):
                probe.members(Mock(return_value=[]))
        for chain in ("test", "main"):
            rpc = Mock(side_effect=[{"chain": chain}, {}])
            with self.assertRaises(probe.Mismatch):
                probe.payment(rpc)
            self.assertEqual(rpc.call_count, 2)

    def test_vote_requires_effect_after_success_and_none_after_rejection(self):
        # The scripted transport exercises the observer, never signature validity.
        parent, tx, vote = (bytes([i] * 32).hex() for i in range(1, 4))
        voters = [("", tx, 3, "", "Regular")]
        for premature, missing in ((False, False), (True, False), (False, True)):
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

            with patch.object(probe, "members", return_value=voters), \
                    patch.object(probe, "owned", return_value=bytes(25)):
                if premature or missing:
                    with self.assertRaises(probe.Mismatch):
                        probe.voting(rpc, parent, voters)
                else:
                    case = probe.voting(rpc, parent, voters)
                    self.assertEqual(outcomes, ["no", "yes"])
                    different = [i for i, (a, b) in enumerate(zip(
                        case.request["bad"], case.request["raw"], strict=True)) if a != b]
                    self.assertEqual(different, [68])


if __name__ == "__main__":
    unittest.main()
