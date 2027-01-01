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

With `--with` it also sets up what you choose, and then checks that it is there:

- **Languages** (`languages`): Node, Bun, Go, and uv, which gets Python. **Rust** (`rust`) with a C compiler and
  [kache](https://github.com/kunobi-ninja/kache), one build cache for all projects at `/srv/agents`. A project's
  `rust-toolchain.toml` decides which Rust it gets, and its `go.mod` can ask for a newer Go. For an older Go or another
  Node: `GOTOOLCHAIN=go1.26.3 go build`, `npx node@22`.
- **Browsers:** Chrome (`chrome`), which also brings what Playwright's own Chromium needs to run, and Firefox (`firefox`).
- **Screens for agents:** programs for X11 or Wayland (`x11`, `wayland`). They are only installed; whatever runs the
  agents starts them.
- **The rest:** small tools (`tools`), swap (`swap`), no sleep (`awake`), and security updates (`updates`).

All of these programs come from [Nix](https://nixos.org), which `setup` installs first. Only the C compiler, fonts and
some libraries come from Ubuntu or Debian. **[flake.nix](flake.nix) is the list**, and [flake.lock](flake.lock) its exact
versions: every machine with the same list has the same programs. They are in `/nix`, belong to root, and are linked in
`/usr/local/bin`, where they come before the system's own.

Every day GitHub tries the newest versions and puts them in the list only if the whole test passes. With `updates` on, a
machine gets the new list every day too, and then clears out what nothing in `/nix` uses any more. To go back to the
versions before, until the next update: `sudo nix profile rollback --profile /nix/var/nix/profiles/stellaros`.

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

If you chose Rust, its build cache is on that disk too: `kache daemon stop` first.

To take one of them back that came from Nix, here Firefox. The names are those in `stellaros options`:

```bash
sudo nix profile remove --profile /nix/var/nix/profiles/stellaros firefox
sudo find /usr/local/bin -lname '/nix/var/nix/profiles/stellaros/*' -xtype l -delete
sudo rm -f /etc/apparmor.d/stellaros-firefox
```

To take them all back, with Nix. **If you had Nix, Rust or kache before, leave out the lines that say so:**

```bash
sudo systemctl disable --now stellaros-renew.timer || true      # only there with security updates
sudo rm -f /etc/systemd/system/stellaros-renew.* /etc/apparmor.d/stellaros-* /etc/profile.d/stellaros.sh
sudo find /usr/local/bin -lname '/nix/var/nix/profiles/stellaros/*' -delete
sudo rm -f /nix/var/nix/profiles/stellaros*
rm -rf /srv/agents/.cargo /srv/agents/.kache
sudo rm -f /etc/kache/config.toml                               # not if you had kache
rm -rf ~/.rustup                                                # not if you had Rust
sudo find /usr/local/bin -lname '/nix/*' -delete                # not if you had Nix
sudo /nix/nix-installer uninstall --no-confirm                  # not if you had Nix
```

For the kernel limits, delete `/etc/sysctl.d/90-stellaros.conf` and restart.

## Good to know

- **Do not copy `agents.btrfs`** next to itself: `cp` shares the space, and it is no longer reserved.
  `sudo stellaros check` notices.
- **On Ubuntu 22.04 with its first kernel, 5.15, do not run `fstrim` on `/srv/agents`,** nor `fstrim -a`: that gives the
  reserved space away too. The weekly clean-up leaves it alone. `sudo apt install linux-generic-hwe-22.04` and a restart
  bring a kernel that prevents it.
- **Do your own backups.**

[Stellarc](https://github.com/NevrLabs/stellarc) can give each agent its own copy of a repo and database on such a
machine: `stellarc-workspaces check --volume /srv/agents`. Neither needs the other.

## Tests

`tests/setup.py` sets a machine up for real, so only run it on a throwaway one. CI does, on
three Ubuntu releases. `tests/upgrade.sh` upgrades real systems in virtual machines; it takes about an hour and is run
by hand.
