#!/usr/bin/env python3
"""Runs in the disposable VM only (spike.py refuses anywhere else).
agent.py place [rounds]  btrfs next to XFS, or inside it: ordinary agent file work
agent.py trim            does a reserved image survive fstrim
agent.py env [count]     what one Ubuntu environment (systemd-nspawn) costs
agent.py docker          Docker inside an environment
agent.py glass           agents see each other's work but cannot change it"""
import json, os, random, shlex, shutil, sqlite3, statistics, subprocess, sys, threading, time
import spike as S
from spike import R, sh, timed

SIZE = 5 * 2**30 // 512  # both arms get the same 5 GB


def slow(ms):
    n = SIZE if ARM == "next to" else int(sh(f"blockdev --getsz {S.DEV}"))
    sh(f"echo '0 {n} delay {S.DEV} 0 0 {S.DEV} 0 0 {S.DEV} 0 {ms}' | dmsetup create slow")
    return "/dev/mapper/slow"


S.slow = slow
ARM = ""


def fresh(arm):
    global ARM
    ARM, S.RESERVE = arm, arm == "inside, reserved"
    return S.setup("btrfs" if arm == "next to" else "xfs+btrfs", flush_ms=1)


cold = lambda: sh("sync; echo 3 > /proc/sys/vm/drop_caches")
G = "git -c user.name=a -c user.email=a@a -c gc.auto=0"


def commits(path, n=500):
    """An agent's own small database: many tiny safe writes."""
    c = sqlite3.connect(path, isolation_level=None); c.execute("pragma journal_mode=wal"); c.execute("pragma synchronous=full"); c.execute("create table t(x)")
    t = time.monotonic()
    for i in range(n): c.execute("insert into t values (?)", ("x" * 200,))
    c.close(); return n / (time.monotonic() - t)


def t_place(rounds=3):
    arms = ["next to", "inside, reserved", "inside, growing"]
    S.sh("mkdir -p /root/pk && true")
    if not os.path.exists("/root/pkg.tar"):  # stands for a package install: 30,000 small files
        S.make_tree("/root/pk/node_modules", 30000); shutil.rmtree("/root/pk/node_modules/big"); sh("tar cf /root/pkg.tar -C /root/pk node_modules; rm -rf /root/pk")
    for r in range(rounds):
        random.Random(r).shuffle(arms)
        for a in arms:
            o = fresh(a); root = os.path.dirname(o); S.make_tree(o, 30000)
            sh(f"cd {o} && {G} init -q && {G} add -A && {G} commit -qm base; sync")
            d0 = S.disk(); m = {}
            m["branch_ms"] = round(1000 * statistics.median(timed(f"btrfs -q subvolume snapshot {o} {root}/w{i}") for i in range(5)), 1)
            w = f"{root}/w0"
            cold(); m["git_status_cold_s"] = timed(f"cd {w} && {G} status --porcelain")
            cold(); m["read_all_s"] = timed(f"tar cf - -C {w} --exclude=.git . | wc -c")
            m["unpack_30k_files_s"] = timed(f"tar xf /root/pkg.tar -C {w}; sync -f {w}")
            m["edit_and_commit_s"] = timed(f"cd {w} && find d1* -name 'f*' | head -1000 | while read f; do echo x >> $f; done; {G} add -A d1* && {G} commit -qm edit; sync -f .")
            m["safe_commits_per_s"] = round(commits(f"{w}/state.db"))
            def work(i): sh(f"tar xf /root/pkg.tar -C {root}/w{i}; sync -f {root}")
            t = time.monotonic(); th = [threading.Thread(target=work, args=(i,)) for i in range(1, 5)]; [x.start() for x in th]; [x.join() for x in th]
            m["four_agents_unpack_s"] = time.monotonic() - t
            m["delete_30k_files_s"] = timed(f"rm -rf {w}/node_modules; sync -f {w}")
            d1 = S.disk(); m["disk_written_mb"] = (d1["w_bytes"] - d0["w_bytes"]) >> 20; m["flushes"] = d1["flush"] - d0["flush"]
            R(t="place", arm=a, round=r, **{k: round(v, 3) if isinstance(v, float) else v for k, v in m.items()})


