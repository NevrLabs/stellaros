use std::path::PathBuf;
use std::process::ExitCode;
use stellaros::doctor::{self, Level};
use stellaros::{DEFAULT_ROOT, Error, Result, Status, Stellaros};

const HELP: &str = "stellaros: every agent its own copy of a repo and its database

  stellaros doctor [--fix] [--user NAME] [--size GB] [--project PROJECT]...
                                                       check this machine; with --fix (root), set it up
  stellaros refresh PROJECT [--repo | --database]      prepare fresh copies for new workspaces
  stellaros ensure PROJECT RUN [--from RUN] [--attempt N]
                                                       the workspace of this run, made or restored if needed; prints JSON.
                                                       --attempt ends what earlier attempts left running, and refuses
                                                       them from now on
  stellaros renew RUN                                  still in use (unused for a day: to the trash)
  stellaros keep RUN [--off]                           never move it to the trash by itself
  stellaros discard RUN                                to the trash, for 14 days
  stellaros restore RUN                                back from the trash
  stellaros delete RUN                                 delete from the trash now, for good
  stellaros sweep                                      clean up what is due; call it about once an hour
  stellaros list                                       everything on this machine

RUN is any name you choose, or the workspace's ID. Options for all: --json, --root DIR (or STELLAROS_ROOT).
Projects are described in /var/lib/stellaros/projects/PROJECT.toml, see the README.";

struct Args {
    words: Vec<String>,
    flags: Vec<String>,
    values: Vec<(String, String)>,
}
impl Args {
    fn parse() -> Result<Self> {
        let mut a = Args {
            words: vec![],
            flags: vec![],
            values: vec![],
        };
        let mut it = std::env::args().skip(1);
        while let Some(x) = it.next() {
            match x.as_str() {
                "--fix" | "--json" | "--off" | "--repo" | "--database" | "--help" => {
                    a.flags.push(x)
                }
                "--user" | "--size" | "--from" | "--attempt" | "--project" | "--root" => {
                    let v = it
                        .next()
                        .ok_or_else(|| Error(format!("{x} needs a value")))?;
                    a.values.push((x, v));
                }
                "--" => a.words.extend(it.by_ref()),
                _ if x.starts_with('-') => return Err(Error(format!("unknown option {x}"))),
                _ => a.words.push(x),
            }
        }
        Ok(a)
    }
    fn flag(&self, f: &str) -> bool {
        self.flags.iter().any(|x| x == f)
    }
    fn value(&self, f: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(k, _)| k == f)
            .map(|(_, v)| v.as_str())
    }
}

fn main() -> ExitCode {
    match go() {
        Ok(good) => ExitCode::from(u8::from(!good)),
        Err(e) => {
            eprintln!("stellaros: {e}");
            ExitCode::FAILURE
        }
    }
}

fn json(v: &impl serde::Serialize) -> Result<bool> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(true)
}

fn go() -> Result<bool> {
    let a = Args::parse()?;
    let words: Vec<&str> = a.words.iter().map(String::as_str).collect();
    if a.flag("--help") || words.is_empty() {
        println!("{HELP}");
        return Ok(true);
    }
    let root = a
        .value("--root")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("STELLAROS_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| DEFAULT_ROOT.into());
    let open = || Stellaros::open(&root);
    match words[..] {
        ["doctor"] => run_doctor(&a, &root),
        ["mount"] => doctor::mount(&root).map(|()| true),
        ["can-isolate"] => Ok(stellaros::can_isolate()),
        ["refresh", p] => open()?
            .refresh(p, !a.flag("--database"), !a.flag("--repo"))
            .map(|()| true),
        ["ensure", p, run] => {
            let attempt = a
                .value("--attempt")
                .map(|n| {
                    n.parse()
                        .map_err(|_| Error("--attempt is a whole number".into()))
                })
                .transpose()?;
            json(&open()?.ensure(p, run, a.value("--from"), attempt)?)
        }
        ["renew", run] => json(&open()?.renew(run)?),
        ["keep", run] => json(&open()?.keep(run, !a.flag("--off"))?),
        ["discard", run] => json(&open()?.discard(run)?),
        ["restore", run] => json(&open()?.restore(run)?),
        ["delete", run] => json(&open()?.delete(run)?),
        ["sweep"] => json(&open()?.sweep()?),
        ["list"] => list(&a, &open()?),
        _ => Err(Error(format!("I do not understand that.\n\n{HELP}"))),
    }
}

fn run_doctor(a: &Args, root: &std::path::Path) -> Result<bool> {
    let user = a
        .value("--user")
        .map(str::to_owned)
        .or_else(|| std::env::var("SUDO_USER").ok())
        .map_or_else(doctor::me, Ok)?;
    let mut done = vec![];
    if a.flag("--fix") {
        let size = a
            .value("--size")
            .map(|s| {
                s.parse()
                    .map_err(|_| Error("--size is a whole number of GB".into()))
            })
            .transpose()?;
        done = doctor::fix(root, &user, size)?;
    }
    let projects: Vec<String> = a
        .values
        .iter()
        .filter(|(k, _)| k == "--project")
        .map(|(_, v)| v.clone())
        .collect();
    let checks = doctor::check(root, &user, &projects);
    let good = checks.iter().all(|c| c.level != Level::Fail);
    if a.flag("--json") {
        json(&serde_json::json!({ "ok": good, "changed": done, "checks": checks }))?;
        return Ok(good);
    }
    for d in &done {
        println!("changed  {d}");
    }
    for c in &checks {
        let mark = match c.level {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        };
        println!("{mark:<8} {:<17} {}", c.name, c.found);
        if let Some(x) = &c.advice {
            println!("{:<26} -> {x}", "");
        }
    }
    println!(
        "{}",
        if good {
            "\nReady for agents."
        } else {
            "\nNot ready yet: see FAIL above."
        }
    );
    Ok(good)
}

fn list(a: &Args, s: &Stellaros) -> Result<bool> {
    let o = s.list()?;
    if a.flag("--json") {
        return json(&o);
    }
    for w in &o.workspaces {
        let state = match w.status {
            Status::Trash => format!("trash, {} days left", 14u64.saturating_sub(w.idle / 86400)),
            _ if w.keep => "kept".into(),
            _ => format!("unused for {} h", w.idle / 3600),
        };
        println!("{}  {:<16} {:<22} {}", w.id, w.project, state, w.run);
    }
    for u in &o.unknown {
        println!("unknown folder, left alone: {}", u.display());
    }
    for p in &o.problems {
        println!("problem, tried again at the next call: {p}");
    }
    for (d, f) in &o.free_percent {
        println!("{f}% free in {}", d.display());
    }
    Ok(true)
}
