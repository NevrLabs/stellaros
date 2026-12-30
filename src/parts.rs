//! What a person can choose on top of the basics. Each part knows whether it is there, and checks itself after it is added.

use crate::machine::{self, GB, changed, fs_of, room};
use crate::{Result, disks, err, run, upgrade};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Command;

const SWAP: &str = "/var/lib/stellaros/swap";
const UPDATES: &str = "/etc/apt/apt.conf.d/20auto-upgrades";
const TIMERS: [&str; 2] = ["apt-daily.timer", "apt-daily-upgrade.timer"];
/// Debian and Ubuntu only update their own packages by themselves, and an old browser is a danger.
const BROWSER_UPDATES: (&str, &str) = (
    "/etc/apt/apt.conf.d/52stellaros-browsers",
    "Unattended-Upgrade::Origins-Pattern { \"site=dl.google.com\"; \"site=packages.mozilla.org\"; };\n",
);
pub const DEB: &str = "/var/lib/stellaros/chrome.deb";
/// Here Google's package remembers that it added its source once, and then never does again, even if it is gone.
const CHROME_ONCE: &str = "/etc/default/google-chrome";
const CHROME: &str = "https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb";
/// Ubuntu's own package of that name only fetches the snap, and has a higher number.
const FIREFOX: (&str, &str) = (
    "/etc/apt/preferences.d/stellaros-firefox",
    "Package: firefox\nPin: origin packages.mozilla.org\nPin-Priority: 1001\n",
);
const KACHE: (&str, &str) = (
    "/etc/kache/config.toml",
    "# On the agents' disk, because only there it shares its files with the repos.\n[cache]\nlocal_store = \"/srv/agents/.kache\"\n",
);

/// Programs that mise keeps in the home of the user the agents run as.
struct Mise {
    /// In ~/.config/mise/conf.d. Never overwritten: the person may want another version.
    file: &'static str,
    config: &'static str,
    /// Linked in /usr/local/bin, so that they are found without a login too, as by a service.
    programs: &'static [&'static str],
}
/// What the links lead to. mise finds the version for the folder it is started in, so an agent's file there decides
/// what runs: never for root. If mise has nothing, it looks for the next program of that name and can find this again,
/// as the same process.
const RUNNER: (&str, &str) = (
    "/usr/local/lib/stellaros/run",
    r#"#!/bin/sh
# From stellaros: the languages of the user the agents run as. Root and all others get the system's own.
name=${0##*/}
mine=$HOME/.local/share/mise/shims/$name
if [ "$(id -u)" != 0 ] && [ "$STELLAROS_RUN" != "$$ $name" ]; then
  if ! [ -x "$mine" ]; then
    # Started with no HOME, or with another one, as tests often do.
    home=$(getent passwd "$(id -u)" | cut -d: -f6)
    mine=$home/.local/share/mise/shims/$name
    if [ -x "$mine" ]; then
      export HOME="${HOME:-$home}" MISE_DATA_DIR="$home/.local/share/mise" MISE_CONFIG_DIR="$home/.config/mise"
      export MISE_STATE_DIR="$home/.local/state/mise" MISE_RUSTUP_HOME="$home/.rustup" MISE_CARGO_HOME="$home/.cargo"
    fi
  fi
  if [ -x "$mine" ]; then
    export STELLAROS_RUN="$$ $name"
    exec "$mine" "$@"
  fi
fi
[ -x "/usr/bin/$name" ] && exec "/usr/bin/$name" "$@"
echo "$name is not there for $(id -un), only for the user the agents run as" >&2
exit 127
"#,
);
const LANGUAGES: Mise = Mise {
    file: "stellaros-languages.toml",
    config: r#"[tools]
node = "lts"
bun = "latest"
go = "latest"
uv = "latest"

[settings]
# A project's own .nvmrc, go.mod or rust-toolchain.toml counts. The same line is in the file for Rust: the last one wins.
idiomatic_version_file_enable_tools = ["node", "bun", "go", "rust"]
"#,
    programs: &[
        "node", "npm", "npx", "bun", "bunx", "go", "gofmt", "uv", "uvx",
    ],
};
/// What `npm install -g` and `cargo install` add, for whoever logs in. Last, so that it hides nothing.
const LOGIN: (&str, &str) = (
    "/etc/profile.d/stellaros-mise.sh",
    "PATH=\"$PATH:$HOME/.local/share/mise/shims:$HOME/.cargo/bin\"\n",
);
const RUST: Mise = Mise {
    file: "stellaros-rust.toml",
    config: r#"[tools]
rust = "stable"
"github:kunobi-ninja/kache" = "latest"

[settings]
# A project's own .nvmrc, go.mod or rust-toolchain.toml counts. The same line is in the file for languages: the last one wins.
idiomatic_version_file_enable_tools = ["node", "bun", "go", "rust"]

[env]
RUSTC_WRAPPER = "kache"
"#,
    programs: &[
        "cargo",
        "rustc",
        "rustup",
        "rustfmt",
        "cargo-fmt",
        "cargo-clippy",
        "clippy-driver",
        "rustdoc",
        "kache",
    ],
};
const SLEEP: [&str; 5] = [
    "sleep.target",
    "suspend.target",
    "hibernate.target",
    "hybrid-sleep.target",
    "suspend-then-hibernate.target",
];

#[derive(Serialize)]
pub struct Part {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// The same for a narrow box.
    #[serde(skip)]
    pub short: &'static str,
    #[serde(skip)]
    pub group: &'static str,
    /// Where it changes something, and how to undo that.
    #[serde(skip)]
    pub place: &'static str,
    #[serde(skip)]
    pub undo: &'static str,
    /// Good for nearly every machine.
    #[serde(skip)]
    pub advised: bool,
    #[serde(skip)]
    packages: &'static [&'static str],
}

