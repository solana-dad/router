#!/usr/bin/env python3
"""Append local /proc and cgroup samples; pass the actual server PID, not bwrap."""
import argparse
import json
from pathlib import Path
import time


def counters(path, keys):
    out = {}
    for line in path.read_text().splitlines():
        name, _, value = line.replace(":", " ", 1).partition(" ")
        if name in keys:
            out[name] = int(value.split()[0])
    return out


def collect(pid):
    p = Path("/proc") / str(pid)
    stat = (p/"stat").read_text().rsplit(")", 1)[1].split()
    cg = Path("/sys/fs/cgroup" + (p/"cgroup").read_text().split("::",1)[1].strip())
    row = {"unix_ns":time.time_ns(), "pid":pid, "start_ticks":int(stat[19]), "user_ticks":int(stat[11]),
           "sys_ticks":int(stat[12]), "minor_faults":int(stat[7]), "major_faults":int(stat[9]),
           "status":counters(p/"status",{"VmRSS","VmHWM","VmSwap","voluntary_ctxt_switches","nonvoluntary_ctxt_switches","Threads"}),
           "io":counters(p/"io",{"read_bytes","write_bytes","rchar","wchar","syscr","syscw"})}
    for name in ("memory.current","memory.peak","memory.events","cpu.stat","io.stat","memory.pressure"):
        f = cg/name
        if f.is_file(): row[name] = f.read_text().strip()
    row["netdev"] = (p/"net/dev").read_text().strip()  # namespace-wide, not per PID
    return row


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("pid", type=int)
    p.add_argument("out", type=Path)
    p.add_argument("--interval", type=float, default=1)
    a = p.parse_args()
    with a.out.open("a", buffering=1) as f:
        while True:
            try:
                sample = collect(a.pid)
            except FileNotFoundError:
                break
            print(json.dumps(sample,separators=(",",":")),file=f)
            time.sleep(a.interval)
