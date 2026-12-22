"""Dash Core 24 provider transactions. The caller owns an isolated, ephemeral node.

Both entry points require typed JSON RPC over the private in-process adapter.
Identifiers in the regular result are for the governance probe only. Publish
only aggregate counts. The adapter must sanitize transport errors before propagating them.
"""

import hashlib
import json
from decimal import Decimal
from pathlib import Path


REGULAR_COUNTS = {"accepted": 5, "rpc_refused": 3, "mempool_refused": 1, "sml": 5}
SHARED_COUNTS = {"accepted": 4, "rpc_refused": 3, "mempool_refused": 3, "sml": 4}
DUFFS = 100_000_000
FIXTURES = Path(__file__).resolve().parents[3] / "crates/evolite-chain/src/testdata"
TYPES = {
    "proRegTx": 1, "proUpServTx": 2, "proUpRegTx": 3, "proUpRevTx": 4,
    "proDisTx": 10, "proUpShareTx": 11, "proUpSharedRegTx": 12,
}


class CheckFailed(RuntimeError):
    """Only static labels may appear in an exception crossing the fixture boundary."""


def check(ok, label):
    if not ok:
        raise CheckFailed(label)


def duffs(value):
    amount = Decimal(str(value)) * DUFFS
    check(amount == int(amount), "fractional duff")
    return int(amount)


def fields(actual, expected):
    for name, value in expected.items():
        check(actual[name] == value, "provider field mismatch")


def inputs_hash(inputs):
    # Core CalcTxInputsHash serializes the outpoints in vin order, without a count.
    encoded = b"".join(bytes.fromhex(i["txid"])[::-1] + i["vout"].to_bytes(4, "little")
                       for i in inputs)
    return hashlib.sha256(hashlib.sha256(encoded).digest()).digest()[::-1].hex()


def check_payload(tx, kind, expected):
    check(tx["version"] == 3 and tx["type"] == TYPES[kind], "transaction type")
    payload = tx[kind]
    fields(payload, expected)
    if kind != "proDisTx":
        check(payload["inputsHash"] == inputs_hash(tx["vin"]), "provider input commitment")
    return payload


def check_shares(actual, shares):
    check(len(actual) == len(shares), "share count")
    for item, expected in zip(actual, shares):
        fields(item, expected)


def one(items):
    check(len(items) == 1, "missing or ambiguous observation")
    return items[0]


def check_isolation(rpc, shared):
    chain = rpc("getblockchaininfo")
    check(chain["chain"] == "regtest" and chain["blocks"] >= 501, "regtest chain")
    network = rpc("getnetworkinfo")
    check(network["version"] == 240000 and network["networkactive"] is False
          and network["connections"] == 0 and rpc("getpeerinfo") == [], "isolation")
    info = rpc("getdeploymentinfo")
    check(info["hash"] == chain["bestblockhash"], "deployment tip")
    if not shared:
        for rule in ("v24", "evo_shares"):
            check(info["deployments"][rule]["bip9"]["ehf"] is True, "native EHF profile")
    else:
        # This is the explicitly signalled miner-only profile. It cannot certify EHF.
        for rule in ("v24", "evo_shares"):
            deployment = info["deployments"][rule]
            check(deployment["active"] is True and deployment["type"] == "bip9",
                  "inactive shared deployment")
            fields(deployment["bip9"], {"ehf": False, "status": "active", "status_next": "active"})
    return info["hash"]


