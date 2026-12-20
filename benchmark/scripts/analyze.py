#!/usr/bin/env python3
"""Summarize paired samples and load replicas without pooling unlike scenarios."""
import argparse
from bisect import bisect_right
from collections import Counter, defaultdict
import csv
from fractions import Fraction
import json
import os
from math import ceil
from pathlib import Path
import random
import re
from statistics import median

from routerconf import local as is_local


def pct(values, q):
    s = sorted(values)
    return s[max(0, ceil(len(s) * q) - 1)] if s else None


def bps(candidate, baseline):
    return Fraction(10_000 * (candidate - baseline), baseline)


def interval(cluster, seed=2929, repetitions=1000):
    """Resample complete request groups; rows within a group are never independent."""
    if len(cluster) < 20:
        return None, None
    rng = random.Random(seed)
    # Atom comparisons and delta division above this layer remain exact.
    cluster = [float(x) for x in cluster]
    n = len(cluster)
    samples = [median(rng.choices(cluster, k=n)) for _ in range(repetitions)]
    return pct(samples, 0.025), pct(samples, 0.975)


def avg(values):
    return sum(values) / len(values) if values else None


def read_run(path):
    meta = json.loads(path.with_suffix(".meta.json").read_text())
    with path.open() as f:
        groups = [json.loads(line) for line in f if line.endswith("\n")]
    return meta["plan"], groups


def route_stats(row):
    edges = defaultdict(list)
    sol = row["response"]
    for step in sol.get("routePlan", []):
        leg = step.get("swapInfo", step)
        if leg.get("inputMint") and leg.get("outputMint"):
            edges[leg["inputMint"]].append(leg["outputMint"])
    if not edges or not sol.get("inputMint"):
        return None, None
    target = sol.get("outputMint")
    def depth(mint, seen):
        if mint == target:
            return 0
        if mint in seen:
            return -100
        return max((1 + depth(out, seen | {mint}) for out in set(edges[mint])), default=-100)
    n = depth(sol["inputMint"], set())
    return (n if n > 0 else None), any(len(children) > 1 for children in edges.values())


def slices(groups):
    yield "all", groups
    for key in ("category", "usd"):
        by_key = defaultdict(list)
        for g in groups:
            by_key[g["case"][key]].append(g)
        for value, gs in by_key.items():
            yield f"{key}={value}", gs
    by_pair = defaultdict(list)
    for g in groups:
        by_pair[g["case"]["id"].rsplit("/", 1)[0]].append(g)
    for value, gs in sorted(by_pair.items()):
        yield f"pair={value}", gs


def resource_stats(path, start, end):
    if not path or not path.is_file() or end <= start:
        return {}
    with path.open() as f:
        samples = [json.loads(l) for l in f]
    valid = [s for s in samples if start <= s["unix_ns"] <= end]
    if len(valid) < 2 or len({(s["pid"],s["start_ticks"]) for s in valid}) != 1:
        return {}
    first,last = valid[0],valid[-1]
    elapsed = (last["unix_ns"]-first["unix_ns"])/1e9
    if elapsed <= 0:
        return {}
    changes = {key:last[key]-first[key] for key in ("user_ticks","sys_ticks","minor_faults","major_faults")}
    tick = os.sysconf("SC_CLK_TCK")
    cpu_s = (changes["user_ticks"]+changes["sys_ticks"])/tick
    def cpu_rate(a,b):
        dt = (b["unix_ns"] - a["unix_ns"]) / 1e9
        d = (b["user_ticks"] + b["sys_ticks"]) - (a["user_ticks"] + a["sys_ticks"])
        return d / (tick*dt) if dt > 0 else 0
    return {"resource_window_s":elapsed,"cpu_seconds":cpu_s,"cpu_cores_mean":cpu_s/elapsed,
            "cpu_cores_peak_sampled":max(cpu_rate(a,b) for a,b in zip(valid,valid[1:])),
            "rss_mean_sampled_kib":avg([s["status"].get("VmRSS",0) for s in valid]),
            "voluntary_cs":last["status"].get("voluntary_ctxt_switches",0)-first["status"].get("voluntary_ctxt_switches",0),
            "nonvoluntary_cs":last["status"].get("nonvoluntary_ctxt_switches",0)-first["status"].get("nonvoluntary_ctxt_switches",0),
            "rss_peak_sampled_kib":max(s["status"].get("VmRSS",0) for s in valid),
            "minor_faults":changes["minor_faults"],"major_faults":changes["major_faults"],
            "disk_read_bytes":last["io"].get("read_bytes",0)-first["io"].get("read_bytes",0),
            "disk_write_bytes":last["io"].get("write_bytes",0)-first["io"].get("write_bytes",0)}