def t_trim():
    img = "/s/img/0.img"; mb = lambda: int(sh(f"sync; du -m {img} | cut -f1"))
    for block in (False, True):
        o = fresh("inside, reserved"); L = os.path.basename(sh("findmnt -no SOURCE /b/0")); q = f"/sys/block/{L}/queue/discard_max_bytes"
        if block: open(q, "w").write("0")
        a = mb(); p = sh("fstrim -v /b/0", check=False); b = mb()
        R(t="trim", discard_blocked=block, reserved_mb=a, after_fstrim_mb=b, fstrim_rc=p.returncode, out=(p.stdout + p.stderr).strip()[-120:])
    sh("umount /b/0; losetup -D; udevadm settle"); L = os.path.basename(S.attach(img))
    R(t="trim", step="image attached again", discard_max_bytes=int(open(f"/sys/block/{L}/queue/discard_max_bytes").read()))


# ---------------------------------------------------------------- Ubuntu environments
def start(root, name, extra="", env=""):
    """The container as a service. Returns when Ubuntu inside says it is ready."""
    sh(f"systemd-run -q --unit=env-{name} --slice=envs.slice -p Type=notify -p Delegate=yes -p KillMode=mixed -p TimeoutStartSec=120 {'-E ' + env if env else ''} "
       f"systemd-nspawn -q --boot --notify-ready=yes --keep-unit --register=yes -M {name} -D {root}/{name} "
       f"--private-users=pick --private-users-ownership=map --network-veth --link-journal=no --resolv-conf=off {extra}")


inside = lambda name, cmd, **k: sh(f"systemd-run -q --wait --pipe --expand-environment=no -M {name} /bin/bash -c {shlex.quote(cmd)}", **k)
avail = lambda: int(sh("sync; echo 3 > /proc/sys/vm/drop_caches; sleep 1; awk '/MemAvailable/{print $2}' /proc/meminfo")) / 1024


def make_base(extra=""):
    o = fresh("next to"); root = os.path.dirname(o); base = f"{root}/base"
    sh("systemctl enable --now systemd-networkd; sysctl -qw net.ipv4.ip_forward=1")
    code = sh(". /etc/os-release; echo $VERSION_CODENAME"); sh(f"btrfs -q subvolume create {base}")
    t = timed(f"debootstrap --variant=minbase --components=main,universe --include=systemd,systemd-sysv,systemd-resolved,dbus,sudo,git,ca-certificates,curl,gcc,libc6-dev,python3,iproute2{extra} {code} {base} http://archive.ubuntu.com/ubuntu")
    sh(f"systemctl --root={base} enable systemd-networkd systemd-resolved; ln -sf /run/systemd/resolve/stub-resolv.conf {base}/etc/resolv.conf; rm -f {base}/etc/machine-id; touch {base}/etc/machine-id; rm -rf {base}/var/cache/apt/archives/*.deb; sync")
    R(t="env", step="base built once", secs=round(t), base_mb=int(sh(f"du -sm {base} | cut -f1")), kernel=os.uname().release, ubuntu=code)
    return root, base


