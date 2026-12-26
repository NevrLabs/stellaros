#!/usr/bin/env python3
"""End-to-end test. Run it as an ordinary user with sudo, only on a throwaway machine that `stelos doctor --fix` has set up.
It makes its own live database and Git repo. usage: e2e.py [rounds of killing it half-way]"""
import json, os, random, shutil, signal, subprocess, sys, time

ROOT = os.environ.get("STELOS_ROOT", "/var/lib/stelos")
if not os.path.exists("/etc/stellaros-spike-disposable"): sys.exit("refused: not a throwaway machine")
BIN = "/usr/lib/postgresql/18/bin/"
SECRET = "Zaphod-Only-In-Production"
checks = 0


def sh(cmd, ok=True, **k):
    p = subprocess.run(cmd, shell=isinstance(cmd, str), capture_output=True, text=True, **k)
    if ok and p.returncode: raise SystemExit(f"FAILED {cmd}\n{p.stdout[-800:]}\n{p.stderr[-1500:]}")
    return p.stdout.strip() if ok else p


def st(*a, ok=True):
    p = sh(["stelos", "--root", ROOT, *a], ok=False)
    if ok and p.returncode: raise SystemExit(f"FAILED stelos {a}: {p.stderr}")
    if not ok: return p
    return json.loads(p.stdout) if p.stdout.startswith(("{", "[")) else p.stdout


def check(what, good, detail=""):
    global checks
    checks += 1
    print("ok  " if good else "FAIL", what, "" if good else detail, flush=True)
    if not good: sys.exit(1)


def sql(url, q, ok=True):
    p = sh([BIN + "psql", "-XAt", "-d", url, "-c", q], ok=False)
    if ok and p.returncode: raise SystemExit(f"FAILED {q}: {p.stderr}")
    return p.stdout.strip() if ok else p


def edit(name, **k):
    p = f"{ROOT}/state/{name}.json"; d = json.load(open(p))
    if not k: return d
    d.update(k); json.dump(d, open(p, "w"))


# ---------------------------------------------------------------- a live project
LIVE = os.path.expanduser("~/live"); SRC = f"host={LIVE}/s port=5432 user=postgres dbname=postgres"
sh(f"{BIN}pg_ctl -D {LIVE}/pg -m immediate stop", ok=False)
for d in os.listdir(f"{ROOT}/state"):
    if d.startswith("ws-"): st("discard", d[3:-5], ok=False); st("delete", d[3:-5], ok=False)
for f in os.listdir(f"{ROOT}/state"):
    if f.startswith("project-"): os.remove(f"{ROOT}/state/{f}")  # the next refresh removes what it named
shutil.rmtree(LIVE, ignore_errors=True); os.makedirs(LIVE + "/s"); os.chdir(LIVE)
sh(f"{BIN}initdb -D pg -U postgres -A trust")
open("pg/postgresql.conf", "a").write(f"listen_addresses=''\nunix_socket_directories='{LIVE}/s'\narchive_mode=on\narchive_command='touch {LIVE}/ARCHIVED-BY-%f'\n")
sh(f"{BIN}pg_ctl -D pg -w -l log start"); live = f"postgresql://postgres@/shop?host={LIVE}/s"
sql(SRC, "create database shop"); sql(SRC, "create role app login password 'live-password'")
sql(live, f"create table customer(id int primary key, name text); insert into customer select g, '{SECRET}-' || g from generate_series(1, 20000) g; grant select on customer to app")
sh("git init -q -b main repo && cd repo && git config user.name t && git config user.email t@t && echo one > a.ts && echo node_modules > .gitignore && git add -A && git commit -qm one")
CONF = f"{ROOT}/projects/shop.toml"
conf = f"""repo = "{LIVE}/repo"
setup = "mkdir -p node_modules && echo installed > node_modules/x"
[database]
version = 18
source = "{SRC}"
name = "shop"
"""
open(CONF, "w").write(conf)

# ---------------------------------------------------------------- the ordinary path
p = st("ensure", "shop", "r0", ok=False); check("not prepared: says what to do", p.returncode and "stelos refresh shop" in p.stderr, p.stderr)
st("refresh", "shop")
t = time.time(); a = st("ensure", "shop", "org/task-1/1"); first = time.time() - t
t = time.time(); again = st("ensure", "shop", "org/task-1/1"); second = time.time() - t
print(f"     first {first:.2f} s, again {second:.2f} s")
check("asking again gives the same workspace", a["id"] == again["id"] and a["created"] and not again["created"])
b = st("ensure", "shop", "org/task-2/1"); A, B = a["path"], b["path"]; da, db = a["env"]["DATABASE_URL"], b["env"]["DATABASE_URL"]
check("repo, dependencies and database are there", open(A + "/a.ts").read() == "one\n" and open(A + "/node_modules/x").read() == "installed\n" and sql(da, "select count(*) from customer") == "20000")
open(A + "/a.ts", "w").write("changed\n"); sql(da, "delete from customer where id > 5")
check("one agent's changes reach neither the other nor the original", open(B + "/a.ts").read() == "one\n" and sql(db, "select count(*) from customer") == "20000" and sql(live, "select count(*) from customer") == "20000")
check("each has a Git branch of its own", sh(f"git -C {A} branch --show-current") == "stelos/" + a["id"])

