#!/usr/bin/env python3
"""StellarOS storage spike. Runs as root INSIDE the disposable VM; it wipes /dev/vdb.
usage: spike.py uuid|tree|extents|full|reclaim|hot|perf [args]
Prints one JSON object per result line, prefixed with 'R '."""
import fcntl, json, os, random, re, shutil, statistics, subprocess, sys, threading, time

def guard():
    """Refuse to go on anywhere but in the VM that up.sh made. Runs at import, so every script that uses this file is covered."""
    ok = (os.uname().nodename == "spike" and os.path.exists("/etc/stellaros-spike-disposable")
          and os.path.exists("/sys/block/vdb/size") and open("/sys/block/vdb/size").read().strip() == str(7 * 2**30 // 512))
    if not ok: sys.exit("refused: not the disposable spike VM")


guard()
RESERVE = False  # reserve the image's space up front and never give it back
DEV, M, PGB = "/dev/vdb", "/s", "/usr/lib/postgresql/18/bin"


def sh(cmd, check=True, timeout=900):
    p = subprocess.run(["bash", "-c", "set -o pipefail; " + cmd], capture_output=True, text=True, timeout=timeout)
    if check and p.returncode:
        raise RuntimeError(f"{cmd}\nrc={p.returncode}\n{p.stdout[-1500:]}\n{p.stderr[-1500:]}")
    return p.stdout.strip() if check else p


def R(**k):
    print("R " + json.dumps(k), flush=True)


def timed(cmd):
    t = time.monotonic(); sh(cmd); return time.monotonic() - t


# ---------------------------------------------------------------- stacks
def teardown():
    sh("pkill -9 -x postgres; pkill -9 -x pgbench; sleep 0.5; true", check=False)
    for _ in range(4):
        sh("awk '$2 ~ \"^/[sb](/|$)\" {print $2}' /proc/mounts | sort -r | xargs -r -n1 umount -l", check=False)
    sh("losetup -D; btrfs device scan --forget; zpool destroy -f z; vgchange -an sv; dmsetup remove -f slow; true", check=False)
    sh("vgremove -ff -y sv; pvremove -ff -y /dev/mapper/slow; true", check=False)
    sh("udevadm settle; dmsetup remove -f slow; true", check=False)
    open("/etc/lvm/lvmlocal.conf", "w").close()
    sh(f"wipefs -aq {DEV}; blkdiscard -f {DEV}")
    os.makedirs(M, exist_ok=True)


def slow(flush_ms):
    """A flush that costs something, like an SSD without a power-loss capacitor."""
    n = sh(f"blockdev --getsz {DEV}")
    sh(f"echo '0 {n} delay {DEV} 0 0 {DEV} 0 0 {DEV} 0 {flush_ms}' | dmsetup create slow")
    return "/dev/mapper/slow"


LOCK = open("/run/spike.lock", "w")


def setup(stack, flush_ms=0):
    fcntl.flock(LOCK, fcntl.LOCK_EX | fcntl.LOCK_NB)  # two tests on one disk would spoil both
    teardown()
    d = slow(flush_ms) if flush_ms else DEV
    with open("/etc/lvm/lvmlocal.conf", "w") as f:  # LVM must not see the raw disk under the slowed one
        f.write('devices { global_filter = [ "a|^/dev/mapper/slow$|", "r|.*|" ] }\n' if flush_ms else "")
    if stack in ("xfs", "xfs+btrfs", "xfs+btrfs-nocow", "xfs+ext4"):
        sh(f"mkfs.xfs -q -f -m reflink=1 {d} && mount -o noatime {d} {M}")
        if "+" in stack:
            sh(f"mkdir -p {M}/img /b/0 && {'fallocate -l' if RESERVE else 'truncate -s'} 5G {M}/img/0.img")
            sh(f"mkfs.{'ext4 -q -F' if 'ext4' in stack else 'btrfs -q -f' + (' -K' if RESERVE else '')} {M}/img/0.img")
            loop = attach(f"{M}/img/0.img")
            sh(f"mount -o noatime{'' if 'ext4' in stack else ',nodiscard' if RESERVE else ',discard=async'} {loop} /b/0")
            root = "/b/0"
        else:
            root = M
    elif stack in ("btrfs", "btrfs-nocow"):
        sh(f"mkfs.btrfs -q -f {d} && mount -o noatime,discard=async {d} {M}"); root = M
    elif stack == "zfs":
        sh(f"zpool create -f -o ashift=12 -o autotrim=on -O atime=off -O compression=off -O recordsize=8k -m {M} z {d}")
        root = M
    elif stack == "thin":
        sh(f"pvcreate -ff -y -q {d} && vgcreate -q sv {d} && lvcreate -q -y -l 90%FREE --thinpool p -c 64k sv && "
           f"lvcreate -q -y -V 6G -T sv/p -n o && udevadm settle && mkfs.xfs -q /dev/sv/o && mount -o noatime,discard /dev/sv/o {M}"); root = M
    if stack == "zfs":
        sh("zfs create z/o")
    elif "btrfs" in stack:
        sh(f"btrfs -q subvolume create {root}/o")
        if "nocow" in stack:
            sh(f"chattr +C {root}/o")
    else:
        sh(f"mkdir {root}/o")
    return f"{root}/o"


def attach(img):
    return sh(f"losetup --find --show --direct-io=on --nooverlap {img} 2>/dev/null || losetup --find --show --direct-io=on {img}")


def branch(stack, n):
    """Branch the resource dir. Returns the path of the branch."""
    if stack == "xfs":
        sh(f"cp -a --reflink=always {M}/o {M}/b{n}"); return f"{M}/b{n}"
    if stack in ("btrfs", "btrfs-nocow"):
        sh(f"btrfs -q subvolume snapshot {M}/o {M}/b{n}"); return f"{M}/b{n}"
    if stack in ("xfs+btrfs", "xfs+btrfs-nocow"):
        sh(f"btrfs -q subvolume snapshot /b/0/o /b/0/b{n}"); return f"/b/0/b{n}"
    if stack == "zfs":
        sh(f"zfs snapshot z/o@{n} && zfs clone z/o@{n} z/b{n}"); return f"{M}/b{n}"
    if stack == "thin":
        sh(f"lvcreate -q -s -kn -n b{n} sv/o && mkdir -p /b/t{n} && mount -o noatime,nouuid /dev/sv/b{n} /b/t{n}"); return f"/b/t{n}/o"
    if stack == "xfs+ext4":
        return image_branch(n) + "/o"


def image_branch(n):
    """Branch the whole image: reflink the file on XFS, attach it, mount it."""
    sh(f"cp --reflink=always {M}/img/0.img {M}/img/{n}.img && mkdir -p /b/{n}")
    sh(f"mount -o noatime {attach(f'{M}/img/{n}.img')} /b/{n}")
    return f"/b/{n}"


def drop(stack, n):
    if stack == "xfs": sh(f"rm -rf {M}/b{n}")
    elif stack in ("btrfs", "btrfs-nocow"): sh(f"btrfs -q subvolume delete {M}/b{n}")
    elif stack in ("xfs+btrfs", "xfs+btrfs-nocow"): sh(f"btrfs -q subvolume delete /b/0/b{n}")
    elif stack == "zfs": sh(f"zfs destroy z/b{n} && zfs destroy z/o@{n}")
    elif stack == "thin": sh(f"umount /b/t{n} && lvremove -q -f sv/b{n}")
    elif stack == "xfs+ext4": sh(f"L=$(findmnt -no SOURCE /b/{n}); umount /b/{n}; losetup -d $L; rm {M}/img/{n}.img")


def used(stack):
    """Bytes the outermost layer has really handed out."""
    sh("sync")
    if stack == "zfs": sh("zpool sync z"); return int(sh("zpool list -Hpo alloc z"))
    if stack == "thin":
        a, b = sh("lvs --noheadings --units b --nosuffix -o data_percent,lv_size sv/p").split(); return int(float(a) * float(b) / 100)
    s = os.statvfs(M); return (s.f_blocks - s.f_bfree) * s.f_frsize


def disk():
    f = [int(x) for x in open(f"/sys/block/{os.path.basename(DEV)}/stat").read().split()]
    return {"w_ios": f[4], "w_bytes": f[6] * 512, "flush": f[15]}


# ---------------------------------------------------------------- 1. same UUID twice
def t_uuid():
    setup("xfs+btrfs")
    sh("echo original > /b/0/o/who; sync")
    p = sh("cp --reflink=always /s/img/0.img /s/img/1.img", check=False)
    sh("mkdir -p /b/1"); l1 = attach("/s/img/1.img")
    m = sh(f"mount {l1} /b/1", check=False)
    R(t="uuid", kernel=os.uname().release, clone_rc=p.returncode, mount_both_rc=m.returncode, err=m.stderr[-200:])
    if m.returncode == 0:
        sh("echo branch > /b/1/o/who; sync")
        sh("umount /b/0 && losetup -D; true", check=False)
        l0 = attach("/s/img/0.img"); a = sh(f"mount {l0} /b/0", check=False)
        R(t="uuid", step="remount original while branch is mounted", rc=a.returncode, original=sh("cat /b/0/o/who"), branch=sh("cat /b/1/o/who"))
        R(t="uuid", blkid=sh(f"blkid -s UUID -o value {l0} {l1}").split(), kernel_fsids=[os.path.basename(x) for x in sh("ls -d /sys/fs/btrfs/*-*").split()],
          temp=sh("grep -H . /sys/fs/btrfs/*-*/temp_fsid"), by_uuid=sh("ls -l /dev/disk/by-uuid | grep loop", check=False).stdout.strip())
        for op, c in {"device add": "truncate -s 300M /s/x.img; btrfs device add -f $(losetup -f --show /s/x.img) /b/0 && echo ADDED; btrfs device add -f $(losetup -f --show /s/x.img) /b/1",
                      "send from branch": "btrfs subvolume snapshot -r /b/1/o /b/1/ro && btrfs send -q /b/1/ro | wc -c",
                      "snapshot in branch": "btrfs subvolume snapshot /b/1/o /b/1/o2",
                      "resize branch": "truncate -s 6G /s/img/1.img; losetup -c $(findmnt -no SOURCE /b/1); btrfs filesystem resize max /b/1",
                      "quota in branch": "btrfs quota enable --simple /b/1",
                      "scrub branch": "btrfs scrub start -B /b/1"}.items():
            q = sh(c, check=False); R(t="uuid", op=op, rc=q.returncode, out=(q.stdout + q.stderr).strip()[-260:])
    # a new permanent identity
    setup("xfs+btrfs"); sh("cp --reflink=always /s/img/0.img /s/img/2.img")
    dt = timed("btrfstune -f -m /s/img/2.img"); sh("mkdir -p /b/2")
    m = sh(f"mount {attach('/s/img/2.img')} /b/2", check=False)
    R(t="uuid", step="btrfstune -m gives the copy its own UUID", secs=round(dt, 3), mount_rc=m.returncode, temp=sh("grep -H . /sys/fs/btrfs/*-*/temp_fsid"))
    # XFS image clone, for comparison
    sh("truncate -s 400M /s/x1; mkfs.xfs -q /s/x1; cp --reflink=always /s/x1 /s/x2; mkdir -p /b/x1 /b/x2; mount -o loop /s/x1 /b/x1")
    a = sh("mount -o loop /s/x2 /b/x2", check=False); b = sh("mount -o loop,nouuid /s/x2 /b/x2", check=False)
    R(t="uuid", step="XFS image clone", plain_rc=a.returncode, nouuid_rc=b.returncode)
    # does the kernel log anything bad
    R(t="uuid", dmesg=sh("dmesg | grep -iE 'btrfs|xfs' | grep -iE 'error|corrupt|warn|temp-fsid' | tail -8", check=False).stdout)


# ---------------------------------------------------------------- 2. file tree
def make_tree(root, files):
    rnd = random.Random(1); os.makedirs(root + "/big")
    for i in range(files):
        d = f"{root}/d{i % 997}/s{i % 13}"
        os.makedirs(d, exist_ok=True)
        with open(f"{d}/f{i}", "wb") as f: f.write(rnd.randbytes(rnd.choice((200, 900, 3000, 9000, 20000))))
    for i in range(4):
        with open(f"{root}/big/pack{i}", "wb") as f: f.write(rnd.randbytes(50 << 20))


def t_tree(files=60000):
    for s in ("xfs", "btrfs", "xfs+btrfs", "zfs", "thin", "xfs+ext4"):
        o = setup(s); make_tree(o, files); sh("sync"); u0 = used(s); br, dl = [], []
        size = int(sh(f"du -s --block-size=1 {o} | cut -f1"))
        for n in range(1, 6):
            t = time.monotonic(); p = branch(s, n); br.append(time.monotonic() - t)
        cnt = int(sh(f"find {p} -type f | wc -l")); u5 = used(s)
        for n in range(1, 6):
            t = time.monotonic(); drop(s, n); dl.append(time.monotonic() - t)
        R(t="tree", stack=s, files=files, tree_mb=size >> 20, branch_s=[round(x, 3) for x in br], drop_s=[round(x, 3) for x in dl],
          mb_per_branch=round((u5 - u0) / 5 / 2**20, 1), files_in_branch=cnt)
        if s == "xfs+btrfs":
            br = []
            for n in (11, 12, 13):
                t = time.monotonic(); image_branch(n); br.append(time.monotonic() - t)
            R(t="tree", stack="xfs+btrfs whole image", branch_s=[round(x, 3) for x in br], mb_per_branch=round((used(s) - u0) / 3 / 2**20, 1))
            sh("btrfs -q subvolume create /b/0/p")
            f = "/b/0/o/big/pack0"
            R(t="cross", hardlink_across_subvolumes=sh(f"ln {f} /b/0/p/l", check=False).stderr.strip(), reflink_across_subvolumes_rc=sh(f"cp --reflink=always {f} /b/0/p/r", check=False).returncode,
              reflink_image_to_host=sh(f"cp --reflink=always {f} /s/r", check=False).stderr.strip()[-90:],
              reflink_image_to_image=sh(f"cp --reflink=always {f} /b/11/r", check=False).stderr.strip()[-90:])


# ---------------------------------------------------------------- 3. does cloning get slower, and does it stall writers
def t_extents():
    """Random 4k writes break one file into many pieces. Clone time and writer stall against piece count."""
    sh("apt-get -y -q install fio >/dev/null 2>&1", check=False)
    for s in ("xfs", "btrfs", "xfs+btrfs"):
        o = setup(s); target = f"{o}/disk.raw"
        sh(f"fio --name=l --filename={target} --size=2G --rw=write --bs=1M --direct=1 --end_fsync=1 >/dev/null")
        if s == "xfs+btrfs": target = "/s/img/0.img"
        for rnd in range(5):
            if rnd:  # one branch stays alive while random writes land: the worst case for pieces
                sh(f"fio --name=r --filename={o}/disk.raw --size=2G --rw=randwrite --bs=4k --iodepth=32 --ioengine=libaio --direct=1 --io_size={96 * rnd}M >/dev/null")
            sh("sync"); ext = int(re.search(r"(\d+) extents? found", sh(f"filefrag {target}")).group(1))
            stall = []; stop = threading.Event()
            def writer():
                fd = os.open(f"{o}/disk.raw", os.O_WRONLY)
                while not stop.is_set():
                    t = time.monotonic(); os.pwrite(fd, b"x" * 4096, 4096 * random.randrange(500000)); os.fdatasync(fd); stall.append(time.monotonic() - t)
                os.close(fd)
            th = threading.Thread(target=writer); th.start(); time.sleep(1); base = max(stall)
            t = time.monotonic()
            if s == "btrfs": sh(f"btrfs -q subvolume snapshot {o} /s/snap{rnd}")
            elif s == "xfs": sh(f"cp --reflink=always {target} /s/clone{rnd}")
            else: sh(f"cp --reflink=always {target} /s/img/c{rnd}.img")
            dt = time.monotonic() - t; time.sleep(0.5); stop.set(); th.join()
            R(t="extents", stack=s, round=rnd, pieces=ext, clone_s=round(dt, 3), worst_write_before_s=round(base, 4), worst_write_during_s=round(max(stall), 4))
        sh("echo 3 > /proc/sys/vm/drop_caches")
        R(t="extents", stack=s, seq_read_mb_s=round(2048 / timed(f"fio --name=q --filename={o}/disk.raw --rw=read --bs=1M --direct=1 --size=2G >/dev/null")))


# ---------------------------------------------------------------- Postgres
def pg(cmd): return sh(f"cd /tmp && sudo -u postgres {cmd}")


def pg_new(d, scale):
    sh(f"install -d -o postgres -g postgres -m 700 {d}/pg")
    pg(f"{PGB}/initdb -D {d}/pg -A trust --no-sync >/dev/null")
    with open(f"{d}/pg/postgresql.conf", "a") as f:
        f.write("shared_buffers=128MB\nmax_wal_size=512MB\ncheckpoint_timeout=60s\nunix_socket_directories='/tmp'\nlisten_addresses=''\n"
                "summarize_wal=off\nlog_min_messages=warning\nfile_copy_method=clone\nautovacuum_naptime=10s\n")
    pg_start(d); pg(f"{PGB}/pgbench -h /tmp -i -q -s {scale} postgres >/dev/null 2>&1")
    pg('psql -h /tmp -qc "create extension amcheck; create table ack(n bigint primary key, pad text)" postgres')
    sh("sync")  # initdb ran with --no-sync; a power-cut image would otherwise rightly miss the config


def pg_start(d, port=5432):
    p = sh(f"cd /tmp && sudo -u postgres {PGB}/pg_ctl -s -w -t 120 -D {d}/pg -o '-p {port}' -l /tmp/pg{port}.log start", check=False)
    return p.returncode


def pg_stop(d, mode="fast"): sh(f"cd /tmp && sudo -u postgres {PGB}/pg_ctl -s -w -m {mode} -D {d}/pg stop", check=False)


def verify(d, acked, port):
    """Start the branch and ask it whether it is a sane database that has every acknowledged commit."""
    sh(f"rm -f {d}/pg/postmaster.pid; rm -f /tmp/pg{port}.log")
    if pg_start(d, port): return {"ok": False, "why": "does not start: " + sh(f"tail -3 /tmp/pg{port}.log", check=False).stdout[-300:]}
    q = lambda s: sh(f"cd /tmp && sudo -u postgres psql -h /tmp -p {port} -Atc \"{s}\" postgres", check=False)
    bad = []
    s = q("select (select sum(abalance) from pgbench_accounts),(select sum(bbalance) from pgbench_branches),(select sum(tbalance) from pgbench_tellers),(select coalesce(sum(delta),0) from pgbench_history)")
    if s.returncode or len(set(s.stdout.strip().split("|"))) != 1: bad.append("balances " + (s.stdout + s.stderr).strip()[-160:])
    a = q("select count(*), coalesce(max(n),0) from ack"); 
    if a.returncode: bad.append("ack " + a.stderr[-160:]); got = -1
    else:
        c, got = map(int, a.stdout.strip().split("|"))
        if c != got: bad.append(f"gap in acks {c} != {got}")
        if got < acked: bad.append(f"lost commits: has {got}, acknowledged {acked}")
    c = sh(f"cd /tmp && sudo -u postgres {PGB}/pg_amcheck -h /tmp -p {port} --heapallindexed -d postgres", check=False)
    if c.returncode: bad.append("amcheck " + (c.stdout + c.stderr).strip()[-200:])
    pg_stop(d)
    return {"ok": not bad, "why": "; ".join(bad), "ack": [acked, got]}


class Acker(threading.Thread):
    """Commits 1,2,3... and remembers the last number Postgres said was safe."""
    def __init__(s): super().__init__(); s.n = 0; s.stop = False; s.lat = []
    def run(s):
        import psycopg2
        c = psycopg2.connect(host="/tmp", dbname="postgres", user="postgres"); c.autocommit = True; k = c.cursor()
        while not s.stop:
            t = time.monotonic()
            k.execute("insert into ack values (%s, repeat('x', 200))", (s.n + 1,)); s.n += 1
            s.lat.append((t, time.monotonic() - t))


def backup_mode_copy(src, dst):
    """Postgres's own online-copy procedure, with reflinks instead of real copies."""
    import psycopg2
    c = psycopg2.connect(host="/tmp", dbname="postgres", user="postgres"); c.autocommit = True; k = c.cursor()
    k.execute("select pg_backup_start('branch', true)")
    # everything but WAL first, WAL last: the end-of-backup record must be in the copy
    sh(f"install -d -o postgres -g postgres -m 700 {dst} {dst}/pg {dst}/pg/pg_wal && cd {src}/pg && "
       f"find . -mindepth 1 -maxdepth 1 ! -name pg_wal ! -name postmaster.pid ! -name postmaster.opts -exec cp -a --reflink=always {{}} {dst}/pg/ \\; 2>/tmp/cp.err || grep -qv 'No such file' /tmp/cp.err || true")
    k.execute("select labelfile from pg_backup_stop(false)"); label = k.fetchone()[0]
    sh(f"cp -a --reflink=always {src}/pg/pg_wal/. {dst}/pg/pg_wal/")
    with open(f"{dst}/pg/backup_label", "w") as f: f.write(label)
    sh(f"chown postgres:postgres {dst}/pg/backup_label")


class Checkpointer(threading.Thread):
    """Checkpoints without pause. A copy that is not one instant then really does mix two moments."""
    def __init__(s): super().__init__(); s.stop = False; s.n = 0
    def run(s):
        import psycopg2
        c = psycopg2.connect(host="/tmp", dbname="postgres", user="postgres"); c.autocommit = True; k = c.cursor()
        while not s.stop: k.execute("checkpoint"); s.n += 1; time.sleep(0.02)


def t_hot(rounds=12, hostile=0):
    """Branch a busy database again and again. How many branches are good, and how long do commits stop?"""
    M_ = {
        "xfs: plain cp --reflink (wrong on purpose)": ("xfs", lambda o, n: branch("xfs", n)),
        "xfs: backup mode + reflink": ("xfs", lambda o, n: (backup_mode_copy(o, f"{M}/b{n}"), f"{M}/b{n}")[1]),
        "btrfs: snapshot": ("btrfs", lambda o, n: branch("btrfs", n)),
        "xfs+btrfs: inner snapshot": ("xfs+btrfs", lambda o, n: branch("xfs+btrfs", n)),
        "xfs+btrfs: reflink the live image, no freeze": ("xfs+btrfs", lambda o, n: image_branch(n) + "/o"),
        "xfs+btrfs: freeze, reflink the image, thaw": ("xfs+btrfs", lambda o, n: (sh(f"fsfreeze -f /b/0; cp --reflink=always /s/img/0.img /s/img/{n}.img; r=$?; fsfreeze -u /b/0; mkdir -p /b/{n}; exit $r"),
                                                       sh(f"mount -o noatime {attach(f'/s/img/{n}.img')} /b/{n}"), f"/b/{n}/o")[2]),
        "xfs+ext4: reflink the live image, no freeze": ("xfs+ext4", lambda o, n: image_branch(n) + "/o"),
        "zfs: snapshot + clone": ("zfs", lambda o, n: branch("zfs", n)),
    }
    for name, (stack, f) in M_.items():
        o = setup(stack); pg_new(o, 10)
        load = subprocess.Popen(f"cd /tmp && exec sudo -u postgres {PGB}/pgbench -h /tmp -n -c 4 -j 2 -T 3000 postgres >/tmp/pgb.log 2>&1", shell=True)
        ck = Checkpointer()
        if hostile: ck.start()
        a = Acker(); a.start(); time.sleep(4); good, whys, secs, stalls, checks = 0, [], [], [], 0
        for n in range(1, rounds + 1):
            acked = a.n; t0 = time.monotonic()
            try: p = f(o, n)
            except Exception as e: whys.append("branch failed: " + str(e)[-160:]); continue
            t1 = time.monotonic(); secs.append(t1 - t0); time.sleep(0.3)
            stalls.append(max([d for t, d in a.lat if t + d >= t0 and t <= t1] or [0]))
            v = verify(p, acked, 5433); good += v["ok"]; checks += 1
            if not v["ok"]: whys.append(v["why"])
            if "image" in name or stack == "xfs+ext4":
                L = sh(f"findmnt -no SOURCE /b/{n}"); sh(f"umount /b/{n}")
                fs = sh(f"btrfs check --readonly {L}" if "btrfs" in stack else f"e2fsck -fn {L}", check=False)
                if fs.returncode: good -= v["ok"]; whys.append("fsck: " + (fs.stdout + fs.stderr)[-200:])
                sh(f"losetup -d {L}; rm /s/img/{n}.img")
            else: drop(stack, n)
            time.sleep(0.5)
        a.stop = ck.stop = True; a.join(); load.terminate()
        if hostile: ck.join()
        R(t="hot", checkpoints=ck.n, method=name, good=good, of=rounds, branch_s=round(statistics.median(secs or [0]), 3), worst_commit_stall_s=round(max(stalls or [0]), 3),
          normal_commit_ms=round(statistics.median(d for _, d in a.lat) * 1000, 2), commits=a.n, problems=whys[:4])
    if hostile: return
    # PG18 native, per database, needs an idle template
    o = setup("xfs"); pg_new(o, 40)
    pg("psql -h /tmp -qc 'create database tpl' postgres"); pg(f"{PGB}/pgbench -h /tmp -i -q -s 40 tpl >/dev/null 2>&1")
    u = used("xfs"); t1 = timed("cd /tmp; sudo -u postgres psql -h /tmp -qc 'create database c1 template tpl strategy file_copy' postgres"); u1 = used("xfs")
    t2 = timed("cd /tmp; sudo -u postgres psql -h /tmp -qc 'create database c2 template tpl strategy wal_log' postgres"); u2 = used("xfs")
    R(t="pg18clone", db_mb=int(pg("psql -h /tmp -Atc \"select pg_database_size('tpl')>>20\" postgres")), clone_s=round(t1, 2), clone_mb=(u1 - u) >> 20, walcopy_s=round(t2, 2), walcopy_mb=(u2 - u1) >> 20)


def bench(secs):
    d0 = disk(); out = pg(f"{PGB}/pgbench -h /tmp -n -c 4 -j 2 -T {secs} -r postgres 2>&1"); sh("sync"); d1 = disk()
    n = int(re.search(r"actually processed: (\d+)", out).group(1))
    return {"tps": round(float(re.search(r"tps = ([\d.]+)", out).group(1))), "kb_per_tx": round((d1["w_bytes"] - d0["w_bytes"]) / n / 1024, 1),
            "ios_per_tx": round((d1["w_ios"] - d0["w_ios"]) / n, 2), "flush_per_tx": round((d1["flush"] - d0["flush"]) / n, 2)}


def t_perf(rounds=3, secs=45, thin_only=0):
    stacks = ["xfs", "thin"] if thin_only else ["xfs", "btrfs", "btrfs-nocow", "zfs", "thin", "xfs+btrfs", "xfs+btrfs-nocow", "xfs+ext4"]
    for r in range(rounds):
        random.Random(r).shuffle(stacks)
        for s in stacks:
            try:
                o = setup(s, flush_ms=1); pg_new(o, 60); pg(f"{PGB}/pgbench -h /tmp -n -c 4 -j 2 -T 20 postgres >/dev/null 2>&1")
                a = bench(secs)
                if s == "xfs": backup_mode_copy(o, f"{M}/b1")
                else: branch(s, 1)
                u = used(s); b = bench(secs); grown = used(s) - u
                R(t="perf", stack=s, round=r, before=a, after_branch=b, grew_mb=grown >> 20)
                if s in ("xfs+btrfs", "xfs+btrfs-nocow"):
                    sh("cp --reflink=always /s/img/0.img /s/img/9.img"); R(t="perf", stack=s + " (inner + image branch)", round=r, before=a, after_branch=bench(secs))
            except Exception as e: R(t="perf", stack=s, round=r, error=str(e)[-400:])


# ---------------------------------------------------------------- 6. disk full
def t_full(only_new=0):
    """Fill the outermost layer while a database works, then make room and see who comes back."""
    global RESERVE
    for s in ("thin", "xfs+btrfs reserved", "xfs+btrfs reserved, then branched") if only_new else ("xfs", "btrfs", "zfs", "thin", "xfs+btrfs", "xfs+btrfs reserved", "xfs+ext4"):
        RESERVE = "reserved" in s; name, s = s, s.split()[0]
        sh("rm -f /tmp/pg5432.log")  # the first full run kept one log, so its error counts add up across stacks
        o = setup(s); pg_new(o, 10)
        if "branched" in name: sh("sync; cp --reflink=always /s/img/0.img /s/img/1.img")
        if s == "thin":  # another volume in the same pool eats the space
            sh("lvcreate -q -y -V 12G -T sv/p -n eater && udevadm settle && mkfs.xfs -q /dev/sv/eater && mkdir -p /b/e && mount -o discard /dev/sv/eater /b/e"); fill = "/b/e/fill"
        else: fill = f"{M}/fill"
        load = subprocess.Popen(f"cd /tmp && exec sudo -u postgres {PGB}/pgbench -h /tmp -n -c 4 -j 2 -T 90 postgres >/tmp/pgb.log 2>&1", shell=True)
        a = Acker(); a.daemon = True
        threading.excepthook = lambda e: None
        a.start(); time.sleep(3)
        sh(f"cat /dev/zero > {fill}; sync -f {fill}", check=False, timeout=400)
        inner = sh(f"df -h --output=avail {o} | tail -1").strip()
        if s == "thin": inner += " (pool " + sh("lvs --noheadings -o data_percent sv/p").strip() + "% full)"
        time.sleep(25); acked = a.n
        rw = sh(f"touch {o}/probe && sync {o}/probe", check=False, timeout=200)
        ro = sh("grep -E ' (/s|/b/0) ' /proc/mounts | awk '{print $2, substr($4,1,2)}'", check=False).stdout.split("\n")
        pgup = sh("cd /tmp && timeout 10 sudo -u postgres psql -h /tmp -Atc 'select 1' postgres", check=False).stdout.strip() == "1"
        err = sh("cd /tmp; tail -400 /tmp/pg5432.log | grep -oE 'No space left on device|Input/output error|Read-only file system' | sort | uniq -c", check=False).stdout.split("\n")
        kern = sh("dmesg | tail -60 | grep -iE 'btrfs|ext4|xfs|I/O error|thin' | tail -4", check=False).stdout
        a.stop = True; sh("pkill -9 -x pgbench; pkill -9 -x postgres; sleep 1", check=False)
        sh(f"rm -f {fill}; sync; true", check=False)
        if s == "thin": sh("umount /b/e; lvremove -q -f sv/eater; true", check=False)
        auto = sh(f"touch {o}/probe2 && sync {o}/probe2", check=False, timeout=200).returncode == 0
        fsck = ""
        if not auto or "+" in s:
            if "+" in s:
                sh("umount -l /b/0; losetup -D; sleep 1; true", check=False); L = attach("/s/img/0.img"); m = sh(f"mount {L} /b/0", check=False)
            else: sh(f"umount -l {M}; sleep 1", check=False); m = sh(f"mount {'/dev/sv/o' if s == 'thin' else DEV} {M}", check=False)
            fsck = f"remount rc={m.returncode} {m.stderr[-160:]}"
        R(t="full", stack=name, inner_free_when_full=inner, write_error=rw.stderr.strip()[-80:], mounts=[x for x in ro if x], db_answers=pgup, db_errors=[x.strip() for x in err if x], kernel=kern[-420:],
          writable_after_space_freed_without_help=auto, repair=fsck, database_after=verify(o, acked, 5433))


# ---------------------------------------------------------------- 7. does space come back
def t_reclaim():
    o = setup("xfs+btrfs"); base = used("xfs+btrfs")
    snap = lambda step: R(t="reclaim", step=step, xfs_used_mb=(used("xfs+btrfs") - base) >> 20, image_mb=int(sh("du -m /s/img/0.img | cut -f1")), inner_used_mb=int(sh("df -m --output=used /b/0 | tail -1")))
    sh(f"dd if=/dev/urandom of={o}/a bs=1M count=1500 status=none"); snap("1.5 GB written inside")
    sh("btrfs -q subvolume snapshot /b/0/o /b/0/b1; dd if=/dev/urandom of=/b/0/b1/c bs=1M count=500 status=none"); snap("branch made, 500 MB written in it")
    sh("btrfs -q subvolume delete -c /b/0/b1; btrfs subvolume sync /b/0"); snap("branch deleted, at once")
    for w in (10, 50): time.sleep(w); snap(f"{w} s later, discard=async")
    t = timed("fstrim /b/0"); snap(f"after fstrim ({t:.1f} s)")
    sh("cp --reflink=always /s/img/0.img /s/img/1.img"); sh(f"rm {o}/a; sync; btrfs filesystem sync /b/0; fstrim /b/0"); snap("image branched, then the 1.5 GB deleted in the original")
    sh("rm /s/img/1.img"); snap("image branch deleted")
    # quota numbers on shared data
    setup("xfs"); sh(f"umount {M}; mount -o prjquota {DEV} {M}; mkdir {M}/p; xfs_quota -xc 'project -s -p {M}/p 7' {M} >/dev/null; dd if=/dev/zero of={M}/p/a bs=1M count=200 status=none; for i in 1 2 3; do cp --reflink=always {M}/p/a {M}/p/b$i; done; sync")
    R(t="quota", fs="xfs project quota", three_reflinks_of_200mb=sh(f"xfs_quota -xc 'report -p -N -b' {M} | grep '#7'"), really_used_mb=used("xfs") >> 20)
    setup("btrfs"); sh(f"btrfs quota enable --simple {M}; btrfs -q subvolume create {M}/q; dd if=/dev/urandom of={M}/q/a bs=1M count=200 status=none; btrfs -q subvolume snapshot {M}/q {M}/r; dd if=/dev/urandom of={M}/r/n bs=1M count=50 status=none; sync")
    R(t="quota", fs="btrfs simple quota", report=sh(f"btrfs qgroup show --mbytes {M}"))


if __name__ == "__main__":
    globals()["t_" + sys.argv[1]](*map(int, sys.argv[2:]))
    teardown()
