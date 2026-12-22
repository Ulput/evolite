"""Private probes for an admitted, isolated Core fixture. No launcher or verdict here."""

import base64
import hashlib
import json
import re
import struct
from dataclasses import dataclass
from decimal import Decimal


class Mismatch(Exception):
    """The node or the product contradicted a required observation."""


class Unavailable(Exception):
    """A prerequisite is missing. Never count this as rejection."""


class SelectionOnly(Unavailable):
    """The selection guard is not a full wallet admission decision."""


class Rejection(RuntimeError):
    """Only for a decoded JSON-RPC error from the requested operation."""

    def __init__(self, code, message):
        super().__init__()
        self.code = code
        self.message = message


def require(condition):
    if not condition:
        raise Mismatch


def rejected(rpc, args, code, message):
    try:
        rpc(*args)
    except Rejection as error:
        require(type(error.code) is int and error.code == code and error.message == message)
        return
    raise Mismatch


def compact(value):
    return json.dumps(value, separators=(",", ":"), allow_nan=False).encode("ascii")


@dataclass(frozen=True, repr=False)
class Probe:
    """Keep the request and expected projection on opposite sides of the sandbox."""

    request: dict
    expected: list

    def encode(self, attempt):
        require(re.fullmatch(r"[A-Za-z0-9_-]{1,80}", attempt))
        payload = compact([attempt, self.request])
        require(len(payload) <= 16384)
        return payload

    def verify(self, attempt, exit_code, private_stdout):
        self.verify_projection(attempt, exit_code, private_stdout)
        if self.request["kind"] == "payment":
            # Even a match cannot establish full wallet admission.
            raise SelectionOnly

    def verify_projection(self, attempt, exit_code, private_stdout):
        require(type(exit_code) is int and exit_code == 0 and len(private_stdout) <= 8192)
        lines = [line for line in private_stdout.splitlines() if b"projection=" in line]
        payload = self.encode(attempt)
        digest = hashlib.sha256(payload + b"\n" + compact(self.expected)).digest()
        require(lines == [b"projection=" + compact(list(digest))])


def duffs(value):
    require(type(value) in (int, Decimal))
    value = Decimal(value)
    require(value.is_finite() and 0 <= value <= 21_000_000)
    require(value.as_tuple().exponent >= -8)
    return int(value * 100_000_000)


def wire(display):
    require(isinstance(display, str) and re.fullmatch("[0-9a-f]{64}", display))
    return bytes.fromhex(display)[::-1]


def digest(raw):
    return hashlib.sha256(hashlib.sha256(raw).digest()).digest()


def vector(raw):
    require(len(raw) <= 65535)
    size = bytes([len(raw)]) if len(raw) < 253 else struct.pack("<BH", 253, len(raw))
    return size + raw


def tip(rpc):
    chain = rpc("getblockchaininfo")
    net = rpc("getnetworkinfo")
    require(chain["chain"] == "regtest" and chain["initialblockdownload"] is False
            and net["version"] == 240000 and net["networkactive"] is False
            and net["connections"] == 0 and rpc("getpeerinfo") == [])
    wire(chain["bestblockhash"])
    require(type(chain["blocks"]) is int and chain["blocks"] == chain["headers"])
    require(rpc("getbestblockhash") == chain["bestblockhash"])
    return chain


def owned(rpc, address, *, voter=False):
    try:
        info = rpc("getaddressinfo", address)
    except Rejection:
        if voter:
            raise Unavailable from None
        raise
    require(info["address"] == address)
    if voter and info["ismine"] is not True:
        raise Unavailable
    require(info["ismine"] is True)
    script = info["scriptPubKey"]
    require(re.fullmatch("76a914[0-9a-f]{40}88ac", script))
    return bytes.fromhex(script)


def funding(rpc, chain):
    for coin in rpc("listunspent", 101):
        if coin["safe"] is not True or coin["spendable"] is not True:
            continue
        if duffs(coin["amount"]) < 200_000_000:
            continue
        txid, index = coin["txid"], coin["vout"]
        wire(txid)
        require(type(index) is int and 0 <= index < 2**32 - 1)
        prev = rpc("gettxout", txid, index, "true")
        require(prev["bestblock"] == chain["bestblockhash"] and prev["coinbase"] is True
                and prev["confirmations"] == coin["confirmations"] >= 101
                and duffs(prev["value"]) == duffs(coin["amount"])
                and prev["scriptPubKey"]["hex"] == owned(rpc, coin["address"]).hex())
        return coin
    raise Unavailable


def duplicate_input(raw):
    # One legacy P2PKH input with a one-byte script length.
    require(raw[:5] == b"\x03\0\0\0\x01" and len(raw) > 46 and raw[41] < 253)
    end = 46 + raw[41]
    require(end < len(raw) and raw[end] == 2)
    return raw[:4] + b"\x02" + raw[5:end] + raw[5:]


