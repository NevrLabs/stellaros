//! What a person can choose on top of the basics. Each part knows whether it is there, and checks itself after it is added.

use crate::machine::{self, GB, fs_of, room};
use crate::{Result, disks, err, run, upgrade};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

const SWAP: &str = "/var/lib/stellaros/swap";
const UPDATES: &str = "/etc/apt/apt.conf.d/20auto-upgrades";
const SLEEP: [&str; 4] = [
    "sleep.target",
    "suspend.target",
    "hibernate.target",
    "hybrid-sleep.target",
];

#[derive(Serialize)]
pub struct Part {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    #[serde(skip)]
    packages: &'static [&'static str],
}

pub const PARTS: [Part; 6] = [
    Part {
        id: "tools",
        name: "Small tools",
        about: "ripgrep, jq, fd",
        packages: &["ripgrep", "jq", "fd-find"],
    },
    Part {
        id: "x11",
        name: "Agent screens, X11",
        about: "Xvnc and Openbox. Installed, not started",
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
        name: "Agent screens, Wayland",
        about: "labwc and wayvnc, X11 apps too. Installed, not started",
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
        id: "swap",
        name: "Swap",
        about: "up to 8 GB, so one greedy build kills nothing",
        packages: &[],
    },
    Part {
        id: "awake",
        name: "Never sleep",
        about: "for a machine that works while you are away",
        packages: &[],
    },
    Part {
        id: "updates",
        name: "Security updates",
        about: "by themselves, every day",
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

/// The parts with these names, or an error before anything is changed.
pub fn find(ids: &str) -> Result<Vec<&'static Part>> {
    let mut found = vec![];
    for id in ids.split(',').filter(|i| !i.is_empty()) {
        let Some(p) = PARTS.iter().find(|p| p.id == id) else {
            return err(format!("there is no option {id}. See: stellaros options"));
        };
        if let State::No(why) = p.state() {
            return err(format!("{id} is not possible here: {why}"));
        }
        found.push(p);
    }
    Ok(found)
}

fn installed(packages: &[&str]) -> bool {
    // Without names, dpkg-query would answer for every package there is.
    packages.is_empty()
        || run(Command::new("dpkg-query")
            .args(["-W", "-f", "${db:Status-Status}\n"])
            .args(packages))
        .is_ok_and(|o| o.lines().all(|l| l == "installed"))
}

impl Part {
    pub fn state(&self) -> State {
        let there = installed(self.packages)
            && match self.id {
                "swap" => machine::memory_gb("SwapTotal:") > 0.0,
                "awake" => sleeps_never(),
                "updates" => updates_itself(),
                _ => true,
            };
        if there {
            return State::On;
        }
        let (id, version, _) = upgrade::release();
        match (self.id, id.as_str(), version.as_str()) {
            ("wayland", "ubuntu", "22.04") => State::No("needs Ubuntu 24.04 or later".into()),
            ("wayland", "debian", "12") => State::No("needs Debian 13 or later".into()),
            ("swap", ..) if fs_of("/var/lib") == "btrfs" => {
                State::No("this system's disk is btrfs. Use a partition for swap".into())
            }
            _ => State::Off,
        }
    }

    /// Returns what was changed, or nothing if it was there already.
    pub fn add(&self) -> Result<Option<String>> {
        if self.state() == State::On {
            return Ok(None);
        }
        if !installed(self.packages) {
            machine::install(self.packages)?;
        }
        let done = match self.id {
            "swap" => make_swap()?,
            "awake" => {
                run(Command::new("systemctl").arg("mask").args(SLEEP))?;
                "this machine never sleeps".into()
            }
            "updates" => {
                let on = "APT::Periodic::Update-Package-Lists \"1\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n";
                fs::write(UPDATES, on)?;
                format!("security updates install themselves ({UPDATES})")
            }
            _ => format!("installed {}", self.packages.join(", ")),
        };
        if self.state() != State::On {
            return err(format!(
                "{} was set up, but does not work: something else on this machine switches it off",
                self.id
            ));
        }
        Ok(Some(done))
    }
}

pub fn sleeps_never() -> bool {
    // is-enabled answers "masked" with a failing exit code, so look at the output only.
    Command::new("systemctl")
        .arg("is-enabled")
        .args(SLEEP)
        .output()
        .is_ok_and(|o| {
            let out = String::from_utf8_lossy(&o.stdout);
            out.lines().count() == SLEEP.len() && out.lines().all(|l| l.starts_with("masked"))
        })
}

pub fn updates_itself() -> bool {
    run(Command::new("apt-config").args(["dump", "APT::Periodic::Unattended-Upgrade"]))
        .is_ok_and(|o| o.contains("\"1\""))
        && Path::new("/usr/bin/unattended-upgrade").exists()
}

fn make_swap() -> Result<String> {
    let want = (machine::memory_gb("MemTotal:").ceil() as u64).clamp(2, 8);
    let gb = want.min(room()? / GB);
    if gb == 0 {
        return err("no room for swap: this system's disk must keep 20% free");
    }
    // Whoever can read it can read the memory of every program.
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(SWAP)?;
    run(Command::new("chmod").args(["600", SWAP]))?;
    run(Command::new("fallocate").args(["-l", &format!("{gb}G"), SWAP]))?;
    run(Command::new("mkswap").args(["-q", SWAP]))?;
    disks::add_to_fstab(SWAP, &format!("{SWAP} none swap sw,nofail 0 0"))?;
    run(Command::new("swapon").arg(SWAP))?;
    Ok(format!("{gb} GB of swap in {SWAP}"))
}

/// For `stellaros options`.
pub fn list() -> Vec<(&'static Part, State)> {
    PARTS.iter().map(|p| (p, p.state())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_options_are_refused() {
        assert!(find("tools,nonsense").is_err_and(|e| e.0.contains("nonsense")));
        assert!(find("").is_ok_and(|v| v.is_empty()));
    }
}
