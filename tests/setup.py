#!/usr/bin/env python3
"""Sets this machine up for real and breaks it in the ways that matter. Only on a throwaway machine, as a user with sudo."""
import fcntl, json, os, pty, select, shlex, struct, subprocess, sys, termios, threading, time

if not os.path.exists("/etc/stellaros-disposable"): sys.exit("refused: not a throwaway machine")
HERE = os.path.dirname(os.path.abspath(__file__)); BIN = "env STELLAROS_LIST=path:/var/tmp/list " + shlex.quote(os.path.abspath(sys.argv[1])); AGENTS = "/srv/agents"; IMAGE = "/var/lib/stellaros/agents.btrfs"


def sh(cmd, ok=True):
    p = subprocess.run(["bash", "-c", cmd], capture_output=True, text=True)
    if ok and p.returncode: sys.exit(f"FAILED {cmd}\n{p.stdout}\n{p.stderr}")
    return p


# an install that takes too long says nothing itself: is it waiting for a lock, downloading, or stuck in a package?
APT = """date; ps -eo pid,ppid,etimes,stat,wchan:20,args --forest | grep -E '[a]pt|[d]pkg|[u]nattended'; sudo fuser -v /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock 2>&1
sudo ls -lt /var/cache/apt/archives/partial /var/lib/apt/lists/partial 2>&1 | head -20; sudo tail -n 12 /var/log/apt/history.log; sudo tail -n 25 /var/log/apt/term.log; sudo tail -n 5 /var/log/unattended-upgrades/unattended-upgrades.log; sudo ss -tnp | grep -E 'apt|http'"""


def watch():
    while True:
        time.sleep(10)
        if sh("ps -C apt-get -o etimes= | awk '$1 > 60' | grep -q .", ok=False).returncode == 0: print("SLOW\n" + sh(APT, ok=False).stdout, flush=True); time.sleep(60)


threading.Thread(target=watch, daemon=True).start()


def check(what, good, p):
    print("ok  " if good else "FAIL", what, flush=True)
    if not good: sys.exit(f"{p.returncode}\n{p.stdout}\n{p.stderr}")


def level(name): return {c["name"]: c["level"] for c in json.loads(sh(f"sudo {BIN} check --json", ok=False).stdout)["checks"]}.get(name)
# with a strict umask, as on a hardened machine: agents must be able to read what it writes all the same
setup = lambda *a: sh(f"umask 077; sudo {BIN} setup {' '.join(a)}", ok=False)


def screens(keys):
    """Runs the screens in a terminal of 100 by 30 and presses these keys, one by one. What it did not get to press is in args. After a quarter of an hour they are stopped."""
    me, other = pty.openpty(); fcntl.ioctl(other, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0)); out = b""
    p = subprocess.Popen(["bash", "-c", f"sudo timeout --foreground -s KILL 900 {BIN}"], stdin=other, stdout=other, stderr=other, start_new_session=True); os.close(other)
    while True:
        ready = select.select([me], [], [], 1)[0]
        try: more = os.read(me, 65536) if ready else b""
        except OSError: break  # it ended
        out += more
        if ready and not more: break
        if not ready and keys and b"StellarOS" in out: os.write(me, keys[0].encode()); keys = keys[1:]
    return subprocess.CompletedProcess(keys, p.wait(), out.decode(errors="replace").replace("\r\n", "\n"), "")