# ---------------------------------------------------------------- a copy cannot act on the world
pid = open(f"{ROOT}/db/run/{a['id']}/postmaster.pid").readline().strip()
check("the database has no network", os.readlink(f"/proc/{pid}/ns/net") != os.readlink("/proc/self/ns/net") and sh(f"sudo nsenter -t {pid} -n ip -br addr").split()[:2] == ["lo", "DOWN"])
sql(da, "select pg_switch_wal()"); time.sleep(1); n = len([f for f in os.listdir(LIVE) if f.startswith("ARCHIVED")]); sql(da, "create table z as select generate_series(1,200000)"); sql(da, "select pg_switch_wal()"); time.sleep(1)
check("the copy does not write to the original's archive", sql(da, "show archive_mode") == "off" and n == len([f for f in os.listdir(LIVE) if f.startswith("ARCHIVED")]))

# ---------------------------------------------------------------- trash
sh(f"cd {A} && git config user.name t && git config user.email t@t && git commit -qam unpushed && echo stashed > a.ts && git stash -q && echo x > node_modules/ignored && echo new > untracked")
w = subprocess.Popen(["sleep", "60"], cwd=A); p = st("discard", "org/task-1/1", ok=False); w.kill(); w.wait()
check("not discarded while a process works in it", p.returncode and "still works" in p.stderr, p.stderr)
st("discard", "org/task-1/1"); T = f"{ROOT}/trees/trash/{a['id']}"
check("in the trash it is out of reach and read-only", not os.path.exists(A) and sh(f"touch {T}/y", ok=False).returncode != 0 and not os.path.exists(f"/proc/{pid}"))
a = st("ensure", "shop", "org/task-1/1"); check("asking for it again brings it back", not a["created"])
check("commits, stash, ignored and new files and data come back", sh(f"git -C {A} log --format=%s -1") == "unpushed" and "WIP" in sh(f"git -C {A} stash list")
      and open(A + "/node_modules/ignored").read() == "x\n" and os.path.exists(A + "/untracked") and sql(a["env"]["DATABASE_URL"], "select count(*) from customer") == "5")
check("deleting needs the trash first", st("delete", "org/task-1/1", ok=False).returncode != 0)

# ---------------------------------------------------------------- continuing an earlier attempt
c = st("ensure", "shop", "org/task-1/2", "--from", "org/task-1/1")
check("a new attempt starts from the old one's files and data", os.path.exists(c["path"] + "/untracked") and sql(c["env"]["DATABASE_URL"], "select count(*) from customer") == "5")
open(c["path"] + "/untracked", "w").write("second"); check("and does not change them", open(A + "/untracked").read() == "new\n")

# ---------------------------------------------------------------- time
ws = "ws-" + b["id"]; sweep = f"{ROOT}/state/sweep.json"; st("sweep")
def later(s): json.dump(int(time.time()) - s, open(sweep, "w")); return st("sweep")
later(3601); r = f"{ROOT}/db/run/{b['id']}/postmaster.pid"; check("unused for an hour: its database server stops", not os.path.exists(r))
st("ensure", "shop", "org/task-2/1"); check("and starts again when asked for, with its data", sql(db, "select count(*) from customer") == "20000")
st("keep", a["id"]); later(23 * 3600); check("used a day ago: stays", edit(ws)["status"] == "active")
st("renew", b["id"]); later(23 * 3600); check("renewed: the day starts again", edit(ws)["status"] == "active")
w = subprocess.Popen(["sleep", "60"], cwd=B); later(5 * 86400); w.kill(); w.wait(); check("somebody works in it: stays", edit(ws)["status"] == "active")
later(5 * 86400); check("unused for a day: trash. Marked to keep: stays", edit(ws)["status"] == "trash" and edit("ws-" + a["id"])["status"] == "active")
later(5 * 365 * 86400); check("a clock that jumps five years does not empty the trash", edit(ws)["status"] == "trash")
for _ in range(13): later(86400)
check("after 14 days it is gone", not any(b["id"] in f for d in ("state", "trees/trash", "db/trash", "sock") for f in os.listdir(f"{ROOT}/{d}")))
os.makedirs(f"{ROOT}/trees/agents/somebodys-folder", exist_ok=True); o = st("list", "--json"); st("sweep")
check("an unknown folder is reported and left alone", any("somebodys-folder" in u for u in o["unknown"]) and os.path.exists(f"{ROOT}/trees/agents/somebodys-folder"), o); os.rmdir(f"{ROOT}/trees/agents/somebodys-folder")