class Probe:
    def __init__(self, rpc, mine, shared=False):
        self.rpc = rpc
        self.mine = mine
        self.anchor = check_isolation(rpc, shared)
        self.counts = dict.fromkeys(REGULAR_COUNTS, 0)
        self.stage = "initialization"

    def new(self):
        return self.rpc("getnewaddress")

    def fund(self, amount):
        address = self.new()
        txid = self.rpc("sendtoaddress", address, amount)
        self.mine(1)
        coin = one([c for c in self.rpc("listunspent", 1) if c["txid"] == txid
                    and c["address"] == address and c["spendable"] is True])
        check(duffs(coin["amount"]) == amount * DUFFS, "funding amount")
        return address, {"txid": txid, "vout": coin["vout"]}

    def snapshot(self):
        height = self.rpc("getblockcount")
        states = self.rpc("protx", "list", "registered", True, height)
        return (height, sorted(self.rpc("getrawmempool")),
                {e["proTxHash"]: e["state"] for e in states})

    def reject_rpc(self, *args):
        before = self.snapshot()
        try:
            self.rpc("protx", *args)
        except RuntimeError as err:
            if type(getattr(err, "code", None)) is not int:
                raise
            check(err.code == -8, "wrong refusal code")
        else:
            raise CheckFailed("invalid provider request accepted")
        check(before == self.snapshot(), "refusal changed node state")
        self.counts["rpc_refused"] += 1

    def reject_tx(self, raw, reason):
        before = self.snapshot()
        result = one(self.rpc("testmempoolaccept", [raw]))
        check(result["allowed"] is False and result["reject-reason"] == reason,
              "wrong consensus refusal")
        check(before == self.snapshot(), "rejected payload changed node state")
        self.counts["mempool_refused"] += 1

    def submit(self, raw, kind, expected):
        tx = self.rpc("decoderawtransaction", raw)
        check_payload(tx, kind, expected)
        accepted = one(self.rpc("testmempoolaccept", [raw]))
        check(accepted["allowed"] is True and accepted["txid"] == tx["txid"], "mempool acceptance")
        tip = self.rpc("getblockcount")
        sent = self.rpc("sendrawtransaction", raw)
        check(sent == tx["txid"] and sent in self.rpc("getrawmempool"), "broadcast")
        self.mine(1)
        check(self.rpc("getblockcount") == tip + 1 and sent not in self.rpc("getrawmempool"),
              "confirmation")
        block = self.rpc("getblock", self.rpc("getblockhash", tip + 1), 2)
        mined = one([item for item in block["tx"] if item["txid"] == sent])
        check_payload(mined, kind, expected)
        check(mined["extraPayload"] == tx["extraPayload"], "mined payload changed")
        self.counts["accepted"] += 1
        return mined

    def observe(self, protx, collateral, *, valid=True, deleted=False):
        height = self.rpc("getblockcount")
        registered = self.rpc("protx", "list", "registered", False, height)
        active = self.rpc("protx", "list", "valid", False, height)
        check(registered.count(protx) == int(not deleted) and active.count(protx) == int(valid),
              "provider list membership")
        # Anchor before registration so even a reward-only change is observable
        # in an extended SML diff. For removal use exactly the preceding block.
        base = self.rpc("getblockhash", height - 1) if deleted else self.anchor
        tip = self.rpc("getblockhash", height)
        diff = self.rpc("protx", "diff", base, tip, True)
        fields(diff, {"baseBlockHash": base, "blockHash": tip})
        matches = [e for e in diff["mnList"] if e["proRegTxHash"] == protx]
        check(diff["deletedMNs"].count(protx) == int(deleted), "SML deletion")
        coin = self.rpc("gettxout", protx, collateral, True)
        if deleted:
            check(not matches and coin is None, "dissolved collateral")
            self.counts["sml"] += 1
            return None
        check(duffs(coin["value"]) == 1000 * DUFFS, "collateral UTXO")
        info = self.rpc("protx", "info", protx)
        fields(info, {"proTxHash": protx, "collateralHash": protx, "collateralIndex": collateral})
        state = info["state"]
        sml = one(matches)
        check(sml["isValid"] is valid, "SML validity")
        for key in ("addresses", "votingAddress", "pubKeyOperator", "shares", "payoutAddress"):
            if key in state:
                check(sml[key] == state[key], "SML and provider state disagree")
        self.counts["sml"] += 1
        return state


