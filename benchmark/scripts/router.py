#!/usr/bin/env python3
"""Launch one foreground router. Keep secrets out of argv and out of recorded logs."""
import argparse
import ctypes
import os
from pathlib import Path
import resource
import signal
import subprocess
import sys
import time
from urllib.parse import quote, urlsplit

ROOT = Path(__file__).resolve().parents[1]

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("router", choices=["dad", "raptor"])
    p.add_argument("binary", type=Path)
    p.add_argument("work", type=Path)
    p.add_argument("scenario", choices=["light", "common", "unrestricted"])
    p.add_argument("--budget-gib", type=int)
    p.add_argument("--raptor-dexes", help="explicit compatible venue list when the provider rejects the full subscription")
    p.add_argument("--workers", type=int, default=min(4, len(os.sched_getaffinity(0))))
    p.add_argument("--rpc-rps", type=int, help="override RPC_RPS for this router (e.g. when it runs alone on the key)")
    a = p.parse_args()
    if os.getuid() == 0:
        p.error("run as an unprivileged user")
    if a.scenario == "light" and a.router == "raptor":
        p.error("Raptor low-memory is not Daddy light; use common or unrestricted")
    env = {"PATH": "/usr/bin:/bin", "RUST_LOG": "info", "LANG": "C.UTF-8"}
    rpc = os.environ.get("RPC_URL", "https://rpc.solana.dad").rstrip("/")
    endpoint = os.environ.get("YELLOWSTONE_ENDPOINT", "https://grpc.solana.dad")
    token = os.environ.get("YELLOWSTONE_TOKEN", "")
    rpc_token = os.environ.get("RPC_TOKEN", "")
    rps = str(a.rpc_rps or int(os.environ.get("RPC_RPS", "10")))
    if not endpoint.startswith(("http://", "https://")):
        endpoint = "https://" + endpoint
    for url in (rpc, endpoint):
        parts = urlsplit(url)
        if parts.scheme != "https" or parts.username or parts.fragment:
            p.error("use HTTPS endpoints without embedded userinfo")
    if rpc_token and urlsplit(rpc).query:
        p.error("RPC_TOKEN uses path authentication; set full RPC_URL for query authentication")
    work, binary = a.work.resolve(), a.binary.resolve(strict=True)
    work.mkdir(parents=True, exist_ok=True)
    if a.router == "dad":
        cmd = [binary]
        env.update(DAD_ROUTER_SETTINGS=str(ROOT / "configs" / (a.scenario + ".conf")),
                   DAD_ROUTER_LISTEN_API="127.0.0.1:4700", DAD_ROUTER_LISTEN_METRICS="127.0.0.1:9104",
                   DAD_ROUTER_STATE_DIR=str(work / "state"), DAD_ROUTER_RPC_URL=rpc,
                   DAD_ROUTER_FEED_URL=endpoint, DAD_ROUTER_RPC_CALLS_PER_SECOND=rps)
        if token:
            env["DAD_ROUTER_FEED_TOKEN"] = token
        if rpc_token:
            env["DAD_ROUTER_RPC_TOKEN"] = rpc_token
        if a.budget_gib:
            env["DAD_ROUTER_MEMORY_MAX_GB"] = str(a.budget_gib)
        if "DAD_ROUTER_FEED_TRANSACTIONS" in os.environ:
            env["DAD_ROUTER_FEED_TRANSACTIONS"] = os.environ["DAD_ROUTER_FEED_TRANSACTIONS"]
    else:
        sig = binary.with_name("raptor.sig")
        if not sig.is_file() or sig.stat().st_size != 64:
            p.error("keep the release raptor.sig alongside the binary")
        if rpc_token:
            rpc += "/" + quote(rpc_token, safe="")
        env.update(RPC_URL=rpc, YELLOWSTONE_ENDPOINT=endpoint, YELLOWSTONE_TOKEN=token,
                   BIND_ADDR="127.0.0.1:8080", RAPTOR_SERVER_TIMING="1",
                   HOME="/work", RAPTOR_POOL_DATA_DIR="/work/cache")
        # No home, git or SSH files; give it only release files, runtime libraries,
        # TLS roots, DNS, a scratch volume and the test machine's network namespace.
        scratch = work / "tmp"
        scratch.mkdir(mode=0o700, exist_ok=True)
        cmd = ["bwrap", "--unshare-all", "--share-net", "--as-pid-1", "--die-with-parent",
               "--cap-drop", "ALL", "--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib",
               "--symlink", "usr/lib64", "/lib64", "--proc", "/proc", "--dev", "/dev",
               "--bind", scratch, "/tmp", "--ro-bind", "/etc/ssl/certs", "/etc/ssl/certs",
               "--ro-bind", "/etc/resolv.conf", "/etc/resolv.conf", "--ro-bind", "/etc/hosts", "/etc/hosts",
               "--ro-bind", binary, "/release/raptor", "--ro-bind", sig, "/release/raptor.sig",
               "--ro-bind", ROOT / "configs", "/configs", "--bind", work, "/work", "--chdir", "/release",
               "--", "/release/raptor", "--rpc-rate-limit", rps, "--workers", str(a.workers)]
        if a.scenario == "common":
            cmd += ["--include-dexes", "whirlpool", "--include-mints-file", "/configs/common-mints.txt",
                    "--include-pools-file", "/configs/common-pools.txt"]
        if a.raptor_dexes:
            if a.scenario != "unrestricted":
                p.error("an explicit Raptor universe applies only to the baseline (unrestricted) configuration")
            cmd += ["--include-dexes", a.raptor_dexes]
        if a.budget_gib:
            cmd += ["--low-memory", "--memory-limit", str(a.budget_gib * 1024)]
    if a.budget_gib is not None and not 1 <= a.budget_gib <= 32:
        p.error("budget must be 1..32 GiB")
    # Raptor's application budget is not a hard limit. Use a cgroup on the benchmark host.
    secrets = [s for s in {token, rpc_token, rpc, endpoint} if s and s not in (
        "https://rpc.solana.dad", "https://grpc.solana.dad", "https://rpc.solana.dad/" )]
    nofile, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if nofile < 16384:
        resource.setrlimit(resource.RLIMIT_NOFILE, (min(16384, hard), hard))
    # Close descriptors and block privilege elevation before any proprietary code.
    if ctypes.CDLL(None, use_errno=True).prctl(38, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "PR_SET_NO_NEW_PRIVS")
    child = subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True)
    def stop(sig, _):
        try:
            os.killpg(child.pid, sig)
        except ProcessLookupError:
            pass
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, stop)
    print(f"launched unix_ns={time.time_ns()} launcher_pid={os.getpid()} child_pid={child.pid}", flush=True)
    for raw in child.stdout:
        line = raw.decode("utf-8", errors="replace")
        for secret in sorted(secrets, key=len, reverse=True):
            line = line.replace(secret, "[redacted]")
        print(line, end="", flush=True)
    return child.wait()

if __name__ == "__main__":
    sys.exit(main())
