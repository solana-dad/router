#!/usr/bin/env python3
"""Write a run manifest; repeat with a distinct name for each measured replica."""
import argparse
import json
from pathlib import Path

from routerconf import ROOT, common_values, fill, routers as described

KEYS = ("key_env", "key_header", "interval_ms", "keyless_interval_ms")


def plan(name, mode, names, count, rps=0, concurrency=32, common=False, routers_file=None):
    found = described(routers_file)
    pools = (ROOT / "configs/common-pools.txt").read_text().split() if common else []
    targets = []
    for n in names:
        if n not in found:
            raise SystemExit(f"unknown router {n!r}; {', '.join(found)} are described")
        r = found[n]
        filters = {}
        if common:
            if "common_filters" not in r:
                raise SystemExit(f"{n}: the common run needs its common_filters (one direct hop on the common pool)")
            filters = fill(r["common_filters"], common_values())
        targets.append({"router": n, "url": r["url"], "version": r["version"], "filters": filters}
                       | {k: r[k] for k in KEYS if k in r})
    return {"name":name,"mode":mode,"targets":targets,"count":count,"rps":rps,
            "concurrency":concurrency,"timeout_ms":3500,"warmup": 0 if mode == "paired" else 32,"allowed_pools":pools}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    p.add_argument("name")
    p.add_argument("mode", choices=["paired", "open", "closed"])
    p.add_argument("routers", help="comma-separated names from the routers file")
    p.add_argument("count", type=int)
    p.add_argument("--rps", type=int, default=0)
    p.add_argument("--concurrency", type=int, default=32)
    p.add_argument("--common", action="store_true")
    p.add_argument("--routers-file", type=Path, help="default: $BENCH_ROUTERS or configs/routers.json")
    a = p.parse_args()
    a.output.write_text(json.dumps(plan(a.name,a.mode,a.routers.split(","),a.count,a.rps,a.concurrency,a.common,a.routers_file),indent=2)+"\n")
