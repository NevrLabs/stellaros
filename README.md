# StellarOS

Makes a Linux machine fit for coding agents, then gets out of the way. The [plan](docs/plan.md) has the whole picture: a
setup program, and later an image to install. What exists so far is the first part of that program. It runs on
Ubuntu 22.04, 24.04 and 26.04, and on Debian 12 and 13.

```bash
sudo stellaros                     # look, choose and set up on screen. Changes nothing before you apply it
```

![The last of its four screens: every change, where it is made, and how to undo it](docs/screens/review.png)

The same as commands, for scripts:

```bash
stellaros check                    # what is missing. Changes nothing, needs no root
sudo stellaros setup --size 50     # GB of this disk that agents may use
sudo stellaros setup --with x11,swap   # more, if you want it. See: stellaros options
sudo stellaros disks               # or: which whole disk agents could have. Then: setup --disk
sudo stellaros upgrade             # to the next Ubuntu or Debian release. Says first what would happen
```

`setup` can be repeated. It changes only what `check` finds missing:

- **A disk for agents at `/srv/agents`**, on btrfs, so that a copy of a whole repo is made at once and
  shares its unchanged files. With
  `--size` it is a file in `/var/lib/stellaros`, with its space reserved. With `--disk` it is a
  whole disk. If you mount a btrfs disk of your own there first, or your system disk is btrfs already, `setup` uses that.
- **A disk is only wiped if you name it and type its serial number:** `--disk DEV --wipe SERIAL`, also if it looks empty.
  For a disk without one, `sudo stellaros disks` shows what to type instead.
  A disk in use is never wiped, whatever you type: mounted, swap, RAID, LVM, ZFS, or used by a container.
- **git and btrfs-progs.**
- **Kernel limits** that many dev servers and browsers run into. It only raises them.

With `--with` it also sets up what you choose, and then checks that it works: small tools (`tools`), programs for X11 or
Wayland screens for agents (`x11`, `wayland`), swap (`swap`), no sleep (`awake`), and security updates (`updates`). The
screens are only installed; whatever runs the agents starts them. `wayland` needs Ubuntu 24.04 or Debian 13.

It only tells you about the rest: clock, Postgres, and the browser sandbox.

`upgrade` goes one release at a time, with a restart after each: Ubuntu 22.04, 24.04, 26.04; Debian 12, 13. It installs
all updates for the current release first, and these may need a restart too. Then Ubuntu's own `do-release-upgrade` does
the work, or on Debian `apt full-upgrade`, as its release notes say. It goes on when your connection drops, and an
interrupted upgrade continues when you run it again. **There is no way back, so make a backup first.**

There is no service that keeps running. The file with the agents' disk is attached once at every start.

To take that file back, **with everything the agents have in it**, stop the agents first. If something still uses their
disk, this stops before it deletes anything, and you can run it again:

```bash
sudo systemctl disable --now stellaros-storage &&
{ ! mountpoint -q /srv/agents || sudo umount /srv/agents; } &&
sudo losetup -nO NAME -j /var/lib/stellaros/agents.btrfs | xargs -r sudo losetup -d &&
sudo rm /var/lib/stellaros/agents.btrfs /etc/systemd/system/stellaros-storage.service /usr/local/bin/stellaros
```

For the kernel limits, delete `/etc/sysctl.d/90-stellaros.conf` and restart.

## Good to know

- **Do not copy `agents.btrfs`** next to itself: `cp` shares the space, and it is no longer reserved.
  `sudo stellaros check` notices.
- **Do your own backups.**

[Stellarc](https://github.com/NevrLabs/stellarc) can give each agent its own copy of a repo and database on such a
machine: `stellarc-workspaces check --volume /srv/agents`. Neither needs the other.

## Tests

`tests/setup.py` sets a machine up for real, so only run it on a throwaway one. CI does, on
three Ubuntu releases. `tests/upgrade.sh` upgrades real systems in virtual machines; it takes about an hour and is run
by hand.
