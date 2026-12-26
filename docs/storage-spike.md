# Storage spike

Measured on 26 Dec 2026 to decide how StellarOS stores and branches things. Scripts and raw output are in
[`spike/`](spike/). Conclusions feed the [plan](plan.md).

## Answers

| Question from the brief | Answer |
|---|---|
| Reflink the btrfs image, snapshot inside it, or both? | **Snapshot inside** for repos, files and environments. **Neither** for databases: they sit directly on XFS, and a stopped copy is reflinked file by file. Reflinking a whole image is only for moving a project |
| Can an image and its copy, with the same btrfs ID, be mounted together? | **Yes** on kernel 7.0. 13 at once worked. Limits [below](#same-id-twice) |
| What makes a branch of a busy image right? | An inner snapshot, or a reflink of the whole image (it copies one file in one step). Both 24 of 24. No freeze needed. **Copying a database folder file by file is not safe** |
| Postgres under load? | Branches: right with backup mode or a real snapshot. Speed: directly on XFS was fastest until the data was shared with a branch; then ZFS was level or slightly ahead. Inside the btrfs image Postgres did less than half the work per second and wrote 3.6 times as much |
| Fragmentation? | Real. On XFS, copying a file in 164,000 pieces takes 9 s and blocks its writers for all of it. A btrfs snapshot takes 0.05 s however broken the file is |
| Space accounting? | btrfs simple quotas count what a branch adds. XFS quotas count shared data in full |
| What does "disk full" do? | Plain XFS, btrfs and ZFS stay mounted and are writable once space is freed. Postgres was restarted by the test. **A normal image goes read-only**, and so does a reserved image that was ever reflinked |
| How does space come back? | By itself within a minute, or at once with `fstrim`. A reserved image keeps its space on purpose |
| Which one? | **XFS for databases, btrfs next to it for trees**, provisionally. The numbers do not rule out ZFS |
| Inside XFS or next to it? | **Next to it.** About equal for most file work, but small safe writes are 1.6 times as fast, and a disk clean-up cannot break it. [Numbers](#next-to-xfs-or-inside-it) |

## How it was measured

- A throwaway VM on `pve-tc02`: Ubuntu 26.04.1, kernel 7.0.0-48, 2 CPUs, 4 GB RAM, PostgreSQL 18.7,
  ZFS 2.4.1. Nothing was written to Terminus's disks or to any cluster storage except one downloaded
  Ubuntu image, removed afterwards.
- **The 7 GB test disk was a file in memory, slowed to 15,000 operations and 400 MB per second**, like a
  middling SSD. For the speed test each flush also cost 1 ms. Compare the rows with each other. Do not
  read them as what a real PC will do.
- MB, GB and KB here count in steps of 1,024.
- The host was running other work, so small differences mean nothing.
- "Commit" times come from a client that writes 1, 2, 3… and remembers the last number Postgres confirmed.
- A database branch is **good** only if it starts, has every confirmed commit from before the branch, its
  account totals agree, and Postgres's own checker (`pg_amcheck`, with every index compared to its table)
  finds nothing. What this check cannot see is [below](#what-the-tests-do-not-prove).

Names used below: *nested* = btrfs in a file on XFS. *ext4 image* = the same with ext4.

## Branching a repo-sized tree

60,000 small files plus 200 MB of large ones. That takes 713 MB on XFS and btrfs, 767 on ext4 and 1,102 on
ZFS as set up here. Middle of five branches, or of three for the whole image.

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
twice: once normal, once **hostile**, with checkpoints only 20 ms apart, so that data files change constantly.

| Method | Good, normal | Good, hostile | Branch time (normal / hostile) | Longest commit during a branch (normal / hostile) | Usual commit (normal / hostile) |
|---|---:|---:|---:|---:|---:|
| XFS, plain copy of the folder | 12 of 12 | **6 of 12** | 0.26 / 0.79 s | 0.03 / 0.02 s | 1.4 / 1.4 ms |
| **XFS, backup mode + reflink** | 12 of 12 | **12 of 12** | 0.42 / 1.17 s | 0.02 / 0.05 s | 1.6 / 1.5 ms |
| btrfs snapshot | 12 of 12 | 12 of 12 | 0.05 / 0.06 s | 0.02 / 0.05 s | 3.2 / 4.4 ms |
| nested, snapshot inside | 12 of 12 | 12 of 12 | 0.03 / 0.05 s | 0.03 / 0.06 s | 5.0 / 7.2 ms |
| nested, reflink the live image | 12 of 12 | 12 of 12 | 0.54 / 0.95 s | **1.6 / 2.0 s** | 7.5 / 11.4 ms |
| nested, freeze + reflink + thaw | 12 of 12 | 12 of 12 | 0.31 / 0.74 s | 0.9 / 1.9 s | 7.0 / 11.1 ms |
| ext4 image, reflink the live image | 12 of 12 | 12 of 12 | 0.29 / 1.14 s | 0.2 / 1.0 s | 2.0 / 3.0 ms |
| ZFS snapshot + clone | 12 of 12 | 12 of 12 | 0.08 / 0.11 s | 0.04 / 0.03 s | 1.8 / 2.2 ms |

**The first row is the most important result.** The six bad branches had totals that did not add up,
index entries that were missing, or did not start at all. In the normal test the same method looked
perfect. The plain copy was included on purpose, to prove that the check can fail.

Why the others are safe: a snapshot, or a reflink of one single image file, catches one instant, and
Postgres recovers from that as from a power cut. A folder copy catches each file at a different time, and
only [backup mode](https://www.postgresql.org/docs/18/continuous-archiving.html) tells Postgres how to
repair that. Twelve good runs do not prove a method correct; here they agree with the documented rules.

**The backup-mode copy here is a test script, not a design to build on.** It hides copy errors, does not
guarantee that every needed log file is still there, and ignores tablespaces. The plan uses Postgres's own
[`pg_basebackup`](https://www.postgresql.org/docs/18/app-pgbasebackup.html), which handles these.

**Postgres 18 can also clone a database inside one server** (`file_copy_method = clone`): 605 MB in 0.14 s
with no extra space, against 2.9 s and 578 MB the normal way. But nobody may be connected to the source,
and the copy lives in the same server, so it is a trick for test data, not a wall between agents.

## Speed with copy-on-write underneath

`pgbench`, database of roughly 900 MB (scale 60, size not logged), four clients, 30 seconds, three rounds in random order. Middle value. Each
flush costs 1 ms. "After" means while one branch exists, so changed data must go to a new place.

| | Transactions/s before (lowest to highest) | after | KB written per transaction before | after | Flushes per transaction before | after |
|---|---:|---:|---:|---:|---:|---:|
| **XFS** | **1,123** (1,115 to 1,140) | **911** (867 to 958) | 30 | 29 | 0.6 | 1.5 |
| ZFS (8 KB records, no compression) | 914 (836 to 929) | 963 (765 to 987) | 38 | 36 | 0.6 | 0.6 |
| ext4 image on XFS | 955 (942 to 980) | 746 (616 to 797) | 29 | 42 | 1.7 | 1.7 |
| btrfs, no copy-on-write (`chattr +C`) | 907 (876 to 962) | 801 (800 to 811) | 65 | 90 | 1.1 | 1.1 |
| btrfs | 707 (675 to 738) | 727 (693 to 782) | 114 | 119 | 1.1 | 1.1 |
| nested, no copy-on-write | 559 (517 to 567) | 512 (501 to 526) | 66 | 91 | 3.1 | 3.1 |
| **nested** | **472** (463 to 519) | **483** (476 to 484) | 109 | 117 | 3.1 | 3.1 |
| nested, plus a reflink of the whole image | | 406 (380 to 417) | | 130 | | 3.3 |
| LVM thin (second session; XFS in it: 1,106, then 931) | 1,061 (1,056 to 1,107) | 756 (754 to 765) | 31 | 78 | 0.6 | 0.9 |

- **Nesting costs twice:** btrfs writes its own trees with each commit, and each of its flushes becomes
  several. A database there runs at 42% of plain XFS.
- Turning copy-on-write off inside btrfs saves writes but little time when nested. It also turns off
  btrfs's checksums, and each snapshot turns copying back on for the next write.
- **XFS slowed by about a fifth once a branch shared its data**, and flushed more than twice as often.
  ZFS, btrfs and nested btrfs did not slow down. With a branch present, ZFS and XFS overlap.
- So the XFS lead holds only for a database whose files are **not** shared. The plan keeps live databases
  that way.
- The nested rows used a growing image, not a reserved one.

## Pieces

A 2 GB file. Between rounds, random 4 KB writes while the previous copies still exist, which breaks the
file into pieces. Then it is copied while something writes to it.

| Round | XFS: pieces | XFS: copy (longest write wait is about the same) | btrfs: pieces | btrfs snapshot | longest write wait | image on XFS: pieces | image copy (wait about the same) |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 2 | 0.005 s | 4 | 0.01 s | 0.005 s | 56 | 0.1 s |
| 1 | 47,455 | 2.3 s | 51,049 | 0.05 s | 0.03 s | 6,613 | 0.5 s |
| 2 | 92,774 | 6.1 s | 97,152 | 0.06 s | 0.04 s | 13,811 | 0.8 s |
| 3 | 131,450 | 7.8 s | 139,791 | 0.06 s | 0.05 s | 22,058 | 1.1 s |
| 4 | 164,052 | **8.7 s** | 178,894 | **0.05 s** | 0.07 s | 28,287 | 1.2 s |

Reading the broken file from start to end ran at 161 to 177 MB/s on all three. (The disk's limit is 400.)

On XFS the time grows with the number of pieces, about 0.05 ms each, and
**the file's writers wait for the whole copy**. Postgres splits its tables into files of at most 1 GB, which limits the wait per file. For
the image row the "file" is the whole image, so everything in it waits.

This is why the live database is never reflinked. It is copied in full into a stopped
[seed](plan.md#database-seeds), and only the seed is reflinked.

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
- One mount in an early trial failed with "File exists". Attempts to repeat it all worked: 24 mounts
  with the same ID, 12 with a fresh ID and one on a reused loop device. The tests now run `btrfs device scan --forget` between setups.
- The kernel logs "unable to release extent buffer" at unmount. It happened as often with one ordinary
  image as with two copies (50 and 40 lines, each in five rounds), so the shared ID is not the cause.
  `btrfs check` found no damage.

## Disk full

A database writes while another file fills the outermost layer. Then the test kills Postgres, frees the
space, and starts Postgres again. So it shows what a restart finds, not whether Postgres recovers alone.

| | While full | After space is freed | Data |
|---|---|---|---|
| XFS | Postgres answers questions, refuses writes | Writable, Postgres starts | Good |
| btrfs | Postgres stops | Writable, Postgres starts | Good |
| ZFS | Postgres stops | Writable, Postgres starts | Good |
| LVM thin | Volume says 5.5 GB free, pool is full. Postgres stops | Writable, Postgres starts | Good |
| **nested, normal image** | **btrfs says 4.2 GB free, then turns read-only** | **Stays read-only until remounted** | Good |
| **nested, space reserved** | **Not affected** | Nothing to do | Good |
| nested, reserved, then reflinked once | Read-only again, like a normal image | Stays read-only until remounted | Good |
| ext4 image | Says 4.3 GB free, write errors, Postgres stops | Writable | Good |

No commit that the counting client had seen confirmed was lost. "Writable" means that a new empty file could
be created and synced. The danger is an image that promises space it does not have.
Three rules follow:

1. **Reserve the image's space** with `fallocate`, and format with `mkfs.btrfs -K` so that formatting does
   not give it back.
2. **Block discard on the loop device itself** (`discard_max_bytes` set to 0). The mount option `nodiscard`
   alone is not enough: `fstrim`, which Ubuntu runs weekly, ignores it. **Tested:** one `fstrim` shrank the
   reserved image from 5,121 to 513 MB. With discard blocked, `fstrim` was refused and the image kept 5,121 MB.
3. **Never reflink that image**, because sharing cancels the reservation.

The block belongs to the loop device and not to the image, so it has to be set again at every start. A restart
was not tested.

## Next to XFS, or inside it

Work that agents do, on a 5 GB btrfs that is either a volume of its own or an image on XFS. Same slowed disk as
in the speed test, 1 ms per flush. Middle of three rounds, in random order.

| | Next to XFS | Inside, reserved | Inside, growing |
|---|---:|---:|---:|
| Branch a 30,000-file repo | 6.9 ms | 7.9 ms | 9.2 ms |
| `git status`, nothing cached | 0.48 s | 0.54 s | 0.53 s |
| Read every file, nothing cached | 5.0 s | 5.6 s | 5.8 s |
| Unpack 30,000 small files (a package install) | 2.9 s | 3.0 s | 3.5 s |
| Four agents do that at once | 9.2 s | 9.2 s | 12.6 s |
| Change 1,000 files and commit | 1.4 s | 1.3 s | 1.5 s |
| Delete 30,000 files | 1.7 s | 1.6 s | 1.5 s |
| **Small safe writes (SQLite, one after another)** | **539 per s** (469 to 572) | **327 per s** (317 to 328) | 268 per s (261 to 284) |
| Flushes sent to the disk in all | 1,044 | 3,123 | 3,487 |
| Written to the disk in all | 1,456 MB | 1,456 MB | 1,481 MB |

A reserved image costs little for file work, but small safe writes ran at 61% of the speed. The whole workload sent
about three times as many flushes to the disk. That fits, but flushes were not counted for the small writes alone,
so it is a likely cause and not a proven one.

**The other benchmark agrees.** A separate run on a real NVMe disk
(kernel 7.0.14, a 13,000-file, 2 GB repo, middle of five) had these numbers:

| | btrfs | btrfs on XFS | btrfs on ext4 | XFS reflink | ext4 full copy |
|---|---:|---:|---:|---:|---:|
| Make a branch | 23 ms | 32 ms | 96 ms | 1.06 s | 32.9 s |
| Change it (66 MB of writes) | 0.8 s | 2.7 s | 5.1 s | 1.4 s | 1.8 s |
| Delete it | 5 ms | 0.4 s | 5 ms | 0.6 s | 0.5 s |
| Space for five branches | about 0 | about 2 MB | about 2 MB | 49 MB | 10 GB |

Read it with two notes. The machine was serving other systems, so single values vary by up to five times (btrfs
on XFS: 0.9 to 4.7 s for the changes). And its "btrfs" was also an image, on the host's ext4, only one layer
less deep. So the direction is clear, the exact factor is not. Its images were growing ones.

**Conclusion: next to XFS** wherever we create the volumes. A reserved image is a good second choice on a machine
that already exists.

## Ubuntu environments

One Ubuntu 26.04 per agent: `systemd-nspawn`, started with its own systemd, own users (root inside is user
323813376 outside) and own network, from a btrfs snapshot of one base. 2 CPUs, 4 GB RAM.

| | |
|---|---|
| Base, built once | 574 MB with Git, Python and a C compiler |
| Snapshot of it | 14 ms |
| Start, until Ubuntu inside says it is ready | 0.67 to 0.91 s |
| Memory, ten idle | 21 MB each |
| Disk, ten running | 9 MB each |
| Processor, ten idle | 0.18% of one core for all ten |

The same files and programs, once run plainly on the host's kernel and once in the environment. Middle of five,
taken in turns:

| | Host | Environment | |
|---|---:|---:|---|
| Compile a 9,000-function C file | 47.1 s | 47.4 s | Same |
| Write 20,000 files | 2.11 s | 2.08 s | Same |
| Git: add, commit, status on 20,000 files | 0.56 s | 0.60 s | Within the spread |
| Start 3,000 programs | 3.49 s | 3.94 s | 13% slower: 0.15 ms per program |

Internet access and `apt install` worked. The two host folders we looked for were not there, only the environment's own
processes were listed, and three tries to change a kernel setting were refused.

**Docker inside an environment works, after one addition.** As delivered, it installed and started but could not
start a container ("error mounting sysfs"): the kernel allows that only where an uncovered `/proc` and `/sys`
exist, and nspawn covers parts of both. [`ownproc.py`](spike/ownproc.py) gives the environment a second pair of
its **own**, the way Incus does. After that, running a container, its internet access and building an image worked,
with no extra permissions. Through the new pair, 10 processes were visible (206 on the host), and all four tries
to change a host setting and one to make it writable were refused. These are five chosen tries, not proof that the
wall holds. Not everything in `/sys` belongs to one container, so an agent can read more about the host's kernel.
The plan treats this as experimental until somebody has tried to break it. Binding the host's own `/proc` in, a common tip on the web, would show it the whole host.

Not tested: browsers with their sandbox, graphics cards, speed of the network, and whether a determined attacker
gets out. The agent program itself is not in these numbers.

## Glass walls

Can agents see each other's work live without being able to change it? Three ordinary environments and one sensitive
one, all with root inside. Each has its own workspace writable, and the folder with all ordinary workspaces
read-only. 20 checks, [raw output](spike/out/glass.log): 19 came out as wanted, one did not. (The log has one more
line, which only counts the processes A sees: 11. It checks nothing.)

| What agent A tried | Result |
|---|---|
| Read B's uncommitted file, then B's next change | Works, the new text is there at once |
| See the workspace of an agent that started later | Works, nothing to set up |
| Change, create, delete or `chmod` something in B's workspace | Refused |
| Make the view writable, directly or in a new namespace | Refused |
| Read B's `0600` file or `0700` folder | Refused |
| Find B's login, which is in B's home folder | Not in the view |
| Find the sensitive workspace | Not in the view |
| Run `git status` in B's repo | Git refuses: "dubious ownership" |
| Connect to a socket in B's workspace, mode `0755` | Refused |
| **The same, mode `0666`** | **Works. This is a gap:** read-only does not cover sockets |

**Seeing what B changed.** [`peer-diff.sh`](spike/peer-diff.sh) is a sketch of `stellaros diff`. It runs as the viewer and
uses B's files and history, but not B's Git settings. Its self-check builds a repo whose settings start a program in
seven ways. Plain `git status` there springs a trap. The sketch springs none, shows the changed and the new file,
skips a file without read rights, and leaves the repo as it was ([output](spike/out/peer-diff.log)). This ran on one
machine under one user, not between two environments, and has no limits on time or size yet.

Not tested: `who` and `logs`, which do not exist yet, blanking of logins, and pipes.

## Getting space back

Normal image, `discard=async`:

| Step | Used on XFS | Used inside |
|---|---:|---:|
| 1.5 GB written, then a branch with 500 MB more | 2,005 MB | 2,010 MB |
| Branch deleted, 10 s later | 2,005 MB | 1,509 MB |
| 60 s later | 1,505 MB | 1,509 MB |
| After `fstrim` | 1,499 MB | 1,509 MB |
| Image reflinked, then everything deleted in the original | 1,499 MB | 6 MB |
| The image copy deleted | about 0 MB | 6 MB |

So "how full" depends on whom you ask. With a reserved image there is one honest answer: the image's size
outside, btrfs's own numbers inside.

**Quotas.** A 200 MB file plus three reflinks of it: an XFS project quota counts 800 MB. A btrfs subvolume
with 200 MB and a branch that added 50 MB: simple quotas count 200 and 50.

## Nomad volume plugin

[`spike/stellar-volume`](spike/stellar-volume) is a 21-line prototype for Nomad 2.1.1's host volume plugins.

| Step | Result |
|---|---|
| Nomad finds the plugin | Yes |
| Create a volume, run a job that writes to it | Works |
| Create a second volume as a branch of the first, run a job that reads and changes it | Works. The first still says `from-main`, the branch says `changed` |
| Ask for a branch of `../../etc` | Refused by the plugin's own check |
| Delete the branch | The subvolume is gone |
| Memory used by Nomad on one idle machine | 94 MB |

`nomad volume create` took 5 to 8 seconds for a snapshot that takes milliseconds. That is fine for a
service and one more reason not to route agent workspaces through Nomad.

## Dumbpipe

Release 0.40.4, forwarding to SSH:

| Test | Result |
|---|---|
| Same key, two starts | The first 40 characters of both addresses match, which is the machine's identity. The rest can change with the network |
| No key given | Makes a new one each time and prints it to the log ([source](https://github.com/n0-computer/dumbpipe/blob/main/src/main.rs)) |
| A caller nobody approved, with a new key and the address | **Gets through to SSH's greeting** |
| Choosing a relay | No option for it |

Both ends ran in the same VM, so this says nothing about crossing real networks or relays.

## Comparison

| | XFS + btrfs next to it | btrfs only | ZFS | LVM thin |
|---|---|---|---|---|
| Tree branch | 5 ms | 5 ms | 34 ms | 240 ms |
| Copy of a live database | Needs backup mode | Snapshot | Snapshot | Snapshot (not tested under load) |
| Database speed, before / with a branch | 1,123 / 911 | 707 / 727 | 914 / 963 | 1,061 / 756 |
| Full disk | Writable once space is freed. An image instead of a volume: fine with the three rules | Writable once space is freed | Writable once space is freed | Free space is wrong |
| Branching slows down over time | Database: yes, pieces. Trees: no | No | Not measured | Not measured |
| Part of the kernel | Yes | Yes | No. Version 2.4.5 (3 Dec 2026) supports up to 7.3; 7.4 came out on 20 Dec | Yes |
| Filesystems to look after | 2 | 1 | 1 | 1 per branch |

**Recommendation: XFS and btrfs next to each other**, databases on XFS and trees on btrfs. It gives nearly free
tree branches and the fastest unshared databases, from parts that ship with every kernel. **This is a preference
that the data allows, not a win that the data proves.**

**ZFS passed everything with fewer rules to remember**, and is level on speed once data is shared. What
speaks against it is that it is not in the kernel. With Ubuntu as the host that weighs less, because Ubuntu
ships a ZFS that fits its kernel. Phase 1 repeats the comparison on a real disk, with old
and full filesystems and several branches at once, before we commit.

## What the tests do not prove

- Only the counting client's commits are checked one by one. For the four `pgbench` clients, equal totals
  would not show a whole transaction that is missing.
- `pg_amcheck` looked at one database and skips kinds of index that it does not know.
- "Longest commit" was read 0.3 s after the branch. A commit that was still waiting then is not counted, so
  a wait can be longer than the table says.
- The scripts did not stop if a client died. The commit counts in the raw files belong to the counting client.
  **That the four `pgbench` clients wrote all the time was not recorded.**
- For images, a failed filesystem check was reported but did not lower the "good" count. None failed. The
  script now counts it.
- In the comparison of btrfs next to and inside XFS, some steps report only whether the last command worked, and
  a failure in one of the four parallel agents would not have stopped the test. All runs of one kind wrote the same
  amount to the disk within 1%, so a missing step is unlikely.
- The plain copy failing shows that the check can catch mixed-up files. There is no such proof for missing
  log files or a single bad index.

## Not measured

A real SSD; databases larger than about 1 GB; many branches running at once; btrfs balance and months of
use; power cuts of the whole machine (a branch from a live image comes close, but is not the same);
sending branches between machines.

## Mistakes made on the way

Kept because they explain the raw files:

- An early clean-up pattern also unmounted `/sys`. The VM was restarted and those runs were thrown away.
- Two batches once ran at the same time on the same disk. Those results were thrown away, and the script
  now takes a lock.
- The Docker test: its Postgres step used a container name that Docker does not allow, and its last variant (`d3`)
  met a leftover from an earlier try. Neither says anything about Docker. The script is fixed; the log is as it was.
- `initdb` first ran without a final sync, so image branches rightly missed a config file. Fixed before
  the counted runs.

## Run it again

```sh
spike/up.sh <public key file>    # on a Proxmox host with 14 GB of free memory: makes the VM
spike/vm.sh -c spike/*.py spike/*.sh spike/stellar-volume   # from your machine: copies the scripts
spike/vm.sh 'cd /root; bash prep.sh; setsid nohup bash all.sh &'    # about 2.5 hours
spike/down.sh                    # on the Proxmox host: removes everything
```

`spike.py` wipes `/dev/vdb`. It refuses to load unless the machine is called `spike`, has the marker file
that `up.sh` creates, and has a `/dev/vdb` of exactly 7 GB. This check was made stricter after the runs.
