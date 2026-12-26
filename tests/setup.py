#!/usr/bin/env python3
"""Sets this machine up for real and breaks it in the ways that matter. Only on a throwaway machine, as a user with sudo."""
import json, os, shlex, subprocess, sys

if not os.path.exists("/etc/stellaros-disposable"): sys.exit("refused: not a throwaway machine")
BIN = shlex.quote(os.path.abspath(sys.argv[1])); AGENTS = "/srv/agents"; IMAGE = "/var/lib/stellaros/agents.btrfs"


def sh(cmd, ok=True):
    p = subprocess.run(cmd, shell=True, capture_output=True, text=True)
    if ok and p.returncode: sys.exit(f"FAILED {cmd}\n{p.stdout}\n{p.stderr}")
    return p


def check(what, good, p):
    print("ok  " if good else "FAIL", what, flush=True)
    if not good: sys.exit(f"{p.returncode}\n{p.stdout}\n{p.stderr}")


def level(name): return {c["name"]: c["level"] for c in json.loads(sh(f"sudo {BIN} check --json", ok=False).stdout)["checks"]}.get(name)
setup = lambda *a: sh(f"sudo {BIN} setup {' '.join(a)}", ok=False)

# as on a machine that keeps such files on another disk
sh("sudo mkdir -p /var/elsewhere && sudo ln -sfn /var/elsewhere /var/lib/stellaros")
p = sh(f"{BIN} check", ok=False); check("a bare machine is not ready, and says what to do", p.returncode and "setup --size" in p.stdout, p)
p = sh(f"{BIN} setup --size 2", ok=False); check("setup needs root", p.returncode and "needs root" in p.stderr, p)
p = setup("--size", "2", "--user", "root"); check("agents never run as root", p.returncode and "not root" in p.stderr, p)
p = setup("--size", "999999"); check("the system disk keeps 20% free", p.returncode and "At most" in p.stderr and not os.path.exists(IMAGE), p)
sh(f"sudo mkdir -p {AGENTS} && sudo touch {AGENTS}/mine"); p = setup("--size", "2"); check("files that are in the way are not hidden", p.returncode and "Move them away" in p.stderr, p); sh(f"sudo rm {AGENTS}/mine")
p = setup(); check("asks for a size", p.returncode and "--size" in p.stderr, p)
p = setup("--size", "2"); check("sets the machine up", p.returncode == 0 and "Ready" in p.stdout, p)
p = setup(); check("again: changes nothing", p.returncode == 0 and not p.stdout.startswith("changed"), p)
p = sh(f"btrfs -q subvolume create {AGENTS}/a && echo work > {AGENTS}/a/f && btrfs -q subvolume snapshot {AGENTS}/a {AGENTS}/b && btrfs -q subvolume delete {AGENTS}/b && cat {AGENTS}/a/f", ok=False); check("an ordinary user copies and deletes there", p.stdout == "work\n", p)
p = sh("stat -c '%a %U' " + IMAGE + " || sudo stat -c '%a %U' " + IMAGE, ok=False); check("nobody else reads the image", p.stdout == "600 root\n", p)

# as after a restart: nothing mounted, nothing attached, the service starts
sh(f"sudo systemctl stop stellaros-storage; sudo umount {AGENTS}; sudo losetup -j {IMAGE} | cut -d: -f1 | xargs -r sudo losetup -d"); p = sh(f"{BIN} check", ok=False); check("not mounted: not ready", p.returncode and "no btrfs" in p.stdout, p)
sh(f"sudo touch {AGENTS}/stray"); p = sh("sudo systemctl start stellaros-storage", ok=False); check("the service hides no files either", p.returncode and sh(f"ls {AGENTS}").stdout == "stray\n", p); sh(f"sudo rm {AGENTS}/stray")
sh("sudo systemctl start stellaros-storage"); p = sh(f"{BIN} check && cat {AGENTS}/a/f", ok=False); check("the service brings it back, with the work in it", p.returncode == 0 and p.stdout.endswith("work\n"), p)
before = sh(f"stat -c %b {IMAGE}").stdout; sh(f"sudo fstrim {AGENTS}", ok=False); after = sh(f"stat -c %b {IMAGE}"); check("a disk clean-up inside gives no reserved space away", after.stdout == before, after)

loop = sh(f"findmnt -no SOURCE {AGENTS}").stdout.strip().removeprefix("/dev/"); sh(f"sudo losetup --list | grep -q {loop} && sudo fallocate -p -o 1800M -l 64M {IMAGE}"); check("lost space is noticed", level("image") == "fail", p)
p = setup(); check("and taken back", p.returncode == 0 and level("image") == "ok", p)
p = sh(f"cat {AGENTS}/a/f && sudo btrfs scrub start -B {AGENTS}", ok=False); check("with nothing damaged", p.returncode == 0 and p.stdout.startswith("work\n"), p)
sh(f"sudo cp --reflink=auto {IMAGE} {IMAGE}.copy"); shared = "shared" in sh(f"sudo filefrag -v {IMAGE}").stdout; p = sh(f"sudo {BIN} check", ok=False); check(f"a copy that shares its space is noticed (this disk can: {shared})", shared == ("shares its space" in p.stdout), p); sh(f"sudo rm {IMAGE}.copy")
sh("sudo systemctl is-enabled stellaros-storage")

# a btrfs disk of your own instead
sh(f"sudo systemctl disable --now stellaros-storage; sudo umount {AGENTS}; sudo losetup -j {IMAGE} | cut -d: -f1 | xargs -r sudo losetup -d; sudo rm {IMAGE}; truncate -s 1G /var/tmp/own && mkfs.btrfs -q /var/tmp/own && sudo mount -o loop /var/tmp/own {AGENTS}")
p = setup("--size", "2"); check("your own disk: --size is refused, not ignored", p.returncode and "cannot limit" in p.stderr, p)
p = setup(); check("your own disk is used as it is", p.returncode == 0 and not os.path.exists(IMAGE) and os.stat(AGENTS).st_uid == os.getuid(), p)
print("all passed")