def timing_total(s):
    if not s:
        return None
    t = re.search(r"(?:^|,)\s*total\s*;\s*dur=([0-9]+(?:\.[0-9]+)?)", s)
    return float(t.group(1)) if t else None


def slot_gaps(rows, tips):
    if not tips:
        return []
    keys, values = tips
    out = []
    for r in rows:
        tt = r["received_unix_ns"]
        if r["slot"] is None or tt is None:
            continue
        i = bisect_right(keys, tt) - 1
        if i >= 0 and tt - keys[i] < 15_000_000_000:
            out.append(values[i] - r["slot"])
    return out


def run_rows(plan, groups, boot, baseline="dad", sample_dir=None, tips=None):
    local = {t["router"] for t in plan["targets"] if is_local(t.get("url", ""))}
    for label, sample in slices(groups) if plan["mode"] == "paired" else [("all", groups)]:
        all_rows = defaultdict(list)
        comparisons = defaultdict(Counter)
        deltas, regrets, dispatch, distance = [defaultdict(list) for _ in range(4)]
        for g in sample:
            rows = {r["router"]:r for r in g["rows"]}
            valid = {name:int(r["output_atoms"]) for name, r in rows.items() if r["result"] == "ok"}
            for name, r in rows.items():
                all_rows[name].append(r)
                base = rows.get(baseline)
                if base and base["sent_unix_ns"] and r["sent_unix_ns"]:
                    dispatch[name].append(abs(base["sent_unix_ns"] - r["sent_unix_ns"]) / 1000)
                if base and base["slot"] and r["slot"]:
                    distance[name].append(abs(base["slot"] - r["slot"]))
                if name in valid:
                    regrets[name].append(-bps(valid[name], max(valid.values())))
                if baseline not in rows:
                    continue
                if baseline in valid and name in valid:
                    delta = bps(valid[name],valid[baseline]); deltas[name].append(delta)
                    comparisons[name]["win" if delta > 0 else "loss" if delta < 0 else "tie"] += 1
                elif name in valid:
                    comparisons[name]["candidate_only"] += 1
                elif baseline in valid:
                    comparisons[name]["baseline_only"] += 1
                else:
                    comparisons[name]["neither_valid"] += 1
        for name, rows in all_rows.items():
            tally = Counter(x["result"] for x in rows)
            success = [r for r in rows if r["result"] == "ok"]
            times = [r["latency_us"] for r in success]
            completion = [r["scheduled_to_complete_us"] for r in rows]
            queue = [r["queue_us"] for r in rows]
            timespan = [r["sent_unix_ns"] - 1000*r["queue_us"] for r in rows if r["sent_unix_ns"]]
            end = max((r["received_unix_ns"] for r in rows if r["received_unix_ns"]), default=0)
            duration = (end - min(timespan)) / 1e9 if timespan else 0
            # Open-loop denominator includes scheduled final arrivals even if all were dropped.
            if plan["mode"] == "open":
                duration = max(duration, len(rows) / plan["rps"])
            shapes = [route_stats(r) for r in success]
            lag = [r["slot"] - slot for r in success if r["slot"] is not None
                   for step in r["response"].get("routePlan", [])
                   if (slot:=step.get("swapInfo", step).get("stateSlot")) is not None]
            chain_gaps = slot_gaps(success, tips)
            server_ms = [s for q in success if (s:=timing_total(q["server_timing"])) is not None]
            status_counts = Counter(str(q["status"]) for q in rows)
            r = {"experiment":plan["name"],"mode":plan["mode"],"slice":label,"router":name,"local":name in local,
                 "count":len(rows),"ok":len(success),"status_counts":json.dumps(tally, sort_keys=True),
                 "http_counts":json.dumps(status_counts, sort_keys=True),
                 "no_route":tally["no_route"],"errors":len(rows)-len(success)-tally["no_route"]-tally["declined"],
                 "valid_rate":len(success)/len(rows),"unique_pools":len({pool for s in success for pool in s["pools"]}),
                 "pair_baseline":baseline,"pair_valid":len(deltas[name]),"target_rps":plan["rps"] or None,
                 "duration_s":duration or None,"successful_rps":len(success)/duration if duration else None,
                 "server_total_ms_p50":pct(server_ms,.5),"server_total_ms_p99":pct(server_ms,.99) if len(server_ms)>=1000 else None,
                 "queue_p99_us":pct(queue,.99),"completion_p99_us":pct(completion,.99),
                 "dispatch_gap_p99_us":pct(dispatch[name],.99),"slot_gap_p99":pct(distance[name],.99),
                 "regret_median_bps":float(median(regrets[name])) if regrets[name] else None,
                 "hop_median":pct([h for h,_ in shapes if h is not None],.5),
                 "route_split_count":sum(s is True for _,s in shapes),
                 "quote_to_pool_state_slots_p99":pct(lag,.99), "chain_prior_tip_slot_gap_n":len(chain_gaps),
                 "chain_prior_tip_slot_gap_p50":pct(chain_gaps,.5), "chain_prior_tip_slot_gap_p99":pct(chain_gaps,.99)}
            for q,n,minimum in [(.5,"50",1),(.9,"90",100),(.95,"95",200),(.99,"99",1000),(.999,"999",10000),(1,"max",1)]:
                r[f"latency_{n}_us"] = pct(times,q) if len(times) >= minimum else None
            if sample_dir and plan["mode"] != "paired" and timespan:
                r.update(resource_stats(sample_dir/(plan["name"]+".proc.jsonl"),min(timespan),end))
                if "cpu_seconds" in r:
                    s_path = sample_dir/(plan["name"]+".proc.jsonl")
                    # No fractional quote interpolation: use the same bracket
                    # used to difference the /proc CPU counters.
                    with s_path.open() as f:
                        times = [s["unix_ns"] for l in f if min(timespan) <= (s:=json.loads(l))["unix_ns"] <= end]
                    n = sum(times[0] <= q["sent_unix_ns"] and q["received_unix_ns"] <= times[-1] for q in success)
                    r["cpu_us_per_completed_quote"] = r["cpu_seconds"]*1e6/n if n else None
            c = comparisons[name]
            r.update({k:c[k] for k in ("win","loss","tie","candidate_only","baseline_only","neither_valid")})
            r["win_rate_when_both_valid"] = c["win"] / len(deltas[name]) if deltas[name] else None
            if deltas[name]:
                ci = interval(deltas[name], repetitions=boot) if boot else (None,None)
                r.update(delta_median_bps=float(median(deltas[name])),
                         delta_low_bps=float(ci[0]) if ci[0] is not None else None,
                         delta_high_bps=float(ci[1]) if ci[1] is not None else None)
            yield r


