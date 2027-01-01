# StellarOS plan

Status: proposal, 26 Dec 2026. What exists of [`stellaros`](../README.md) is `check` and `setup`; the rest is plan. Reviewed three times by a model
from another family. Each round ended in "reject"; the findings are worked in, and the fixes from the last round
were not reviewed again.
Read with the [t3os study](t3os-study.md) and the [storage spike](storage-spike.md). Words in **bold**
at first use are in the [glossary](#glossary).

## Changed on 27 Dec 2026

The owner drew the line between StellarOS and Stellarc differently. **Where the rest of this plan says otherwise, this
section counts.** The parts about resources, branches and workspaces belong to Stellarc now. Their code moved
there on 27 Dec 2026, to `apps/stellarc-node/workspaces`.

- **`stellaros` sets up a machine, then exits.** It is one small Rust program with a text interface, and plain commands
  for scripts. It checks the machine, says which disks can be wiped and why, installs dependencies, and sets up storage,
  screens and ways in. It has no service, manages no volumes, and does not know Stellarc.
- **The Stellarc daemon manages copies** of repos and databases, and checks for itself that the machine has what it
  needs.
- **Two ways to use it, one program:** on an Ubuntu or Debian that is already there, and in the StellarOS image. The
  first is built first, because the image uses the same setup.
- **The image is Ubuntu, set up our way.** As in t3os, scripts on your own computer build the installer from the
  official Ubuntu ISO. So nobody hands out a modified Ubuntu, which
  [Canonical's policy](https://canonical.com/legal/intellectual-property-policy) allows only with approval. We say "based
  on Ubuntu", not "flavour". t3os also publishes a layer of installed Ubuntu packages, to save time at the first start.
  Whether that policy allows it is open; without it the first start downloads more.
- **Older systems are brought up to date.** `stellaros` runs on Ubuntu 22.04 and 24.04 and on Debian 12 too, and takes
  them to Ubuntu 26.04 and Debian 13, one release at a time, with their own tools.
- **A desktop for people is optional.** Normally you watch and take over agents' screens remotely. A full desktop on the
  machine's own monitor can be switched on. The owner approved this and the mockup of the text interface.
- **X11 and Wayland, side by side.** For agents that test apps, and for people who look in. See below.
- **Nix brings the programs (31 Dec 2026).** [flake.nix](../flake.nix) is one list for everything that does not have to
  come from Ubuntu or Debian, and later the blueprint for sandboxes too. Tried without System Manager and it is not needed:
  that puts its own `sh` and `mount` before Ubuntu's, and reports success when a service fails.
- **Rust, with [kache](https://github.com/kunobi-ninja/kache)** for our own builds, and on the machine for agents. Its
  cache belongs on the same btrfs volume as the repos, because only then do its files share space with them.

### Screens

Ubuntu 26.04 has no GNOME on X11 any more, but Xorg and its other window managers are still there. t3os has X11 only.

| | X11 | Wayland |
|---|---|---|
| Screen and windows | Xvnc, Openbox | labwc, made after Openbox |
| Watch and take over | Xvnc itself | wayvnc |
| Type, screenshot | xdotool, import | wtype, grim |
| Apps of the other kind | none | X11 apps, through Xwayland |

Tried on 27 Dec 2026 with Ubuntu's own packages, in a container without a graphics card. Both screens ran at once at
1440x900; a terminal of each kind took typed text; an X11 app ran on the Wayland screen; both viewers answered. Memory:
about 90 MB for X11, about 150 MB for Wayland with its X11 support.

Not tried: browsers, a graphics card, the mouse, and one screen per agent. The first text ever typed on the Wayland
screen lost its first letter; eight later tries did not.

## The recommendation in short

1. **Build a resource manager first, an operating system second.** The part nobody else has is "give
   this agent its own copy of the project, database included, in a few seconds, and throw it away
   safely". That is one small Rust service. It runs on any Linux machine and is useful before an
   installer exists.
2. **Use both filesystems, each for what suits it.** Databases and machine disks sit directly on XFS. Repos, files and agent environments sit on btrfs, next to it. This is a provisional choice; ZFS is close.
3. **The host is Ubuntu 26.04 and looks after itself.** Ubuntu brings the kernel and security updates. Nix
   brings our own parts as one pinned bundle. Updates go into a copy of the system,
   which is started on trial; the old system stays until the new one has proved itself.
4. **Four owners, no overlap.** Ubuntu and Nix own the machine, the resource manager owns data and branches,
   Nomad owns running services, Stellarc owns intent and permission.
5. **Glass walls between agents.** Each agent works in its own Ubuntu. It sees what the others are doing, live, but
   can only change its own work.
6. **Access is chosen per session.** Normally an agent is root in its own environment and nobody on the host.
   A person can grant one session root on the host; other agents are paused meanwhile.
7. **The way in does not depend on the thing it repairs.** An iroh pipe to SSH is always on. NetBird or
   Tailscale is a choice on top.

The owner's answers of 26 Dec 2026 are [here](#decisions).

## What StellarOS is

A Linux machine for agents, where the things agents work on are **managed resources**: the machine knows
each repo, database, doc set and service, who owns it, which copies exist and when they may go.

It is **not** a control plane (that is Stellarc), an agent (Claude Code, Codex, Hermes, arclet), a
virtual-machine platform (Castellan), or a cloud service for strangers. Version 1 is one machine that
belongs to one org, which matches Stellarc's rule that a daemon belongs to exactly one org
([ADR 0015 §7](https://github.com/NevrLabs/stellarc/blob/fabf9954/docs/adrs/0015-apps-clients-and-arclet.md)).

The same ADR lists copy-on-write workspaces as "not decided for other harnesses". StellarOS fills that
gap for every harness, without changing Stellarc's decisions.

## The model

Three nouns.

- **Resource**: a named thing with a kind, an owner and a definition. The owner is a person, team or org,
  never an agent.
- **Branch**: a cheap private copy of one resource, made from one moment of it.
- **Workspace**: the branches one **run** works in, made together. "Repo + database + docs for task 42."
  This is what an agent gets, and what a person keeps or throws away.

```mermaid
stateDiagram-v2
  [*] --> creating: request saved in the journal first
  creating --> ready: copy made and checked
  creating --> deleted: failed, cleaned up
  ready --> ready: run renews its lease
  ready --> merging: owner or policy says merge
  merging --> ready: conflict or half done, shown to the owner
  merging --> trash: merged
  ready --> idle: run ended or lease ran out
  idle --> ready: resumed
  idle --> kept: a person says keep
  idle --> trash: grace period over
  trash --> ready: a person takes it back
  trash --> deleted: 14 days over
```

**The clean-up rule** comes from t3os: a thing lives as long as the run that asked for it. We add a lease
and a grace period (24 hours to start), so a dropped connection or a restart never deletes work.

**Nothing is deleted directly. It goes to the trash first:** the run's processes are stopped, and the whole
branch becomes read-only and moves out of every agent's reach. That includes commits that were never
pushed, stashes and ignored files, because it is the same folder, not a rescue made with Git. It costs only
what the branch changed. `stellaros restore <branch>` brings it back for 14 days. If moving it fails, the
branch stays where it is and the owner is told.

**Nothing leaves the trash early on its own,** not even a merged branch: it can still hold an unpushed commit,
a stash or changed data. When space is short, new branches are refused and a person is shown what could be
deleted. Only that person's yes deletes it before the 14 days are over.

### One file declares a project

```toml
# stellaros.toml, in the repo
[repo.app]
url = "git@github.com:example/app"

[database.main]
engine = "postgres"
version = 18
migrate = "bun run db:migrate"     # also how changes are merged

[files.fixtures]
[docs.handbook]
space = "strata:handbook"
[board.main]
project = "kaneo:APP"

[service.web]
run = "bun run start"
port = 3000
uses = ["database.main", "files.fixtures"]
```

The file asks; it does not grant. A repo can name only resources its project already has. A new
resource, or access to another project's, needs the owner's approval in Stellarc.

### Each kind

| Kind | Where it lives | Branch | Merge | Discard |
|---|---|---|---|---|
| **repo** | btrfs subvolume: an ordinary clone with dependencies installed | Snapshot, 8 ms for 60,000 files | Push and pull request. The forge's rules decide | Delete the subvolume |
| **database** (Postgres) | XFS folder, one server per resource | Reflink of a **seed**: a recent, checked, stopped copy. See [below](#database-seeds) | **Never merges rows.** The migration files travel in the repo and run on the real database | Stop the server, delete the folder |
| **files** | btrfs subvolume | Snapshot | Copy back, only for files unchanged on the base. Else a conflict. **SQLite files can be branched but not merged**: the database and its log belong together, and swapping one under a running app damages it | Delete |
| **environment** (an agent's Ubuntu) | btrfs subvolume, from a base built once | Snapshot | None. Lasting changes go into the definition | Delete |
| **docs** (Strata) | Strata | Page files in the workspace, each with the revision it started from | Pages written in Strata: save against that revision; Strata answers 409 with a diff if the page moved on. Pages that Strata syncs from a repo are read-only there: a pull request to that repo | Drop the files |
| **board** (Kaneo) | Kaneo | A list of proposed card changes with each card's version | Apply through Kaneo's API. A card that changed is a conflict. **Not checked yet: whether Kaneo can refuse a write to a changed card** | Drop the list |
| **machine disk** | Raw file on XFS | Reflink. Castellan boots it | None | Delete |
| **service** | Nomad job | Same job with branch data and a private address: a preview | Deploy the merged commit | Stop the job |
| **secret** | Outside StellarOS. We keep a reference, never the value | **Never branched.** A branch gets its own short-lived credentials | None | They expire |

"Delete" always means: to the trash, then gone after 14 days. A preview stops with its workspace. A list of
proposed docs or board changes stays with its run.

**A merge can touch several things, and no undo covers them all.** Each step (push, migration, each docs
page, each card) records its own result. If step three fails, the owner sees "two done, one failed", not a
pretended rollback. If the machine dies between doing a step and recording it, the result is **unknown**.
`stellarosd` then looks at the target (is the commit there, does the project's migration table list it, has the
page moved on?) and asks a person if that does not settle it. It never repeats an unknown step by itself,
because running a migration twice can destroy data.

Three points that are easy to get wrong:

- **A repo branch is a whole clone, not a `git worktree`.** Worktrees share one `.git`, so one agent could
  plant a hook or setting that runs in another agent's tree. With snapshots, separate clones cost almost
  no space. This replaces step 4 of Stellarc ADR 0011 ("a git worktree per task") on StellarOS machines.
- **Docs and boards are other apps' data.** Copying their storage would create a second truth. StellarOS
  holds proposals and lets the app decide. Progress notes ("started", "blocked") go to the live board.
- **A database branch is real data.** It has the same sensitivity as its source, and an app connected to
  it can still send real email. See [branches must not act on the world](#branches-must-not-act-on-the-world).

### Database seeds

Agents never branch the live database. They branch its **seed**: a stopped, checked copy. A person or a
schedule refreshes it; "use data from right now" is a refresh first.

```mermaid
flowchart LR
  L[(Live database)] -->|1: pg_basebackup| Q[Quarantine<br/>no network, own user, our settings]
  Q -->|2: verify, start, switch off outgoing features| M[3: Mask, if defined]
  M -->|4: masked: export into a new, empty server| C[5: Check]
  C -->|6: stop, make read-only| S[(Seed)]
  S -->|reflink, per run| B1[(Branch)] & B2[(Branch)]
```

1. **Copy** with Postgres's own `pg_basebackup -X stream`, then `pg_verifybackup`. It handles running
   writes, missing logs and copy errors, which our test script did not. Databases with tablespaces outside
   their folder are refused at first.
2. **Quarantine.** The first start is the dangerous one: the copy still has production's settings,
   subscriptions and scheduled jobs. So it starts without any network, as its own user, with nothing of
   production mounted, and with our configuration. `postgresql.auto.conf` is emptied, because it would
   override ours.
   (Built so far: no network and our configuration. Its own user and closed-off files come with phase 2.)
3. **Mask** with the project's command, in quarantine.
4. **Masked data goes into a new server folder**, made with `initdb`, with new roles, through export and
   import. Only that folder becomes the seed. A new database inside the copied server is not enough: the
   folder would still hold every original database, the old values of changed rows, and the logs. The same
   applies if the source server also holds databases of other projects.
5. **Check** for corruption. A new seed replaces the old one only after it passed.

What this buys: the slow and risky work happens once per refresh, and a branch of a stopped folder is
quick and always the same. The live database is **never reflinked**, so it keeps full speed and its files do
not break into pieces ([measured](storage-spike.md#pieces)). It may even run on another machine.

What it costs: **each refresh is a full copy**, in time and space. A 100 GB database needs 100 GB for its
seed. If that hurts, a reflinked refresh can come later, with its own tests.

## Who owns what

```mermaid
flowchart TB
  S[Stellarc<br/>who may do what, which run, which project]
  subgraph M[One StellarOS machine]
    D[Stellarc daemon<br/>claims runs, drives the harness]
    R[Resource manager stellarosd<br/>resources, branches, leases, disk budget]
    E[Agent environments<br/>Ubuntu, one per run]
    N[Nomad<br/>services and previews]
    X[(XFS: databases, seeds, disks)]
    B[(btrfs: repos, files, environments)]
    H[Ubuntu 26.04: kernel, network, SSH<br/>Nix bundle: all of the above]
  end
  S -->|run + project| D
  D -->|workspace for this run| R
  D -->|starts the harness in| E
  R --> X
  R --> B
  R -->|creates| E
  R -->|jobs from fixed templates| N
  N -->|asks for volumes| R
  H -.->|installs and configures| D & R & N
```

| Owner | Is the only writer of | Must keep working without |
|---|---|---|
| **Ubuntu** | Kernel, drivers, base packages and their security updates | everything else |
| **Nix bundle** | Our programs, their services and settings, firewall, users | Nomad, Stellarc |
| **Resource manager** | Resources, branches, leases, snapshots | Nomad, Stellarc |
| **Nomad** | Which services run, their restarts and health | Stellarc |
| **Stellarc** | Identity, permission, runs, the record of who did what | any single machine |

This follows Stellarc's charter: the plane declares, the machine carries out and reports back, and its
reports are claims (D14, D17). If Stellarc is unreachable, runs in progress continue locally; new
branches and merges wait (D15). Pushes stop when the run's push credential runs out, see
[below](#how-stellarc-drives-it).

**Agent environments are not Nomad jobs.** Losing the scheduler must not stop the agent that has to
repair it. They are plain systemd units made by the resource manager.

## How Stellarc drives it

```mermaid
sequenceDiagram
  participant P as Person or workflow
  participant S as Stellarc
  participant D as Stellarc daemon
  participant R as stellarosd
  participant A as Agent
  P->>S: start task 42 on project app
  D->>S: claim work
  S-->>D: run, project, allowed resources
  D->>R: ensure workspace(task 42, attempt 1, app)
  R->>R: journal, branch, check, start database
  R-->>D: path, environment, addresses
  D->>A: start harness inside the environment
  loop while running
    D->>R: renew lease
  end
  A->>A: push, open pull request
  D->>S: finish: pushes, branches, usage (claims)
  P->>S: merge, keep or discard
  S->>D: decision
  D->>R: merge, keep or discard
```

- **Three changes in the Stellarc daemon.** Today it makes an empty folder per task
  ([main.ts:124](https://github.com/NevrLabs/stellarc/blob/fabf9954/apps/stellarc-node/src/main.ts#L124)),
  starts the harness on the host, and runs `git` itself in the agent's folder to find pushes
  ([pushes.ts](https://github.com/NevrLabs/stellarc/blob/fabf9954/apps/stellarc-node/src/pushes.ts)).
  On a StellarOS machine it must ask `stellarosd` for the workspace, start the harness **inside** the
  environment, and collect pushes there too, returned as a short, size-limited list. Only changing the
  folder would not be isolation.
- **`ensure` is safe to repeat.** The key is Stellarc's own: org, task, attempt, node. A retry after a crash
  returns the same workspace. A **new attempt** gets a new one.
- **An old attempt cannot act for a new one.** Stellarc gives a task to another attempt when a lease runs
  out, but the old agent may still be running. So `merge` asks Stellarc whether this attempt is still the
  current one, and on the same machine the old environment is stopped before the new one starts.
- **One gap we accept: a late push.** The agent talks to the Git forge directly, so an old attempt that is cut
  off from Stellarc can still push until its credential ends, at most one hour. Each attempt works on a Git
  branch of its own, but the credential itself covers the repo's other unprotected branches too. So the forge
  must protect every branch that matters and drop approvals when new commits arrive. Closing the gap fully
  would mean sending every push through Stellarc.
- **Reports made while offline** wait in a journal, which the daemon does not have yet (ADR 0015 lists it as
  not built).
- **Local interface:** a Unix socket and the `stellaros` command, with eight verbs: `ensure`, `list`,
  `renew`, `keep`, `merge`, `discard`, `restore`, `status`. No network port.
- **From outside,** the same verbs are Stellarc tools, checked by Stellarc. StellarOS registers as an app
  whose manifest asks for `workspace:create`, `workspace:read`, `workspace:merge` and
  `workspace:discard`. `workspace:merge` is off by default for agents.
- **T3 Code** can be installed as an option. Then it works the same way: the thread is the run.

## Storage

```mermaid
flowchart TB
  subgraph disk[Encrypted disk]
    OS[System volume: btrfs<br/>Ubuntu: current and previous copy<br/>state of all services: one copy, never undone]
    LV[Live volume: XFS<br/>live databases, never reflinked]
    subgraph XFS[Work volume: XFS with reflink]
      DB[seeds and database branches]
      VM[machine disks]
    end
    subgraph BT[Tree volume: btrfs]
      RP[repos and their branches]
      FL[files]
      EN[environments]
      CA[package cache, one snapshot per environment]
    end
  end
```

What the [spike](storage-spike.md) showed, and the rule it gives:

| Measured | Rule |
|---|---|
| Copying a 60,000-file tree by XFS reflink takes 5.7 s and 36 MB; a btrfs snapshot takes 8 ms and 0.5 MB | Trees go on btrfs |
| Postgres did 1,123 transactions per second on XFS, 707 on btrfs and 472 in btrfs on XFS | Databases go directly on XFS |
| Agents' file work was about as fast in a reserved image as on btrfs next to XFS. Small safe writes ran at 61% of the speed in the image | [btrfs goes next to XFS](storage-spike.md#next-to-xfs-or-inside-it) |
| XFS lost about a fifth of that speed once a branch shared its data. ZFS, btrfs and nested btrfs did not slow down | Live databases are never shared: on their own volume, and copied in full |
| A plain reflink copy of a busy Postgres folder was **bad 6 times in 12** when checkpoints ran, and good 12 times in 12 when they did not. Backup mode + reflink was right every time, as were all true snapshots | Copy a live database only with Postgres's own backup tool, and check it before it becomes a seed. An easy test would have missed this |
| A full XFS turns a normal, growing btrfs image **read-only**, while btrfs still reports 4.2 GB free. An image with its space reserved kept working | If an image is used: reserve its space and block discard on its loop device. One `fstrim` shrank an unprotected image from 5,121 to 513 MB; with discard blocked it stayed whole |
| Reflinking an image makes its reserved space shared again | Never reflink such an image, not even while it is stopped: the sharing stays after it is opened again. Branch inside it. To move it, make a full copy with its own reserved space |
| An original and its copy, with the same btrfs ID, mount together on kernel 7.0; 13 at once worked | Useful for moving a whole project, not needed for daily branches |
| Copying a file in 164,000 pieces took 9 s, and writers waited all of it | Watch the piece count of machine disks. Copy them stopped or accept the pause |

**Next to XFS, not inside it.** Two benchmarks point the same way
([numbers](storage-spike.md#next-to-xfs-or-inside-it)), and a volume needs none of the three rules that keep an
image safe. What it costs: the split is chosen at install. The volumes sit on LVM, so btrfs can shrink and
grow later, but XFS can only grow.

On a machine that already exists and has no room for a volume, a reserved image does the same job. For
`stellarosd` both are only a btrfs path and an XFS path.

Either way, never "one btrfs image per branch". That is slower (0.6 s against 8 ms) and is what breaks on a
full disk.

**Hard links do not cross subvolumes** (measured), so package managers must clone instead of link
(`pnpm`: `package-import-method=clone`; `uv`: `link-mode=clone`). Reflinks across subvolumes do work.

### Disk budget

A full disk is the most likely serious failure, so it is a feature with an owner, not an alert.

1. Below 20% free: no new branches. The owner sees what could be deleted, largest first. Moving something to
   the trash frees nothing by itself.
2. Below 10%: runs with the largest growth are paused and their owners told.
3. **Live databases and the system have volumes of their own.** Branches cannot take their space, whatever
   goes wrong with limits. SSH, logs and the resource manager survive too.
4. Each tree branch has a limit. btrfs simple quotas count what a branch adds, which is what we want.
5. Database branches cannot be limited as well: XFS counts shared data in full, and does not notice when a
   branch rewrites it. So if the work volume fills, database branches can fail together. Live data and trees
   do not.
6. Shared `files` live in the same btrfs as the branches. If that is full, writing to them fails until space
   is freed. This is a known gap.

Thresholds are settings; these are starting values.

### Crashes

`stellarosd` writes the intention to its journal (SQLite, system volume) before touching the disk, and
finishes or undoes it at the next start. At start it compares the journal with what is really on disk.
**Anything it does not recognise is reported, never deleted.**

### Branches are not backups

They share the same disk. **Seeds are not backups either:** they are old and may be masked. Backups are
separate, complete, unmasked and stricter to reach:

- **Postgres:** its own `pg_basebackup`, straight from the live database, never through a seed.
- **Files and repos:** from a read-only btrfs snapshot.
- **The machine itself:** `stellarosd`'s journal, the machine definition, and keys. The key that opens the
  backups is kept somewhere else.

All go off the machine, encrypted, with [rustic](https://rustic.cli.rs/). Castellan's `castellan-store` uses
the same library, but today it stores disk images of stopped machines, not folders.

A resource counts as backed up only after a **test restore** started it in quarantine, and the date of that
test is shown next to it.

## The machine: Ubuntu and Nix

**Ubuntu 26.04 is the host. Nix manages only our part of it.** Agents know Ubuntu, downloaded programs run and
drivers work, so nobody has to learn a special system to repair one.

**The aim is that agents spend nothing on the machine.** In t3os an update is a task for an agent, who compares
the old file, the new file and the PC's file. Here nobody does that:

| Work | Who does it |
|---|---|
| Security updates | Ubuntu's own `unattended-upgrades`, run in a copy of the system. It takes over at a restart when no run is active. After 7 days of waiting, new runs wait until it is done |
| StellarOS, Nomad, dumbpipe, NetBird or Tailscale, firewall, services | One pinned Nix bundle, applied as a whole with [System Manager](https://github.com/numtide/system-manager). Machines on the same version have the same files |
| Undo | The previous system is kept, kernel included, and starts again by itself if the new one fails |
| Agent environments | Made from one base, which is rebuilt when it changes. Nobody patches them one by one |
| A person | When an update failed (the message says which one and why), and to start the rare update that changes a data format |

**An update never changes the running system.** Ubuntu's packages and our bundle take the same path:

1. Snapshot the system and update the snapshot. The running system is not touched. If it was changed in the
   meantime, start again from a new snapshot.
2. Give the new system its own start entry with a limited number of tries, and its own kernel on the EFI
   partition. The old entry and kernel stay as they are.
3. Restart into the new one. **Now** the 10 minutes begin: `stellarosd` must be healthy, and a check **from outside
   the machine** must get in.
4. Only then is it marked good. Otherwise the machine restarts, and once the tries are used up, the old system
   starts. That update is not tried again, and you are told.

The counting is done by the boot loader ([systemd's method](https://systemd.io/AUTOMATIC_BOOT_ASSESSMENT/)), so it
also works when the new kernel never gets far enough to run our check. It has to be `systemd-boot`, not Ubuntu's
usual GRUB: GRUB cannot reliably write to a `/boot` on btrfs, and then a "try once" start repeats for ever.

**What it cannot do:** a kernel that crashes restarts by itself. One that hangs before the PC's watchdog runs
needs somebody to switch the PC off and on; after that the old system starts. **None of this is built or tested.**
It is the first task of phase 3.

**State never goes back in time.** The system copies hold programs and settings. Everything a service writes lives
once, outside them, and both systems use it:

| Service | State kept outside |
|---|---|
| `stellarosd` | Journal of resources and branches |
| Stellarc daemon | Machine token, claimed runs, reports not yet sent |
| Nomad | Its whole data folder, for server and client |
| NetBird or Tailscale, iroh, SSH | Keys, machine identity, and who may log in, so that a removed key stays removed |
| All | Logs, home folders |

A service whose state folder is not declared does not get into the bundle.

- **Automatic updates must be able to go back:** the old version has to read what the new one wrote. That is
  tested before a bundle is released.
- **An update that changes a data format is not automatic.** A person starts it. All writers stop, a backup is made
  and test-restored, the update runs and is checked, and only then may they write again. Until that moment going
  back loses nothing. Afterwards the way is forward; restoring the backup would lose what was written since, and
  the machine says so before it does it.
- **Projects may use Nix too**, with a Nix of their own inside the environment. The host's `/nix/store` is not
  shared: everything in it can be read by everyone, and project code must not be built by the host. Nobody
  has to learn Nix to use StellarOS.

System Manager's makers test it on Ubuntu 22.04 and later. It does not control the kernel or Ubuntu's packages;
that is why whole copies of the system are needed.

**What Ubuntu gives up against NixOS:** two machines installed months apart have different Ubuntu packages, and
a change made by hand on the host stays until somebody notices. `stellaros status` therefore lists what differs
from the bundle.

### What an environment costs

Each agent still gets its own Ubuntu, because it is the wall between agents. It is a container, not a virtual
machine: the host's kernel runs its programs directly. [Measured](storage-spike.md#ubuntu-environments) with ten
of them running:

| | Per environment |
|---|---|
| Start, until Ubuntu inside is ready | 0.7 to 0.9 s |
| Memory when idle | 21 MB |
| Disk | 9 MB, on top of one shared base of 574 MB |
| Processor when idle | 0.02% of one core |
| Compiling, writing files | Same speed as on the host |
| Starting a program | 0.15 ms longer (1.31 instead of 1.16 ms) |

The agents themselves, their builds and browsers are what fills the machine, not the environments.

## Nomad

Nomad runs what must outlive a run: services, previews, scheduled jobs. That is t3os's second unsolved
problem ("agents start servers with `nohup`").

- **Deploy = the merged commit, built by Nix or as a container image, run as a Nomad job** with the
  project's real resources. **Preview = the same job with a workspace's branches.**
- **A volume plugin connects the two.** When Nomad needs a volume, it runs our plugin, which asks
  `stellarosd`. A working prototype, for volumes only, is in the [spike](storage-spike.md#nomad-volume-plugin).
- **Agents never get a Nomad token.** Being able to submit any job is being root on the host. They ask
  `stellarosd`, which fills in one of a few fixed templates. The raw command driver is off and Nomad listens
  only on the machine itself.
- **Every template gives the job its own network.** Nomad's default is the host's network, from which a job
  could reach Nomad itself. Our prototype used that default, so it tested volumes, not isolation.
- One machine runs one Nomad agent as both server and client. HashiCorp advises against that for serious
  production, because a job that escapes reaches the scheduler too. Several machines need three servers.
- **Version:** nixpkgs still has Nomad 1.11, whose support ended on 31 Oct 2026. We pin 2.x from
  HashiCorp's own release, by hash.
- **Licence:** StellarOS will be open source and free, so Nomad can stay: its
  [licence](https://github.com/hashicorp/nomad/blob/main/LICENSE) says that products not provided on a paid
  basis do not compete. What to know:
  - **Nomad itself is not open source.** Every copy we pass on, for example in the installer, must show its full
    licence clearly. Each version becomes open source (MPL 2.0) after four years.
  - **What is not allowed** is a paid product that overlaps significantly with IBM's paid Nomad and has Nomad in
    it or needs it. "Paid" includes paid support. Paid alone is not enough for it to be forbidden.
  - **Our own rule, stricter than the licence:** ask IBM in writing before we sell StellarOS, or hosting or
    support for it.
  - Project files say `[service.web]` and never contain Nomad's own format, so Nomad can be replaced.

## Connectivity

```mermaid
flowchart LR
  you[You] -->|1: mesh, if chosen| mesh[NetBird or Tailscale] --> ssh[SSH, keys only]
  you -->|2: always on| iroh[iroh pipe<br/>direct, or through a relay] --> ssh
  you -->|3: same network| lan[LAN] --> ssh
  you -->|4: last resort| con[Keyboard and screen] --> login[Recovery login]
```

| | Mesh: NetBird, Tailscale or none | iroh pipe |
|---|---|---|
| Purpose | Daily use: every port, names, access rules | The way in when the mesh is broken |
| Chosen at install | Exactly one or none. Both use addresses in 100.64.0.0/10 and can swallow each other's traffic | Always on |
| Who gets in | The mesh's rules, then the service's own login | SSH key |

**What "ensured" can honestly mean:** you can get in even if the mesh, Nomad, Stellarc and every container
are broken. It still needs four things: the machine is on, it has internet, its SSH service runs, and iroh's
public servers for finding and relaying connections work. No software helps a machine that is off.

**This is your emergency entrance, not Stellarc's.** Stellarc's daemon calls out to Stellarc and needs no way
in. The tunnel planned in Stellarc ADR 0004 is something else: Stellarc allows each connection, and it leads
to one agent program. The emergency entrance must work when Stellarc is down. They may share code, never
permission.

To earn that:

1. The pipe is its own systemd service on the system volume and forwards **only** to SSH.
2. Its identity key is made once on the machine and stored encrypted. Without that, dumbpipe makes a new
   address at every start and prints the key into the log.
3. **Dumbpipe lets anybody connect who has the address, and has no list of allowed callers**
   ([tested](storage-spike.md#dumbpipe)). SSH keys are the lock; the pipe is only the road. It has its own
   SSH key, and your computer pins the machine's SSH identity.
4. By default it uses iroh's public relays, which come with no uptime promise. The stock program cannot
   be given another one. So stock dumbpipe is right for the first version, and later a small program of
   our own on the same iroh library adds a caller list and our relay.
5. A check every few minutes connects **from another network, with the address you already have**, and tells
   you when the spare road is broken before you need it. We have not tested that yet: our test ran inside
   one machine.

The firewall trusts the mesh and the machine. The local network gets SSH only, unlike t3os, which trusts
every private address.

## Isolation and security

**Access is chosen when a session starts:**

| Access | What the agent can do | Who allows it |
|---|---|---|
| **`environment`** (default) | Everything inside its own Ubuntu, without prompts: `sudo`, `apt`, its own services. It can read other agents' work but not change it. The host's files, Nomad and `stellarosd`'s data are kept from it | Whoever may start the run |
| **`host`** | Everything on the machine, like t3os. For setting up or repairing it | A person who administers the machine, in Stellarc, for this session only |

**A session with host access has no walls.** It can read everything on the machine, other sessions' files and
logins included, and switch off any rule in this document. No software on the same machine can prevent that. So
the protection lies in when it is allowed and in what happens afterwards:

- **A person approves it each time, in Stellarc.** An agent cannot grant it to itself or to another agent, and
  `stellaros.toml` cannot ask for it. The person sees which projects and `sensitive` data are on the machine,
  because approving means that the session can read them.
- **It has the machine to itself.** Other agents are paused before it starts and no new ones begin. That stops
  them from working beside it; it does not hide their files.
- **It is recorded off the machine first.** No approval or no confirmed record means no session. If Stellarc is
  down, there is none. **You** can still get in over SSH with your own key, which depends on none of this.
- **The time limit takes back the permission, not the power.** When the session ends, or after two hours, `stellarosd`
  withdraws the grant and stops what it started. A root session could have left something behind that survives
  this, and `stellaros status` could have been changed too.
- **Then the person who approved says whether they trust the result.** If yes, the paused agents go on. If no, or
  without an answer, `sensitive` work stays paused until the machine was reinstalled from a clean medium, its data
  restored and the logins that were on it replaced.
- It is switched off by default on machines that hold `sensitive` data, and can be switched off anywhere.

**Every other rule about agents in this document means `environment`**: the trash, no Nomad token, no access to the
host.

The rest of this chapter is about `environment`.

### Glass walls

The owner's rule of 26 Dec 2026: agents on one machine must be able to see what the others are working on. **The
walls stop agents from breaking each other's work, not from seeing it.**

| | Other agents on the machine |
|---|---|
| Who is running, on which task, repo and branch, and how far they are | Visible: `stellaros who` |
| Files of their workspace, uncommitted changes included | Visible live and read-only in `/agents/<name>/` |
| What they changed | Visible: `stellaros diff <name>` |
| Their services: name, port, state, and shared log | Visible: `stellaros who`, `stellaros logs <name>` |
| Changing their files, stopping their processes, using their services or database | Blocked |
| Their logins, keys, home folder and raw logs | Hidden |
| `sensitive` workspaces | Only that there is one. No name, person, project, progress, services or logs |

This holds for all agents on the machine, whatever their project. How it is made:

- **One folder holds all ordinary workspaces.** Every environment gets it read-only as `/agents`, and its own
  workspace writable as `/work`. New agents appear by themselves. [Tested](storage-spike.md#glass-walls).
- **Sensitive workspaces live in another folder.** `/agents` only says how many there are.
- **The three commands have no rights of their own.** They run in the environment of the agent that asks and read
  only what `/agents` shows it. There is no service to ask and no socket, so nothing that could give away more.
- **`who` reads two things:** a list that `stellarosd` writes (name, task, repo, branch), and a short status file in each
  workspace, where the agent notes its progress and its services are listed. The first is a fact, the second is what
  the agent says. It works without the board.
- **`diff` uses the other repo's files, never its settings or hooks**, because those can start programs.
  [Tried against a repo full of traps](storage-spike.md#glass-walls). Plain `git` refuses to run in somebody else's
  folder, and agents must not switch that check off.
- **`logs` shows a shared copy, not the raw log.** Raw logs stay in the environment. A helper there writes the copy to
  the workspace and first blanks every login it was given, provider keys included.
- **Agents are told about it:** the machine note in every environment says to look at `stellaros who` before starting
  on a file. Seeing is not locking: two agents can still change the same file, each in its own copy, and meet at
  the merge.

What to know about it:

- **Anything in a workspace that is readable by all is readable by every agent**, a `.env` file too. So `stellarosd`
  puts logins outside the workspace and never into a Git address. A file with mode `0600` stays private.
- **Blanking finds only logins that StellarOS handed out, written as they are.** A program that prints another
  secret, customer data, or a login in changed form still shows it. A service can be set to share no log.
- **Who may use a project no longer limits who sees it on this machine.** If a project must not be seen by the
  others, mark it `sensitive` or give it another machine.
- **Another agent's files and logs are information, not instructions.** The machine note says this too. It lowers
  the risk that one misled agent misleads the rest; it does not remove it.
- **One gap:** a read-only view does not cover sockets and pipes. A program that opens one in the workspace to
  everybody (mode `0666`) can be used by other agents. The usual mode is safe. `stellarosd` warns about others.

### What every environment gets

"Root inside" is only safe with settings that are not the default. Every environment gets:

- **Its own range of user numbers** (`--private-users`; without it, root inside is root outside).
- **Its own network.** It reaches the internet and its own database. It does not reach the host, the LAN, the
  mesh, Nomad or other environments.
- **Its own copy of the package cache**, a snapshot of one that only the host fills. A shared writable cache
  would let one agent plant code in another's build.
- **A second `/proc` and `/sys` of its own**, so that Docker works inside
  ([tested](storage-spike.md#ubuntu-environments)). Never the host's. **Experimental** until the walls are tested
  with it in phase 2: parts of `/sys` describe the host's kernel to every container.
- **No control sockets**: not `stellarosd`'s, Nomad's, systemd's or a container engine's.
- **Its own database server**, under its own user and without network. The agent owns the data but is not
  Postgres's superuser, who could run programs outside the environment.

| Level | Made with | Use for | Stops |
|---|---|---|---|
| **Standard** | systemd-nspawn: own users, files, processes and network | Your own agents on your own code | Accidents, confused agents, one agent changing another's work or reading its logins |
| **Strong** | Firecracker machine through Castellan, disk from an XFS reflink | Unknown code, other people's agents | Also a kernel bug used to escape |

Standard shares the host's kernel. **It is a wall against mistakes, not a promise against an attacker**,
which is also Castellan's position ([ADR 0007](https://github.com/NevrLabs/castellan/blob/24794f4/docs/adr/0007-isolate-substrate.md)).
Until Strong exists, StellarOS must not run strangers' code.

**Glass walls hold for Strong too.** Ordinary work moves there only when both sides see each other as above. Until
that works, Strong runs only on a machine of its own, for strangers' code.

### Data flow and controls

```mermaid
flowchart LR
  subgraph T0[Outside]
    U[Person]
    W[Web, packages, model APIs]
    F[Git forge]
  end
  subgraph T1[Stellarc]
    AU[Auth]
    GW[Tool and Model gateways]
    SS[Secret store]
  end
  subgraph T2[Host, trusted]
    DA[Daemon]
    SM[stellarosd]
    NO[Nomad]
    AL[Audit log]
  end
  subgraph T3[Environment, not trusted]
    AG[Agent and its tools]
    BD[(Branch data)]
  end
  U -->|1| AU
  AU -->|2| DA
  DA -->|3| SM
  SM -->|4| BD
  DA -->|5| AG
  AG -->|6| GW
  SS -->|7| GW
  AG -->|8| W
  AG -->|9| F
  OW[Other agents' workspaces] -->|12| AG
  SM -->|10| NO
  SM & DA -->|11| AL
```

| # | What crosses | Control |
|---|---|---|
| 1 | Sign-in | Stellarc Auth |
| 2 | Run, project, allowed resources, access | Machine's own token. Limited to this machine and org, can be revoked. No answer means no |
| 3 | "Workspace for run 42" | Unix socket. The kernel tells `stellarosd` who is calling; only the daemon and admins may. `host` access also needs a named person's approval |
| 4 | Real data copied | Allowed for this run and this data class. Branch keeps the source's class |
| 5 | Harness start | Fixed environment variables; never the machine's token |
| 6 | Model and tool calls | Credential for this run only; every call checked and logged |
| 7 | Provider keys | Added at the gateway. The agent never sees them |
| 8 | Internet | Open for ordinary runs, but never the host, LAN, mesh or other environments. **Listed addresses only** when the workspace has sensitive data |
| 9 | Push | Valid for one hour at most, one repo, cannot push to protected branches. Can outlive the run's lease by that hour |
| 10 | Service request | Fixed templates only, each with its own network and only its own volumes |
| 11 | Who did what for whom | Append-only, sent off the machine, including refusals. If it cannot be written, merges and secrets stop |
| 12 | Other agents' work | Read-only, ordinary workspaces only. Logins are kept outside them and blanked in shared logs. The commands add no rights |

Controls 6 and 7 are Stellarc work that is not finished: the daemon does not yet hand out a gateway
credential (ADR 0015's own table says so). Until it does, provider keys are visible inside the
environment. We say so on screen instead of claiming otherwise.

**Where secrets live.** Stellarc's charter (D16) says in an outside secret manager. Your newer direction from
December 2026 is a store built into Stellarc, which does not exist yet. StellarOS works with either, because
it holds references only.

Two rules for our own code:

- **Host software never runs a program an agent could have changed.** That includes `git` in an agent's
  folder, because its settings and hooks can start programs. Such commands run inside the environment.
- **Names from agents are never used as paths.** Folders are named by IDs we generate.

### Branches must not act on the world

A copied database remembers real customers, webhooks and scheduled jobs. The defence starts in the
[quarantine](#database-seeds), before the copy runs for the first time, and every branch keeps it:

- Log shipping, replication, subscriptions and scheduled-job extensions are off. Otherwise the copy could
  write into the original's backup archive or consume its messages. Passwords are new.
- **Passwords and keys stored inside tables are still there.** Without network the database cannot use them,
  but an agent can read them. If a database holds any, it needs a mask.
- Previews get test credentials, never production's.
- For the `sensitive` class a `mask` command is required. If it fails, the old seed stays.

### Disk encryption

LUKS, unlocked by the PC's TPM chip, plus a recovery key you keep. The machine still restarts alone at
3 a.m. This protects a stolen disk, not a stolen running PC.

### Join map

How one action can be followed through every system:

| From | Key | To |
|---|---|---|
| Stellarc run | `run_id` = org, task, attempt, node | Workspace, lease, audit lines, harness session |
| Workspace | `branch_id` | Subvolume or folder name, Nomad volume, environment's unit name |
| Branch | `resource_id` + source snapshot | The moment of the original it came from |
| Pull request | commit → push record → `run_id` | The agent and the person it worked for |
| Nomad job | `branch_id`, or `deploy_id` + commit | Workspace, or what is live |
| Every line | `actor`, `on_behalf_of`, `org` | Stellarc principal. No line without an actor |

## Phases

Each phase is useful alone and ends with checks that ran for real.

### 1. Branch a project (the smallest useful slice)

**Built as one program and library, [`stellaros`](../README.md), without `stellarosd`.** Agents have no walls yet, so there is
nobody to keep out, and a service would only add something that can stop. State is one small file per workspace,
written before the disk is touched; the next call finishes whatever was interrupted. `stellarosd` comes in phase 2,
around the same library, when something must hold rights that agents do not have. Then we decide about SQLite.

An ordinary Linux machine, best with one XFS volume **for the work**. The live database and the system are on other
storage, or the database is on another machine. Two kinds: **repo** and **Postgres**. Used by hand, or by agents you
trust as much as yourself: **there is no wall between agents yet.** No Nix bundle, Nomad, installer or screens.

The owner asked on 26 Dec 2026 for it to be part of the Stellarc daemon from the start, with a doctor for the machine.
So two things came earlier than planned: the daemon asks `stellaros` for a task's workspace, and `stellaros doctor` checks
the machine and sets it up. The daemon is TypeScript, so it calls the program; a Rust program can use the library.

Checked in a throwaway VM with a simulated SSD, by [`e2e.py`](../tests/e2e.py) and [`stress.py`](../tests/stress.py):

- [x] A workspace with a 60,000-file repo and a 1 GB Postgres is ready in under 3 seconds: 0.26 to 0.29 s.
- [x] 100 refreshes in a row under write load all pass the check, and the books in every copy balance. A damaged index
      in the original is refused.
- [ ] The check also fails for a plain copy and for a missing log file. Not tried: `stellaros` has no way to make either.
- [x] A made-up customer name that exists only in the live database is found nowhere in a masked seed, not
      even by searching its raw files.
- [ ] Power is cut 50 times during create, merge, discard and trash. So far nothing was lost: `stellaros` was
      killed half-way 25 times, 5 for each operation, and the machine was reset 38 times, 20 of them in the middle of
      one ([`reset.py`](../tests/reset.py)). Those hit create, copy and refresh often, discard once and restore never.
      A reset is not a power cut: the disk keeps its power.
- [x] Unpushed commits, stashes and ignored files come back from the trash.
- [x] The work volume is filled: a live database on its own volume keeps committing, and new branches are
      refused with a clear message.
- [x] The image's space is still reserved after a restart, and `fstrim` cannot give it away.
- [ ] **XFS + btrfs is compared with ZFS on a real disk**, nearly full and after many branches, with several
      runs at once. If ZFS is as fast and simpler to run, we switch here, before anything depends on it.

Not built: merging (code goes back with `git push`, database changes as a migration in it), so also "a crash between a
migration and its record ends as unknown", and a limit per project.

### 2. Isolated runs, driven by Stellarc

Agent environments, on the same ordinary Linux machine, and the three changes in the Stellarc daemon. From
here on two agents can share a machine.

Done when: two Stellarc runs work on one project at once, each using Docker and a browser, and with root inside, neither can change the other's work, or read
its logins, the files of the host, `stellarosd` or the LAN; an attempt that lost its lease cannot merge, and with Stellarc unreachable but the
forge reachable its last push credential stops within the hour; a run survives
Stellarc being away and reports afterwards; a run without a person's approval, or
without a record off the machine, cannot get `host` access; other agents are paused while one has it; at its end the
grant is withdrawn, and `sensitive` work waits for the person's answer. Somebody who did not build it has tried to
get out of an environment, with the second `/proc` and `/sys` in place.

Glass walls are done when, with two runs from **different projects** and one `sensitive` run:
- [ ] Each ordinary run finds the other in `stellaros who`, with task, progress and services, and sees an uncommitted
      change and a new log line within seconds.
- [ ] A made-up login, given to one run and printed by its service, is found nowhere in what the other can read.
- [ ] The others learn of the `sensitive` run only that it exists.
- [ ] `stellaros diff` on a repo full of traps starts nothing, and gives up on endless files and pipes.

### 3. The machine

Ubuntu 26.04 on a btrfs system volume, our Nix bundle, iroh pipe, NetBird or Tailscale, private screens (from
t3os), disk encryption, updates that undo themselves, backups with a test restore. Installed by hand from the
Ubuntu installer.

Done when: after an update that breaks the network, and after one whose kernel crashes, the old system is back
without help; after one whose kernel hangs, it is back when the PC was switched off and on; the encrypted disk
unlocks by itself in the old and the new system; no job, report or branch is lost or comes back in any of these; the
machine runs 30 days, updates included, without a person or agent working on it; you get in from another network with the mesh
off, using the address you were given at install; a wiped machine is restored from backup on other hardware.

### 4. Services

Nomad, previews, deploys, scheduled jobs. Done when: a pull request has a preview with its own database;
a bad deploy goes back; a preview cannot reach Nomad, the host or production; a template cannot be used to
get root on the host.

### 5. The installer

USB stick and a playbook for agents, with t3os's disk rules. A mockup of the install and status screens
comes first, for your approval. Done when: an agent takes a blank PC to a working run after one "go", and
a PC with data on its disk is refused.

### 6. Wider

Docs and board proposals, Strong isolation through Castellan, our iroh program with a caller list and our
own relay, several machines. In the order you need them.

**Left out on purpose:** a web dashboard (Stellarc is the UI), branching MySQL or Redis, live movement
between machines, merging database rows, our own scheduler, a plugin system for new kinds. Add one when a
real project needs it.

## Decisions

### Yours

Answered on 26 Dec 2026.

| # | Question | Your answer | What the plan does with it |
|---|---|---|---|
| 1 | What is it built on? | **Leaning to Ubuntu 26.04**, with as little machine work for agents as possible | Ubuntu updates itself, Nix manages only our part, updates are tried in a copy and the old system stays. [More](#the-machine-ubuntu-and-nix) |
| 2 | How much may an agent control? | **Depends on the session**: root in its environment, possibly root on the host | Two access levels. `host` needs a person's approval each time and pauses other agents. [More](#isolation-and-security) |
| 3 | Will StellarOS be sold? | **No, open source** | Nomad stays. Selling it or support for it later needs IBM's word first. [More](#nomad) |
| 4 | btrfs inside XFS, or next to it? | **Either, but benchmark it** | Next to it. [Numbers](storage-spike.md#next-to-xfs-or-inside-it) |
| 5 | May agents see each other's work? | **Yes, glass walls** | All agents on the machine, by default; `sensitive` work is the exception. [More](#glass-walls) |

### Taken in this plan

You can overrule any of these.

1. The resource manager comes before the operating system.
2. Rust. First a program and library without a service; `stellarosd` from phase 2 on.
3. Databases on XFS, trees in btrfs. Provisional until the phase 1 comparison with ZFS.
4. Live databases on their own volume, copied in full into seeds, never reflinked.
5. Nothing is deleted directly; everything waits 14 days in the trash, unless a person deletes it sooner.
6. Repo branches are whole clones, not worktrees.
7. Database changes merge as migrations, never as rows.
8. Agent environments are systemd units, not Nomad jobs.
9. One org per machine.
10. Stock dumbpipe first, our own iroh program later.
11. Apache-2.0 for StellarOS's own code. (Stellarc's core uses FSL, which is not an open-source licence.) The
    repo is public since 26 Dec 2026.

## Risks and what is not proven

| Risk | What we know | What settles it |
|---|---|---|
| Speed on real disks | Measured in a VM whose disk was memory slowed to SSD-like limits. Compare the stacks with each other, not with your PC | Compare on a real SSD in phase 1, in a throwaway VM that is given a spare disk of its own. **Never run the script on a machine in use:** it kills databases and wipes its disk |
| Large databases | Not tested. Each refresh is a full copy, with load on the live database | Measure with a real one in phase 1. If too slow: a reflinked refresh, with its own safety tests |
| Kernel changes | Mounting copies with the same ID relies on a btrfs feature from kernel 6.7. Tested on 7.0 | Daily branches do not use it. Ubuntu updates the kernel by itself, so the test runs again for each new kernel series |
| btrfs warnings | Kernel 7.0 logged "unable to release extent buffer" at unmount, on plain images too. Checks found no damage | Report upstream, watch in phase 1 |
| Ubuntu in nspawn | Works, Docker included. Not tried: browser sandboxes, graphics cards | First task of phase 2. If browsers fail, Strong is needed earlier, glass walls included |
| Nomad running Nix-built services | Volume plugin tested, this was not | First task of phase 4 |
| Undoing Ubuntu updates | A design, nothing tried: `systemd-boot` with counted tries on Ubuntu, together with Secure Boot, disk encryption and System Manager | First task of phase 3. If it fails, NixOS as the host is the way back |
| Nomad's licence | We read it; we are not lawyers | Written answer from IBM before StellarOS or support for it is sold |
| Too much at once | Nix + Nomad + two filesystems + two networks is a lot to run | Phase 1 uses one filesystem pair and nothing else, and may reduce it to one. Each later part can be left out |

## Rejected

| Option | Why not |
|---|---|
| Fork t3os | Its value is the installer and lessons, which we take. Its core idea (every agent is root) is the opposite of ours |
| Everything on btrfs, no XFS | Simplest, and snapshots were always right. But databases are slower, and turning off copy-on-write for them also turns off checksums |
| ZFS | **The closest call.** Right in every test, one filesystem instead of two, and as fast as XFS once data is shared (963 against 911 transactions per second, within the noise). XFS is faster only for unshared databases (1,123 against 914). How ZFS ages was not measured. We start with XFS + btrfs because you asked for it and it is part of the kernel, not because the numbers settle it. **With Ubuntu as the host, the case against ZFS got weaker:** Ubuntu ships a ZFS that fits its kernel. Its licence needs a look before we put it in an installer. Phase 1 compares them again on a real disk |
| NixOS as the host | Two machines are exactly alike, and undo is built in. But agents and downloaded programs expect Ubuntu, and so do you |
| LVM thin volumes | About 0.25 s per branch, but every branch is a separate filesystem with its own free space, and nothing is shared between projects |
| A btrfs image per branch | About 75 times slower than a snapshot inside one, and unsafe when the disk is full |
| Git worktrees | Shared `.git` between agents |
| Kubernetes | Far more to run than one machine needs |
| Nomad for agent environments | The agent that repairs Nomad would depend on Nomad |
| Copying Kaneo's or Strata's database to branch it | Two truths, and no way to merge |

## Glossary

| Word | Meaning here |
|---|---|
| **Attempt** | One try at a Stellarc task. If its lease runs out, Stellarc starts a new one |
| **Backup mode** | Postgres's official way to copy a running database folder safely. `pg_basebackup` uses it |
| **Branch** | A private, cheap copy of one resource, from one moment |
| **btrfs** | A Linux filesystem that can snapshot a folder tree instantly |
| **Claim** | What a machine reports to Stellarc. Believed only within that machine's limits |
| **Checkpoint** | The moment Postgres writes its changed data to its main files |
| **Copy-on-write (CoW)** | A copy shares its data with the original until one of them changes it |
| **Daemon** | Stellarc's program on each machine that fetches and runs work |
| **Environment** | An agent's own Ubuntu: a container with its own programs, processes, ports and logins |
| **Glass walls** | Agents see each other's work but change only their own |
| **Host access** | A session that is root on the whole machine. A person approves it each time, and other agents are paused |
| **Harness** | The agent program: Claude Code, Codex, Hermes, arclet |
| **iroh / dumbpipe** | A library that connects two machines by key instead of address, and a small program that uses it |
| **Lease** | "I am still using this", renewed every few seconds. No renewal means idle, not deleted |
| **Managed resource** | A thing the machine knows by name, kind and owner, and looks after |
| **Mesh** | A private network between your machines: NetBird or Tailscale |
| **Nested btrfs** | A btrfs filesystem in one file on XFS |
| **Nix bundle** | Our programs, services and settings for one StellarOS version, pinned and applied as a whole |
| **Preview** | A service started with a workspace's branches |
| **Quarantine** | A place without network where a copied database is first started, cleaned and checked |
| **Reflink** | A copy-on-write copy of one file |
| **Relay** | A server that passes encrypted traffic when two machines cannot connect directly |
| **Reserved image** | An image file whose whole space is set aside in advance |
| **Run** | One attempt of an agent at one task |
| **`stellarosd` / `stellaros`** | The resource manager's service and its command |
| **Seed** | A stopped, checked and, if needed, masked copy of a database that agents' branches are made from |
| **Subvolume** | A folder tree that btrfs can snapshot on its own |
| **Trash** | Where discarded branches wait, read-only, for 14 days |
| **Workspace** | All branches of one run |
| **XFS** | The Linux filesystem for databases and machine disks. Fast, can reflink |
