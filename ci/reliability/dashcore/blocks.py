"""Build blocks from the node's BIP22 templates in isolated regtest only."""

import hashlib
import struct
import time

from regtest import expect, valid_hash


def compact(n):
    expect(0 <= n < 65536)
    return bytes([n]) if n < 253 else b"\xfd" + struct.pack("<H", n)


def vector(data):
    return compact(len(data)) + data


def digest(data):
    return hashlib.sha256(hashlib.sha256(data).digest()).digest()


def root(transactions):
    layer = [digest(tx) for tx in transactions]
    while len(layer) > 1:
        if len(layer) % 2:
            layer.append(layer[-1])
        layer = [digest(layer[i] + layer[i + 1]) for i in range(0, len(layer), 2)]
    return layer[0]


def coinbase(template, script):
    payload = bytes.fromhex(template["coinbase_payload"])
    height = template["height"]
    expect(0 < height < 32768)
    if payload:
        prefix, sig = 3 | (5 << 16), b"\x6a"
    else:
        prefix = 2
        encoded = height.to_bytes((height.bit_length() + 8) // 8, "little")
        sig = (bytes([80 + height]) if height <= 16 else vector(encoded)) + b"\0"
    payouts = [(item["amount"], bytes.fromhex(item["script"]))
               for item in template["masternode"] + template["superblock"]]
    amount = template["coinbasevalue"] - sum(value for value, _ in payouts)
    outputs = [(amount, script), *payouts]
    expect(all(type(value) is int and value >= 0 for value, _ in outputs))
    return (struct.pack("<I", prefix) + b"\x01" + bytes(32) + b"\xff" * 4
            + vector(sig) + b"\xff" * 4 + compact(len(outputs))
            + b"".join(struct.pack("<Q", n) + vector(s) for n, s in outputs)
            + bytes(4) + (vector(payload) if payload else b""))


def mine(rpc, count, address, timeout):
    deadline = time.monotonic() + timeout
    chain = rpc("getblockchaininfo")
    net = rpc("getnetworkinfo")
    expect(chain["chain"] == "regtest" and net["networkactive"] is False
           and net["connections"] == 0 and rpc("getpeerinfo") == [])
    info = rpc("getaddressinfo", address)
    expect(info["ismine"] is True and info["address"] == address and 0 < count <= 501)
    script = bytes.fromhex(info["scriptPubKey"])
    tip = chain["bestblockhash"]
    hashes = []
    for height in range(chain["blocks"] + 1, chain["blocks"] + 1 + count):
        template = rpc("getblocktemplate", {"rules": ["v24", "evo_shares"]})
        expect(template["previousblockhash"] == tip and template["height"] == height)
        expect(template["bits"] == "207fffff")
        transactions = [coinbase(template, script)]
        for tx in template["transactions"]:
            data = bytes.fromhex(tx["data"])
            expect(digest(data)[::-1].hex() == tx["hash"])
            transactions.append(data)
        header = (struct.pack("<I", template["version"]) + bytes.fromhex(tip)[::-1]
                  + root(transactions) + struct.pack("<II", template["curtime"],
                                                    int(template["bits"], 16)))
        body = compact(len(transactions)) + b"".join(transactions)
        # Core validates the complete header and PoW. Only an explicit high-hash
        # rejection permits another nonce, never a lost or uncertain response.
        for nonce in range(128):
            expect(time.monotonic() < deadline)
            outcome = rpc("submitblock", (header + struct.pack("<I", nonce) + body).hex())
            if outcome is None:
                break
            expect(outcome == "high-hash")
        else:
            raise TimeoutError
        block = rpc("getblockhash", height)
        expect(valid_hash(block) and block == rpc("getbestblockhash"))
        expect(rpc("getblock", block, 1)["tx"] == [digest(tx)[::-1].hex() for tx in transactions])
        hashes.append(block)
        tip = block
    return hashes
