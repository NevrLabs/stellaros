//! What a person can choose on top of the basics. Each part knows whether it is there, and checks itself after it is added.

use crate::machine::{self, AGENTS, GB, changed, fs_of, room};
use crate::{Result, disks, err, run};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Command;

const SWAP: &str = "/var/lib/stellaros/swap";
const UPDATES: &str = "/etc/apt/apt.conf.d/20auto-upgrades";
const TIMERS: [&str; 2] = ["apt-daily.timer", "apt-daily-upgrade.timer"];
/// Nix, and what it made of our list. What is in there belongs to root, so everyone may run it.
pub const NIX: &str = "/nix/var/nix/profiles/default/bin/nix";
const LIST: &str = "/nix/var/nix/profiles/stellaros";
/// Where the list comes from. Only versions that passed the full test get there.
const SOURCE: &str = "github:NevrLabs/stellaros";
const INSTALLER: (&str, &str) = (
    "https://github.com/NixOS/nix-installer/releases/download/2.35.4/nix-installer-x86_64-linux",
    "60f39200fc2690bcf4da7ba3f8b2e4dee0118f487bc9f41cd4e153d1a02dce77",
);
const FEATURES: &str = "extra-experimental-features = nix-command flakes";
/// Lets the browsers from the list use their sandbox, where Ubuntu forbids it. Copies, because AppArmor goes by a
/// file's date, and in the Nix store all have the same. One line, because the daily service runs it too.
const RULES: &str = "[ -e /etc/apparmor.d/abi/4.0 ] && [ -e /sys/module/apparmor ] || exit 0; \
    for f in /nix/var/nix/profiles/stellaros/etc/apparmor.d/*; do \
    [ -e \"$f\" ] || continue; t=/etc/apparmor.d/${f##*/}; \
    cp \"$f\" \"$t\" && apparmor_parser -r \"$t\" || exit 1; done";
const RENEWAL: &str = "/etc/systemd/system/stellaros-renew.service";
const RENEW: &str = "stellaros-renew.timer";
const TIMER: (&str, &str) = (
    "/etc/systemd/system/stellaros-renew.timer",
    "[Unit]\nDescription=Newer versions of what stellaros installed, every day\n\n[Timer]\nOnCalendar=daily\nRandomizedDelaySec=4h\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n",
);
const KACHE: (&str, &str) = (
    "/etc/kache/config.toml",
    "# On the agents' disk, because only there it shares its files with the repos.\n[cache]\nlocal_store = \"/srv/agents/.kache\"\n",
);
/// What `npm install -g`, `uv tool`, `cargo install` and `go install` add, for whoever logs in. Last, so that it hides nothing.
const LOGIN: (&str, &str) = (
    "/etc/profile.d/stellaros.sh",
    "PATH=\"$PATH:$HOME/.local/bin:$HOME/.cargo/bin:$HOME/go/bin\"\n",
);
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
    /// From Ubuntu or Debian.
    #[serde(skip)]
    packages: &'static [&'static str],
    /// From our list, where the part has the same name. Linked in /usr/local/bin, so that a service finds them too.
    #[serde(skip)]
    pub programs: &'static [&'static str],
}

