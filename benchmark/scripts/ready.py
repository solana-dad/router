#!/usr/bin/env python3
"""Poll a local router until readiness, index completion and valid quotes agree."""
import argparse
import json
from pathlib import Path
import time
import urllib.error
import urllib.parse
import urllib.request

PORT = {"dad":4700,"raptor":8080}


def get(url):
    start = time.monotonic_ns()
    try:
        with urllib.request.urlopen(url,timeout=5) as r:
            status, body = r.status, json.load(r)
    except urllib.error.HTTPError as e:
        status = e.code
        try:
            body = json.load(e)
        except ValueError:
            body = {}
    except (OSError,ValueError):
        status,body = 0,{}
    return {"status":status,"body":body,"latency_us":(time.monotonic_ns()-start)//1000}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("router",choices=PORT)
    p.add_argument("startup_log",type=Path)
    p.add_argument("out",type=Path)
    p.add_argument("--seconds",type=int,default=300)
    p.add_argument("--common",action="store_true")
    a = p.parse_args()
    root = Path(__file__).resolve().parents[1]
    dataset = json.loads((root/"datasets/common.json").read_text())
    case = next(c for c in dataset["cases"] if c["id"] == "SOL/USDC/10")
    query = dict(inputMint=case["input"],outputMint=case["output"],amount=case["atoms"],slippageBps=50)
    if a.router == "raptor":
        # Calibration is a known direct pool to prove feed/index readiness,
        # not a promise that an unrestricted search meets its quote deadline.
        query.update(pools=",".join(dataset["pool_programs"]),jitRouting="false",onlyDirectRoutes="true",maxHops=1)
    base = f"http://127.0.0.1:{PORT[a.router]}"
    deadline = time.monotonic() + a.seconds
    streak = 0
    slots = set()
    with a.out.open("a",buffering=1) as f:
        while time.monotonic() < deadline:
            ready = get(base+"/ready")
            sync = "Sync complete:" in a.startup_log.read_text(errors="replace") if a.router == "raptor" and a.startup_log.exists() else a.router == "dad"
            q = get(base+"/quote?"+urllib.parse.urlencode(query))
            b = q["body"]
            small = {k:b[k] for k in ("contextSlot","amountOut","outAmount","reason","code","error") if k in b}
            valid = ready["status"] == 200 and ready["body"].get("ready") is True and sync and q["status"] == 200 and bool(b.get("amountOut",b.get("outAmount")))
            streak = streak+1 if valid else 0
            if not valid:
                slots.clear()
            elif b.get("contextSlot"):
                slots.add(b["contextSlot"])
            print(json.dumps({"unix_ns":time.time_ns(),"router":a.router,"ready":ready,"valid":valid,
                              "index_sync":sync,"quote_status":q["status"],"quote":small}),file=f)
            if streak >= 3 and len(slots) >= 2:
                break
            time.sleep(2)
        else:
            raise SystemExit("readiness/index/advancing-slot probe did not pass; retain diagnostics, do not measure throughput")