def check_decode(tx, raw, coin, outputs):
    txid = digest(raw)[::-1].hex()
    require(all(type(tx[k]) is int for k in ("version", "type", "locktime", "size")))
    require(tx["txid"] == txid and tx["version"] == 3 and tx["type"] == 0
            and tx["locktime"] == 0 and tx["size"] == len(raw))
    vin, = tx["vin"]
    require(type(vin["vout"]) is int and type(vin["sequence"]) is int)
    require((vin["txid"], vin["vout"], vin["sequence"]) ==
            (coin["txid"], coin["vout"], 0xffffffff))
    actual = [[duffs(o["value"]), list(bytes.fromhex(o["scriptPubKey"]["hex"]))]
              for o in tx["vout"]]
    require(all(type(o["n"]) is int for o in tx["vout"]))
    require([o["n"] for o in tx["vout"]] == [0, 1] and actual == outputs)
    return [txid, tx["version"], tx["locktime"], vin["txid"], vin["vout"],
            vin["sequence"], actual]


def submit(rpc, raw):
    try:
        receipt = rpc("sendrawtransaction", raw.hex())
    except Rejection as error:
        require(type(error.code) is int and error.code == -26
                and error.message == "bad-txns-inputs-duplicate")
        return False
    require(receipt == digest(raw)[::-1].hex())
    return True


def spend(rpc, commitment=None):
    chain = tip(rpc)
    require(rpc("getrawmempool") == [])
    coin = funding(rpc, chain)
    selected = [list(wire(coin["txid"])), coin["vout"]]
    value = duffs(coin["amount"])
    destination, change = rpc("getnewaddress"), rpc("getnewaddress")
    require(destination != change and change != coin["address"])
    burn = commitment is not None
    if burn:
        require(len(commitment) == 32)
        first = b"\x6a\x20" + commitment
        amount, fee, depth = 100_000_000, 235, 6
    else:
        first = owned(rpc, destination)
        amount, fee, depth = 12_345_678, 1000, 1
    outputs = [[amount, list(first)], [value - amount - fee, list(owned(rpc, change))]]
    point = wire(coin["txid"]) + struct.pack("<I", coin["vout"])
    unsigned = (struct.pack("<IB", 3, 1) + point + b"\0\xff\xff\xff\xff\x02"
                + b"".join(struct.pack("<Q", n) + vector(bytes(s)) for n, s in outputs)
                + bytes(4))
    signed = rpc("signrawtransactionwithwallet", unsigned.hex())
    require(signed["complete"] is True)
    raw = bytes.fromhex(signed["hex"])
    decoded = check_decode(rpc("decoderawtransaction", raw.hex()), raw, coin, outputs)
    txid = decoded[0]
    bad = duplicate_input(raw)
    duplicate_accepted = submit(rpc, bad)
    require(not duplicate_accepted)
    require(rpc("getrawmempool") == [] and rpc("getbestblockhash") == chain["bestblockhash"])
    original_accepted = submit(rpc, raw)
    require(original_accepted and rpc("getrawmempool") == [txid])
    paid = duffs(rpc("getmempoolentry", txid)["fees"]["base"])
    require(paid == fee and paid == value - sum(n for n, _ in decoded[-1]))
    blocks = rpc("generatetoaddress", depth, destination)
    require(isinstance(blocks, list) and len(blocks) == len(set(blocks)) == depth)
    for height, block_id in enumerate(blocks, chain["blocks"] + 1):
        wire(block_id)
        require(rpc("getblockhash", height) == block_id)
    after = tip(rpc)
    require(after["blocks"] == chain["blocks"] + depth and after["bestblockhash"] == blocks[-1])
    block = rpc("getblock", blocks[0], 1)
    require(block["hash"] == blocks[0] and block["previousblockhash"] == chain["bestblockhash"]
            and block["tx"].count(txid) == 1 and digest(bad)[::-1].hex() not in block["tx"])
    mined = rpc("getrawtransaction", txid, 1, blocks[0])
    require(type(mined["confirmations"]) is int)
    require(mined["hex"] == raw.hex() and mined["blockhash"] == blocks[0]
            and mined["confirmations"] == depth and rpc("getrawmempool") == [])
    require(check_decode(mined, raw, coin, outputs) == decoded)
    request = dict(raw=list(raw), value=value, source=coin["address"], change=change)
    if not burn:
        request.update(bad=list(bad), selected=selected)
    return request, [decoded, value, paid, depth], [original_accepted, duplicate_accepted]


def payment(rpc):
    request, observed, decisions = spend(rpc)
    return Probe(dict(kind="payment", **request), [observed, decisions])


def proposal_hash(data, when):
    header = bytes(32) + struct.pack("<iq", 1, when)
    legacy_null = bytes(32) + b"\xff" * 4 + b"\0" + b"\xff" * 4
    return digest(header + vector(data.hex().encode("ascii")) + legacy_null + b"\0")


def counts(state):
    result = state["FundingResult"]
    values = [result[k] for k in ("YesCount", "NoCount", "AbstainCount", "AbsoluteYesCount")]
    require(all(type(v) is int for v in values))
    return values