# the list of this checkout, not the one that is out there
sh(f"rm -rf /var/tmp/list && mkdir /var/tmp/list && cp {HERE}/../flake.nix {HERE}/../flake.lock /var/tmp/list")
# as on a machine that keeps such files on another disk
sh("sudo mkdir -p /var/elsewhere && sudo ln -sfn /var/elsewhere /var/lib/stellaros")
p = sh(f"{BIN} check", ok=False); check("a bare machine is not ready, and says what to do", p.returncode and "setup --size" in p.stdout, p)
p = sh(f"{BIN} setup --size 2", ok=False); check("setup needs root", p.returncode and "needs root" in p.stderr, p)
p = setup("--size", "2", "--user", "root"); check("agents never run as root", p.returncode and "not root" in p.stderr, p)
p = setup("--size", "999999"); check("the system disk keeps 20% free", p.returncode and "At most" in p.stderr and not os.path.exists(IMAGE), p)
sh(f"sudo mkdir -p {AGENTS} && sudo touch {AGENTS}/mine"); p = setup("--size", "2"); check("files that are in the way are not hidden", p.returncode and "Move them away" in p.stderr, p); sh(f"sudo rm {AGENTS}/mine")
p = setup(); check("asks for a size", p.returncode and "--size" in p.stderr, p)
# before 5.19, as in Ubuntu 22.04, the kernel cannot protect the image, and check warns of that
OLD = tuple(map(int, os.uname().release.split(".")[:2])) < (5, 19); SAFE = "warn" if OLD else "ok"
modes, busy = set(), True


def peek():
    while busy:
        try: modes.add(oct(os.stat(IMAGE + ".new").st_mode & 0o777))
        except OSError: pass


peeking = threading.Thread(target=peek); peeking.start()
p = setup("--size", "2"); busy = False; peeking.join(); check("nobody else can open the image while it is made", modes == {"0o600"}, subprocess.CompletedProcess("", 0, str(modes), ""))
check("sets the machine up", p.returncode == 0 and "Ready" in p.stdout, p)
p = setup(); check("again: changes nothing", p.returncode == 0 and not p.stdout.startswith("changed"), p)
p = sh(f"btrfs -q subvolume create {AGENTS}/a && echo work > {AGENTS}/a/f && btrfs -q subvolume snapshot {AGENTS}/a {AGENTS}/b && btrfs -q subvolume delete {AGENTS}/b && cat {AGENTS}/a/f", ok=False); check("an ordinary user copies and deletes there", p.stdout == "work\n", p)
p = sh("stat -c '%a %U' " + IMAGE + " || sudo stat -c '%a %U' " + IMAGE, ok=False); check("nobody else reads the image", p.stdout == "600 root\n", p)

# as after a restart: nothing mounted, nothing attached, the service starts
sh(f"sudo systemctl stop stellaros-storage; sudo umount {AGENTS}; sudo losetup -j {IMAGE} | cut -d: -f1 | xargs -r sudo losetup -d"); p = sh(f"{BIN} check", ok=False); check("not mounted: not ready", p.returncode and "no btrfs" in p.stdout, p)
sh(f"sudo touch {AGENTS}/stray"); p = sh("sudo systemctl start stellaros-storage", ok=False); check("the service hides no files either", p.returncode and sh(f"ls {AGENTS}").stdout == "stray\n", p); sh(f"sudo rm {AGENTS}/stray")
sh("sudo systemctl start stellaros-storage"); p = sh(f"{BIN} check && cat {AGENTS}/a/f", ok=False); check("the service brings it back, with the work in it", p.returncode == 0 and p.stdout.endswith("work\n"), p)
before = sh(f"stat -c %b {IMAGE}").stdout; sh(f"sudo fstrim {AGENTS}", ok=False); after = sh(f"stat -c %b {IMAGE}")
if OLD: check("a disk clean-up inside gives reserved space away with this kernel, and that is noticed", after.stdout != before and level("image") == "fail", after); setup()
else: check("a disk clean-up inside gives no reserved space away", after.stdout == before, after)

loop = sh(f"findmnt -no SOURCE {AGENTS}").stdout.strip().removeprefix("/dev/"); sh(f"sudo losetup --list | grep -q {loop} && sudo fallocate -p -o 1800M -l 64M {IMAGE}"); check("lost space is noticed", level("image") == "fail", p)
p = setup(); check("and taken back", p.returncode == 0 and level("image") == SAFE, p)
p = sh(f"cat {AGENTS}/a/f && sudo btrfs scrub start -B {AGENTS}", ok=False); check("with nothing damaged", p.returncode == 0 and p.stdout.startswith("work\n"), p)
sh(f"sudo cp --reflink=auto {IMAGE} {IMAGE}.copy"); shared = "shared" in sh(f"sudo filefrag -v {IMAGE}").stdout; p = sh(f"sudo {BIN} check", ok=False); check(f"a copy that shares its space is noticed (this disk can: {shared})", shared == ("shares its space" in p.stdout), p); sh(f"sudo rm {IMAGE}.copy")
for now, do in ("", "true"), (", also while it is not mounted", f"sudo umount {AGENTS}"):
    sh(f"sudo systemctl is-enabled stellaros-storage && sudo systemctl disable stellaros-storage && {do}"); off = level("at the start"); p = setup(); check("a disk that would be gone after a restart is noticed and put right" + now, off == "warn" and p.returncode == 0 and "mounted at every start" in p.stdout and level("at the start") is None, p); sh("sudo systemctl is-enabled stellaros-storage")

