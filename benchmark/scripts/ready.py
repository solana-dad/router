#!/usr/bin/env python3
"""Poll a local router until readiness, index completion and valid quotes agree."""
import argparse
import json
from pathlib import Path
import time
import urllib.error
import urllib.parse
import urllib.request

from routerconf import common_values, fill, router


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
    p.add_argument("router",help="a local router from the routers file")
    p.add_argument("startup_log",type=Path)
    p.add_argument("out",type=Path)
    p.add_argument("--seconds",type=int,default=300)
    p.add_argument("--routers-file",type=Path,help="default: $BENCH_ROUTERS or configs/routers.json")
    a = p.parse_args()
    conf = router(a.router,a.routers_file)
    root = Path(__file__).resolve().parents[1]
    dataset = json.loads((root/"datasets/common.json").read_text())
    case = next(c for c in dataset["cases"] if c["id"] == "SOL/USDC/10")
    query = dict(inputMint=case["input"],outputMint=case["output"],amount=case["atoms"],slippageBps=50)
    # ready_filters: a known direct pool to prove feed/index readiness, not a promise
    # that an unrestricted search meets its quote deadline.
    query.update(fill(conf.get("ready_filters",{}),common_values()))
    marker = conf.get("ready_log")
    base = conf["url"].rstrip("/")
    deadline = time.monotonic() + a.seconds
    streak = 0
    slots = set()
    with a.out.open("a",buffering=1) as f:
        while time.monotonic() < deadline:
            ready = get(base+"/ready")
            sync = marker is None or (a.startup_log.exists() and marker in a.startup_log.read_text(errors="replace"))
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