def register(probe, endpoint):
    rpc = probe.rpc
    fund, _ = probe.fund(1100)
    owner, voting, payout, collateral = [probe.new() for _ in range(4)]
    operator = rpc("bls", "generate")
    args = ("register_fund", collateral, endpoint, owner, operator["public"], voting)
    if not probe.counts["accepted"]:
        probe.reject_rpc(*args, 101, payout, fund, False)
    raw = rpc("protx", *args, 0, payout, fund, False)
    expected = {"ownerAddress": owner, "votingAddress": voting,
                "pubKeyOperator": operator["public"], "payoutAddress": payout}
    mined = probe.submit(raw, "proRegTx", {**expected, "type": 0, "operatorReward": 0,
                                         "collateralHash": "0" * 64})
    protx, index = mined["txid"], mined["proRegTx"]["collateralIndex"]
    output = mined["vout"][index]
    check(output["n"] == index and output["scriptPubKey"]["address"] == collateral,
          "collateral destination")
    state = probe.observe(protx, index)
    fields(state, expected)
    check(state["addresses"]["core_p2p"] == [endpoint] == mined["proRegTx"]["addresses"]["core_p2p"],
          "registered service")
    return protx, index, voting, operator, fund


def regular(probe):
    rpc = probe.rpc
    probe.stage = "regular registration"
    protx, index, voting, operator, fund = register(probe, "127.0.0.1:21101")
    other = rpc("bls", "generate")
    check(other["public"] != operator["public"], "independent operator")
    probe.stage = "service update"
    service = "127.0.0.2:21102"
    probe.reject_rpc("update_service", protx, service, other["secret"], "", fund, False)
    raw = rpc("protx", "update_service", protx, service, operator["secret"], "", fund, False)
    tx = probe.submit(raw, "proUpServTx", {"proTxHash": protx})
    state = probe.observe(protx, index)
    check(state["addresses"]["core_p2p"] == [service] == tx["proUpServTx"]["addresses"]["core_p2p"],
          "updated service")
    check(state["votingAddress"] == voting, "service update changed voter")

    probe.stage = "registrar update"
    voter, payout = probe.new(), probe.new()
    raw = rpc("protx", "update_registrar", protx, "", voter, payout, fund, False)
    probe.reject_tx(clear_signature(raw), "bad-protx-sig")
    expected = {"votingAddress": voter, "payoutAddress": payout, "pubKeyOperator": operator["public"]}
    probe.submit(raw, "proUpRegTx", {"proTxHash": protx, **expected})
    fields(probe.observe(protx, index), expected)

    probe.stage = "revocation"
    probe.reject_rpc("revoke", protx, other["secret"], 1, fund, False)
    raw = rpc("protx", "revoke", protx, operator["secret"], 1, fund, False)
    probe.submit(raw, "proUpRevTx", {"proTxHash": protx, "reason": 1})
    state = probe.observe(protx, index, valid=False)
    fields(state, {"revocationReason": 1, "PoSeBanHeight": rpc("getblockcount")})

    probe.stage = "governance registration"
    active, index, voter, _, _ = register(probe, "127.0.0.3:21103")
    return {"protx_hash": active, "voting_address": voter, "collateral_txid": active,
            "collateral_vout": index, "counts": probe.counts}


def clear_signature(raw):
    # Trailing length-prefixed compact signature of ProUpRegTx or ProUpShareTx.
    data = bytes.fromhex(raw)
    check(len(data) > 66 and data[-66] == 65 and any(data[-65:]), "compact signature layout")
    return (data[:-65] + bytes(65)).hex()