# undone, with the very commands from the README
readme = open(HERE + "/../README.md").read(); undo = readme.split("To take that file back")[1].split("```bash\n")[1].split("```")[0]
def undone(): p = sh(undo, ok=False); check("the README says how to undo it", p.returncode == 0 and not os.path.exists(IMAGE) and "agents.btrfs" not in sh("sudo losetup --list; mount").stdout, p)
busy = subprocess.Popen(["sleep", "600"], cwd=AGENTS); p = sh(undo, ok=False); check("and deletes nothing while something uses it", p.returncode and os.path.exists(IMAGE) and sh(f"cat {AGENTS}/a/f").stdout == "work\n", p); busy.kill(); busy.wait()
undone(); p = screens("2 4\r"); check("the screens: a part of this system's disk", p.returncode == 0 and "changed  reserved" in p.stdout and level("image") == SAFE, p); undone()

# a btrfs disk of your own instead
sh(f"truncate -s 1G /var/tmp/own && mkfs.btrfs -q /var/tmp/own && sudo mount -o loop /var/tmp/own {AGENTS}")
p = setup("--size", "2"); check("your own disk: --size is refused, not ignored", p.returncode and "cannot limit" in p.stderr, p)
p = setup(); check("your own disk is used as it is", p.returncode == 0 and not os.path.exists(IMAGE) and os.stat(AGENTS).st_uid == os.getuid(), p)

