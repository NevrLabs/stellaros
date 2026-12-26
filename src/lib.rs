//! Gives every agent run its own copy of a repo and its database.
//!
//! No service, and root only for [`doctor::fix`]: a program calls this library, or runs the `stelos` binary and reads JSON.
//! State is one small file per workspace. It says where the workspace *should* be; [`Stelos::settle`] makes the
//! disk match. Every change is "write the state, then settle", so a crash at any point is finished by the next call.

pub mod doctor;
mod pg;
pub use pg::can_isolate;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_ROOT: &str = "/var/lib/stelos";
const HOUR: u64 = 3600;
const IDLE_LIMIT: u64 = 24 * HOUR;
const TRASH_LIMIT: u64 = 14 * 24 * HOUR;
/// One sweep never counts more than this, so a clock that jumps ahead cannot empty the trash.
const MAX_STEP: u64 = 24 * HOUR;
/// Below this share of free space no new workspace is made.
const MIN_FREE: f64 = 0.20;

#[derive(Debug)]
pub struct Error(pub String);
pub type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error(e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error(e.to_string())
    }
}

pub(crate) fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(Error(m.into()))
}

/// Runs a program to its end. Its error output becomes our error.
pub(crate) fn run(cmd: &mut Command) -> Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| Error(format!("cannot run {name}: {e}")))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = text.trim().lines().rev().take(6).collect();
    err(format!("{name} failed ({}): {}", out.status, tail.into_iter().rev().collect::<Vec<_>>().join(" / ")))
}

