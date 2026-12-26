#!/usr/bin/env python3
"""ownproc.py PID   run as:  nsenter -t PID -p -n python3 ownproc.py PID
Gives an environment a second, uncovered /proc and /sys of its OWN namespaces, so that Docker inside can start
containers. The kernel refuses to mount these from inside; so mount them here, detached, and move them in."""
import ctypes, os, sys
libc = ctypes.CDLL(None, use_errno=True)


def call(nr, *a):
    r = libc.syscall(nr, *[ctypes.c_char_p(x) if isinstance(x, bytes) else ctypes.c_long(x) for x in a])
    if r < 0: raise OSError(ctypes.get_errno(), f"syscall {nr}")
    return r


def detached(kind):
    fs = call(430, kind, 0)                 # fsopen
    call(431, fs, 6, 0, 0, 0)               # fsconfig: create
    return call(432, fs, 0, 2 | 4 | 8)      # fsmount: nosuid, nodev, noexec


mounts = {"proc": detached(b"proc"), "sys": detached(b"sysfs")}
os.setns(os.open(f"/proc/{int(sys.argv[1])}/ns/mnt", os.O_RDONLY), os.CLONE_NEWNS)
for name, fd in mounts.items():
    os.makedirs(f"/run/own/{name}", exist_ok=True)
    call(429, fd, b"", -100, f"/run/own/{name}".encode(), 4)   # move_mount from the descriptor
