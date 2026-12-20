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

from routerconf import ROOT, common_values, fill, router

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("router", help="dad, or a name from the routers file with a launch section")
    p.add_argument("binary", type=Path)
    p.add_argument("work", type=Path)
    p.add_argument("scenario", choices=["light", "common", "unrestricted"])
    p.add_argument("--budget-gib", type=int)
    p.add_argument("--workers", type=int, default=min(4, len(os.sched_getaffinity(0))))
    p.add_argument("--rpc-rps", type=int, help="override RPC_RPS for this router (e.g. when it runs alone on the key)")
    p.add_argument("--routers-file", type=Path, help="default: $BENCH_ROUTERS or configs/routers.json")
    a = p.parse_args()
    if os.getuid() == 0:
        p.error("run as an unprivileged user")
    if a.scenario == "light" and a.router != "dad":
        p.error("light is Daddy's mode for a feed without transactions; use common or unrestricted")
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
        launch = router(a.router, a.routers_file).get("launch")
        if launch is None:
            p.error(f"{a.router} has no launch section in the routers file")
        values = common_values() | {
            "rpc_base": rpc, "rpc_token": rpc_token,
            "rpc_url": rpc + "/" + quote(rpc_token, safe="") if rpc_token else rpc,
            "feed_url": endpoint, "feed_token": token, "rps": rps, "workers": a.workers,
            "budget_mib": (a.budget_gib or 0) * 1024}
        env.update(fill(launch.get("env", {}), values))
        args = fill(launch.get("args", []), values)
        if a.scenario == "common":
            args += fill(launch.get("common_args", []), values)
        if a.budget_gib:
            if not launch.get("budget_args"):
                p.error(f"{a.router} has no budget_args: give it its own memory setting, or use the cgroup alone")
            args += fill(launch["budget_args"], values)
        # No home, git or SSH files; give it only its release directory (read-only, so a
        # signature or companion file next to the binary comes along), runtime libraries,
        # TLS roots, DNS, a scratch volume and the test machine's network namespace.
        scratch = work / "tmp"
        scratch.mkdir(mode=0o700, exist_ok=True)
        cmd = ["bwrap", "--unshare-all", "--share-net", "--as-pid-1", "--die-with-parent",
               "--cap-drop", "ALL", "--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib",
               "--symlink", "usr/lib64", "/lib64", "--proc", "/proc", "--dev", "/dev",
               "--bind", scratch, "/tmp", "--ro-bind", "/etc/ssl/certs", "/etc/ssl/certs",
               "--ro-bind", "/etc/resolv.conf", "/etc/resolv.conf", "--ro-bind", "/etc/hosts", "/etc/hosts",
               "--ro-bind", binary.parent, "/release",
               "--ro-bind", ROOT / "configs", "/configs", "--bind", work, "/work", "--chdir", "/release",
               "--", "/release/" + binary.name, *args]
    if a.budget_gib is not None and not 1 <= a.budget_gib <= 32:
        p.error("budget must be 1..32 GiB")
    # A router's own memory setting is not a hard limit. Use a cgroup on the benchmark host.
    secrets = [s for s in {token, rpc_token, rpc, endpoint} if s and s not in (
        "https://rpc.solana.dad", "https://grpc.solana.dad", "https://rpc.solana.dad/" )]
    nofile, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if nofile < 16384:
        resource.setrlimit(resource.RLIMIT_NOFILE, (min(16384, hard), hard))
    # Close descriptors and block privilege elevation before any third-party code.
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
