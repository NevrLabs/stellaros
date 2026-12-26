#!/usr/bin/env python3
"""The slow checks: size, refreshes under load, a damaged index, a full disk. Same rules as e2e.py; run that first.
usage: stress.py [refreshes under load]"""
import os, shutil, subprocess, sys, time
sys.argv, N = [sys.argv[0], "0"], int(sys.argv[1]) if len(sys.argv) > 1 else 100
from e2e import BIN, LIVE, ROOT, check, sh, sql, st

sh(f"{BIN}pg_ctl -D {LIVE}/pg -w -l {LIVE}/log start")
SRC = f"host={LIVE}/s port=5432 user=postgres dbname=postgres"
url = lambda name: f"postgresql://postgres@/{name}?host={LIVE}/s"
def project(name, repo): open(f"{ROOT}/projects/{name}.toml", "w").write(f'repo = "{repo}"\n[database]\nversion = 18\nsource = "{SRC}"\nname = "{name}"\n')
def bench(name, *a): return [BIN + "pgbench", "-h", LIVE + "/s", "-U", "postgres", *a, name]
SUMS = "select (select sum(abalance) from pgbench_accounts) = (select sum(delta) from pgbench_history), (select sum(tbalance) from pgbench_tellers) = (select sum(bbalance) from pgbench_branches), (select count(*) > 0 from pgbench_history)"

# refreshes while the live database is written to
sql(SRC, "create database load"); sh(bench("load", "-i", "-q", "-s", "5")); project("load", LIVE + "/repo"); st("refresh", "load", "--repo")
w = subprocess.Popen(bench("load", "-c", "4", "-T", "100000"), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(2); t = time.time()
for i in range(N):
    st("refresh", "load", "--database"); e = st("ensure", "load", "load"); got = sql(e["env"]["DATABASE_URL"], SUMS)
    if got != "t|t|t": check(f"refresh {i}: the books balance", False, got)
    st("discard", "load"); st("delete", "load")
w.terminate(); w.wait(); check(f"{N} refreshes under load: every copy complete and its books balance ({(time.time() - t) / max(N, 1):.1f} s each)", True)

# an index that misses a row
before = open(f"{ROOT}/state/project-load.json").read()
sql(url("load"), "update pg_index set indisready = false, indisvalid = false where indexrelid = 'pgbench_tellers_pkey'::regclass")
sql(url("load"), "insert into pgbench_tellers values (999999, 1, 0, '')"); sql(url("load"), "update pg_index set indisready = true, indisvalid = true where indexrelid = 'pgbench_tellers_pkey'::regclass")
p = st("refresh", "load", "--database", ok=False)
check("a damaged index in the original: refused, the old copy stays", p.returncode and "damaged" in p.stderr and before == open(f"{ROOT}/state/project-load.json").read(), p.stderr); sql(SRC, "drop database load")

# size
big = LIVE + "/big"; os.makedirs(big)
for d in range(600):
    os.makedirs(f"{big}/{d}")
    for f in range(100): open(f"{big}/{d}/{f}.ts", "w").write(f"export const x = {d * f}\n" * 20)
sh(f"cd {big} && git init -q -b main && git add -A && git -c user.name=t -c user.email=t@t commit -qm big")
sql(SRC, "create database big"); sh(bench("big", "-i", "-q", "-s", "68")); size = sql(SRC, "select pg_size_pretty(pg_database_size('big'))"); project("big", big)
t = time.time(); st("refresh", "big"); r = time.time() - t; times = []
for i in range(5): t = time.time(); e = st("ensure", "big", f"big-{i}"); times.append(time.time() - t)
check(f"60,000 files and {size}: ready in {', '.join(f'{x:.2f}' for x in times)} s (refresh took {r:.0f} s)", max(times) < 3 and sql(e["env"]["DATABASE_URL"], "select count(*) from pgbench_accounts") == "6800000")

# a full disk, while the live database is on another one
fill = f"{ROOT}/state/FILL"; free = lambda: shutil.disk_usage(ROOT).free
sh(["fallocate", "-l", str(free() - int(shutil.disk_usage(ROOT).total * 0.1)), fill]); p = st("ensure", "big", "one-more", ok=False)
check("a nearly full disk: no new workspace, and it says why", p.returncode and "free" in p.stderr and "trash" in p.stderr, p.stderr); print("    ", p.stderr.strip())
check("existing workspaces still open", st("ensure", "big", "big-0")["created"] is False)
sh(["fallocate", "-l", str(max(free() - 4096, 1)), fill + "2"], ok=False); sh(["dd", "if=/dev/zero", f"of={fill}3", "bs=1M"], ok=False); print("     free now:", free())
open(e["path"] + "/written-when-full", "wb").write(os.urandom(50 << 20)); sh(f"sync -f {e['path']}")
check("a full disk: files in workspaces can still be written, the live database still commits", os.path.getsize(e["path"] + "/written-when-full") == 50 << 20 and sql(SRC, "create table still(x int)") == "CREATE TABLE")
for f in ("", "2", "3"):
    if os.path.exists(fill + f): os.remove(fill + f)
o = st("list", "--json"); check("space back: all in order", not o["problems"] and not o["unknown"], o)
for w in o["workspaces"]: st("discard", w["id"]); st("delete", w["id"])
sh(f"{BIN}pg_ctl -D {LIVE}/pg -m fast stop"); print("stress passed")
