#!/usr/bin/env python3
"""Collect unsigned-build evidence; never read keypairs, sign, or submit."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import time
import urllib.error
import urllib.parse
import urllib.request

from routerconf import router as described

ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def dummy_pubkey():
    # Find a curve encoding directly, without deriving from or creating a private key.
    prime = 2**255 - 19
    d = -121665 * pow(121666, -1, prime) % prime
    for counter in range(100):
        data = hashlib.sha256(f"router-bench/no-private-key/{counter}".encode()).digest()
        y = int.from_bytes(data, "little") & (2**255 - 1)
        yy = y*y % prime
        if y >= prime or (d*yy+1) % prime == 0:
            continue
        x2 = (yy-1) * pow((d*yy+1) % prime, -1, prime) % prime
        if pow(x2,(prime-1)//2,prime) != 1:
            continue
        n = int.from_bytes(data, "big")
        out = ""
        while n:
            n, rest = divmod(n,58)
            out = ALPHABET[rest] + out
        return "1" * (len(data) - len(data.lstrip(b"\0"))) + out
    raise RuntimeError("could not find dummy curve point")


def b58decode(s):
    n = 0
    for ch in s:
        n = n * 58 + ALPHABET.index(ch)
    raw = n.to_bytes(32, "big")
    return raw


def b58encode(data):
    n = int.from_bytes(data, "big"); out = ""
    while n:
        n, rest = divmod(n, 58); out = ALPHABET[rest] + out
    return "1" * (len(data) - len(data.lstrip(b"\0"))) + out


def on_curve(key):
    prime = 2**255 - 19
    d = -121665 * pow(121666, -1, prime) % prime
    y = int.from_bytes(key, "little") & (2**255 - 1)
    if y >= prime:
        return False
    yy = y * y % prime
    x2 = (yy - 1) * pow((d * yy + 1) % prime, -1, prime) % prime
    return x2 == 0 or pow(x2, (prime - 1) // 2, prime) == 1


def ata(owner, mint, token_program="TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"):
    program = b58decode("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL")
    seeds = [b58decode(owner), b58decode(token_program), b58decode(mint)]
    for bump in range(255, -1, -1):
        h = hashlib.sha256(b"".join(seeds) + bytes([bump]) + program + b"ProgramDerivedAddress").digest()
        if not on_curve(h):
            return b58encode(h)
    raise ValueError("no PDA")


def message_stats(encoded):
    data = base64.b64decode(encoded, validate=True)
    pos = 0
    def take(n):
        nonlocal pos
        if not 0 <= n <= len(data) - pos:
            raise ValueError("short transaction")
        pos += n
        return data[pos-n:pos]
    def short():
        n = 0
        for i in range(3):
            b = take(1)[0]
            n |= (b & 127) << (7*i)
            if b < 128:
                if n > 65535:
                    raise ValueError("invalid shortvec")
                return n
        raise ValueError("invalid shortvec")
    if data and data[0] == 129:  # V1 message first, unsigned signatures last.
        _, signers, _, _ = take(4)
        mask = int.from_bytes(take(4), "little")
        if mask & ~31 or mask & 3 not in (0, 3) or signers > 12:
            raise ValueError("unsupported v1 header")
        take(32)
        instructions, static = take(2)
        take(static * 32)
        fee = int.from_bytes(take(8), "little") if mask & 3 else None
        limit = int.from_bytes(take(4), "little") if mask & 4 else None
        take(4 * ((mask & 8 != 0) + (mask & 16 != 0)))
        sizes = [(head[1], int.from_bytes(head[2:4], "little")) for head in (take(4) for _ in range(instructions))]
        take(sum(a+b for a,b in sizes))
        if any(take(signers * 64)) or pos != len(data):
            raise ValueError("signed or malformed v1")
        return {"bytes":len(data),"version":"v1","static_accounts":static,"loaded_accounts":0,
                "lookup_tables":0,"compute_limit":limit,"estimated_priority_fee_lamports":fee}
    sigs = short()
    if any(take(64*sigs)):
        raise ValueError("refusing a transaction containing a signature")
    version = take(1)[0]
    if version == 128:
        take(3)
    elif version >= 128:
        return {"bytes":len(data),"version":version & 127,"parsed":False}
    else:
        take(2)
    static = short(); take(static*32+32)
    for _ in range(short()):
        take(1); take(short()); take(short())
    lookups, loaded = 0, 0
    if version == 128:
        lookups = short()
        for _ in range(lookups):
            take(32)
            for _ in range(2):
                n = short(); loaded += n; take(n)
    if pos != len(data):
        raise ValueError("trailing bytes in transaction")
    return {"bytes":len(data),"version":"v0" if version == 128 else "legacy",
            "static_accounts":static,"loaded_accounts":loaded,"lookup_tables":lookups}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


http = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())


def request(url, body=None, headers=None):
    h = {"User-Agent":"dad-router-benchmark/0.1"} | (headers or {})
    if body is not None:
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(url, json.dumps(body).encode() if body is not None else None, h)
    try:
        with http.open(req, timeout=12) as res:
            return res.status, json.load(res)
    except urllib.error.HTTPError as e:
        try:
            return e.code, json.loads(e.read(64 * 1024))
        except ValueError:
            return e.code, {"error":"non_json"}
    except (OSError, ValueError):
        return None, {"error":"transport_or_decode"}


def rpc_url():
    rpc = os.environ.get("RPC_URL","https://solana.dad").rstrip("/")
    token = os.environ.get("RPC_TOKEN")
    return rpc + "/" + urllib.parse.quote(token,safe="") if token else rpc


def rpc_call(method, params):
    s, body = request(rpc_url(), {"jsonrpc":"2.0","id":1,"method":method,"params":params})
    return body.get("result") if s == 200 and isinstance(body, dict) else None


def holdings(owner, mint):
    """The owner's token accounts of a mint, or the owner itself for native SOL (lamports)."""
    if mint == WSOL:
        # Native lamports plus any wrapped SOL left in token accounts; the fee the
        # payer spends lands in this delta (a few thousand lamports a swap).
        r = rpc_call("getBalance", [owner, {"commitment":"confirmed"}])
        accounts, wrapped, _ = holdings(owner, WSOL + "#token")
        if not r or wrapped is None:
            return [], None, None
        return [owner] + accounts, r["value"] + wrapped, r["context"]["slot"]
    mint = mint.removesuffix("#token")
    # The swap pays the owner's associated account (classic token program here);
    # a missing one counts as zero before.
    account = ata(owner, mint)
    r = rpc_call("getMultipleAccounts", [[account], {"encoding":"jsonParsed","commitment":"confirmed"}])
    if not r:
        return [], None, None
    state = r["value"][0]
    total = int(state["data"]["parsed"]["info"]["tokenAmount"]["amount"]) if state else 0
    return [account], total, r["context"]["slot"]