# a whole disk. The kernel can pretend to have one
if sh("sudo modprobe scsi_debug dev_size_mb=600 add_host=1 vpd_use_hostno=0", ok=False).returncode: sys.exit("FAIL no pretend disk on this machine: scsi_debug")
sh("sudo udevadm settle"); disks = json.loads(sh("lsblk -J -d -o PATH,MODEL,SERIAL").stdout)["blockdevices"]
DEV, SERIAL = next((d["path"], d["serial"]) for d in disks if "scsi_debug" in (d["model"] or "")); SYSTEM = sh("lsblk -nrso PATH,TYPE /dev/block/$(mountpoint -d /) | awk '$2 == \"disk\" {print $1; exit}'").stdout.strip()
check("the test knows the system's disk", SYSTEM, sh("mountpoint -d /; findmnt /; lsblk -o NAME,PATH,TYPE,PKNAME,MAJ:MIN,MOUNTPOINTS; ls -l /dev/root /dev/block", ok=False))
p = setup("--disk", DEV); check("a second disk is refused while agents have one", p.returncode and "have a disk already" in p.stderr, p)
sh(f"sudo umount {AGENTS}")
p = setup("--disk", SYSTEM, "--wipe", "x"); check("never the system's disk", p.returncode and "never wiped" in p.stderr, p)
p = setup("--disk", DEV); check("asks for the serial number, also if the disk looks empty", p.returncode and "gone for good" in p.stderr and "looks empty" in p.stderr, p)
p = setup("--disk", DEV, "--size", "2"); check("a disk or a size, not both", p.returncode and "choose one" in p.stderr, p)
sh(f"echo 'label: gpt\n,,L' | sudo sfdisk -q {DEV} && sudo udevadm settle && sudo mkfs.ext4 -q -L photos {DEV}1 && sudo mkdir -p /mnt/photos && sudo mount {DEV}1 /mnt/photos && echo me | sudo tee /mnt/photos/me")
p = setup("--disk", DEV, "--wipe", SERIAL); check("never a mounted disk, even with its serial number", p.returncode and "never wiped" in p.stderr, p)
# the same disk on a second cable: the kernel sees another disk that nobody uses
ADD = "/sys/bus/pseudo/drivers/scsi_debug/add_host"; before = set(sh("lsblk -dno PATH").stdout.split()); sh(f"echo 1 | sudo tee {ADD}; sleep 2; sudo udevadm settle")
TWIN = (set(sh("lsblk -dno PATH").stdout.split()) - before).pop(); same = sh(f"lsblk -dno SERIAL {DEV} {TWIN}").stdout.split(); p = setup("--disk", TWIN, "--wipe", SERIAL); check("nor a mounted disk by its second name", same == [SERIAL, SERIAL] and p.returncode and "same disk" in p.stderr, p)
sh(f"echo -1 | sudo tee {ADD}; sleep 1; sudo udevadm settle")
# mounted where only another process sees it, as in a container
sh("sudo systemd-run -q --unit=hides -p PrivateMounts=yes -p MountFlags=private sleep 600; sleep 1; sudo umount /mnt/photos")
hidden = "photos" not in sh(f"lsblk -no MOUNTPOINTS {DEV}").stdout; p = setup("--disk", DEV, "--wipe", SERIAL); check("nor one that only a container uses", hidden and p.returncode and "never wiped" in p.stderr, p)
sh("sudo systemctl stop hides; sleep 1")
p = setup("--disk", DEV); check("files on it: asks for the serial number, and names it", p.returncode and "gone for good" in p.stderr and SERIAL in p.stderr, p)
p = setup("--disk", DEV, "--wipe", "wrong"); check("a wrong serial number is refused", p.returncode and "gone for good" in p.stderr, p)
p = sh(f"sudo mount {DEV}1 /mnt/photos && cat /mnt/photos/me; sudo umount /mnt/photos", ok=False); check("all that changed nothing on it", p.stdout == "me\n", p)
p = sh(f"sudo {BIN} disks"); check("the list shows it", any(l.startswith("ask ") and DEV in l for l in p.stdout.splitlines()) and "photos" in p.stdout and any(l.startswith("no ") and SYSTEM + " " in l for l in p.stdout.splitlines()), p)
sh(f"echo 'UUID=0b1d6a5c-0000-4000-8000-000000000000 {AGENTS} btrfs nofail 0 0' | sudo tee -a /etc/fstab")  # as after an interrupted try
p = setup("--disk", DEV, "--wipe", SERIAL); left = sh(f"sudo blockdev --rereadpt {DEV}; sudo udevadm settle; lsblk -nro NAME {DEV}", ok=False).stdout.split(); check("with the right one it becomes the agents' disk, with no old partitions", len(left) == 1 and p.returncode == 0 and f"btrfs on {DEV}" in p.stdout and "at the start" not in p.stdout, p)
p = sh(f"echo work > {AGENTS}/f && sudo umount {AGENTS} && sudo mount -a && cat {AGENTS}/f; sudo findmnt --verify --fstab 2>&1", ok=False); check("and comes back as at a start, with a clean fstab", p.stdout.startswith("work\n") and "0 parse errors" in p.stdout and AGENTS not in p.stdout, p)
sh("sudo cp /etc/fstab /tmp/fstab && sudo sed -i 's/^UUID=[^ ]* .srv.agents /UUID=0b1d6a5c-0000-4000-8000-000000000000 \\/srv\\/agents /' /etc/fstab"); p = sh(f"{BIN} check", ok=False); check("a wrong line in fstab is noticed", "gone after a restart" in p.stdout, p); sh("sudo cp /tmp/fstab /etc/fstab")
p = setup(); check("again: changes nothing", p.returncode == 0 and not p.stdout.startswith("changed"), p)