pub const PARTS: [Part; 10] = [
    Part {
        id: "x11",
        name: "X11 screens",
        about: "Xvnc and Openbox, for agents. Installed, not started",
        short: "Xvnc and Openbox",
        group: "Screens",
        place: "/nix, /usr/local",
        undo: "see the README",
        advised: true,
        packages: &["fontconfig", "fonts-dejavu-core"],
        programs: &[
            "Xvnc", "openbox", "xdotool", "import", "identify", "convert",
        ],
    },
    Part {
        id: "wayland",
        name: "Wayland screens",
        about: "labwc and wayvnc, for agents, X11 apps too. Installed, not started",
        short: "labwc and wayvnc",
        group: "Screens",
        place: "/nix, /usr/local",
        undo: "see the README",
        advised: true,
        packages: &["fontconfig", "fonts-dejavu-core"],
        programs: &["labwc", "wayvnc", "wayvncctl", "Xwayland", "wtype", "grim"],
    },
    Part {
        id: "tools",
        name: "Small tools",
        about: "ripgrep, jq, fd",
        short: "rg, jq, fd",
        group: "Dependencies",
        place: "/nix, /usr/local",
        undo: "see the README",
        advised: true,
        packages: &[],
        programs: &["rg", "jq", "fd"],
    },
    Part {
        id: "languages",
        name: "Node, Bun, Go, uv",
        about: "current versions, and uv gets Python. go.mod can ask for a newer Go",
        short: "uv gets Python",
        group: "Dependencies",
        place: "/nix, /usr/local",
        undo: "see the README",
        advised: true,
        packages: &[],
        programs: &[
            "node", "npm", "npx", "bun", "bunx", "go", "gofmt", "uv", "uvx",
        ],
    },
    Part {
        id: "rust",
        name: "Rust with kache",
        about: "stable Rust, a C compiler, and one build cache for all projects",
        short: "one build cache",
        group: "Dependencies",
        place: "/nix, /usr/local",
        undo: "see the README",
        advised: true,
        packages: &["build-essential", "pkg-config"],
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
    },
    Part {
        id: "chrome",
        name: "Chrome",
        about: "from Google. Also brings what Playwright's own Chromium needs to run",
        short: "for Playwright too",
        group: "Browsers",
        place: "/nix, /usr/local",
        undo: "see the README",
        advised: true,
        packages: &[
            "libnss3",
            "libgbm1",
            "libgtk-3-bin",
            "libasound2-dev",
            "fonts-dejavu-core",
        ],
        programs: &["google-chrome-stable"],
    },
    Part {
        id: "firefox",
        name: "Firefox",
        about: "from Mozilla, not as a snap",
        short: "not as a snap",
        group: "Browsers",
        place: "/nix, /usr/local",
        undo: "see the README",
        advised: false,
        packages: &["fontconfig", "fonts-dejavu-core"],
        programs: &["firefox"],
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
        programs: &[],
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
        programs: &[],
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
        programs: &[],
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
fn link(program: &str) -> String {
    format!("/usr/local/bin/{program}")
}
fn from_list(program: &str) -> String {
    format!("{LIST}/bin/{program}")
}
fn is_ours(program: &str) -> bool {
    fs::read_link(link(program)).is_ok_and(|to| to == Path::new(&from_list(program)))
}
fn nix(args: &[&str]) -> Result<String> {
    run(Command::new(NIX).env("NIX_CONFIG", FEATURES).args(args))
}
fn install_nix() -> Result<()> {
    if Path::new(NIX).exists() {
        return Ok(());
    }
    machine::install(&["curl", "ca-certificates"])?;
    fs::create_dir_all("/var/lib/stellaros")?;
    let file = "/var/lib/stellaros/nix-installer";
    run(Command::new("curl").args(["-fsSL", "--proto", "=https", "-o", file, INSTALLER.0]))?;
    if !run(Command::new("sha256sum").arg(file))?.starts_with(INSTALLER.1) {
        return err("the download of Nix is not the one we know, so it is not used");
    }
    fs::set_permissions(file, fs::Permissions::from_mode(0o755))?;
    let args = [
        "install",
        "linux",
        "--no-confirm",
        "--no-modify-profile",
        "--extra-conf",
        FEATURES,
    ];
    run(Command::new(file).args(args))?;
    fs::remove_file(file)?;
    // rustup uses nix-store to keep what its toolchains need.
    for p in ["nix", "nix-store", "nix-shell", "nix-build"] {
        if fs::symlink_metadata(link(p)).is_err() {
            std::os::unix::fs::symlink(Path::new(NIX).with_file_name(p), link(p))?;
        }
    }
    changed("installed Nix in /nix");
    Ok(())
}
/// The daily service. In a unit, a dollar sign is written twice.
fn renewal() -> String {
    let rules = RULES.replace('$', "$$");
    format!(
        "[Unit]\nDescription=Newer versions of what stellaros installed\nWants=network-online.target\nAfter=network-online.target\n\n[Service]\nType=oneshot\nNice=19\nIOSchedulingClass=idle\nEnvironment=\"NIX_CONFIG={FEATURES}\"\nExecStart={NIX} profile upgrade --all --refresh --profile {LIST}\nExecStart=/bin/sh -c '{rules}'\nExecStart={NIX} profile wipe-history --older-than 14d --profile {LIST}\nExecStart={NIX} store gc\n"
    )
}
pub fn renews_daily() -> bool {
    machine::text(RENEWAL) == renewal().trim() && units("is-enabled", "enabled", &[RENEW])
}
fn renew_daily() -> Result<()> {
    if renews_daily() {
        return Ok(());
    }
    write((RENEWAL, &renewal()))?;
    write(TIMER)?;
    run(Command::new("systemctl").arg("daemon-reload"))?;
    run(Command::new("systemctl").args(["enable", "-q", "--now", RENEW]))?;
    changed("programs from our list are renewed every day");
    Ok(())
}
/// Does the rule for this browser fit the version that is there?
fn may_sandbox(browser: &str) -> bool {
    let rule = format!("/etc/apparmor.d/stellaros-{browser}");
    let needed = ["/etc/apparmor.d/abi/4.0", "/sys/module/apparmor"];
    !needed.iter().all(|p| Path::new(p).exists())
        || fs::read(&rule).ok() == fs::read(format!("{LIST}{rule}")).ok()
}
/// An error if that cannot be told, or can never be.
fn rust_is_there(user: &str) -> Result<bool> {
    let script = format!("rustc --version && test -f {AGENTS}/.cargo/config.toml");
    Ok(run(as_user(user, "sh")?.args(["-c", &script])).is_ok())
}
/// The person's own version and settings stay.
fn add_rust(user: &str) -> Result<()> {
    if !Path::new(KACHE.0).exists() {
        write(KACHE)?;
    }
    eprintln!("installing Rust for {user}. This can take minutes ...");
    let script = format!(
        "rustc --version || rustup default stable; mkdir -p {AGENTS}/.cargo && cd {AGENTS}/.cargo && {{ test -f config.toml || printf '[build]\\nrustc-wrapper = \"kache\"\\n' >config.toml; }}"
    );
    run(as_user(user, "sh")?.args(["-c", &script]))?;
    changed(format!(
        "Rust for {user}, and kache for all projects in {AGENTS}"
    ));
    Ok(())
}

impl Part {
    /// `user` is who the agents run as.
    pub fn state(&self, user: &str) -> State {
        let rust = if self.id == "rust" {
            match rust_is_there(user) {
                Err(e) => return State::No(e.0),
                Ok(there) => there,
            }
        } else {
            true
        };
        let there = installed(self.packages)
            && self
                .programs
                .iter()
                .all(|p| is_ours(p) && Path::new(&from_list(p)).exists())
            && match self.id {
                "swap" => machine::memory_gb("SwapTotal:") > 0.0,
                "awake" => sleeps_never(),
                "updates" => updates_itself(),
                "chrome" | "firefox" => may_sandbox(self.id),
                _ => rust,
            };
        if there {
            return State::On;
        }
        if self.id == "swap" && swap_on_btrfs() {
            return State::No("its file would be on btrfs. Use a partition for swap".into());
        }
        if !self.programs.is_empty() && Path::new("/nix").exists() && !Path::new(NIX).exists() {
            return State::No(format!("there is a /nix already, but no {NIX}"));
        }
        let in_the_way = |p: &&&str| fs::symlink_metadata(link(p)).is_ok() && !is_ours(p);
        match self.programs.iter().find(in_the_way) {
            Some(p) => State::No(format!(
                "{} is there already, and not from stellaros",
                link(p)
            )),
            None => State::Off,
        }
    }

    fn add_programs(&self) -> Result<()> {
        install_nix()?;
        if self
            .programs
            .iter()
            .any(|p| !Path::new(&from_list(p)).exists())
        {
            eprintln!("fetching {}. This can take minutes ...", self.name);
            // One that was added by an older list may lack something.
            let _ = nix(&["profile", "remove", "--profile", LIST, self.id]);
            // The test brings the list it tests.
            let source = std::env::var("STELLAROS_LIST").unwrap_or(SOURCE.into());
            let what = format!("{source}#{}", self.id);
            nix(&["profile", "add", "--profile", LIST, &what])?;
        }
        for p in self.programs.iter().filter(|p| !is_ours(p)) {
            std::os::unix::fs::symlink(from_list(p), link(p))?;
        }
        run(Command::new("sh").args(["-c", RULES]))?;
        if ["languages", "rust"].contains(&self.id) {
            write(LOGIN)?;
        }
        changed(format!("{} from our list", self.programs.join(", ")));
        // Ubuntu's own updates do not know them.
        if apt_updates_itself() {
            renew_daily()?;
        }
        Ok(())
    }

    /// Says what it changed, as it goes.
    pub fn add(&self, user: &str) -> Result<()> {
        if self.state(user) == State::On {
            return Ok(());
        }
        if !installed(self.packages) {
            machine::install(self.packages)?;
            changed(format!("installed {}", self.packages.join(", ")));
        }
        if !self.programs.is_empty() {
            self.add_programs()?;
        }
        match self.id {
            "rust" => add_rust(user)?,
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
                if Path::new(LIST).exists() {
                    renew_daily()?;
                }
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

pub fn sleeps_never() -> bool {
    units("is-enabled", "masked", &SLEEP)
}

/// The system, and what came from our list.
pub fn updates_itself() -> bool {
    apt_updates_itself() && (!Path::new(LIST).exists() || renews_daily())
}
fn apt_updates_itself() -> bool {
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
