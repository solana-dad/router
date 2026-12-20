#!/usr/bin/env python3
"""Main quality-vs-speed view of one paired capture.

Regret is measured against the best valid quote of the same request group,
on the groups where every compared router returned a valid quote, so no
router is scored on pairs it refused.  Atoms are compared as integers;
bps are exact fractions until the bootstrap.
"""
import argparse, csv, json, random
from collections import Counter, defaultdict
from fractions import Fraction
from math import ceil
from pathlib import Path
from statistics import mean, median

from routerconf import local as is_local


def pct(v, q):
    s = sorted(v)
    return s[max(0, ceil(len(s) * q) - 1)] if s else None


def boot(values, stat, seed=2929, reps=2000):
    if len(values) < 20:
        return None, None
    rng = random.Random(seed); n = len(values)
    s = sorted(stat(rng.choices(values, k=n)) for _ in range(reps))
    return s[int(.025 * reps)], s[int(.975 * reps) - 1]


def load(path):
    with open(path) as f:
        return [json.loads(l) for l in f if l.endswith("\n")]


def regret_table(groups, routers):
    """Per router: regret (bps below best of the group) on groups where all routers are valid."""
    out = defaultdict(list); kept = 0
    for g in groups:
        rows = {r["router"]: r for r in g["rows"]}
        if not all(rows.get(n, {}).get("result") == "ok" for n in routers):
            continue
        outs = {n: int(rows[n]["output_atoms"]) for n in routers}
        best = max(outs.values()); kept += 1
        for n, o in outs.items():
            out[n].append(float(Fraction(10_000 * (best - o), best)))
    return kept, out


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("raw", type=Path); p.add_argument("out", type=Path)
    p.add_argument("--title", default="Paired quotes")
    a = p.parse_args()
    groups = load(a.raw)
    # Daddy first, then the plan's targets in their order; local means a 127.0.0.1 URL.
    targets = json.loads(a.raw.with_suffix(".meta.json").read_text())["plan"]["targets"]
    order = sorted((t["router"] for t in targets), key=lambda n: n != "dad")
    LOCAL = {t["router"] for t in targets if is_local(t.get("url", ""))}
    present = [n for n in order if any(r["router"] == n for g in groups for r in g["rows"])]
    a.out.mkdir(parents=True, exist_ok=True)
    lat = {n: [r["latency_us"] / 1000 for g in groups for r in g["rows"] if r["router"] == n and r["result"] == "ok"] for n in present}
    valid = {n: Counter(r["result"] for g in groups for r in g["rows"] if r["router"] == n) for n in present}
    kept, reg = regret_table(groups, present)
    local_routers = [n for n in present if n in LOCAL]
    kept_l, reg_l = regret_table(groups, local_routers)
    pair = {}
    for n in present:
        d = []
        for g in groups:
            rows = {r["router"]: r for r in g["rows"]}
            if n != "dad" and rows.get(n, {}).get("result") == "ok" and rows.get("dad", {}).get("result") == "ok":
                d.append(float(Fraction(10_000 * (int(rows[n]["output_atoms"]) - int(rows["dad"]["output_atoms"])), int(rows["dad"]["output_atoms"]))))
        pair[n] = d
    rows = []
    for n in present:
        total = sum(valid[n].values()); ok = valid[n]["ok"]
        r = reg[n]; lo, hi = boot(r, mean)
        d = pair[n]; dlo, dhi = boot(d, mean) if d else (None, None)
        rows.append({"router": n, "groups": total, "valid": ok, "valid_pct": 100 * ok / total if total else None,
                     "latency_p50_ms": pct(lat[n], .5), "latency_p90_ms": pct(lat[n], .9),
                     "latency_p99_ms": pct(lat[n], .99) if len(lat[n]) >= 1000 else None,
                     "allvalid_groups": kept, "regret_mean_bps": mean(r) if r else None, "regret_ci_low": lo, "regret_ci_high": hi,
                     "regret_median_bps": median(r) if r else None, "regret_p90_bps": pct(r, .9),
                     "best_or_tied_pct": 100 * sum(x == 0 for x in r) / len(r) if r else None,
                     "vs_dad_n": len(d), "vs_dad_mean_bps": mean(d) if d else None, "vs_dad_ci_low": dlo, "vs_dad_ci_high": dhi,
                     "vs_dad_median_bps": median(d) if d else None,
                     "vs_dad_win": sum(x > 0 for x in d), "vs_dad_tie": sum(x == 0 for x in d), "vs_dad_loss": sum(x < 0 for x in d),
                     "local_groups": kept_l, "local_regret_mean_bps": mean(reg_l[n]) if n in reg_l and reg_l[n] else None})
    with open(a.out / "quality-speed.csv", "w") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0])); w.writeheader(); w.writerows(rows)
    import matplotlib; matplotlib.use("Agg")
    from matplotlib import pyplot as plt
    palette = plt.rcParams["axes.prop_cycle"].by_key()["color"]
    colors = {n: palette[i % len(palette)] for i, n in enumerate(present)}
    fig, (ax, bx) = plt.subplots(1, 2, figsize=(13, 5.2), gridspec_kw={"width_ratios": [1.6, 1]})
    for r in rows:
        n = r["router"]; x = r["latency_p50_ms"]; y = r["regret_mean_bps"]
        if x is None or y is None: continue
        err = [[y - r["regret_ci_low"]], [r["regret_ci_high"] - y]] if r["regret_ci_low"] is not None else None
        ax.errorbar(x, y, yerr=err, fmt="o" if n in LOCAL else "s", ms=9, capsize=4, color=colors[n],
                    label=f'{n}{" (local)" if n in LOCAL else " (hosted, via Internet)"}: {r["valid_pct"]:.0f}% valid')
        ax.annotate(n, (x, y), textcoords="offset points", xytext=(7, 6), fontsize=9)
    ax.set_xscale("log"); ax.invert_yaxis()
    ax.set_xlabel("Client-measured p50 latency, ms (log scale). Local = 127.0.0.1, hosted = benchmark host→provider")
    ax.set_ylabel(f"Mean regret vs the group's best quote, bps (higher = better)\n{kept} groups where all {len(present)} answered")
    ax.axhline(0, color="0.6", lw=1); ax.grid(alpha=.25, which="both"); ax.legend(fontsize=8, loc="lower right")
    ax.set_title("Price quality vs speed (95% CI: bootstrap over groups)")
    names = [r["router"] for r in rows]
    bars = bx.barh(names, [r["valid_pct"] for r in rows], color=[colors[n] for n in names])
    bx.bar_label(bars, labels=[f'{r["valid"]}/{r["groups"]}' for r in rows], padding=3, fontsize=8)
    bx.set(xlim=(0, 115), xlabel="Valid quotes over all requested groups (%)", title="Coverage (refusals and errors count)")
    bx.invert_yaxis()
    fig.suptitle(a.title); fig.tight_layout(); fig.savefig(a.out / "quality-vs-speed.png", dpi=150); plt.close(fig)
    # Distribution of per-group delta vs Daddy.
    fig, ax = plt.subplots(figsize=(9, 4.6))
    for n in present:
        if n == "dad" or not pair[n]: continue
        s = sorted(max(-50, min(50, x)) for x in pair[n])
        ax.plot(s, [i / len(s) for i in range(1, len(s) + 1)], label=f"{n} (n={len(s)})", color=colors[n])
    ax.axvline(0, color="0.6", lw=1); ax.set(xlabel="Output vs Daddy in the same group, bps (clipped at ±50)", ylabel="Cumulative share of groups",
                                            title="Per-group output difference vs Daddy (right of 0 = better than Daddy)")
    ax.grid(alpha=.25); ax.legend(fontsize=8); fig.tight_layout(); fig.savefig(a.out / "delta-vs-dad-cdf.png", dpi=150); plt.close(fig)
    # Coverage by category.
    cats = sorted({g["case"]["category"] for g in groups})
    fig, ax = plt.subplots(figsize=(12, 4.8)); w = .8 / len(present)
    for i, n in enumerate(present):
        vals = []
        for c in cats:
            rs = [r for g in groups if g["case"]["category"] == c for r in g["rows"] if r["router"] == n]
            vals.append(100 * sum(r["result"] == "ok" for r in rs) / len(rs) if rs else 0)
        ax.bar([j + i * w for j in range(len(cats))], vals, w, label=n, color=colors[n])
    ax.set_xticks([j + .4 - w / 2 for j in range(len(cats))], cats, rotation=30, ha="right")
    ax.set(ylabel="Valid quotes (%)", title="Coverage by token category"); ax.legend(fontsize=8, ncol=5)
    fig.tight_layout(); fig.savefig(a.out / "coverage-by-category.png", dpi=150); plt.close(fig)
    for r in rows:
        print({k: (round(v, 3) if isinstance(v, float) else v) for k, v in r.items()})


if __name__ == "__main__":
    main()