def decode_references(rpc):
    # Old fixture outpoints do not exist on this fresh chain. Compare their
    # shape and amounts via the real decoder, then create fresh spendable inputs.
    vectors = json.loads((FIXTURES / "shared_dashd.json").read_bytes())
    updates = json.loads((FIXTURES / "shared_update.json").read_bytes())["cases"]
    reg = one([v for v in vectors if v["name"] == "two_shares_no_early"])
    swapped = one([v for v in vectors if v["name"] == "two_shares_no_early_swap_0_1"])
    dis = one([v for v in vectors if v["name"] == "standby_no_early"])
    upd = one([v for v in updates if v["name"] == "reward_new"])
    check(reg["valid"] is True and swapped["valid"] is False and dis["valid"] is True,
          "shared reference verdicts")
    payload = rpc("decoderawtransaction", reg["tx"])["proRegTx"]
    fields(payload, {"version": 3, "earlyPeriodBlocks": 0, "earlyPenalty": 0})
    amounts = [share["amount"] for share in payload["shares"]]
    check(amounts == [500 * DUFFS, 500 * DUFFS] and reg["count"] == 2, "reference split")
    update = rpc("decoderawtransaction", upd["tx"])
    check_payload(update, "proUpShareTx", {"shareIndex": upd["share_index"], "version": 1})
    check(upd["share_index"] == 1 and upd["inputs_hash"] == update["proUpShareTx"]["inputsHash"],
          "reference update commitment")
    refund = rpc("decoderawtransaction", dis["tx"])
    fields(refund["proDisTx"], {"sigCount": 1, "actorIndex": 0, "version": 1})
    payouts = [duffs(v["value"]) for v in refund["vout"]]
    check(payouts == [500 * DUFFS, 500 * DUFFS - 1000], "reference refunds")
    return amounts, payouts


def combine_registration(rpc, tx, signatures):
    combined = rpc("protx", "shared_combine", tx, signatures, False)
    signed = rpc("signrawtransactionwithwallet", combined)
    check(signed["complete"] is True, "funding signatures")
    return signed["hex"]