pub const PARTS: [Part; 10] = [
    Part {
        id: "x11",
        name: "X11 screens",
        about: "Xvnc and Openbox, for agents. Installed, not started",
        short: "Xvnc and Openbox",
        group: "Screens",
        place: "packages",
        undo: "remove packages",
        advised: true,
        packages: &[
            "tigervnc-standalone-server",
            "openbox",
            "xdotool",
            "imagemagick",
            "fonts-dejavu-core",
        ],
    },
    Part {
        id: "wayland",
        name: "Wayland screens",
        about: "labwc and wayvnc, for agents, X11 apps too. Installed, not started",
        short: "labwc and wayvnc",
        group: "Screens",
        place: "packages",
        undo: "remove packages",
        advised: true,
        packages: &[
            "labwc",
            "wayvnc",
            "xwayland",
            "wtype",
            "grim",
            "fonts-dejavu-core",
        ],
    },
    Part {
        id: "tools",
        name: "Small tools",
        about: "ripgrep, jq, fdfind",
        short: "rg, jq, fdfind",
        group: "Dependencies",
        place: "packages",
        undo: "remove packages",
        advised: true,
        packages: &["ripgrep", "jq", "fd-find"],
    },
    Part {
        id: "languages",
        name: "Node, Bun, Go, uv",
        about: "current versions, and uv gets Python. A project that asks for another version gets it",
        short: "uv gets Python",
        group: "Dependencies",
        place: "~/.config, /usr/local",
        undo: "see the README",
        advised: true,
        // Node does not start without libatomic1, and Debian 12 does not have it.
        packages: &["mise", "libatomic1"],
    },
    Part {
        id: "rust",
        name: "Rust with kache",
        about: "stable Rust, a C compiler, and one build cache for all projects",
        short: "one build cache",
        group: "Dependencies",
        place: "~/.config, /usr/local",
        undo: "see the README",
        advised: true,
        packages: &["mise", "build-essential", "pkg-config"],
    },
    Part {
        id: "chrome",
        name: "Chrome",
        about: "from Google. Also brings what Playwright's own Chromium needs to run",
        short: "for Playwright too",
        group: "Browsers",
        place: "packages, /etc/apt",
        undo: "see the README",
        advised: true,
        packages: &["google-chrome-stable"],
    },
    Part {
        id: "firefox",
        name: "Firefox",
        about: "from Mozilla, not as a snap",
        short: "not as a snap",
        group: "Browsers",
        place: "packages, /etc/apt",
        undo: "see the README",
        advised: false,
        packages: &["firefox"],
    },
    Part {
        id: "swap",
        name: "Swap",
        about: "up to 8 GB, so one greedy build kills nothing",
        short: "up to 8 GB",
        group: "Running it",
        place: "/var/lib/stellaros",
        undo: "swapoff, fstab",
        advised: true,
        packages: &[],
    },
    Part {
        id: "awake",
        name: "Never sleep",
        about: "for a machine that works while you are away",
        short: "for a server",
        group: "Running it",
        place: "systemd",
        undo: "systemctl unmask",
        advised: false,
        packages: &[],
    },
    Part {
        id: "updates",
        name: "Security updates",
        about: "by themselves, every day",
        short: "automatic, daily",
        group: "Running it",
        place: "/etc/apt/apt.conf.d",
        undo: "switch off there",
        advised: true,
        packages: &["unattended-upgrades"],
    },
];