/// What a person sets up per project, in `<root>/projects/<name>.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// Anything `git clone` takes.
    pub repo: String,
    #[serde(rename = "ref", default = "main_ref")]
    pub git_ref: String,
    /// Run in the fresh checkout, for example `bun install`.
    pub setup: Option<String>,
    pub database: Option<Database>,
}
fn main_ref() -> String {
    "main".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    pub version: u32,
    /// libpq connection string of the live database. Keep the password in `~/.pgpass`.
    pub source: String,
    /// The database inside that server which agents use.
    pub name: String,
    #[serde(default = "postgres_user")]
    pub superuser: String,
    /// Run on the copy before any agent sees it, with PGHOST, PGUSER and PGDATABASE set and without network.
    pub mask: Option<String>,
}
fn postgres_user() -> String {
    "postgres".into()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Creating,
    Active,
    Trash,
    Deleting,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Workspace {
    pub id: String,
    /// The caller's name for the run. Asking again with the same one returns the same workspace.
    pub run: String,
    pub project: String,
    pub status: Status,
    pub created: u64,
    /// Seconds without use while active, seconds in the trash after that.
    pub idle: u64,
    pub keep: bool,
    pub database: bool,
    /// The run whose files this one started from, if any.
    pub from: Option<String>,
}

/// What the caller hands to the agent.
#[derive(Serialize, Debug)]
pub struct Ready {
    pub id: String,
    pub path: PathBuf,
    pub env: BTreeMap<String, String>,
    pub created: bool,
}

#[derive(Serialize)]
pub struct Overview {
    pub workspaces: Vec<Workspace>,
    /// Folders nobody has a record of. Reported, never deleted.
    pub unknown: Vec<PathBuf>,
    /// Clean-ups that did not work. They are tried again at every call.
    pub problems: Vec<String>,
    pub free_percent: BTreeMap<PathBuf, u32>,
}

/// The current prepared copies of a project.
#[derive(Serialize, Deserialize, Default)]
struct Current {
    repo: Option<String>,
    database: Option<String>,
}

/// Written before a prepared copy is made, so a half-made one is known to be ours.
#[derive(Serialize, Deserialize)]
struct Prepared {
    id: String,
    project: String,
}

pub struct Stelos {
    root: PathBuf,
}

impl Stelos {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let s = Stelos { root: root.into() };
        // Postgres refuses to run as root, and nothing here needs it.
        if unsafe { libc::geteuid() } == 0 {
            return err("run this as the user the agents run as, not as root");
        }
        if fs_type(&s.trees())? != "btrfs" {
            return err(format!("{} is not on btrfs. Run: stelos doctor", s.trees().display()));
        }
        for d in ["state", "projects", "sock", "trees/agents", "trees/trash", "trees/bases", "db/run", "db/trash", "db/seeds"] {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(s.root.join(d))?;
        }
        Ok(s)
    }

    fn trees(&self) -> PathBuf {
        self.root.join("trees")
    }
    fn tree(&self, id: &str, trash: bool) -> PathBuf {
        self.root.join(if trash { "trees/trash" } else { "trees/agents" }).join(id)
    }
    fn db(&self, id: &str, trash: bool) -> PathBuf {
        self.root.join(if trash { "db/trash" } else { "db/run" }).join(id)
    }
    fn base(&self, id: &str) -> PathBuf {
        self.root.join("trees/bases").join(id)
    }
    fn seed(&self, id: &str) -> PathBuf {
        self.root.join("db/seeds").join(id)
    }
    fn sock(&self, id: &str) -> PathBuf {
        self.root.join("sock").join(id)
    }
    fn state(&self, name: &str) -> PathBuf {
        self.root.join("state").join(format!("{name}.json"))
    }

    /// ponytail: one lock for the whole machine. Snapshots take milliseconds; use one per workspace if that hurts.
    fn lock(&self, name: &str) -> Result<File> {
        let f = File::create(self.root.join("state").join(format!("{name}.lock")))?;
        f.lock()?;
        Ok(f)
    }

    pub fn project(&self, name: &str) -> Result<Project> {
        if name.is_empty() || name.len() > 40 || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return err("a project name has only a-z, 0-9 and -");
        }
        let p = self.root.join("projects").join(format!("{name}.toml"));
        let text = fs::read_to_string(&p).map_err(|e| Error(format!("{}: {e}", p.display())))?;
        toml::from_str(&text).map_err(|e| Error(format!("{}: {}", p.display(), e.message())))
    }

    fn workspaces(&self) -> Result<Vec<Workspace>> {
        let mut v: Vec<Workspace> = self.records("ws-")?;
        v.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        Ok(v)
    }
    fn records<T: for<'a> Deserialize<'a>>(&self, prefix: &str) -> Result<Vec<T>> {
        let mut v = vec![];
        for e in fs::read_dir(self.root.join("state"))? {
            let p = e?.path();
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if name.starts_with(prefix) && name.ends_with(".json") {
                v.push(read(&p)?);
            }
        }
        Ok(v)
    }
    fn save(&self, w: &Workspace) -> Result<()> {
        write(&self.state(&format!("ws-{}", w.id)), w)
    }
    fn find(&self, run: &str) -> Result<Workspace> {
        match self.workspaces()?.into_iter().find(|w| w.run == run || w.id == run) {
            Some(w) => Ok(w),
            None => err(format!("no workspace for {run:?}")),
        }
    }

    /// Returns the workspace of this run, making it if needed. Safe to repeat.
    /// `from` is an earlier, finished run whose files and data to start from (its database server is stopped for the copy).
    /// If it is gone, the project's prepared copy is used.
    pub fn ensure(&self, project: &str, run_name: &str, from: Option<&str>) -> Result<Ready> {
        if run_name.is_empty() || run_name.len() > 300 || run_name.chars().any(char::is_control) {
            return err("a run needs a name of 1 to 300 plain characters");
        }
        let p = self.project(project)?;
        let _lock = self.lock("all")?;
        self.settle_all()?;
        let found = self.workspaces()?.into_iter().find(|w| w.run == run_name);
        let created = found.is_none();
        let w = match found {
            Some(w) if w.project != project => return err(format!("{run_name:?} belongs to project {}", w.project)),
            Some(mut w) => {
                // Asked for again after a long pause: back from the trash, with everything in it.
                if w.status == Status::Trash {
                    w.status = Status::Active;
                    self.save(&w)?;
                    self.settle(&w)?;
                }
                if !self.tree(&w.id, false).is_dir() {
                    return err(format!("the files of {} are gone from {}", w.id, self.tree(&w.id, false).display()));
                }
                w.idle = 0;
                self.save(&w)?;
                w
            }
            None => self.create(project, run_name, &p, from)?,
        };
        let mut env = BTreeMap::from([("STELOS_WORKSPACE".into(), w.id.clone())]);
        if let (true, Some(d)) = (w.database, &p.database) {
            let sock = self.sock(&w.id);
            pg::start(d, &self.db(&w.id, false), &sock)?;
            env.insert("DATABASE_URL".into(), format!("postgresql://{}@/{}?host={}", d.superuser, d.name, sock.display()));
        }
        Ok(Ready { path: self.tree(&w.id, false), id: w.id, env, created })
    }

    fn create(&self, project: &str, run_name: &str, p: &Project, from: Option<&str>) -> Result<Workspace> {
        for d in ["trees", "db"] {
            let free = free(&self.root.join(d))?;
            if free < MIN_FREE {
                let trash = self.workspaces()?.iter().filter(|w| w.status == Status::Trash).count();
                return err(format!(
                    "only {:.0}% free in {}, so no new workspace. {trash} in the trash: see `stelos list`, then `stelos delete <id>`",
                    free * 100.0,
                    self.root.join(d).display()
                ));
            }
        }
        let current: Current = read_or_default(&self.state(&format!("project-{project}")))?;
        let old = from.and_then(|f| self.find(f).ok()).filter(|w| w.project == project);
        let (tree, data) = match &old {
            Some(o) => {
                let trash = o.status == Status::Trash;
                (self.tree(&o.id, trash), o.database.then(|| self.db(&o.id, trash)))
            }
            None => match (&current.repo, &current.database) {
                (None, _) => return err(format!("{project} is not prepared yet. Run: stelos refresh {project}")),
                (_, None) if p.database.is_some() => {
                    return err(format!("the database of {project} is not prepared yet. Run: stelos refresh {project}"));
                }
                (Some(b), s) => (self.base(b), s.as_ref().filter(|_| p.database.is_some()).map(|s| self.seed(s))),
            },
        };
        let mut w = Workspace {
            id: new_id()?,
            run: run_name.into(),
            project: project.into(),
            status: Status::Creating,
            created: now(),
            idle: 0,
            keep: false,
            database: data.is_some(),
            from: old.as_ref().map(|o| o.run.clone()),
        };
        self.save(&w)?;
        let made = (|| {
            let to = self.tree(&w.id, false);
            snapshot(&tree, &to)?;
            run(git(&to).args(["switch", "-q", "-c", &format!("stelos/{}", w.id)]))?;
            if let (Some(data), Some(d)) = (&data, &p.database) {
                if old.is_some() {
                    pg::stop(d, data)?;
                }
                copy(data, &self.db(&w.id, false))?;
            }
            w.status = Status::Active;
            self.save(&w)
        })();
        if made.is_err() {
            w.status = Status::Creating;
            let _ = self.settle(&w);
        }
        made.map(|()| w)
    }

    /// Makes the disk match the record. Everything here can be repeated after a crash.
    fn settle(&self, w: &Workspace) -> Result<()> {
        let (tree, tree_trash) = (self.tree(&w.id, false), self.tree(&w.id, true));
        let (db, db_trash) = (self.db(&w.id, false), self.db(&w.id, true));
        match w.status {
            Status::Active => {
                if tree_trash.exists() && !tree.exists() {
                    read_only(&tree_trash, false)?;
                    fs::rename(&tree_trash, &tree)?;
                }
                if db_trash.exists() && !db.exists() {
                    fs::rename(&db_trash, &db)?;
                }
            }
            Status::Trash => {
                self.stop_database(w)?;
                if tree.exists() {
                    fs::rename(&tree, &tree_trash)?;
                }
                if tree_trash.exists() {
                    read_only(&tree_trash, true)?;
                }
                if db.exists() {
                    fs::rename(&db, &db_trash)?;
                }
            }
            // Creating: the caller never got it, so there is no work in it.
            Status::Creating | Status::Deleting => {
                self.stop_database(w)?;
                for d in [&tree, &tree_trash, &db, &db_trash, &self.sock(&w.id)] {
                    remove(d)?;
                }
                fs::remove_file(self.state(&format!("ws-{}", w.id)))?;
            }
        }
        Ok(())
    }
    fn stop_database(&self, w: &Workspace) -> Result<()> {
        let dir = self.db(&w.id, false);
        if dir.join("postmaster.pid").exists() { pg::stop_dir(&dir) } else { Ok(()) }
    }
    /// One workspace that cannot be cleaned up must not stop work on the others.
    fn settle_all(&self) -> Result<Vec<String>> {
        Ok(self.workspaces()?.iter().filter_map(|w| self.settle(w).err().map(|e| format!("{}: {e}", w.id))).collect())
    }

    fn change(&self, run: &str, f: impl FnOnce(&mut Workspace) -> Result<()>) -> Result<Workspace> {
        let _lock = self.lock("all")?;
        self.settle_all()?;
        let mut w = self.find(run)?;
        f(&mut w)?;
        self.save(&w)?;
        self.settle(&w)?;
        Ok(w)
    }

    /// "I am still using this."
    pub fn renew(&self, run: &str) -> Result<Workspace> {
        self.change(run, |w| {
            if w.status != Status::Active {
                return err(format!("{} is in the trash", w.id));
            }
            w.idle = 0;
            Ok(())
        })
    }
    /// Never moved to the trash by [`Self::sweep`].
    pub fn keep(&self, run: &str, keep: bool) -> Result<Workspace> {
        self.change(run, |w| {
            w.keep = keep;
            Ok(())
        })
    }
    /// Moves it to the trash, whole and read-only, for 14 days.
    pub fn discard(&self, run: &str) -> Result<Workspace> {
        self.change(run, |w| {
            if let Some(pid) = user_of(&self.tree(&w.id, false)) {
                return err(format!("process {pid} still works in {}", w.id));
            }
            if w.status == Status::Active {
                (w.status, w.idle) = (Status::Trash, 0);
            }
            Ok(())
        })
    }
    pub fn restore(&self, run: &str) -> Result<Workspace> {
        self.change(run, |w| {
            (w.status, w.idle) = (Status::Active, 0);
            Ok(())
        })
    }
    /// For good, before the 14 days are over. Only from the trash. This is a person's decision.
    pub fn delete(&self, run: &str) -> Result<Workspace> {
        self.change(run, |w| {
            if w.status != Status::Trash {
                return err(format!("{} is not in the trash. First: stelos discard {}", w.id, w.id));
            }
            w.status = Status::Deleting;
            Ok(())
        })
    }

    /// Unused for an hour: its database server stops until the next [`Self::ensure`]. For a day: to the trash.
    /// In the trash for 14 days: gone. Call it about once an hour.
    pub fn sweep(&self) -> Result<Vec<Workspace>> {
        self.forget_removed_projects()?;
        let _lock = self.lock("all")?;
        self.settle_all()?;
        let mark = self.state("sweep");
        let last: u64 = read(&mark).unwrap_or_else(|_| now());
        let step = now().saturating_sub(last).min(MAX_STEP);
        let mut changed = vec![];
        for mut w in self.workspaces()? {
            let busy = w.status == Status::Active && user_of(&self.tree(&w.id, false)).is_some();
            let before = w.status;
            age(&mut w, step, busy);
            self.save(&w)?;
            if w.status != before {
                self.settle(&w)?;
                changed.push(w);
            } else if w.status == Status::Active && w.idle >= HOUR {
                self.stop_database(&w)?;
            }
        }
        write(&mark, &now())?;
        Ok(changed)
    }

    /// Whoever deletes a project's file is done with it: its prepared copies go. Workspaces run out as usual.
    fn forget_removed_projects(&self) -> Result<()> {
        let mut gone: Vec<String> = {
            let _lock = self.lock("all")?;
            self.records::<Prepared>("prepared-")?.into_iter().map(|p| p.project).collect()
        };
        gone.retain(|p| !self.root.join("projects").join(format!("{p}.toml")).exists());
        gone.dedup();
        for p in gone {
            let _refresh = self.lock(&format!("refresh-{p}"))?;
            let state = self.state(&format!("project-{p}"));
            if state.exists() {
                fs::remove_file(state)?;
            }
            self.clear_prepared(&p)?;
        }
        Ok(())
    }

    pub fn list(&self) -> Result<Overview> {
        let _lock = self.lock("all")?;
        let problems = self.settle_all()?;
        let workspaces = self.workspaces()?;
        let prepared: Vec<Prepared> = self.records("prepared-")?;
        let known = |id: &str| workspaces.iter().any(|w| w.id == id) || prepared.iter().any(|p| p.id == id);
        let mut unknown = vec![];
        for d in ["trees/agents", "trees/trash", "trees/bases", "db/run", "db/trash", "db/seeds"] {
            for e in fs::read_dir(self.root.join(d))? {
                let e = e?;
                // A refresh that was interrupted leaves <id>.raw; the next one removes it.
                if !known(e.file_name().to_string_lossy().trim_end_matches(".raw")) {
                    unknown.push(e.path());
                }
            }
        }
        let mut free_percent = BTreeMap::new();
        for d in ["trees", "db"] {
            free_percent.insert(self.root.join(d), (free(&self.root.join(d))? * 100.0) as u32);
        }
        Ok(Overview { workspaces, unknown, problems, free_percent })
    }

    /// Prepares fresh copies that new workspaces start from. Slow; existing workspaces are not touched.
    pub fn refresh(&self, project: &str, repo: bool, database: bool) -> Result<()> {
        let p = self.project(project)?;
        let _refresh = self.lock(&format!("refresh-{project}"))?;
        self.clear_prepared(project)?;
        let made = self.prepare(project, &p, repo, database);
        self.clear_prepared(project)?;
        made
    }
    fn prepare(&self, project: &str, p: &Project, repo: bool, database: bool) -> Result<()> {
        let state = self.state(&format!("project-{project}"));
        let mut current: Current = read_or_default(&state)?;
        let new = || -> Result<String> {
            let id = new_id()?;
            write(&self.state(&format!("prepared-{id}")), &Prepared { id: id.clone(), project: project.into() })?;
            Ok(id)
        };
        if repo {
            let id = new()?;
            self.prepare_repo(p, current.repo.as_deref(), &self.base(&id))?;
            current.repo = Some(id);
            write(&state, &current)?;
        }
        if let (true, Some(d)) = (database, &p.database) {
            let id = new()?;
            pg::prepare(d, &self.seed(&id), &self.sock(&id))?;
            current.database = Some(id);
            write(&state, &current)?;
        }
        Ok(())
    }
    fn prepare_repo(&self, p: &Project, old: Option<&str>, to: &Path) -> Result<()> {
        match old {
            Some(o) => snapshot(&self.base(o), to)?,
            None => {
                run(Command::new("btrfs").args(["-q", "subvolume", "create"]).arg(to))?;
                run(Command::new("git").args(["clone", "-q", "--"]).arg(&p.repo).arg(to))?;
            }
        }
        run(git(to).args(["remote", "set-url", "origin", &p.repo]))?;
        run(git(to).args(["fetch", "-q", "--prune", "origin", "--", &p.git_ref]))?;
        run(git(to).args(["checkout", "-q", "-f", "--detach", "FETCH_HEAD"]))?;
        run(git(to).args(["clean", "-q", "-fd"]))?;
        if let Some(c) = &p.setup {
            run(Command::new("sh").args(["-c", c]).current_dir(to))?;
        }
        sync(to)
    }
    /// Removes half-made and outdated prepared copies. The caller holds the project's refresh lock.
    fn clear_prepared(&self, project: &str) -> Result<()> {
        let _lock = self.lock("all")?;
        let c: Current = read_or_default(&self.state(&format!("project-{project}")))?;
        for g in self.records::<Prepared>("prepared-")? {
            if g.project != project || [&c.repo, &c.database].into_iter().flatten().any(|x| *x == g.id) {
                continue;
            }
            for d in pg::parts(&self.seed(&g.id)) {
                if d.join("postmaster.pid").exists() {
                    pg::stop_dir(&d)?;
                }
                remove(&d)?;
            }
            remove(&self.base(&g.id))?;
            remove(&self.sock(&g.id))?;
            fs::remove_file(self.state(&format!("prepared-{}", g.id)))?;
        }
        Ok(())
    }
}