def proposal(rpc):
    chain = tip(rpc)
    when = rpc("getblock", chain["bestblockhash"], 1)["time"]
    require(type(when) is int and when > 0)
    fee = duffs(rpc("getgovernanceinfo")["proposalfee"])
    require(fee == 100_000_000)
    address = rpc("getnewaddress")
    owned(rpc, address)
    data = compact(dict(name="fixture", payment_address=address, payment_amount=2,
                        url="https://example.invalid/", start_epoch=when,
                        end_epoch=when + 86400, type=1))
    obj = proposal_hash(data, when)
    request, observed, _ = spend(rpc, obj)
    collateral = observed[0][0]
    wrong = proposal_hash(data, when + 1)[::-1].hex()
    rejected(rpc, ("gobject", "submit", "0", 1, when + 1, data.hex(), collateral),
             -32603, f"Governance object is not valid - {wrong} - Invalid proposal collateral")
    rejected(rpc, ("gobject", "get", wrong), -8, "Unknown governance object")
    accepted = rpc("gobject", "submit", "0", 1, when, data.hex(), collateral)
    require(wire(accepted) == obj)
    state = rpc("gobject", "get", accepted)
    require(type(state["ObjectType"]) is int and type(state["CreationTime"]) is int)
    require(state["Hash"] == accepted and state["CollateralHash"] == collateral
            and state["DataHex"] == data.hex() and state["ObjectType"] == 1
            and state["CreationTime"] == when and state["fLocalValidity"] is True
            and counts(state) == [0, 0, 0, 0])
    expected = [observed, list(obj), fee, 200_000_000, True, False]
    return Probe(dict(kind="proposal", data=list(data), when=when, **request), expected), accepted


def roster(entries):
    require(isinstance(entries, list))
    ids, points, rows = set(), set(), []
    for row in entries:
        require(isinstance(row, dict) and isinstance(row.get("state"), dict))
        require({"proTxHash", "collateralHash", "collateralIndex", "type"} <= row.keys())
        identity, tx, index = row["proTxHash"], row["collateralHash"], row["collateralIndex"]
        wire(identity)
        wire(tx)
        require(type(index) is int and 0 <= index < 2**31)
        require(identity not in ids and (tx, index) not in points)
        ids.add(identity)
        points.add((tx, index))
        address = row["state"].get("votingAddress")
        require(isinstance(address, str) and re.fullmatch("[1-9A-HJ-NP-Za-km-z]{26,35}", address))
        require(row["type"] in ("Regular", "Evo"))
        rows.append((identity, tx, index, address, row["type"]))
    return tuple(sorted(rows))


def members(rpc):
    chain = tip(rpc)
    valid = roster(rpc("protx", "list", "valid", "true", chain["blocks"]))
    registered = roster(rpc("protx", "list", "registered", "true", chain["blocks"]))
    require(set(valid) <= set(registered))
    require(rpc("getbestblockhash") == chain["bestblockhash"])
    if not valid:
        raise Unavailable
    return registered, valid


def voting(rpc, parent, before, prepared):
    # Only the voter provisioned by the trusted fixture may sign.
    wire(parent)
    if prepared is None:
        raise Unavailable
    wire(prepared)
    current = members(rpc)
    require(current == before)
    _, valid = current
    voter = next((entry for entry in valid if entry[0] == prepared), None)
    if voter is None:
        raise Unavailable
    _, tx, index, address, kind = voter
    key_id = owned(rpc, address, voter=True)[3:23]
    weight = 4 if kind == "Evo" else 1
    when = rpc("gobject", "get", parent)["CreationTime"]
    point = f"{tx}-{index}"
    try:
        signature = rpc("signmessage", address, f"{point}|{parent}|1|1|{when}")
    except Rejection:
        raise Unavailable from None
    sig = base64.b64decode(signature, validate=True)
    require(len(sig) == 65)

    def snapshot():
        state = rpc("gobject", "get", parent)
        require(state["Hash"] == parent and state["fLocalValidity"] is True)
        return rpc("gobject", "getcurrentvotes", parent), counts(state)

    require(snapshot() == ({}, [0, 0, 0, 0]))
    args = ("voteraw", tx, index, parent, "funding")
    rejected(rpc, (*args, "no", when, signature), -32603, "Failure to verify vote.")
    require(snapshot() == ({}, [0, 0, 0, 0]))
    require(rpc(*args, "yes", when, signature) == "Voted successfully")
    votes, result = snapshot()
    require(len(votes) == 1 and result == [weight, 0, 0, weight])
    vote_id, value = next(iter(votes.items()))
    require(value == f"{point}:{when}:yes:funding:{weight}" and members(rpc) == before)
    raw = (wire(tx) + struct.pack("<I", index) + wire(parent)
           + struct.pack("<iiq", 1, 1, when) + vector(sig))
    bad = raw[:68] + struct.pack("<i", 2) + raw[72:]
    return Probe(dict(kind="vote", raw=list(raw), bad=list(bad), now=when,
                      key_id=list(key_id), evo=kind == "Evo"),
                 [list(wire(vote_id)), True, False, result])
