#!/usr/bin/env python3
"""The routers under test, as the user describes them in configs/routers.json (see routers.example.json)."""
import json
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def routers(path=None):
    path = Path(path or os.environ.get("BENCH_ROUTERS") or ROOT / "configs/routers.json")
    if not path.is_file():
        raise SystemExit(f"{path}: describe the routers to compare (copy configs/routers.example.json)")
    found = json.loads(path.read_text())["routers"]
    return {name: r for name, r in found.items() if not name.startswith("_")}


def router(name, path=None):
    found = routers(path)
    if name not in found:
        raise SystemExit(f"unknown router {name!r}; {', '.join(found)} are described")
    return found[name]


def fill(value, values):
    """`{placeholder}`s in a configured string, list or map."""
    if isinstance(value, str):
        for k, v in values.items():
            value = value.replace("{" + k + "}", str(v))
        return value
    if isinstance(value, list):
        return [fill(v, values) for v in value]
    if isinstance(value, dict):
        return {k: fill(v, values) for k, v in value.items() if not k.startswith("_")}
    return value


def common_values():
    return {"common_pools": ",".join((ROOT / "configs/common-pools.txt").read_text().split()),
            "common_mints": ",".join((ROOT / "configs/common-mints.txt").read_text().split())}


def local(url):
    from urllib.parse import urlsplit
    host = urlsplit(url).hostname or ""
    return host in ("localhost", "::1") or host.startswith("127.")