def after(sim, accounts, native):
    value = ((sim or {}).get("result") or {}).get("value") or {}
    states = value.get("accounts") or []
    # An account the swap closed (temporary wrapped SOL) comes back null: it holds nothing.
    if len(states) != len(accounts) or (native and states[0] is None):
        return None
    tokens = sum(int(s["data"]["parsed"]["info"]["tokenAmount"]["amount"]) for s in states
                 if s and isinstance(s.get("data"), dict) and s["data"].get("program") in ("spl-token", "spl-token-2022"))
    return states[0]["lamports"] + tokens if native else tokens


WSOL = "So11111111111111111111111111111111111111112"


def test(router, conf, case, taker, jit, funded=False):
    headers = {}
    key = os.getenv(conf["key_env"]) if conf.get("key_env") else None
    if key:
        headers[conf.get("key_header", "x-api-key")] = key
    q = dict(inputMint=case["input"],outputMint=case["output"],amount=case["atoms"],slippageBps=50)
    if jit is not None:
        q["jitRouting"] = jit
    base = conf["url"].rstrip("/")
    start = time.monotonic()
    status, quote = request(base+"/quote?"+urllib.parse.urlencode(q),headers=headers)
    evidence = {"router":router,"case":case,"jit_requested":jit,"quote_status":status}
    if status != 200:
        return evidence | {"quote_error":quote}
    # A rate-limited API counts the quote and the build in the same bucket.
    spacing = conf.get("interval_ms", 0) if key or not conf.get("key_env") else conf.get("keyless_interval_ms", conf.get("interval_ms", 0))
    time.sleep(max(0, spacing/1000-(time.monotonic()-start)))
    params = {"quoteResponse":quote,"userPublicKey":taker} | conf.get("swap", {})
    status, build = request(base+"/swap",params,headers)
    evidence.update(quote_out=quote.get("outAmount",quote.get("amountOut")), quote_slot=quote.get("contextSlot"),
                    jit_returned=quote.get("jitRouting"), build_status=status)
    if status != 200 or not build.get("swapTransaction"):
        return evidence | {"build_error":build}
    tx = build["swapTransaction"]
    try:
        evidence.update(message_stats(tx))
    except ValueError:
        return evidence | {"error":"unparsed_or_signed_transaction"}
    evidence.setdefault("compute_limit", build.get("computeUnitLimit"))
    evidence.setdefault("estimated_priority_fee_lamports", build.get("prioritizationFeeLamports"))
    config = {"encoding":"base64","replaceRecentBlockhash":True,"sigVerify":False,"commitment":"confirmed"}
    accounts, before, before_slot = holdings(taker, case["output"]) if funded else ([], None, None)
    if accounts:
        config["accounts"] = {"addresses":accounts, "encoding":"jsonParsed"}
    # Unsigned simulation is the standard RPC dry run. No send method exists here.
    s, sim = request(rpc_url(),{"jsonrpc":"2.0","id":1,"method":"simulateTransaction","params":[tx, config]})
    evidence.update(simulation_status=s, simulation=sim,
                    simulation_taker=f"public funded address {taker} (no key, sigVerify off)" if funded else "unfunded diagnostic only")
    failed = (((sim or {}).get("result") or {}).get("value") or {}).get("err") is not None
    got = after(sim, accounts, case["output"] == WSOL) if accounts and not failed else None
    if got is not None and before is not None:
        received = got - before
        evidence.update(output_before=str(before), output_before_slot=before_slot, simulated_received=str(received),
                        simulation_slot=(((sim or {}).get("result") or {}).get("context") or {}).get("slot"))
        try:
            quoted = int(evidence["quote_out"])
            evidence["simulated_vs_quote_bps"] = 10000 * (received - quoted) / quoted
        except (TypeError, ValueError, ZeroDivisionError):
            pass
    return evidence


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("router",help="a name from the routers file")
    p.add_argument("dataset",type=Path)
    p.add_argument("case_id")
    p.add_argument("output",type=Path)
    p.add_argument("--jit",choices=["false","auto","true"],help="send jitRouting with the quote, for routers that take it")
    p.add_argument("--routers-file",type=Path,help="default: $BENCH_ROUTERS or configs/routers.json")
    p.add_argument("--taker", help="a public funded address to simulate as (never its key; nothing is signed)")
    a = p.parse_args()
    case = next(c for c in json.loads(a.dataset.read_text())["cases"] if c["id"] == a.case_id)
    conf = described(a.router,a.routers_file)
    data = json.dumps(test(a.router,conf,case,a.taker or dummy_pubkey(),a.jit,funded=bool(a.taker)))
    keys = ("YELLOWSTONE_TOKEN","RPC_TOKEN","RPC_URL") + ((conf["key_env"],) if conf.get("key_env") else ())
    for secret in filter(None,(os.getenv(k) for k in keys)):
        data = data.replace(secret,"[redacted]")
    with a.output.open("a") as f:
        f.write(data+"\n")