#[derive(Serialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State {
    On,
    Off,
    /// Not possible on this machine, and why.
    No(String),
}

/// The parts with these names, or an error before anything is changed. In our order: security updates come last,
/// because once they are on they start at once, and everything else has to wait for them.
pub fn find(ids: &str, user: &str) -> Result<Vec<&'static Part>> {
    let mut found = vec![];
    for id in ids.split(',').filter(|i| !i.is_empty()) {
        let Some(p) = PARTS.iter().find(|p| p.id == id) else {
            return err(format!("there is no option {id}. See: stellaros options"));
        };
        if let State::No(why) = p.state(user) {
            return err(format!("{id} is not possible here: {why}"));
        }
        found.push(p.id);
    }
    Ok(PARTS.iter().filter(|p| found.contains(&p.id)).collect())
}

fn installed(packages: &[&str]) -> bool {
    // Without names, dpkg-query would answer for every package there is.
    packages.is_empty()
        || run(Command::new("dpkg-query")
            .args(["-W", "-f", "${db:Status-Status}\n"])
            .args(packages))
        .is_ok_and(|o| o.lines().all(|l| l == "installed"))
}

/// Runs this as that user, so that nothing in their home can lead root somewhere else.
fn as_user(user: &str, program: &str) -> Result<Command> {
    let line = run(Command::new("getent").args(["passwd", user]))?;
    let home = line.split(':').nth(5).unwrap_or_default();
    if !Path::new(home).is_dir() {
        return err(format!("{user} has no home folder"));
    }
    if !machine::is_root() && machine::me()? != user {
        return err(format!(
            "only root can see what {user} has: start with sudo"
        ));
    }
    let mut c = if machine::is_root() {
        let mut c = Command::new("/usr/sbin/runuser");
        c.args(["-u", user, "--", program]);
        c
    } else {
        Command::new(program)
    };
    c.env_clear()
        .envs([("HOME", home), ("USER", user)])
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .current_dir(home);
    Ok(c)
}
fn write(file: (&str, &str)) -> Result<()> {
    if let Some(folder) = Path::new(file.0).parent() {
        fs::create_dir_all(folder)?;
    }
    Ok(fs::write(file.0, file.1)?)
}
/// Does apt get packages from there? Also if it has not fetched its list yet.
fn has_source(site: &str) -> bool {
    run(Command::new("apt-get").args(["update", "--print-uris"])).is_ok_and(|o| o.contains(site))
}
/// Debian's own list of package sources of other makers, with their keys.
fn add_source(name: &str, site: &str) -> Result<()> {
    // Twice the same source with another key file, and apt refuses to do anything at all.
    if has_source(site) {
        return Ok(());
    }
    machine::install(&["extrepo", "ca-certificates"])?;
    run(Command::new("extrepo").args(["enable", name]))?;
    changed(format!("the package source of {name} is on"));
    Ok(())
}

impl Mise {
    fn links(&self) -> impl Iterator<Item = String> {
        let link = |p| format!("/usr/local/bin/{p}");
        self.programs.iter().map(link)
    }
    fn is_ours(link: &str) -> bool {
        fs::read_link(link).is_ok_and(|to| to == Path::new(RUNNER.0))
    }
    /// A program with that name that is not ours.
    fn in_the_way(&self) -> Option<String> {
        self.links()
            .find(|l| fs::symlink_metadata(l).is_ok() && !Self::is_ours(l))
    }
    /// An error if that cannot be told, or can never be.
    fn there(&self, user: &str) -> Result<bool> {
        let mut shell = as_user(user, "sh")?;
        let script = "test -x $1 && test -f .config/mise/conf.d/$0 && gone=$(mise ls --current --missing) && test -z \"$gone\"";
        Ok(self.links().all(|l| Self::is_ours(&l))
            && run(shell.args(["-c", script, self.file, RUNNER.0])).is_ok())
    }
    fn add(&self, user: &str) -> Result<()> {
        let script = "mkdir -p .config/mise/conf.d && cd .config/mise/conf.d && { test -f $0 || printf %s \"$1\" >$0; }";
        run(as_user(user, "sh")?.args(["-c", script, self.file, self.config]))?;
        eprintln!("installing what ~/.config/mise asks for. This can take minutes ...");
        run(as_user(user, "mise")?.args(["install", "--yes"]))?;
        write(RUNNER)?;
        fs::set_permissions(RUNNER.0, fs::Permissions::from_mode(0o755))?;
        for l in self.links().filter(|l| !Self::is_ours(l)) {
            std::os::unix::fs::symlink(RUNNER.0, l)?;
        }
        write(LOGIN)?;
        changed(format!(
            "{} for {user}, set in ~/.config/mise/conf.d/{}",
            self.programs.join(", "),
            self.file
        ));
        Ok(())
    }
}

