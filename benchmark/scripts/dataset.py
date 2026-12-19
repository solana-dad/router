#!/usr/bin/env python3
"""Freeze independently sourced USD notionals at one on-chain mint snapshot."""
import argparse
import base64
import datetime as dt
from decimal import Decimal
from fractions import Fraction
import json
from pathlib import Path
import struct
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
DEX = "https://api.dexscreener.com"
RPC = "https://solana.dad"
SPL = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
T22 = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
WHIRLPOOL = "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc"


def fetch(url, request=None):
    body = json.dumps(request).encode() if request else None
    with urllib.request.urlopen(urllib.request.Request(url, body, {"User-Agent": "curl/8.14.1", **({"Content-Type": "application/json"} if body else {})}), timeout=25) as fp:
        return json.load(fp, parse_float=Decimal)


def mint_info(account):
    raw = base64.b64decode(account["data"][0], validate=True)
    owner = account["owner"]
    if owner not in (SPL, T22) or len(raw) < 82 or raw[45] != 1:
        raise ValueError("not an initialized SPL mint")
    extensions = []
    if len(raw) > 82:
        if owner != T22 or raw[165] != 1:
            raise ValueError("not a Token-2022 mint with extensions")
        offset = 166
        while offset + 4 <= len(raw):
            tag, size = struct.unpack_from("<HH", raw, offset)
            if tag == 0:
                break
            if offset + 4 + size > len(raw):
                raise ValueError("malformed extension length")
            extensions.append(tag)
            offset += size + 4
    return {"decimals": raw[44], "owner": owner, "extensions": extensions}


def order_key(pool):
    return (Decimal(str((pool.get("liquidity") or {}).get("usd", 0))), pool["pairAddress"])


def freeze(out):
    started = dt.datetime.now(dt.timezone.utc)
    spec = json.loads((ROOT / "datasets/universe.json").read_text())
    mints = dict(spec["mints"])
    # First in a deterministic sort of the public, live profile universe.
    profiles = fetch(DEX + "/token-profiles/latest/v1")
    listed = sorted({q["tokenAddress"] for q in profiles if q["chainId"] == "solana"})
    recent = fetch(DEX + "/tokens/v1/solana/" + ",".join(listed[:30]))
    floor = int((started - dt.timedelta(days=7)).timestamp() * 1000)
    fresh = [q for q in recent if q.get("pairCreatedAt", 0) >= floor
             and Decimal(str((q.get("liquidity") or {}).get("usd", 0))) >= 10000 and q.get("priceUsd")]
    if not fresh:
        raise ValueError("no recent, priced pool with USD liquidity >= 10000")
    newest = sorted(fresh, key=lambda q:(q["baseToken"]["address"], q["pairAddress"]))[0]
    mints["NEW"] = newest["baseToken"]["address"]
    pools = (ROOT / "configs/common-pools.txt").read_text().split()
    r = fetch(RPC, {"jsonrpc": "2.0", "id": 2929, "method": "getMultipleAccounts",
                    "params": [list(mints.values()) + pools, {"encoding": "base64", "commitment": "confirmed"}]})["result"]
    slot, accounts = r["context"]["slot"], r["value"]
    tokens = {}
    prices = fetch(DEX + "/tokens/v1/solana/" + ",".join(a for s, a in mints.items() if s != "NO_ROUTE"))
    for (symbol, addr), account in zip(mints.items(), accounts):
        info = mint_info(account)
        if symbol == "NO_ROUTE":
            tokens[symbol] = {"address": addr, **info, "price_usd": None}
            continue
        eligible = [q for q in prices + [newest] if q["baseToken"]["address"] == addr and Decimal(q.get("priceUsd", "0")) > 0]
        if eligible:
            q = max(eligible, key=order_key)
            price = Decimal(q["priceUsd"])
            source = "base_priceUsd"
        else:
            # DexScreener expresses priceNative in units of the quote mint.
            q = max((q for q in prices if q["quoteToken"]["address"] == addr
                     and Decimal(q.get("priceNative", "0")) > 0 and q.get("priceUsd")), key=order_key)
            price = Decimal(q["priceUsd"]) / Decimal(q["priceNative"])
            source = "base_priceUsd / priceNative"
        tokens[symbol] = {"address": addr, **info, "price_usd": str(price),
                          "price_pair": q["pairAddress"], "price_method": source,
                          "liquidity_usd": str(order_key(q)[0])}
    if 1 not in tokens["BERN"]["extensions"] or tokens["PYUSD"]["owner"] != T22:
        raise ValueError("Token-2022 control extensions changed")
    owners = dict(zip(pools, (a["owner"] for a in accounts[len(mints):])))
    if set(owners.values()) != {WHIRLPOOL}:
        raise ValueError(f"common pool owner changed: {owners}")
    cases = []
    for a, b, category in spec["pairs"]:
        for left, right in ((a, b), (b, a)):
            x, y = tokens[left], tokens[right]
            for usd in ([1] if category == "negative_control" else [1, 10, 100, 1000, 10000, 100000]):
                # No fictitious USD price for the negative no-route control.
                notional = Fraction(usd, 1) / Fraction(x["price_usd"]) if x["price_usd"] else Fraction(1)
                atoms = int(notional * (10 ** x["decimals"]))
                if not 0 < atoms < 2 ** 64:
                    raise ValueError(f"invalid u64 notional for {left}, {usd}: {atoms}")
                cases.append({"id": f"{left}/{right}/{usd}", "category": category, "input": x["address"],
                              "output": y["address"], "atoms": str(atoms), "usd": usd if x["price_usd"] else 0})
    snapshot = {"seed": spec["seed"], "as_of": started.isoformat(), "mint_rpc": RPC, "mint_slot": slot,
                "price_source": DEX, "recent_profile_pair": newest["pairAddress"],
                "recent_profile_pair_created_at_ms": newest["pairCreatedAt"],
                "pool_programs": owners, "mints": tokens, "cases": cases}
    out.write_text(json.dumps(snapshot, indent=2) + "\n")
    return snapshot


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    args = p.parse_args()
    data = freeze(args.output)
    print(f"slot {data['mint_slot']}: {len(data['mints'])} mints, {len(data['cases'])} cases")
