# StellarOS

An agent-first OS, native to [Stellarc](https://github.com/NevrLabs/stellarc). The [plan](docs/plan.md) has the whole
picture. What exists so far is its first piece: **`stelos`**.

## stelos

Gives every agent its own copy of a repo, dependencies installed, and its own copy of the database. A copy takes
a fraction of a second and no extra space until it changes. `stelos doctor` checks a machine and sets it up for this.

One program, no service in the background. It is also a Rust library: `stelos::Stelos` does everything the commands do.
The Stellarc daemon (`apps/stellarc-node`) calls the program and reads its JSON.

```bash
sudo stelos doctor --fix --size 50    # GB for repos and their copies; without --fix it only looks
$EDITOR /var/lib/stelos/projects/shop.toml
stelos refresh shop                   # prepare it: slow, and again whenever copies should be newer
stelos ensure shop my-task            # {"path": "...", "env": {"DATABASE_URL": "..."}, ...}
stelos discard my-task                # to the trash, for 14 days
```

`ensure` again with the same name gives the same workspace, from the trash too. `stelos --help` lists the rest.

```toml
# /var/lib/stelos/projects/shop.toml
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

### Good to know

- **There is no wall between agents yet.** They run as one user and can reach each other's copies and whatever that
  user can. Use it for agents you trust as much as yourself.
- **A copied database cannot reach the network**, so it cannot send, replicate or archive anything. An app that you
  connect to it still can.
- **Not in here yet:** bringing changes back. Code goes back with `git push` as always. Database changes go back as a
  migration in that code.
- **Done with a project?** Delete its `.toml`; the next sweep removes its prepared copies.
- **Do your own backups.** The trash protects from mistakes, not from a broken disk.
- **It counts as unused** when no process has its working folder in there. After an hour its database server stops,
  after a day it goes to the trash, both when `stelos sweep` runs. The Stellarc daemon runs it every hour.

### Tests

`tests/e2e.py` and `tests/stress.py` run against real btrfs, XFS and Postgres, and only on a throwaway machine.