impl Part {
    fn mise(&self) -> Option<&'static Mise> {
        match self.id {
            "languages" => Some(&LANGUAGES),
            "rust" => Some(&RUST),
            _ => None,
        }
    }
    /// Where its updates come from.
    fn site(&self) -> Option<&'static str> {
        match self.id {
            "chrome" => Some("dl.google.com"),
            "firefox" => Some("packages.mozilla.org"),
            _ => None,
        }
    }
    /// `user` is who the agents run as.
    pub fn state(&self, user: &str) -> State {
        let mise = match self.mise().map(|m| m.there(user)) {
            Some(Err(e)) => return State::No(e.0),
            Some(Ok(there)) => there,
            None => true,
        };
        let there = installed(self.packages)
            && self.site().is_none_or(has_source)
            && match self.id {
                "swap" => machine::memory_gb("SwapTotal:") > 0.0,
                "awake" => sleeps_never(),
                "updates" => updates_itself(),
                "firefox" => firefox_is_mozillas() && Path::new(BROWSER_UPDATES.0).exists(),
                "chrome" => Path::new(BROWSER_UPDATES.0).exists(),
                _ => mise,
            };
        if there {
            return State::On;
        }
        let (id, version, _) = upgrade::release();
        match (self.id, id.as_str(), version.as_str()) {
            ("wayland", "ubuntu", "22.04") => State::No("needs Ubuntu 24.04 or later".into()),
            ("wayland", "debian", "12") => State::No("needs Debian 13 or later".into()),
            ("swap", ..) if swap_on_btrfs() => {
                State::No("its file would be on btrfs. Use a partition for swap".into())
            }
            // On an Ubuntu desktop the snap is there, and makes way. Any other is the person's own.
            ("firefox", ..)
                if installed(self.packages) && !firefox_is_snap() && !firefox_is_mozillas() =>
            {
                State::No(
                    "another Firefox is there already, not from Mozilla. Remove it first".into(),
                )
            }
            _ => match self.mise().and_then(Mise::in_the_way) {
                Some(l) => State::No(format!("{l} is there already, and not from stellaros")),
                None => State::Off,
            },
        }
    }

    /// What has to be there before its packages can be installed, and what to install then.
    fn prepare(&self) -> Result<Vec<&'static str>> {
        match self.id {
            "languages" | "rust" if !installed(&["mise"]) => add_source("mise", "mise.jdx.dev")?,
            "firefox" => {
                add_source("mozilla", "packages.mozilla.org")?;
                write(FIREFOX)?;
            }
            "chrome" => {
                // Google's package brings its own source, so apt keeps it up to date.
                if !has_source("dl.google.com") && Path::new(CHROME_ONCE).exists() {
                    fs::remove_file(CHROME_ONCE)?;
                }
                machine::install(&["curl", "ca-certificates"])?;
                fs::create_dir_all("/var/lib/stellaros")?;
                run(Command::new("curl").args(["-fsSL", "--proto", "=https", "-o", DEB, CHROME]))?;
                return Ok(vec![DEB]);
            }
            _ => {}
        }
        Ok(self.packages.to_vec())
    }

    /// Says what it changed, as it goes.
    pub fn add(&self, user: &str) -> Result<()> {
        if self.state(user) == State::On {
            return Ok(());
        }
        // A browser without its source never gets an update.
        if !installed(self.packages)
            || self.site().is_some_and(|s| !has_source(s))
            || (self.id == "firefox" && firefox_is_snap())
        {
            machine::install(&self.prepare()?)?;
            let _ = fs::remove_file(DEB);
            changed(format!("installed {}", self.packages.join(", ")));
        }
        if self.id == "rust" && !Path::new(KACHE.0).exists() {
            write(KACHE)?;
        }
        if let Some(m) = self.mise() {
            m.add(user)?;
        }
        match self.id {
            // Also for a browser that was there already.
            "chrome" | "firefox" if !Path::new(BROWSER_UPDATES.0).exists() => {
                write(BROWSER_UPDATES)?;
                changed("security updates include Chrome and Firefox");
            }
            "swap" => make_swap()?,
            "awake" => {
                run(Command::new("systemctl").arg("mask").args(SLEEP))?;
                changed("this machine never sleeps");
            }
            "updates" => {
                let keys = ["Enable", "Update-Package-Lists", "Unattended-Upgrade"];
                let on = keys.map(|k| format!("APT::Periodic::{k} \"1\";\n"));
                fs::write(UPDATES, on.concat())?;
                changed(format!("security updates are on in {UPDATES}"));
                // Often switched off on servers, and without them nothing ever runs.
                run(Command::new("systemctl")
                    .args(["unmask", "-q"])
                    .args(TIMERS))?;
                run(Command::new("systemctl")
                    .args(["enable", "-q", "--now"])
                    .args(TIMERS))?;
                changed("the daily timers for updates run");
            }
            _ => {}
        }
        if self.state(user) != State::On {
            return err(format!(
                "{} was set up, but does not work: something else on this machine switches it off",
                self.id
            ));
        }
        Ok(())
    }
}

