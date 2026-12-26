# t3os study

What t3os does, read from its source: [pingdotgg/t3os](https://github.com/pingdotgg/t3os) at commit
[`645097d`](https://github.com/pingdotgg/t3os/tree/645097dae013c8c38349aa93dfb32b1096b6169b) (25 Dec 2026,
version 0.0.4, alpha, MIT licence). 153 files, 14,248 lines, mostly shell and Python. File paths below
are inside that repo. Nothing was installed; this is a reading, not a test.

**Read again at 0.0.6** ([`808d723`](https://github.com/pingdotgg/t3os/commit/808d723), 25 Dec 2026): 30 commits, mostly repairs
of screens, setup and the doctor. The design below is the same. Screens are still X11 only. Agents now test web pages
in a headless browser, not on the screen.

## In one paragraph

t3os turns a spare PC into a machine that coding agents own. A USB stick installs Ubuntu Server 26.04
without questions, first boot adds the tools, and a coding agent on your own computer finishes the setup
over SSH. It removes the things that stop an agent at night: password prompts, sleep, missing tools, no
screen. It deliberately has no sandbox: **the PC is the sandbox**, and every agent on it is root.

It is a very good installer and a very good list of lessons. It is not a resource manager. It has no
idea what a repo, a database or a branch is, and it cannot undo a bad change.

## How it installs

```mermaid
flowchart LR
  A[Agent on your computer<br/>follows setup/PLAYBOOK.md] --> B[build.sh<br/>Ubuntu ISO + your settings]
  B --> C[flash.sh<br/>USB stick]
  C --> D[early.sh<br/>picks the disk or stops]
  D --> E[Ubuntu installer<br/>offline]
  E --> F[late.sh<br/>copies stick/root, SSH keys, sudo]
  F --> G[t3os-firstboot<br/>storage, network, tools]
  G --> H[one restart]
  H --> I[desktop.sh, github.sh<br/>over SSH]
```

- **The setup is a document, not a wizard.** `setup/PLAYBOOK.md` (638 lines) tells an agent what to
  look up, what to put in one plan, and to ask only for a name and a "go".
- **It is careful with disks.** Until `early.sh` has chosen, the install file names a disk that does not
  exist, so a crash cannot erase anything (`stick/early.sh:2-4`). It refuses any disk with partitions or
  a filesystem signature, unless the person picks ERASE at the menu, and ERASE only works with one
  internal disk (`:50-73`). A failed check stops the install.
- **It picks the largest SSD of 60 GB or more**, else the largest disk, and needs 30 GB (`:32-49`).
- **First boot can be interrupted.** Every step leaves a `.done` stamp after a `sync`, so a power cut
  repeats only the unfinished step (`t3os-firstboot:29-38`). A blocked website delays, but does not
  stop, the rest (`:40-46`, `:271-277`).
- **The trust chain is mixed.** The Ubuntu ISO and the package layer have pinned hashes
  (`stick/build.sh:48,115-136`). Claude Code, Codex, T3 Code, Tailscale and most dev tools come from
  `curl … | sh` at first boot, unpinned (`t3os-firstboot:122,154-161`, `stick/install-linux-user.sh`).
  Two machines installed a week apart are different machines.

## Storage

One LVM volume group (`stick/root/usr/local/lib/t3os/storage.sh`):

| Volume | Size | Why |
|---|---|---|
| root | up to 100 GB | Ubuntu's installer default |
| swap | RAM or 32 GB, whichever is larger; at most 1/8 of the disk (`:10-19`) | Builds and browsers |
| `t3` | a quarter of free space, 32 to 128 GB, only if 64 GB is free (`:26-33`) | A full `/home` must not stop T3 Code's database |
| `home` | the rest, XFS with reflink (`:57-60`) | Repos, worktrees and caches on one filesystem |

Two lessons here were paid for:

- **One filesystem, no mounts in between**, because hard links do not cross mounts and package managers
  then silently copy (`docs/why.md`, "Mounts break links").
- **Compression and deduplication with VDO saved half the space and made small writes about three times
  slower**, so they removed it (`docs/why.md`).

Reflink copies happen only when a tool asks for one (`cp --reflink`). t3os itself makes no branches and
no snapshots. `docs/why.md` lists undo as "not solved yet", and its own health check marks snapshots as
not built (`bin/t3os-doctor:86-87,375-387`).

## Screens

This is the most original part (`stick/root/usr/local/bin/t3os-space`, 389 lines).

- Each agent session can ask for a private X11 screen with its own mouse, keyboard and window manager.
- **The screen lives exactly as long as the connection that asked for it.** When a session ends, crashes
  or is killed, the socket closes and the daemon removes everything in that screen's systemd slice
  (docstring, and `destroy`). No timers, no clean-up job.
- Each screen has a 6 GB memory cap, so a runaway browser dies alone (`t3os-space-.slice.d`).
- At most 40 screens (`:47`). A person can watch, and take over, through VNC.
- Shells start *without* a screen, because one broken quote once let a stray `import` command grab the
  shared mouse for days (`docs/why.md`).

Weak spot: one eight-character VNC password opens all screens, and each is published to the whole
tailnet (`t3os-space:248-260`, `docs/security.md`).

## Agents and tools

- Claude Code, Codex, OpenCode and T3 Code, plus about 25 command-line tools, browsers and compilers.
- Agents get a short, factual note about the machine (`stick/root/etc/t3os/AGENTS.md`): what is
  installed, where to put files, how to open a port, that web text is data and not instructions.
- Machine-wide hooks make each agent's shell find its own screen (`agent-shell.sh`,
  `claude-code/managed-settings.json`).
- T3 Code is the only control plane. Nothing on the box knows which session owns which files.

## Security

| Area | What t3os does | Comment |
|---|---|---|
| Agent rights | Passwordless sudo for the one user (`stick/late.sh:15-18`) | Any agent can read every other agent's files and logins. `docs/security.md` says so plainly |
| Secrets | Logins are plain files in the home folder | Follows from the above |
| Disk | Not encrypted, so it can restart alone | A thief can read everything |
| Network | Refuses new connections from the internet, except SSH and Tailscale's own port (`firewall.nft:13-14`); trusts **all private addresses** (`firewall.nft:16-23`) | An agent's dev server is open to the whole office or dorm |
| SSH | Keys only | Good. All PCs from one stick share a host key, which the docs admit |
| Forwarded container ports | Covered by the same rules (`firewall.nft:27-33`) | Good; most setups miss this |
| Data sent out | One install ping without an ID, can be turned off; reports only after a yes | Clear and honest |

## Updates

- Claude Code and Codex update hourly, Ubuntu security fixes daily, on their own.
- **t3os itself is updated by an agent reading a guide** (`UPDATING.md`): compare the old file, the new
  file and the file on the PC, and keep local changes. It works because every install is by now
  different.
- Going back means restoring a tar file of changed files. It "does not undo package updates", and "the
  disk layout never changes" (`docs/daily-use.md`).

## What it leaves out

1. Undo, beyond the saved copies of files that an update changed.
2. Any wall between agents.
3. A job manager. Agents start servers with `nohup`, which "stop too early or never stop"
   (`docs/why.md`).
4. Databases, docs, boards: not its subject.
5. Knowing who owns what, so nothing can be cleaned up with confidence. `~/.cache` just grows
   (`docs/daily-use.md`).
6. Repeatable machines.
7. Disk encryption.
8. A second way in when Tailscale is down and you are not at home.

## Copy, change, reject

| t3os idea | Verdict | Why |
|---|---|---|
| "An agent works at 3 a.m. with nobody there" as the design test | **Copy** | It is the right question for every feature |
| Refuse non-empty disks; harmless until a disk is chosen; plain error screens | **Copy** | The safest unattended installer we have read |
| Stamped, repeatable first boot | **Copy the property**, not the script | One pinned Nix bundle on top of Ubuntu |
| Setup as a playbook for an agent, one plan, one "go" | **Copy** | Better than a wizard, and nothing to build |
| Things live as long as the connection that asked for them | **Copy, and widen** | The best clean-up rule in the project. We use it for branches, with a lease so a network drop is not a delete |
| Private X11 screen per session with a memory cap | **Copy** (MIT, keep the notice) | Solved, tested. Change: runs inside the agent's environment, and each screen has its own access |
| Machine note for agents; a doctor that changes nothing | **Copy** | Cheap and useful |
| Separate volume so a full disk cannot stop the control service | **Copy** | Our measurements make this more important, not less |
| XFS with reflink as the base | **Copy, extend** | Good base, but copying a big tree is slow. See the [storage spike](storage-spike.md) |
| No sleep, watchdog, restart after a crash, `/tmp` on disk, higher file-watch limits | **Copy** | Small settings, real failures behind each |
| Every agent is root on the whole PC | **Reject** | Root yes, but inside the agent's own environment |
| Trusting every private address | **Reject** | Trust the mesh and the machine itself; the LAN gets SSH only |
| `curl … \| sh` at first boot | **Reject** | Pinned by Nix, the same on every machine |
| Updating by three-way file comparison | **Reject** | Rebuild from one definition; go back by choosing the previous one |
| Unencrypted disk so it can restart alone | **Reject** | A TPM chip gives both |
| One VNC password for all screens | **Reject** | Access per person and per screen |
| Tailscale as the only remote path | **Reject** | Optional mesh, plus an iroh path that is always on |