# what a person can choose
listen = lambda: sh("sudo ss -Hltnu | awk '{print $1, $5}' | sort -u").stdout; before = listen()
state = lambda: {l.split()[1]: l.split()[0] for l in sh(f"{BIN} options").stdout.splitlines()}
sh("sudo swapoff -a && sudo systemctl unmask sleep.target suspend.target hibernate.target hybrid-sleep.target && sudo systemctl disable --now apt-daily.timer apt-daily-upgrade.timer && echo 'APT::Periodic::Unattended-Upgrade \"0\";' | sudo tee /etc/apt/apt.conf.d/20auto-upgrades; echo 'APT::Periodic::Enable \"0\";' | sudo tee /etc/apt/apt.conf.d/15off")
p = setup("--with", "swap,nonsense"); check("an unknown option stops it before anything changes", p.returncode and "nonsense" in p.stderr and state()["swap"] == "-", p)
# what GitHub's machines have already, and something of the person's own in the way
sh("sudo rm -f /usr/local/bin/{node,npm,npx,bun,bunx,go,gofmt,uv,uvx}; echo mine | sudo tee /usr/local/bin/bun")
p = setup("--with", "tools,languages"); check("a program of your own is not replaced", p.returncode and "/usr/local/bin/bun is there already" in p.stderr and "changed" not in p.stdout and sh("cat /usr/local/bin/bun").stdout == "mine\n", p); sh("sudo rm /usr/local/bin/bun")
ALL = "updates,tools,languages,rust,chrome,firefox,x11,wayland,swap,awake"; LIST = "/nix/var/nix/profiles/stellaros"
p = setup("--with", ALL); check("sets up all options", p.returncode == 0 and all(state()[i] == "on" for i in ALL.split(",")), p)
p = setup("--with", ALL); check("again: changes nothing", p.returncode == 0 and not p.stdout.startswith("changed"), p)
service = lambda cmd: sh(f"sudo systemd-run --wait --pipe -q --uid=$(id -u) bash -c {shlex.quote(cmd)}", ok=False)
p = service("node --version && npm --version && bun --version && go version && uv --version && cargo --version && cargo clippy --version && kache --version"); check("a service finds the languages without a login", p.returncode == 0 and "go version go" in p.stdout and "kache " in p.stdout, p)
p = service("GOTOOLCHAIN=go1.26.3 go version && npx --yes node@22 --version && uv run -q --no-project --python 3.12 python --version"); check("a project can have another version", "go1.26.3" in p.stdout and "\nv22." in p.stdout and "Python 3.12" in p.stdout, p)
p = service("npm install -g cowsay && ~/.local/bin/cowsay hi && npm rm -g cowsay"); check("npm install -g works without root", p.returncode == 0 and "< hi >" in p.stdout, p)
sh("sudo useradd -m other"); p = sh("sudo -iu other node --version; sudo node --version; node --version", ok=False); check("everyone has the same Node", len(p.stdout.split()) == 3 and len(set(p.stdout.split())) == 1, p)
p = sh("cd $(mktemp -d /srv/agents/r.XXXX) && mkdir -p t/bin t/lib && printf '#!/bin/sh\\necho chosen by an agent\\n' | tee t/bin/cargo t/bin/rustc && chmod +x t/bin/* && printf '[toolchain]\\npath = \"%s\"\\n' $PWD/t >rust-toolchain.toml && echo USER && cargo --version; echo ROOT; sudo cargo --version", ok=False); mine, roots = p.stdout.split("USER")[1].split("ROOT"); check("root does not run what an agent chose", "chosen" in mine and "chosen" not in roots, p)
p = service("export HOME=$(mktemp -d); node --version && npm --version && go version && uv --version && cargo --version && kache --version"); check("found with another HOME, as tests often have", p.returncode == 0 and "kache " in p.stdout, p)
p = service("env -i PATH=/usr/local/bin:/usr/bin:/bin bash -c 'node --version && cargo --version'"); check("and with none", p.returncode == 0 and "cargo " in p.stdout, p)
sh("sudo useradd -M nohome"); p = setup("--user", "nohome", "--with", "rust"); check("a user without a home stops it before anything changes", p.returncode and "no home folder" in p.stderr and "changed" not in p.stdout, p)
new = "cd $(mktemp -d /srv/agents/p.XXXX) && cargo init -q --name p && cargo add -q regex && s=$(date +%s%N) && cargo build -q && echo $((($(date +%s%N) - s) / 1000000))"; a, b = service(new), service(new)
check(f"a second Rust project reuses the first one's work: {b.stdout.strip()} ms after {a.stdout.strip()}", a.returncode == b.returncode == 0 and int(b.stdout) * 2 < int(a.stdout) and os.path.isdir(AGENTS + "/.kache"), b)