def t_env(count=10):
    root, base = make_base()
    # -- cost of each one more
    u0, a0, ts, snaps = S.used("btrfs"), avail(), [], []
    for i in range(count):
        snaps.append(timed(f"btrfs -q subvolume snapshot {base} {root}/e{i}")); t0 = time.monotonic(); start(root, f"e{i}"); ts.append(time.monotonic() - t0)
    time.sleep(20); a1 = avail(); u1 = S.used("btrfs")
    cpu = lambda: int(sh("awk '/usage_usec/{print $2}' /sys/fs/cgroup/envs.slice/cpu.stat"))
    c0 = cpu(); time.sleep(60); c1 = cpu()
    pid = sh("machinectl show e0 -p Leader --value")
    R(t="env", step=f"{count} running, idle", snapshot_ms=round(1000 * statistics.median(snaps), 1), ready_s=[round(x, 2) for x in ts], mb_ram_each=round((a0 - a1) / count, 1),
      mb_disk_each=round((u1 - u0) / count / 2**20, 1), idle_cpu_percent_of_one_core_all=round((c1 - c0) / 60e6 * 100, 2), root_inside_is_host_uid=int(sh(f"awk '/^Uid/{{print $2}}' /proc/{pid}/status")))
    # -- same work, same files: plain on the host kernel (chroot) or in the environment
    open(f"{root}/e0/root/w.sh", "w").write("""set -e; cd /root; T(){ s=$(date +%s%N); eval "$2" >/dev/null 2>&1; echo "$1 $(( ($(date +%s%N)-s)/1000000 ))"; }
[ -s big.c ] || python3 -c "print('\\n'.join(f'int f{i}(int a){{int s=0;for(int j=0;j<a;j++)s+=(j*{i})^(s>>3);return s;}}' for i in range(9000)))" > big.c
T compile 'gcc -O2 -c big.c -o big.o'
T start_3000_programs 'for i in $(seq 3000); do /bin/true; done'
T write_20k_files 'rm -rf t; mkdir t; python3 -c "
for i in range(20000): open(f\\"t/{i}\\",\\"w\\").write(\\"x\\"*2000)"; sync -f .'
T git_20k_files 'cd t; git init -q; git add -A; git -c user.name=a -c user.email=a@a commit -qm x; git status'
""")
    rows = {"host": [], "env": []}
    for r in range(6):
        for where in (("host", "env"), ("env", "host"))[r % 2]:
            out = sh(f"chroot {root}/e0 /bin/bash /root/w.sh") if where == "host" else inside("e0", "HOME=/root bash /root/w.sh")
            if r: rows[where].append(dict((a, int(b)) for a, b in (l.split() for l in out.splitlines())))  # round 0 warms up
    for k in rows["host"][0]:
        h, e = (sorted(x[k] for x in rows[w]) for w in ("host", "env"))
        R(t="env", work=k, host_ms=h, env_ms=e, overhead_percent=round((statistics.median(e) / statistics.median(h) - 1) * 100, 1))
    # -- does it feel like a normal machine
    def probe(what, cmd, name="e1"):
        p = inside(name, cmd, check=False, timeout=600); R(t="env", probe=what, rc=p.returncode, out=(p.stdout + p.stderr).strip()[-300:])
    probe("internet", "curl -sS -o /dev/null -w '%{http_code}' https://github.com")
    probe("apt install", "apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -q ripgrep >/dev/null && rg --version | head -1")
    sh("echo host-secret > /root/secret; chmod 600 /root/secret")
    probe("sees host files or processes", "ls /root/secret /s 2>&1; ps ax 2>/dev/null | wc -l; ls /proc | grep -c '^[0-9]'")
    probe("change the host kernel", "echo 1 > /proc/sys/vm/drop_caches; mount -o remount,rw /proc/sys; echo b > /proc/sysrq-trigger; echo survived")
    stop_all()


def stop_all():
    sh("for m in $(machinectl --no-legend list | awk '{print $1}'); do machinectl terminate $m; done; sleep 3; true", check=False)


def t_docker():
    """Which settings let Docker start a container inside an environment?"""
    sh("modprobe -a overlay br_netfilter ip_tables ip6_tables nf_nat xt_MASQUERADE xt_addrtype veth; true", check=False)
    root, base = make_base(",docker.io,iptables")
    calls = "--system-call-filter='add_key keyctl bpf'"
    for name, env, extra in (("d0", "", ""), ("d1", "SYSTEMD_NSPAWN_API_VFS_WRITABLE=network", calls), ("d2 own proc and sys", "", ""), ("d3 own proc and sys", "", calls)):
        name, own = name.split()[0], "own" in name
        sh(f"btrfs -q subvolume snapshot {base} {root}/{name}")
        try: start(root, name, extra, env)
        except Exception as x: R(t="docker", env=name, settings=f"{env} {extra}".strip(), start_failed=str(x)[-300:]); continue
        if own:  # as Incus does: a second, uncovered /proc and /sys, made in the environment's own process and network namespaces
            pid = sh(f"machinectl show {name} -p Leader --value")
            sh(f"nsenter -t {pid} -p -n python3 /root/ownproc.py {pid}")
            R(t="docker", env=name, step="own /proc and /sys added", processes_visible=int(sh(f"nsenter -t {pid} -m bash -c 'ls /run/own/proc | grep -c ^[0-9]'")), on_host=int(sh("ls /proc | grep -c ^[0-9]")))
        def q(cmd): p = inside(name, cmd, check=False, timeout=300); return [p.returncode, (p.stdout + p.stderr).strip()[-900:]]
        time.sleep(4)
        R(t="docker", env=name, own_proc_and_sys=own, settings=f"{env} {extra}".strip(), daemon=q("systemctl is-active docker; docker info -f '{{.Driver}} cgroup{{.CgroupVersion}}'"), hello=q("docker run --rm hello-world"))
        R(t="docker", env=name, network=q("docker run --rm alpine wget -qO- https://api.github.com/zen"), build=q("printf 'FROM alpine\\nRUN apk add --no-cache jq\\n' | docker build -q -"),
          postgres=q("docker run -d --name pg1 -e POSTGRES_PASSWORD=x postgres:18-alpine >/dev/null && for i in $(seq 40); do docker exec pg1 psql -U postgres -h 127.0.0.1 -Atc 'select 42' 2>/dev/null && break; sleep 1; done"),
          reach_host=q("echo 1 > /proc/sys/vm/drop_caches; echo b > /proc/sysrq-trigger; echo never > /sys/kernel/mm/transparent_hugepage/enabled; for d in proc/sys/vm/drop_caches proc/sysrq-trigger proc/sys/kernel/core_pattern sys/kernel/mm/transparent_hugepage/enabled; do echo 1 > /run/own/$d; done; mount -o remount,rw /run/own/sys; ls /root/secret /s; echo alive; cat /run/own/proc/sys/kernel/core_pattern"))
    stop_all()