def chart(rows, out):
    import matplotlib
    matplotlib.use("Agg")
    from matplotlib import pyplot as plt
    out.mkdir(parents=True, exist_ok=True)
    paired = [r for r in rows if r["slice"] == "all" and r["mode"] == "paired" and r["pair_valid"]]
    for exp in sorted({r["experiment"] for r in paired}):
        rs = [r for r in paired if r["experiment"] == exp]
        baseline = rs[0]["pair_baseline"]
        local = [r for r in rs if r["local"]]
        hosted = [r for r in rs if r not in local]
        panels = [("Local HTTP",local), ("Hosted HTTP (includes WAN)",hosted)] if hosted and local else [("Matched quote sample",rs)]
        fig, axes = plt.subplots(1,len(panels),figsize=(5.4*len(panels),4.6),sharey=True,squeeze=False)
        for p,(title,points) in enumerate(panels):
            ax=axes[0][p]
            ax.set_title(title)
            if p==0: ax.set_ylabel(f"Median matched output vs {baseline} (bps)")
            for j,r in enumerate(points):
                x, y = r["latency_50_us"]/1000, r["delta_median_bps"]
                lo, hi = (r.get(k) for k in ("delta_low_bps", "delta_high_bps"))
                ax.errorbar(x,y,yerr=[[max(0,y-lo)],[max(0,hi-y)]] if lo is not None else None,fmt="o",label=f'{r["router"]} ({r["pair_valid"]} matched, {r["valid_rate"]:.0%} valid)')
            ax.axhline(0,color="0.7",lw=1)
            ax.set_xscale("log")
            ax.set_xlabel("Client p50 end-to-end (ms; log scale)")
            ax.grid(axis="x",which="both",alpha=.2)
            ax.legend(loc="best",fontsize=8)
        fig.suptitle(f"{exp}: output vs client latency")
        fig.tight_layout(); fig.savefig(out/f"{exp}-quality-speed.png",dpi=150); plt.close(fig)
        fig, ax = plt.subplots(figsize=(7,3.8))
        full = [r for r in rows if r["experiment"] == exp and r["slice"] == "all"]
        counts = [100*r["valid_rate"] for r in full]
        bars = ax.barh([r["router"] for r in full], counts)
        ax.bar_label(bars,labels=[f'{r["ok"]}/{r["count"]}' for r in full],padding=4)
        ax.set(xlim=(0,114), xlabel="Valid full-input quotes (%)", title=f"{exp}: availability")
        fig.tight_layout(); fig.savefig(out/f"{exp}-coverage.png",dpi=150); plt.close(fig)
    load = [r for r in rows if r["slice"] == "all" and r["mode"] == "open" and r["target_rps"]]
    for metric, file, ylabel in [("latency_99_us","latency","Successful quote p99 (µs)"), ("successful_rps","throughput","Successful quotes/s"), ("rss_peak_sampled_kib","memory","Peak sampled router RSS (KiB)")]:
        fig, ax = plt.subplots()
        for router in sorted({r["router"] for r in load}):
            pts = [(r["target_rps"],r[metric]) for r in load if r["router"] == router and r.get(metric) is not None]
            if pts:
                ax.scatter(*zip(*pts),label=router)
        if ax.has_data():
            ax.set(xscale="log", xlabel="Offered requests/s", ylabel=ylabel)
            ax.legend(); fig.tight_layout(); fig.savefig(out/(file+".png"),dpi=150)
        plt.close(fig)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("inputs", nargs="+", type=Path)
    p.add_argument("--summary", required=True, type=Path)
    p.add_argument("--charts", type=Path)
    p.add_argument("--baseline", default="dad")
    p.add_argument("--bootstrap", type=int, default=1000)
    p.add_argument("--tip", type=Path, help="processed-slot samples from scripts/tip.py")
    p.add_argument("--samples", type=Path, help="directory of EXPERIMENT.proc.jsonl files")
    a = p.parse_args()
    tips = None
    if a.tip:
        records = [json.loads(l) for l in a.tip.read_text().splitlines()]
        items = sorted((t["received_unix_ns"], t["slot"]) for t in records if isinstance(t.get("slot"),int))
        if items:
            tips = tuple(zip(*items))
    rows = [r for path in a.inputs for r in run_rows(*read_run(path),boot=a.bootstrap,baseline=a.baseline,sample_dir=a.samples,tips=tips)]
    a.summary.parent.mkdir(parents=True,exist_ok=True)
    with a.summary.open("w") as f:
        w = csv.DictWriter(f, fieldnames=list(dict.fromkeys(k for r in rows for k in r)))
        w.writeheader(); w.writerows(rows)
    if a.charts:
        chart(rows,a.charts)


if __name__ == "__main__":
    main()