def shared(probe):
    rpc = probe.rpc
    probe.stage = "shared reference decoding"
    amounts, payouts = decode_references(rpc)
    probe.stage = "shared registration"
    shares = [{"amount": amount, "refundAddress": probe.new(), "ownerAddress": probe.new()}
              for amount in amounts]
    voter, operator = probe.new(), rpc("bls", "generate")["public"]
    endpoint = "127.0.0.1:21104"
    _, coin = probe.fund(1001)
    # The provider RPC appends 1,000 DASH of collateral. Reserve a 10,000 duff fee.
    raw = rpc("createrawtransaction", [coin], {probe.new(): "0.99990000"})
    params = (endpoint, operator, voter, 0, 0, 0)
    bad = [dict(shares[0], amount=amounts[0] - 1), shares[1]]
    probe.reject_rpc("shared_register_prepare", raw, bad, *params)
    prep = rpc("protx", "shared_register_prepare", raw, shares, *params)
    signed = rpc("protx", "shared_sign", prep["tx"])
    check(signed["type"] == "registration", "wrong consent kind")
    check_shares(signed["terms"]["shares"], shares)
    sigs = sorted(signed["signatures"], key=lambda item: item["shareIndex"])
    check([s["shareIndex"] for s in sigs] == [0, 1], "share authorizations")
    swapped = [dict(sigs[1], shareIndex=0), dict(sigs[0], shareIndex=1)]
    probe.reject_tx(combine_registration(rpc, prep["tx"], swapped), "bad-protx-shares-sig")
    raw = combine_registration(rpc, prep["tx"], sigs)
    index = prep["collateralIndex"]
    expected = {"votingAddress": voter, "pubKeyOperator": operator, "earlyPeriodBlocks": 0,
                "earlyPenalty": 0}
    tx = probe.submit(raw, "proRegTx", {**expected, "version": 3, "type": 0,
                                       "collateralIndex": index, "collateralHash": "0" * 64})
    protx = tx["txid"]
    check_shares(tx["proRegTx"]["shares"], shares)
    state = probe.observe(protx, index)
    fields(state, expected)
    check(state["addresses"]["core_p2p"] == [endpoint], "shared service")
    for item in shares:
        item["rewardAddress"] = item["refundAddress"]
    check_shares(state["shares"], shares)

    probe.stage = "share reward update"
    fee, _ = probe.fund(1)
    new_reward = probe.new()
    raw = rpc("protx", "shared_update_share", protx, 1, new_reward, fee, False)
    probe.reject_tx(clear_signature(raw), "bad-proupshare-sig")
    probe.submit(raw, "proUpShareTx", {"proTxHash": protx, "version": 1, "shareIndex": 1,
                                      "rewardAddress": new_reward})
    shares[1]["rewardAddress"] = new_reward
    check_shares(probe.observe(protx, index)["shares"], shares)

    probe.stage = "shared registrar update"
    fee, _ = probe.fund(1)
    voter = probe.new()
    probe.reject_rpc("update_registrar", protx, "", "", fee)
    prep = rpc("protx", "shared_update_registrar_prepare", protx, "", voter, fee)
    signed = rpc("protx", "shared_sign", prep["tx"])
    check(signed["type"] == "registrarUpdate", "wrong registrar consent")
    sigs = signed["signatures"]
    check(sorted(s["shareIndex"] for s in sigs) == [0, 1], "unanimous authorization")
    probe.reject_rpc("shared_combine", prep["tx"], sigs[:1], False)
    raw = rpc("protx", "shared_combine", prep["tx"], sigs, False)
    probe.submit(raw, "proUpSharedRegTx", {"proTxHash": protx, "votingAddress": voter,
                                          "pubKeyOperator": operator, "sigCount": 2})
    state = probe.observe(protx, index)
    fields(state, {"votingAddress": voter, "pubKeyOperator": operator})
    check_shares(state["shares"], shares)

    probe.stage = "dissolution and refunds"
    raw = rpc("protx", "shared_dissolve", protx, 0, 1000, False, False)
    # A unilateral ProDisTx ends with a fixed-width compact signature.
    check(any(bytes.fromhex(raw[-130:])), "empty actor signature")
    probe.reject_tx(raw[:-130] + "00" * 65, "bad-prodis-sig")
    tx = probe.submit(raw, "proDisTx", {"version": 1, "actorIndex": 0, "sigCount": 1,
                                       "proTxHash": protx})
    fields(one(tx["vin"]), {"txid": protx, "vout": index})
    check([duffs(out["value"]) for out in tx["vout"]] == payouts, "dissolution amounts")
    check([out["scriptPubKey"]["address"] for out in tx["vout"]]
          == [shares[1]["refundAddress"], shares[0]["refundAddress"]], "dissolution destinations")
    probe.observe(protx, index, valid=False, deleted=True)
    return probe.counts


def execute(rpc, mine, scenario, expected):
    probe = None
    try:
        probe = Probe(rpc, mine, shared=scenario is shared)
        result = scenario(probe)
        check(probe.counts == expected, "incomplete provider coverage")
        return result
    except CheckFailed as error:
        detail = str(error)
    except RuntimeError as error:
        # Preserve adapter stop/timeout/authorization failures as infrastructure blocks.
        if type(getattr(error, "code", None)) is not int:
            raise
        detail = f"unexpected RPC code {error.code}"
    except (KeyError, IndexError, TypeError):
        detail = "invalid result shape"
    stage = probe.stage if probe else "initial checks"
    raise CheckFailed(f"{stage} / {detail}") from None


def run(rpc, mine):
    """Native deployments. Keep one valid voter registered for the governance probe."""
    return execute(rpc, mine, regular, REGULAR_COUNTS)


def run_shared(rpc, mine):
    """Separate miner-signalled profile; does not establish native EHF readiness."""
    return execute(rpc, mine, shared, SHARED_COUNTS)