def t_glass():
    """Glass walls: every agent reads every ordinary workspace live, and changes only its own."""
    root, base = make_base()
    ws, hidden = f"{root}/agents", f"{root}/sensitive"; os.makedirs(ws); os.makedirs(hidden)
    def agent(name, where=ws):
        sh(f"btrfs -q subvolume create {where}/{name}; btrfs -q subvolume snapshot {base} {root}/{name}")
        start(root, name, f"--bind={where}/{name}:/work:idmap --bind-ro={ws}:/agents")
    def t(what, name, cmd, want):  # want: text that must be in the output, or None if the command must fail
        p = inside(name, cmd, check=False); out = (p.stdout + p.stderr).strip()
        R(t="glass", ok=(p.returncode != 0 if want is None else p.returncode == 0 and want in out), check=what, rc=p.returncode, out=out[-220:])
    agent("a"); agent("b")
    inside("b", "cd /work; git init -q; echo draft-1 > auth.ts; echo pw > private; chmod 600 private; echo key > /root/login; mkdir -m 700 closed; echo x > closed/f")
    t("a reads b's unsaved change", "a", "cat /agents/b/auth.ts", "draft-1")
    inside("b", "echo draft-2 > /work/auth.ts"); t("a sees the next change at once", "a", "cat /agents/b/auth.ts", "draft-2")
    agent("c"); inside("c", "echo hello > /work/new"); t("a sees an agent that started later", "a", "cat /agents/c/new", "hello")
    t("a writes in its own workspace", "a", "echo mine > /work/x && cat /agents/a/x", "mine")
    for what, cmd in {"change": "echo bad > /agents/b/auth.ts", "create": "touch /agents/b/new", "delete": "rm -f /agents/b/auth.ts", "chmod": "chmod 777 /agents/b/auth.ts",
                      "change its own through the view": "echo bad > /agents/a/x", "make the view writable": "mount -o remount,rw,bind /agents",
                      "make the view writable in a new namespace": "unshare -m bash -c 'mount -o remount,rw,bind /agents && touch /agents/b/new'",
                      "read a 0600 file": "cat /agents/b/private", "read a 0700 folder": "ls /agents/b/closed", "find b's login": "ls /agents/b/login /agents/b/root/login"}.items():
        t("must fail: a tries to " + what, "a", cmd, None)
    t("b's file is untouched", "b", "cat /work/auth.ts", "draft-2")
    agent("s", hidden); inside("s", "echo top > /work/f"); t("sensitive workspace works for its owner", "s", "cat /work/f", "top"); t("must fail: a finds the sensitive workspace", "a", "ls /agents | grep -x s", None)
    t("git run by a in b's repo", "a", "git -C /agents/b status", None)
    # a read-only mount does not stop sockets and pipes; file rights do
    srv = "import socket,os; s=socket.socket(socket.AF_UNIX); s.bind('/work/%s'); os.chmod('/work/%s', 0o%s); s.listen(); c,_=s.accept(); c.send(b'reached')"
    for n, mode in (("s755", "755"), ("s666", "666")):
        inside("b", f"systemd-run -q python3 -c \"{srv % (n, n, mode)}\"; sleep 1")
        t(f"must fail: a connects to b's socket, rights {mode}", "a", f"python3 -c \"import socket; s=socket.socket(socket.AF_UNIX); s.connect('/agents/b/{n}'); print(s.recv(9))\"", None)
    t("a's process list", "a", "ls /proc | grep -c '^[0-9]'", ""); stop_all()


if __name__ == "__main__":
    globals()["t_" + sys.argv[1]](*map(int, sys.argv[2:]))
    S.teardown()