# ---------------------------------------------------------------- refresh
sh("cd repo && echo two > a.ts && git commit -qam two"); sql(live, "insert into customer values (0, 'fresh')"); st("refresh", "shop")
d = st("ensure", "shop", "after-refresh")
check("new workspaces start from the refreshed copy, old ones stay", open(d["path"] + "/a.ts").read() == "two\n" and sql(d["env"]["DATABASE_URL"], "select count(*) from customer") == "20001" and sh(f"git -C {A} show HEAD:a.ts") == "changed")
check("outdated prepared copies are gone", len(os.listdir(f"{ROOT}/trees/bases")) == 1 and len(os.listdir(f"{ROOT}/db/seeds")) == 1)
good = open(CONF).read(); open(CONF, "w").write(good.replace("mkdir -p", "false &&")); p = st("refresh", "shop", ok=False); open(CONF, "w").write(good)
check("a failed refresh keeps the old copy", p.returncode and st("ensure", "shop", "after-failed")["path"] and len(os.listdir(f"{ROOT}/trees/bases")) == 1)

# ---------------------------------------------------------------- mask
open(CONF, "w").write(conf + f"""mask = "psql -v ON_ERROR_STOP=1 -c \\"update customer set name = 'masked'\\""\n"""); st("refresh", "shop", "--database"); m = st("ensure", "shop", "masked")
check("masked: the agent sees the masked data, with its rights", sql(m["env"]["DATABASE_URL"], "select count(*), min(name), has_table_privilege('app', 'customer', 'select') from customer") == "20001|masked|t")
sql(m["env"]["DATABASE_URL"], "checkpoint")
files = lambda i: sh(f"grep -rlaF -e {SECRET} {ROOT}/db/run/{i} {ROOT}/db/seeds {ROOT}/sock", ok=False).stdout.split()
check("the search does find the secret in an unmasked copy", any(f"db/run/{d['id']}/" in f for f in files(d["id"])))
check("masked: the secret is in none of the raw files", not files(m["id"]), files(m["id"]))
check("masked: no password travels along", sql(m["env"]["DATABASE_URL"], "select count(*) from pg_authid where rolpassword is not null") == "0")
open(CONF, "w").write(conf + 'mask = "psql -c \'select broken\'"\n'); before = edit("project-shop"); p = st("refresh", "shop", "--database", ok=False)
check("a failed mask: no new copy, the old one stays", p.returncode and "mask" in p.stderr and edit("project-shop") == before and len(os.listdir(f"{ROOT}/db/seeds")) == 1, p.stderr); open(CONF, "w").write(conf)

# ---------------------------------------------------------------- names from outside
check("a run name is never a path", os.path.dirname(st("ensure", "shop", "../../../etc/x; rm -rf /")["path"]) == f"{ROOT}/trees/agents")
check("strange project names are refused", all(st("ensure", n, "r", ok=False).returncode for n in ("../shop", "", "a/b", "Shop")))

# ---------------------------------------------------------------- killed half-way
rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 40; random.seed(1); hit = 0
for i in range(rounds):
    run = f"kill-{i}"; e = st("ensure", "shop", run); open(e["path"] + "/work", "w").write(str(i)); sh(f"sync -f {e['path']}")
    what = [("ensure", "shop", run + "-new"), ("discard", run), ("restore", run), ("refresh", "shop")][i % 4]
    if what[0] == "restore": st("discard", run)
    q = subprocess.Popen(["stelos", "--root", ROOT, *what], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    time.sleep(random.uniform(0, 2.5 if what[0] == "refresh" else 0.25))
    if q.poll() is None: hit += 1; os.killpg(q.pid, signal.SIGKILL)
    q.wait(); o = st("list", "--json"); w = [x for x in o["workspaces"] if x["run"] == run]
    if o["unknown"] or o["problems"] or len(w) != 1 or any(x["status"] not in ("active", "trash") for x in o["workspaces"]): check(f"round {i} {what}", False, o)
    if w[0]["status"] == "trash": st("restore", run)
    e = st("ensure", "shop", run)
    if open(e["path"] + "/work").read() != str(i) or sql(e["env"]["DATABASE_URL"], "select count(*) from customer") != "20001": check(f"round {i} {what}: work lost", False)
    for x in (run, run + "-new"): st("discard", x, ok=False); st("delete", x, ok=False)
st("refresh", "shop"); o = st("list", "--json")
check(f"killed half-way {hit} times in {rounds} rounds: nothing lost, nothing left over", not o["unknown"] and not o["problems"] and len(os.listdir(f"{ROOT}/trees/bases")) == 1 and len(os.listdir(f"{ROOT}/db/seeds")) == 1, o)
for w in o["workspaces"]: st("discard", w["id"]); st("delete", w["id"])
left = {d: os.listdir(f"{ROOT}/{d}") for d in ("trees/agents", "trees/trash", "db/run", "db/trash")}
check("everything deleted: empty", not any(left.values()), left)
os.remove(CONF); st("sweep")
check("a removed project: its prepared copies go", not os.listdir(f"{ROOT}/trees/bases") and not os.listdir(f"{ROOT}/db/seeds")); open(CONF, "w").write(conf); st("refresh", "shop")
sh(f"{BIN}pg_ctl -D pg -m fast stop"); print(f"{checks} checks passed")