def browsers(when):
    for b, shot in ("google-chrome-stable", "--screenshot=a.png"), ("firefox", "--screenshot $PWD/a.png"): p = service(f"cd $(mktemp -d) && timeout 90 {b} --headless {shot} about:blank; file a.png; readlink -f $(command -v {b})"); check(f"{b} takes a picture, inside its sandbox{when}", "PNG image" in p.stdout and "/nix/store/" in p.stdout and "CanCreateUserNamespace" not in p.stderr, p)


browsers("")
if os.path.exists("/etc/apparmor.d/abi/4.0"): sh("echo '# old' | sudo tee /etc/apparmor.d/stellaros-chrome"); off = state()["chrome"]; p = setup("--with", "chrome"); check("a rule for another Chrome is noticed and put right", off == "-" and p.returncode == 0 and state()["chrome"] == "on", p)
sh("sudo ln -sfn /bin/true /usr/local/bin/bun"); off = state()["languages"]; sh(f"sudo ln -sfn {LIST}/bin/bun /usr/local/bin/bun"); check("a replaced program is noticed", off == "no" and state()["languages"] == "on", p)
sh(f"sudo nix profile remove --profile {LIST} tools"); off = state()["tools"]; p = setup("--with", "tools"); check("lost programs are noticed and put back", off == "-" and p.returncode == 0 and service("rg --version && jq --version && fd --version").returncode == 0, p)
sh("sudo systemctl disable --now stellaros-renew.timer"); off = state()["updates"]; p = setup("--with", "updates"); check("programs that nothing renews are noticed and put right", off == "-" and p.returncode == 0 and state()["updates"] == "on", p)
# a day later: the list has something new, everything else has another path, and the old versions are gone
sh("sed -i 's/tools = \\[ ripgrep/tools = [ hello ripgrep/; s/profile stellaros-/profile  stellaros-/' /var/tmp/list/flake.nix"); was = os.path.realpath(LIST); p = sh("sudo systemctl start stellaros-renew; systemctl show -p Result stellaros-renew; sudo journalctl -u stellaros-renew --no-pager | tail -n 40", ok=False); check("the daily service brings what is new in the list", "Result=success" in p.stdout and os.path.realpath(LIST) != was and os.path.exists(LIST + "/bin/hello") and all(state()[i] == "on" for i in ALL.split(",")), p)
browsers(", after an update"); p = service("cd $(mktemp -d /srv/agents/p.XXXX) && cargo init -q --name p && cargo run -q"); check("Rust still works after an update", "Hello, world!" in p.stdout, p)
p = sh(f"{BIN} options --user other"); check("what another user has is not guessed", p.stdout.count("only root can see what other has") == 1, p)
sh("sudo apt-get remove -y -q -o DPkg::Lock::Timeout=600 pkg-config"); lock = subprocess.Popen(["sudo", "python3", "-c", "import fcntl, time; f = open('/var/lib/apt/lists/lock', 'w'); fcntl.lockf(f, fcntl.LOCK_EX); print(flush=True); time.sleep(8)"], stdout=subprocess.PIPE)
lock.stdout.readline(); p = setup("--with", "rust"); check("waits for whoever is installing, and says so", p.returncode == 0 and "waiting for python3" in p.stderr and "changed  installed build-essential, pkg-config" in p.stdout, p); lock.wait()
ours = lambda: any(l.endswith("/stellaros/swap") or l == "/var/elsewhere/swap" for l in sh("swapon --show=NAME --noheadings").stdout.split()); was = ours(); sh("sudo swapoff -a"); gone = not ours(); p = sh("sudo stat -Lc '%a %U' /var/lib/stellaros/swap; sudo swapon -a", ok=False); check("swap: nobody else reads it, and it comes back as at a start", was and gone and ours() and p.stdout == "600 root\n", p)
sh("sudo swapoff -a; set -- $(df -B1 --output=avail,size /var/lib/stellaros/ | tail -1); sudo fallocate -l $(($1 - $2 / 5)) /var/lib/stellaros/filler"); p = setup("--with", "swap"); check("a full disk: an older swap file of ours is used again", p.returncode == 0 and ours(), p); sh("sudo rm /var/lib/stellaros/filler")
sh("sudo systemctl stop apt-daily.timer"); off = state()["updates"]; p = setup("--with", "updates"); check("a stopped timer for updates is noticed and started", off == "-" and p.returncode == 0 and state()["updates"] == "on", p)
sh("echo 'APT::Periodic::Enable \"0\";' | sudo tee /etc/apt/apt.conf.d/99off"); off = state()["updates"]; p = setup("--with", "updates"); check("updates that something else switches off are not called on", off == "-" and p.returncode and "changed" in p.stdout and "switches it off" in p.stderr, p); sh("sudo rm /etc/apt/apt.conf.d/99off")
PASTE = "\x1b[200~a\r\x1b[201~"; p = screens([*"3 4", PASTE, "q"]); after = p.stdout.split("\x1b[?1049l")[-1]; check("the screens: looking around changes nothing, nor does a pasted line break", p.returncode == 0 and not p.args and "The same as a command" in p.stdout and "changed" not in after and "Ready for agents." not in after, p)  # only what is said once they are closed: advice on them has such words too
sh("sudo rm /usr/local/bin/jq"); p = screens("3a4\r"); check("the screens: what is chosen there is set up", p.returncode == 0 and "--with tools" in p.stdout and "changed  rg, jq, fd from our list" in p.stdout and state()["tools"] == "on", p)
check("nothing new listens on the network", listen() == before, sh("sudo ss -ltnup"))
p = sh("""cd $(mktemp -d); Xvnc :71 -geometry 800x600 -SecurityTypes None -localhost -rfbport 5971 >x.log 2>&1 & sleep 2; export DISPLAY=:71; cd $(mktemp -d); openbox & sleep 2
xdotool mousemove 30 40 && xdotool getmouselocation && import -window root s.png && identify s.png; xdotool search --name . | wc -l; kill %1 %2""", ok=False); check("an X11 screen starts, moves the mouse and takes a picture", "x:30 y:40" in p.stdout and "800x600" in p.stdout, p)
p = sh("""export XDG_RUNTIME_DIR=$(mktemp -d) WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman; cd $XDG_RUNTIME_DIR; labwc >l.log 2>&1 & sleep 3; export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR; ls | grep -E '^wayland-[0-9]+$'); cd $XDG_RUNTIME_DIR; grim s.png && identify s.png
wayvnc 127.0.0.1 5972 >w.log 2>&1 & sleep 2; timeout 2 bash -c 'head -c 3 </dev/tcp/127.0.0.1/5972'; echo; cat l.log w.log >&2; kill %1 %2""", ok=False); check("a Wayland screen starts, takes a picture and can be watched", " PNG " in p.stdout and "RFB" in p.stdout, p)
# undone too, with the README's commands
def undo_of(what): return sh("set -e\n" + readme.split(what)[1].split("```bash\n")[1].split("```")[0], ok=False)
p = undo_of("To take one of them back"); check("the README says how to take one back", p.returncode == 0 and state()["firefox"] == "-" and state()["chrome"] == "on" and not os.path.lexists("/usr/local/bin/firefox"), p)
sh("kache daemon stop", ok=False); p = undo_of("To take them all back"); check("and all of them, with Nix", p.returncode == 0 and not os.path.exists("/nix") and not sh("find /usr/local/bin /etc/systemd /etc/apparmor.d -lname '/nix/*' -o -name 'stellaros-*' | grep -v stellaros-storage", ok=False).stdout and {state()[i] for i in "tools,languages,rust,chrome,firefox,x11,wayland".split(",")} == {"-"}, p)
print("all passed")