/// Do all these units have this state? For anything but "enabled" the exit code says failure, so look at the output only.
pub fn units(ask: &str, state: &str, names: &[&str]) -> bool {
    Command::new("systemctl")
        .arg(ask)
        .args(names)
        .output()
        .is_ok_and(|o| {
            let out = String::from_utf8_lossy(&o.stdout);
            out.lines().count() == names.len() && out.lines().all(|l| l == state)
        })
}

fn firefox(field: &str) -> String {
    run(Command::new("dpkg-query").args(["-W", "-f", field, "firefox"])).unwrap_or_default()
}
/// Ubuntu's package that only fetches the snap.
fn firefox_is_snap() -> bool {
    firefox("${Version}").starts_with("1:1snap")
}
fn firefox_is_mozillas() -> bool {
    firefox("${Maintainer}").ends_with("@mozilla.com>")
}

pub fn sleeps_never() -> bool {
    units("is-enabled", "masked", &SLEEP)
}

pub fn updates_itself() -> bool {
    let all = run(Command::new("apt-config").args(["dump", "APT::Periodic"])).unwrap_or_default();
    // The value is a number of days, and 0 is never.
    let on = |key: &str, default: bool| {
        all.lines()
            .find_map(|l| l.strip_prefix("APT::Periodic::")?.strip_prefix(key))
            .map_or(default, |v| ![" \"0\";", " \"\";"].contains(&v))
    };
    on("Enable", true)
        && on("Unattended-Upgrade", false)
        && on("Update-Package-Lists", false)
        && Path::new("/usr/bin/unattended-upgrade").exists()
        && units("is-enabled", "enabled", &TIMERS)
        && units("is-active", "active", &TIMERS)
}

/// Our folder can be on another disk than the system, and may not be there yet.
fn swap_on_btrfs() -> bool {
    let fs = fs_of("/var/lib/stellaros");
    if fs.is_empty() {
        fs_of("/var/lib") == "btrfs"
    } else {
        fs == "btrfs"
    }
}

/// How big the swap file can be, if `planned` GB go to something else first.
pub fn swap_gb(planned: u64) -> Result<u64> {
    // An older file of ours that is not in use makes way for the new one.
    let old = fs::metadata(SWAP).map_or(0, |m| m.blocks() * 512);
    let room = room(old)?.saturating_sub(planned.saturating_mul(GB));
    let want = (machine::memory_gb("MemTotal:").ceil() as u64).clamp(2, 8);
    match want.min(room / GB) {
        0 => err("no room for swap: this system's disk must keep 20% free"),
        gb => Ok(gb),
    }
}

fn make_swap() -> Result<()> {
    fs::create_dir_all("/var/lib/stellaros")?;
    let gb = swap_gb(0)?;
    // Whoever can read it can read the memory of every program.
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(SWAP)?;
    run(Command::new("chmod").args(["600", SWAP]))?;
    run(Command::new("fallocate").args(["-l", &format!("{gb}G"), SWAP]))?;
    run(Command::new("mkswap").arg(SWAP))?;
    disks::add_to_fstab(SWAP, &format!("{SWAP} none swap sw,nofail 0 0"))?;
    changed(format!("{gb} GB of swap in {SWAP}"));
    run(Command::new("swapon").arg(SWAP)).map(drop)
}

/// For `stellaros options`.
pub fn list(user: &str) -> Vec<(&'static Part, State)> {
    PARTS.iter().map(|p| (p, p.state(user))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_options_are_refused() {
        assert!(find("tools,nonsense", "me").is_err_and(|e| e.0.contains("nonsense")));
        assert!(find("", "me").is_ok_and(|v| v.is_empty()));
    }

    #[test]
    fn security_updates_come_last() {
        let found = find("updates,tools", "me").unwrap();
        let ids: Vec<_> = found.iter().map(|p| p.id).collect();
        assert_eq!(ids, ["tools", "updates"]);
        assert_eq!(PARTS.last().map(|p| p.id), Some("updates"));
    }
}
