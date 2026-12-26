# StellarOS: first task

## What the owner asked for (25 Dec 2026)

> agent first OS, similar to t3os. we call it StellarOS. its first task is to study t3os and what
> it does, and to plan a better one called StellarOS which implement managed resources approach.
> it's made to be Stellarc native. allowing managed resources (repos, board, docs, database, etc)
> with branching/CoW using XFS and nested btrfs.

Added by the owner on 26 Dec 2026:

> also, we want it to come with Nix and Nomad so it can manage deployments and other stuff.
> for connectivity, it'll have option of netbird or tailscale. with iroh dumbpipe comes by
> default too, so connection is ensured.

> I dont want agent to be invisible of what other agents are doing. single machine coexistence make it
> possibel for agents to see what other agents are working on

(Agreed answer: "glass walls", see `plan.md`.)

Research and plan only. No installer, no product code yet.

## Deliverables, in `docs/`

1. `t3os-study.md`: what t3os actually does, read from its source (not from articles): install,
   storage, per-session screens, agent setup, security model, updates, and what it leaves out.
   Say what to copy, what to reject, and why.
2. `plan.md`: StellarOS. Managed resources as the core model; how each kind (repo, board, docs,
   database, others) is declared, branched, merged or discarded, and garbage-collected; how
   Stellarc drives it; storage layout; isolation and security; Mermaid diagrams, a data-flow
   diagram with controls, and one glossary. Phased, with the smallest useful first slice.
3. `storage-spike.md`: the measurements the XFS + nested btrfs decision needs (below).

## Starting points

- t3os: https://github.com/pingdotgg/t3os (`docs/why.md`), https://t3os.dev. Alpha.
  Ubuntu Server autoinstall plus scripts; XFS with reflink on `/home`; one X11 screen per agent
  thread; no snapshots or rollback; no per-agent sandbox; disk not encrypted.
- An earlier thread today, "Agent machine config choices", covered X11 vs Wayland and XFS vs btrfs.
  Its point: btrfs copies on every write, XFS reflink only on explicit copies.
- Stellarc: the `stellarc-architecture` skill and the repo. Core is Auth, Agent Harness,
  MachineGW, ToolGW, ModelGW.
- Related NevrLabs work to reuse before inventing: `castellan` (machines, deduplicated snapshots),
  `arclet` (agent runtime), `strata` (docs); Kaneo for the board.

## Storage questions to answer with evidence, not opinion

- How a branch is made: reflink copy of a btrfs image file on XFS, btrfs subvolume snapshot
  inside it, or both, and which resource uses which.
- A reflinked image keeps the same btrfs filesystem UUID. Can original and copy be mounted at once
  on the target kernel?
- Branching a mounted, busy image: what makes it consistent (freeze, inner snapshot, stop)?
- Database branching: Postgres under load, data and WAL consistency, write cost under two CoW layers.
- Fragmentation, space accounting, what "disk full" does at each layer, and how space comes back.
- Compare against plain XFS reflink, btrfs alone, ZFS and LVM thin. Recommend one.

Run filesystem experiments on a disposable VM or the builder, never on Terminus's own disks.

## Rules

- Rust preferred; native binaries with systemd.
- Owner decisions go through the native question prompt; write them into the plan once answered.
- UI: mockup first. Plain English.
- Before calling the plan done, have a reviewer from a different model family attack it.
