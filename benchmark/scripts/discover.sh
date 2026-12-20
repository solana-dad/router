#!/usr/bin/env bash
set -eu
uname -a
printf 'CLK_TCK: '; getconf CLK_TCK
cat /etc/os-release
lscpu
free -h
cat /proc/swaps
lsblk -o NAME,TYPE,SIZE,FSTYPE,ROTA,MOUNTPOINTS
findmnt -T .
df -h .
for cmd in rustc cargo cc clang ld protoc bwrap python3; do
  if command -v "$cmd" >/dev/null; then "$cmd" --version 2>&1 | head -1; else echo "missing: $cmd"; fi
done
root=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)
for file in memory.max cpu.max cpuset.cpus.effective; do
  if [[ -r $root/$file ]]; then printf '%s: ' "$file"; cat "$root/$file"; fi
done
ss -lnt | grep -F '127.0.0.1:' || true
for v in RPC_URL RPC_TOKEN YELLOWSTONE_ENDPOINT YELLOWSTONE_TOKEN $(compgen -e | grep -E '_API_KEY$' || true); do
  if [[ -n ${!v-} ]]; then echo "$v=set"; else echo "$v=unset"; fi
done
