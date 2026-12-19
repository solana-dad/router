#!/usr/bin/env python3
"""Write a run manifest; repeat with a distinct name for each measured replica."""
import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DAD = "96aad60c5ec182f0bd30e380d4837c9ec2d2c992"


def plan(name, mode, routers, count, rps=0, concurrency=32, common=False):
    targets = []
    pools = (ROOT / "configs/common-pools.txt").read_text().split() if common else []
    versions = {"dad":DAD, "raptor":"1.0.2", "raptor_hosted":"hosted/unknown", "jupiter":"Metis hosted /swap/v1/quote"}
    for router in routers:
        filters = {}
        if common and router == "dad":
            filters = {"maxHops":"1", "onlyDirectRoutes":"true", "includeDex":"Orca Whirlpool", "allowSplit":"false"}
        if common and router == "raptor":
            filters = {"maxHops":"1", "onlyDirectRoutes":"true", "dexes":"whirlpool", "pools":",".join(pools), "jitRouting":"false"}
        if common and router not in ("dad", "raptor"):
            raise ValueError("common requires the configured local routers")
        targets.append({"router":router, "version":versions[router], "filters":filters})
    return {"name":name,"mode":mode,"targets":targets,"count":count,"rps":rps,
            "concurrency":concurrency,"timeout_ms":3500,"warmup": 0 if mode == "paired" else 32,"allowed_pools":pools}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    p.add_argument("name")
    p.add_argument("mode", choices=["paired", "open", "closed"])
    p.add_argument("routers", help="comma-separated adapter names")
    p.add_argument("count", type=int)
    p.add_argument("--rps", type=int, default=0)
    p.add_argument("--concurrency", type=int, default=32)
    p.add_argument("--common", action="store_true")
    a = p.parse_args()
    a.output.write_text(json.dumps(plan(a.name,a.mode,a.routers.split(","),a.count,a.rps,a.concurrency,a.common),indent=2)+"\n")