fn age(w: &mut Workspace, step: u64, busy: bool) {
    w.idle = if busy || (w.keep && w.status == Status::Active) { 0 } else { w.idle + step };
    let next = match w.status {
        Status::Active if w.idle >= IDLE_LIMIT => Status::Trash,
        Status::Trash if w.idle >= TRASH_LIMIT => Status::Deleting,
        s => s,
    };
    if next != w.status {
        (w.status, w.idle) = (next, 0);
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
fn new_id() -> Result<String> {
    let mut b = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}
fn read<T: for<'a> Deserialize<'a>>(p: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(p)?).map_err(|e| Error(format!("{}: {e}", p.display())))
}
fn read_or_default<T: for<'a> Deserialize<'a> + Default>(p: &Path) -> Result<T> {
    if p.exists() { read(p) } else { Ok(T::default()) }
}
/// Either the old or the new content survives a power cut, never half of it.
fn write<T: Serialize>(p: &Path, v: &T) -> Result<()> {
    let tmp = p.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(v)?)?;
    f.sync_all()?;
    fs::rename(&tmp, p)?;
    if let Some(d) = p.parent() {
        File::open(d)?.sync_all()?;
    }
    Ok(())
}
fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir);
    c
}
fn snapshot(from: &Path, to: &Path) -> Result<()> {
    run(Command::new("btrfs").args(["-q", "subvolume", "snapshot"]).arg(from).arg(to)).map(drop)
}
fn read_only(p: &Path, on: bool) -> Result<()> {
    run(Command::new("btrfs").args(["property", "set", "-ts"]).arg(p).args(["ro", if on { "true" } else { "false" }])).map(drop)
}
/// Copies a stopped database folder. The files share their space until one side changes them.
fn copy(from: &Path, to: &Path) -> Result<()> {
    run(Command::new("cp").args(["-a", "--reflink=always"]).arg(from).arg(to))?;
    sync(to)
}
pub(crate) fn sync(p: &Path) -> Result<()> {
    run(Command::new("sync").arg("-f").arg(p)).map(drop)
}
fn remove(p: &Path) -> Result<()> {
    // Only ever a folder named by one of our own IDs.
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    let id = name.split('.').next().unwrap_or_default();
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return err(format!("refusing to delete {}", p.display()));
    }
    if fs::symlink_metadata(p).is_err() {
        return Ok(());
    }
    let is_subvolume = fs::metadata(p)?.ino() == 256 && fs_type(p)? == "btrfs";
    if is_subvolume {
        read_only(p, false)?;
        if run(Command::new("btrfs").args(["-q", "subvolume", "delete"]).arg(p)).is_ok() {
            return Ok(());
        }
    }
    // Some tools leave folders that even their owner may not change.
    let _ = run(Command::new("chmod").args(["-R", "u+rwX"]).arg(p));
    fs::remove_dir_all(p).map_err(|e| Error(format!("cannot delete {}: {e}", p.display())))
}
pub(crate) fn fs_type(p: &Path) -> Result<String> {
    run(Command::new("stat").args(["-f", "-c", "%T"]).arg(p))
}
fn free(p: &Path) -> Result<f64> {
    let out = run(Command::new("df").args(["-B1", "--output=avail,size"]).arg(p))?;
    let n: Vec<f64> = out.lines().last().unwrap_or_default().split_whitespace().filter_map(|x| x.parse().ok()).collect();
    match n[..] {
        [avail, size] if size > 0.0 => Ok(avail / size),
        _ => err(format!("cannot read the free space of {}", p.display())),
    }
}
/// A process of ours that has its working folder in there.
fn user_of(dir: &Path) -> Option<String> {
    fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let cwd = fs::read_link(e.path().join("cwd")).ok()?;
        cwd.starts_with(dir).then(|| e.file_name().to_string_lossy().into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(status: Status) -> Workspace {
        Workspace {
            id: "0".into(),
            run: "r".into(),
            project: "p".into(),
            status,
            created: 0,
            idle: 0,
            keep: false,
            database: false,
            from: None,
        }
    }

    #[test]
    fn ages_into_the_trash_and_out() {
        let mut w = ws(Status::Active);
        age(&mut w, IDLE_LIMIT - 1, false);
        assert_eq!(w.status, Status::Active);
        age(&mut w, 1, false);
        assert_eq!((w.status, w.idle), (Status::Trash, 0));
        for _ in 0..13 {
            age(&mut w, MAX_STEP, false);
        }
        assert_eq!(w.status, Status::Trash);
        age(&mut w, MAX_STEP, false);
        assert_eq!(w.status, Status::Deleting);
    }

    #[test]
    fn work_in_progress_and_kept_work_stay() {
        let mut w = ws(Status::Active);
        age(&mut w, IDLE_LIMIT, true);
        assert_eq!((w.status, w.idle), (Status::Active, 0));
        w.keep = true;
        age(&mut w, IDLE_LIMIT, false);
        assert_eq!(w.status, Status::Active);
    }

    #[test]
    fn deletes_only_folders_named_by_an_id() {
        for p in ["/", "/var/lib/stelos", "/var/lib/stelos/trees/agents", "/x/..", "/x/0123456789abcde", "/x/0123456789abcdeg"] {
            assert!(remove(Path::new(p)).is_err(), "{p}");
        }
        assert!(remove(Path::new("/nowhere/0123456789abcdef")).is_ok());
    }
}
