# Storage spike

Measured on 26 Dec 2026 to decide how StellarOS stores and branches things. Scripts and raw output are in
[`spike/`](spike/). Conclusions feed the [plan](plan.md).

## Answers

| Question from the brief | Answer |
|---|---|
| Reflink the btrfs image, snapshot inside it, or both? | **Snapshot inside** for repos, files and environments. **Neither** for databases: they sit directly on XFS. Reflinking a whole image is only for moving a project |
| Can an image and its copy, with the same btrfs ID, be mounted together? | **Yes** on kernel 7.0. 13 at once worked. Limits [below](#same-id-twice) |
| What makes a branch of a busy image right? | An inner snapshot, or a reflink of the whole image (it copies one file in one step). Both 24 of 24. No freeze needed. **Copying a database folder file by file is not safe** |
| Postgres under load? | Branches: right with backup mode or a real snapshot. Speed: directly on XFS is fastest. Inside the btrfs image it does less than half the work per second and writes 3.6 times as much |
| Fragmentation? | Real. On XFS, copying a file in 164,000 pieces takes 9 s and blocks its writers for all of it. A btrfs snapshot takes 0.05 s however broken the file is |
| Space accounting? | btrfs simple quotas count what a branch adds. XFS quotas count shared data in full |
| What does "disk full" do? | Plain XFS, btrfs and ZFS recover alone. **A normal image goes read-only**, and so does a reserved image that was ever reflinked |
| How does space come back? | By itself within a minute, or at once with `fstrim`. A reserved image keeps its space on purpose |
| Which one? | **XFS, with databases directly on it and one reserved btrfs image for trees.** ZFS is a close second |

## How it was measured

- A throwaway VM on `pve-tc02`: Ubuntu 26.04.1, kernel 7.0.0-48, 2 CPUs, 4 GB RAM, PostgreSQL 18.7,
  ZFS 2.4.1. Nothing was written to Terminus's disks or to any cluster storage except one downloaded
  Ubuntu image, removed afterwards.
- **The 7 GB test disk was a file in memory, slowed to 15,000 operations and 400 MB per second**, like a
  middling SSD. For the speed test each flush also cost 1 ms. Compare the rows with each other. Do not
  read them as what a real PC will do.
- The host was running other work, so small differences mean nothing.
- "Commit" times come from a client that writes 1, 2, 3… and remembers the last number Postgres confirmed.
- A database branch is **good** only if it starts, has every confirmed commit from before the branch, its
  account totals agree, and Postgres's own checker (`pg_amcheck`, with every index compared to its table)
  finds nothing.

Names used below: *nested* = btrfs in a file on XFS. *ext4 image* = the same with ext4.

## Branching a repo-sized tree

60,000 small files plus 200 MB of large ones, 713 MB in total. Middle of five branches.

| | Make a branch | Delete it | Space per branch |
|---|---:|---:|---:|
| XFS, `cp --reflink` | 5.7 s | 3.1 s | 36 MB |
| btrfs snapshot | 0.005 s | 0.004 s | under 0.1 MB |
| **nested, snapshot inside** | **0.008 s** | **0.004 s** | **0.5 MB** |
| nested, reflink the whole image and mount it | 0.6 s | not measured | 1.1 MB |
| ZFS snapshot + clone | 0.03 s | 0.04 s | 0.1 MB |
| LVM thin snapshot | 0.24 s | 0.09 s | 2 MB |
| ext4 image, reflink and mount | 0.7 s | 0.04 s | 41 MB |

Between subvolumes, reflinks work and **hard links do not** ("Invalid cross-device link"). Between an
image and the host, or two images, neither works.

## Branching a busy database

Postgres with four clients writing without pause, plus the counting client. Twelve branches per method,
twice: once normal, once **hostile**, with a checkpoint every 20 ms so that data files change constantly.

| Method | Good, normal | Good, hostile | Branch time | Longest commit during a branch (normal / hostile) | Usual commit (normal / hostile) |
|---|---:|---:|---:|---:|---:|
| XFS, plain copy of the folder | 12 of 12 | **6 of 12** | 0.3 s | 0.03 / 0.02 s | 1.4 / 1.4 ms |
| **XFS, backup mode + reflink** | 12 of 12 | **12 of 12** | 0.4 to 1.2 s | 0.02 / 0.05 s | 1.6 / 1.5 ms |
| btrfs snapshot | 12 of 12 | 12 of 12 | 0.05 s | 0.02 / 0.05 s | 3.2 / 4.4 ms |
| nested, snapshot inside | 12 of 12 | 12 of 12 | 0.03 s | 0.03 / 0.06 s | 5.0 / 7.2 ms |
| nested, reflink the live image | 12 of 12 | 12 of 12 | 0.5 to 0.9 s | **1.6 / 2.0 s** | 7.5 / 11.4 ms |
| nested, freeze + reflink + thaw | 12 of 12 | 12 of 12 | 0.3 to 0.7 s | 0.9 / 1.9 s | 7.0 / 11.1 ms |
| ext4 image, reflink the live image | 12 of 12 | 12 of 12 | 0.3 to 1.1 s | 0.2 / 1.0 s | 2.0 / 3.0 ms |
| ZFS snapshot + clone | 12 of 12 | 12 of 12 | 0.1 s | 0.04 / 0.03 s | 1.8 / 2.2 ms |

**The first row is the most important result.** The six bad branches had totals that did not add up,
index entries that were missing, or did not start at all. In the normal test the same method looked
perfect. The plain copy was included on purpose, to prove that the check can fail.

Why the others are safe: a snapshot, or a reflink of one single image file, catches one instant, and
Postgres recovers from that as from a power cut. A folder copy catches each file at a different time, and
only [backup mode](https://www.postgresql.org/docs/18/continuous-archiving.html) tells Postgres how to
repair that. Twelve good runs do not prove a method correct; here they agree with the documented rules.

**Postgres 18 can also clone a database inside one server** (`file_copy_method = clone`): 605 MB in 0.14 s
with no extra space, against 2.9 s and 578 MB the normal way. But nobody may be connected to the source,
and the copy lives in the same server, so it is a trick for test data, not a wall between agents.

## Speed with copy-on-write underneath

`pgbench`, 900 MB database, four clients, 30 seconds, three rounds in random order. Middle value. Each
flush costs 1 ms. "After" means while one branch exists, so changed data must go to a new place.

| | Transactions/s before | after | KB written per transaction before | after | Flushes per transaction |
|---|---:|---:|---:|---:|---:|
| **XFS** | **1,123** | **911** | 30 | 29 | 0.6 |
| ZFS (8 KB records, no compression) | 914 | 963 | 38 | 36 | 0.6 |
| ext4 image on XFS | 955 | 746 | 29 | 42 | 1.7 |
| btrfs, no copy-on-write (`chattr +C`) | 907 | 801 | 65 | 89 | 1.1 |
| btrfs | 707 | 727 | 114 | 119 | 1.1 |
| nested, no copy-on-write | 559 | 512 | 66 | 91 | 3.1 |
| **nested** | **472** | **483** | 109 | 117 | 3.1 |
| nested, plus a reflink of the whole image | | 406 | | 130 | 3.3 |
| LVM thin (second session; XFS in it: 1,106, then 931) | 1,061 | 756 | 31 | 78 | 0.6 |

- **Nesting costs twice:** btrfs writes its own trees with each commit, and each of its flushes becomes
  several. A database there runs at 42% of plain XFS.
- Turning copy-on-write off inside btrfs saves writes but little time when nested. It also turns off
  btrfs's checksums, and each snapshot turns copying back on for the next write.
- **ZFS is the only one that did not get slower with a branch present**, and then matched XFS.

## Pieces

A 2 GB file. Between rounds, random 4 KB writes while the previous copies still exist, which breaks the
file into pieces. Then it is copied while something writes to it.

| Round | XFS: pieces | XFS: copy = longest write wait | btrfs: pieces | btrfs snapshot | longest write wait | image on XFS: pieces | image copy = longest write wait |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 2 | 0.005 s | 4 | 0.01 s | 0.005 s | 56 | 0.1 s |
| 1 | 47,455 | 2.3 s | 51,049 | 0.05 s | 0.03 s | 6,613 | 0.5 s |
| 2 | 92,774 | 6.1 s | 97,152 | 0.06 s | 0.04 s | 13,811 | 0.8 s |
| 3 | 131,450 | 7.8 s | 139,791 | 0.06 s | 0.05 s | 22,058 | 1.1 s |
| 4 | 164,052 | **8.7 s** | 178,894 | **0.05 s** | 0.07 s | 28,287 | 1.2 s |

Reading the broken file from start to end ran at 161 to 179 MB/s on all three. (The disk's limit is 400.)

On XFS the time grows with the number of pieces, about 0.05 ms each in three separate runs, and **the file's writers wait for the
whole copy**. Postgres splits its tables into files of at most 1 GB, which limits the wait per file. For
the image row the "file" is the whole image, so everything in it waits.

This is why agents branch a stopped [seed](plan.md#database-seeds) and not the live database.

## Same ID twice

A reflinked image has the same btrfs ID as its original.

- Kernel 7.0 mounts both, in any order. It gives the copy a temporary ID (`temp_fsid`, since kernel 6.7).
  The original kept its data and the copy kept its own. 13 at once worked, with and without pauses.
- Inside such a copy, snapshots, `send`, resizing, quotas and scrub work. **Adding a disk is refused**
  ("device add not supported on cloned temp-fsid mount").
- `/dev/disk/by-uuid` shows only one of them. **Mount by path, never by ID.**
- `btrfstune -m` gives a copy its own permanent ID in 0.01 s, before mounting. That removes the special
  case, so a moved project should always get it.
- An XFS image copy does not mount next to its original unless told to (`nouuid`).

**Two oddities, not explained:**
- One mount in an early trial failed with "File exists". Three attempts to repeat it (36 mounts, plus one
  on a reused loop device) all worked. The tests now run `btrfs device scan --forget` between setups.
- The kernel logs "unable to release extent buffer" at unmount. It happened as often with one ordinary
  image as with two copies (50 and 40 lines in five unmounts), so the shared ID is not the cause.
  `btrfs check` found no damage.

## Disk full

A database writes while another file fills the outermost layer. Then the space is freed.

| | While full | After space is freed | Data |
|---|---|---|---|
| XFS | Answers questions, refuses writes | Continues alone | Good |
| btrfs | Postgres stops | Writable alone, restart Postgres | Good |
| ZFS | Postgres stops | Writable alone, restart Postgres | Good |
| LVM thin | Volume says 5.5 GB free, pool is full. Postgres stops | Writable alone | Good |
| **nested, normal image** | **btrfs says 4.2 GB free, then turns read-only** | **Stays read-only until remounted** | Good |
| **nested, space reserved** | **Not affected** | Nothing to do | Good |
| nested, reserved, then reflinked once | Read-only again, like a normal image | Stays read-only until remounted | Good |
| ext4 image | Says 4.3 GB free, write errors, Postgres stops | Writable | Good |

No confirmed commit was lost in any case. The danger is an image that promises space it does not have.
Two rules follow: **reserve the image's space** (`fallocate`, and mount with `nodiscard` so that btrfs
does not give it back), and **never reflink that image**, because sharing cancels the reservation.

## Getting space back

Normal image, `discard=async`:

| Step | Used on XFS | Used inside |
|---|---:|---:|
| 1.5 GB written, then a branch with 500 MB more | 2,005 MB | 2,010 MB |
| Branch deleted, 10 s later | 2,005 MB | 1,509 MB |
| 60 s later | 1,505 MB | 1,509 MB |
| After `fstrim` | 1,499 MB | 1,509 MB |
| Image reflinked, then everything deleted in the original | 1,499 MB | 6 MB |
| The image copy deleted | 0 MB | 6 MB |

So "how full" depends on whom you ask. With a reserved image there is one honest answer: the image's size
outside, btrfs's own numbers inside.

**Quotas.** A 200 MB file plus three reflinks of it: an XFS project quota counts 800 MB. A btrfs subvolume
with 200 MB and a branch that added 50 MB: simple quotas count 200 and 50.

## Nomad volume plugin

[`spike/stellar-volume`](spike/stellar-volume) is a 25-line prototype for Nomad 2.1.1's host volume plugins.

| Step | Result |
|---|---|
| Nomad finds the plugin | Yes |
| Create a volume, run a job that writes to it | Works |
| Create a second volume as a branch of the first, run a job that reads and changes it | Works. The first still says `from-main`, the branch says `changed` |
| Ask for a branch of `../../etc` | Refused by the plugin's own check |
| Delete the branch | The subvolume is gone |
| Run a job as root | Refused by Nomad unless allowed |
| Memory used by Nomad on one idle machine | 94 MB |

`nomad volume create` took 5 to 8 seconds for a snapshot that takes milliseconds. That is fine for a
service and one more reason not to route agent workspaces through Nomad.

## Dumbpipe

Release 0.40.4, forwarding to SSH:

| Test | Result |
|---|---|
| Same key, two starts | Same address |
| No key given | Makes a new one each time and prints it to the log ([source](https://github.com/n0-computer/dumbpipe/blob/main/src/main.rs)) |
| A caller nobody approved, with a new key and the address | **Gets through to SSH's greeting** |
| Choosing a relay | No option for it |

## Comparison

| | XFS + reserved btrfs image | btrfs only | ZFS | LVM thin |
|---|---|---|---|---|
| Tree branch | 8 ms | 5 ms | 34 ms | 240 ms |
| Database branch | Needs backup mode | Snapshot | Snapshot | Snapshot (not tested under load) |
| Database speed, before / with a branch | 1,123 / 911 | 707 / 727 | 914 / 963 | 1,061 / 756 |
| Full disk | Fine with the two rules | Recovers alone | Recovers alone | Free space is wrong |
| Branching slows down over time | Database: yes, pieces. Trees: no | No | Not measured | Not measured |
| Part of the kernel | Yes | Yes | No. Version 2.4.5 (3 Dec 2026) supports up to 7.3; 7.4 came out on 20 Dec | Yes |
| Filesystems to look after | 2 | 1 | 1 | 1 per branch |

**Recommendation: XFS plus one reserved btrfs image**, as you proposed, with databases outside the image.
It gives the fastest databases and nearly free tree branches, from parts that ship with every kernel.

**The honest counter-argument is ZFS.** It passed everything with fewer rules to remember. What speaks
against it is that it is not in the kernel. The plan sets a test for phase 1 that would make us switch.

## Not measured

A real SSD; databases larger than about 1 GB; many branches running at once; btrfs balance and months of
use; power cuts of the whole machine (a branch from a live image comes close, but is not the same);
sending branches between machines; Docker inside an environment on btrfs.

## Mistakes made on the way

Kept because they explain the raw files:

- An early clean-up pattern also unmounted `/sys`. The VM was restarted and those runs were thrown away.
- Two batches once ran at the same time on the same disk. Those results were thrown away, and the script
  now takes a lock.
- `initdb` first ran without a final sync, so image branches rightly missed a config file. Fixed before
  the counted runs.

## Run it again

```sh
spike/up.sh <public key file>    # on a Proxmox host with 14 GB of free memory: makes the VM
spike/vm.sh -c spike/*.py spike/*.sh spike/stellar-volume   # from your machine: copies the scripts
spike/vm.sh 'cd /root; bash prep.sh; setsid nohup bash all.sh &'    # about 90 minutes
spike/down.sh                    # on the Proxmox host: removes everything
```

`spike.py` wipes `/dev/vdb` and refuses to run unless the machine is called `spike`.
