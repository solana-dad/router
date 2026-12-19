#!/usr/bin/env python3
"""Read the selected provider's processed tip at low rate for slot alignment."""
import argparse
import json
import os
from pathlib import Path
import time
import urllib.error
import urllib.parse
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("outfile", type=Path)
    p.add_argument("stop_file", type=Path)
    a = p.parse_args()
    url = os.getenv("RPC_URL", "https://solana.dad").rstrip("/")
    if os.getenv("RPC_TOKEN"):
        url += "/" + urllib.parse.quote(os.environ["RPC_TOKEN"], safe="")
    if not url.startswith("https://"):
        p.error("RPC_URL must be HTTPS")
    opener = urllib.request.build_opener(NoRedirect())
    payload = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "getSlot",
                          "params": [{"commitment": "processed"}]}).encode()
    request = urllib.request.Request(url, data=payload, headers={"Content-Type":"application/json"})
    with a.outfile.open("a", buffering=1) as out:
        while not a.stop_file.exists():
            record = {"sent_unix_ns": time.time_ns(), "slot": None}
            try:
                with opener.open(request,timeout=4) as r:
                    body = json.load(r)
                    record.update(status=r.status, slot=body.get("result"), rpc_code=(body.get("error") or {}).get("code"))
            except urllib.error.HTTPError as e:
                record["status"] = e.code
            except (OSError,ValueError):
                record["status"] = None
            record["received_unix_ns"] = time.time_ns()
            print(json.dumps(record),file=out)
            time.sleep(10)
