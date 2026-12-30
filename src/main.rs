mod disks;
mod machine;
mod parts;
mod tui;
mod upgrade;

use machine::Level;
use std::io::IsTerminal;
use std::process::{Command, ExitCode, Stdio};

const HELP: &str = "stellaros: makes a Linux machine fit for coding agents, then gets out of the way

  sudo stellaros                    look, choose and set up on screen. Changes nothing before you apply it
  stellaros check [--json]          what is missing. Changes nothing
  sudo stellaros setup [--size GB]  set it up. --size: how much of this disk agents may use, if they have none of their own
  sudo stellaros disks              which disks there are, and which could be wiped for agents
  sudo stellaros setup --disk DEV --wipe SERIAL
                                    wipe that whole disk and give it to agents. `disks` shows the serial number
  stellaros options                 what else can be set up: languages, browsers, screens for agents, ...
  sudo stellaros setup --with A,B   set those up too
  sudo stellaros upgrade [--yes]    to the next Ubuntu or Debian release. Without --yes it only says what would happen

The screens, check, setup and options take --user NAME: who the agents run as. Default: you.";

#[derive(Debug)]
struct Error(String);
type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error(e.to_string())
    }
}
fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(Error(m.into()))
}

/// As one word for the shell, whatever is in it: people copy the commands we show.
fn quote(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:,=+@".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// Runs a program to its end. Its error output becomes our error.
fn run(cmd: &mut Command) -> Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error(format!("cannot run {name}: {e}")))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = text.trim().lines().rev().take(6).collect();
    err(format!(
        "{name} failed ({}): {}",
        out.status,
        tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
    ))
}

fn main() -> ExitCode {
    // sudo keeps a stricter one, and then neither agents nor apt could read what we and apt write.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    match go() {
        Ok(good) => ExitCode::from(u8::from(!good)),
        Err(e) => {
            eprintln!("stellaros: {e}");
            ExitCode::FAILURE
        }
    }
}

fn go() -> Result<bool> {
    let (mut words, mut json, mut yes) = (vec![], false, false);
    let (mut user, mut size, mut disk, mut wipe) = (None, None, None, None);
    let mut with = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(x) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| Error(format!("{x} needs a value")))
        };
        match x.as_str() {
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(true);
            }
            "--json" => json = true,
            "--yes" => yes = true,
            "--user" => user = Some(value()?),
            "--with" => with = value()?,
            "--disk" => disk = Some(value()?),
            "--wipe" => wipe = Some(value()?),
            "--size" => {
                let n = value()?.parse();
                size = Some(n.map_err(|_| Error("--size is a whole number of GB".into()))?);
            }
            _ if x.starts_with('-') => return err(format!("unknown option {x}")),
            _ => words.push(x),
        }
    }
    let user = || {
        user.or_else(|| std::env::var("SUDO_USER").ok())
            .map_or_else(machine::me, Ok)
    };
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() => {
            match tui::start(user()?)? {
                tui::End::Quit => Ok(true),
                tui::End::Upgrade => upgrade::upgrade(false).map(|()| true),
                tui::End::Apply(plan) => {
                    println!("{}\n", plan.command());
                    let disk = plan
                        .disk
                        .as_ref()
                        .map(|(d, id)| (d.as_str(), Some(id.as_str())));
                    machine::setup(
                        &plan.user,
                        plan.size,
                        disk,
                        &parts::find(&plan.with, &plan.user)?,
                    )?;
                    report(&plan.user, false)
                }
            }
        }
        [] => {
            println!("{HELP}");
            Ok(true)
        }
        ["check"] => report(&user()?, json),
        ["setup"] => {
            let user = user()?;
            let disk = disk.as_deref().map(|d| (d, wipe.as_deref()));
            machine::setup(&user, size, disk, &parts::find(&with, &user)?)?;
            report(&user, false)
        }
        ["options"] => {
            for (p, state) in parts::list(&user()?) {
                let (mark, more) = match state {
                    parts::State::On => ("on", String::new()),
                    parts::State::Off => ("-", String::new()),
                    parts::State::No(why) => ("no", format!(". {why}")),
                };
                println!("{mark:<4} {:<9} {:<24} {}{more}", p.id, p.name, p.about);
            }
            Ok(true)
        }
        ["disks"] => {
            for d in disks::list()? {
                let (mark, more) = match d.wipe {
                    disks::Wipe::Asks => ("ask", format!(". To wipe it: --wipe {}", quote(&d.id))),
                    disks::Wipe::Never(why) if why == d.holds => ("no", String::new()),
                    disks::Wipe::Never(why) => ("no", format!(". {why}")),
                };
                let gb = d.size as f64 / 1e9;
                let used = d.used.map_or(String::new(), |u| {
                    format!(", {:.0} GB used", u as f64 / 1e9)
                });
                println!(
                    "{mark:<6} {:<14} {gb:>7.0} GB  {:<22} {}{used}{more}",
                    d.path, d.model, d.holds
                );
                for p in d.parts {
                    println!("{:<33}{p}", "");
                }
            }
            Ok(true)
        }
        ["upgrade"] => upgrade::upgrade(yes).map(|()| true),
        // For the service that setup installs.
        ["mount"] => machine::mount().map(|()| true),
        _ => err(format!("I do not understand that.\n\n{HELP}")),
    }
}

fn report(user: &str, json: bool) -> Result<bool> {
    let checks = machine::check(user);
    let good = checks.iter().all(|c| c.level != Level::Fail);
    if json {
        println!("{}", serde_json::json!({ "ok": good, "checks": checks }));
        return Ok(good);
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
    let end = if good {
        "Ready for agents."
    } else {
        "Not ready yet: see FAIL above."
    };
    println!("\n{end}");
    Ok(good)
}
