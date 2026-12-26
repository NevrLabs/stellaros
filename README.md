# StellarOS

An agent-first OS, native to [Stellarc](https://github.com/NevrLabs/stellarc). The [plan](docs/plan.md) has the whole
picture. What exists so far is its first piece, the program `stellaros`.

It gives every agent its own copy of a repo, dependencies installed, and its own copy of the database. Copies share all
unchanged data, and making one took under half a second in our test machine. `stellaros doctor` checks a machine and
sets it up for this.

One program, no service in the background. It is also a Rust library: `stellaros::Stellaros` does everything the commands do.
The Stellarc daemon (`apps/stellarc-node`) calls the program and reads its JSON.

```bash
sudo stellaros doctor --fix --size 50    # GB for repos and their copies; without --fix it only looks
$EDITOR /var/lib/stellaros/projects/shop.toml
stellaros refresh shop                   # prepare it: slow, and again whenever copies should be newer
stellaros ensure shop my-task            # {"path": "...", "env": {"DATABASE_URL": "..."}, ...}
stellaros discard my-task                # to the trash, for 14 days
```

`ensure` again with the same name gives the same workspace, from the trash too. `stellaros --help` lists the rest.

```toml
# /var/lib/stellaros/projects/shop.toml
repo = "git@github.com:acme/shop.git"
ref = "main"                          # default
setup = "bun install"                 # optional, run once per refresh, not per copy

[database]                            # optional
version = 18                          # the same major version as the live one
source = "host=db.example user=replicator dbname=postgres"   # password: ~/.pgpass
name = "shop"
mask = "psql -v ON_ERROR_STOP=1 -f /etc/shop/mask.sql"       # optional, before any agent sees the data
```

The live database is only read. `source` needs a role with `REPLICATION`.

## Good to know

- **There is no wall between agents yet.** They run as one user and can reach each other's copies and whatever that
  user can. Use it for agents you trust as much as yourself.
- **A copied database has no network**, and its settings are replaced: it cannot replicate, archive or call out by
  itself. It is not locked in: it runs as your user and sees your files. An app that you connect to it can still send
  a real email.
- **A mask is as good as you write it.** Its result goes into new files, so nothing of the original stays behind, but
  nobody checks whether you forgot a column. Change the settings and new workspaces wait for the next `refresh`.
  Change only the script behind them, and you must run `refresh` yourself.
- **`doctor --fix` lets `stellaros` cut programs off from the network**, which Ubuntu reserves for chosen programs. Every
  user of the machine can then do that through `stellaros`.
- **Do not copy `trees.btrfs`** next to itself: `cp` shares the space, and it is no longer
  reserved. Root's `doctor` notices.
- **Not in here yet:** bringing changes back. Code goes back with `git push` as always. Database changes go back as a
  migration in that code.
- **Done with a project?** Delete its `.toml`; the next sweep removes its prepared copies.
- **Do your own backups.** The trash protects from mistakes, not from a broken disk.
- **It counts as unused** when nothing that the agent started is still running, and nobody has a shell in there. A dev
  server that an agent leaves behind keeps its copy, until a new attempt (`ensure --attempt N`) ends it. Unused for an hour: its database
  server stops. For a day: it goes to the trash. `stellaros sweep` does both; the Stellarc daemon runs it every hour.

## Tests

`tests/e2e.py`, `stress.py` and `reset.py` run against real btrfs, XFS and Postgres, and only on a throwaway machine.
