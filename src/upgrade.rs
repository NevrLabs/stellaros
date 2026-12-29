//! Brings Ubuntu and Debian to the release StellarOS is made for, one release at a time, with their own tools.

use crate::machine::{Check, GB, Level, bad, is_root, ok, space, text};
use crate::{Error, Result, err, run};
use std::fs;
use std::path::Path;
use std::process::Command;

/// Distribution, release, its code name, and the release that comes next.
const RELEASES: [(&str, &str, &str, Option<&str>); 5] = [
    ("ubuntu", "22.04", "jammy", Some("24.04")),
    ("ubuntu", "24.04", "noble", Some("26.04")),
    ("ubuntu", "26.04", "resolute", None),
    ("debian", "12", "bookworm", Some("13")),
    ("debian", "13", "trixie", None),
];
const JOB: &str = "stellaros-upgrade.service";
/// Holds the release an upgrade goes to, from its first change until it is complete.
const UNFINISHED: &str = "/var/lib/stellaros/upgrading-to";
/// The script, in a file of root's: on a command line, systemd would replace the variables in it.
const SCRIPT_FILE: &str = "/var/lib/stellaros/upgrade.sh";
const RESTART: &str = "/run/reboot-required";

/// Runs apart from the terminal, so a lost connection does not stop it. Can be repeated: it goes on where it stopped.
const SCRIPT: &str = r#"
set -eu
export HOME=/root LC_ALL=C.UTF-8 DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 NEEDRESTART_MODE=l
get() { apt-get -y -o DPkg::Lock::Timeout=600 -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold "$@"; }
is() { (. /etc/os-release; echo "$VERSION_ID"); }

mark() { echo "$TO" >"$UNFINISHED.new"; mv "$UNFINISHED.new" "$UNFINISHED"; sync; }
OLD=/var/lib/stellaros/apt-sources-$FROM_NAME
put_back() { cp -a "$OLD/." /etc/apt/; sync; rm -rf "$OLD"; }

if [ -e "$OLD" ] && [ ! -e "$UNFINISHED" ]; then
  echo "== The last try stopped before it upgraded anything. Its package sources are put back."
  put_back
fi

echo "== 1 of 3: every update for the release that is here now"
# After an interruption the first can fail for want of a package that only the second brings.
dpkg --configure -a || true
get -f install
dpkg --configure -a
get update
get full-upgrade
if [ ! -e "$UNFINISHED" ] && [ -e "$RESTART" ]; then
  echo "== These updates need a restart first. Then run this again."
  exit 75
fi

echo "== 2 of 3: to $DISTRO $TO"
if [ "$DISTRO" = ubuntu ]; then
  if [ "$(is)" != "$TO" ]; then
    get install ubuntu-release-upgrader-core
    mark
    do-release-upgrade -f DistUpgradeViewNonInteractive || true
    if [ "$(is)" != "$TO" ]; then
      # It puts everything back if it cannot start.
      grep -rqs "^[^#]*\b$TO_NAME\b" /etc/apt/sources.list /etc/apt/sources.list.d || rm "$UNFINISHED"
      echo "== Ubuntu's upgrade did not get through. Its own log: /var/log/dist-upgrade/main.log"
      exit 1
    fi
  fi
elif [ ! -e "$UNFINISHED" ]; then
  # A source without the new release stops this here, with nothing changed.
  # -L: a source can be a link, and then the file behind it is what changes.
  rm -rf "$OLD.new" && mkdir "$OLD.new"
  for f in /etc/apt/sources.list /etc/apt/sources.list.d; do [ ! -e "$f" ] || cp -aL "$f" "$OLD.new"; done
  mv "$OLD.new" "$OLD" && sync
  find /etc/apt/sources.list /etc/apt/sources.list.d \( -name '*.list' -o -name '*.sources' \) \
    -exec sed -i --follow-symlinks "s/\b$FROM_NAME\b/$TO_NAME/g" {} + 2>/dev/null || true
  stop() { put_back; get update || true; echo "== $1 Nothing was upgraded."; exit 1; }
  get -o APT::Update::Error-Mode=any update || stop "A package source above has nothing for $TO_NAME yet. Switch it off in /etc/apt, then run this again."
  apt-cache policy base-files | grep -q "Candidate: $TO" || stop "Something in /etc/apt keeps this machine at $FROM_NAME."
  mark
  get upgrade --without-new-pkgs
  get full-upgrade
fi

echo "== 3 of 3: is it complete?"
get full-upgrade
if [ "$(is)" != "$TO" ] || [ -n "$(dpkg --audit)" ]; then
  echo "== Not complete: this is $(is), not $TO, or packages are half installed:"
  dpkg --audit
  exit 1
fi
rm "$UNFINISHED"
touch "$RESTART"
"#;

pub fn release() -> (String, String, String) {
    let all = text("/etc/os-release");
    let get = |k: &str| {
        all.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .unwrap_or_default()
            .trim_matches('"')
            .to_owned()
    };
    (get("ID"), get("VERSION_ID"), get("PRETTY_NAME"))
}
fn running() -> bool {
    // "activating" is a failing exit code, so look at the output only.
    Command::new("systemctl")
        .args(["show", "-p", "ActiveState", "--value", JOB])
        .output()
        .is_ok_and(|o| {
            ["active", "activating"].contains(&String::from_utf8_lossy(&o.stdout).trim())
        })
}
/// The step from this release to the next: distribution, from, its name, to, its name.
type Step = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);
/// An unfinished upgrade counts, not what the machine calls itself halfway.
fn step(id: &str, version: &str, unfinished: &str) -> Option<Step> {
    RELEASES.iter().find_map(|&(d, from, from_name, next)| {
        let to = next?;
        let wanted = if unfinished.is_empty() {
            from == version
        } else {
            to == unfinished
        };
        let to_name = RELEASES.iter().find(|r| r.0 == d && r.1 == to)?.2;
        (d == id && wanted).then_some((d, from, from_name, to, to_name))
    })
}

pub fn check() -> Check {
    let (id, version, name) = release();
    let unfinished = text(UNFINISHED);
    let say = |level, found: String, advice: &str| bad("system", level, found, advice);
    if running() {
        return say(
            Level::Fail,
            format!("{name}, being upgraded right now"),
            &format!("watch it: journalctl -fu {JOB}"),
        );
    }
    if !unfinished.is_empty() {
        return say(
            Level::Fail,
            format!("{name}, and the upgrade to {unfinished} is not complete"),
            "do not restart yet. To go on: sudo stellaros upgrade --yes",
        );
    }
    if Path::new(RESTART).exists() {
        return say(
            Level::Warn,
            format!("{name}, updates wait for a restart"),
            "sudo reboot",
        );
    }
    if let Some((_, _, _, to, _)) = step(&id, &version, "") {
        return say(
            Level::Warn,
            format!("{name}. It can go to {to}"),
            "sudo stellaros upgrade",
        );
    }
    if RELEASES.iter().any(|r| r.0 == id && r.1 == version) {
        ok("system", name)
    } else {
        say(
            Level::Warn,
            format!("{name}, not tested"),
            "made for Ubuntu 26.04 and Debian 13. Can upgrade Ubuntu 22.04 and 24.04, and Debian 12",
        )
    }
}

/// Without `yes` it only says what would happen. Returns after the upgrade, which goes on if this is stopped.
pub fn upgrade(yes: bool) -> Result<()> {
    let (id, version, name) = release();
    let unfinished = text(UNFINISHED);
    let Some((distro, _, from_name, to, to_name)) = step(&id, &version, &unfinished) else {
        return err(format!(
            "nothing to do: there is no upgrade from {name} that I know"
        ));
    };
    if running() {
        return err(format!(
            "an upgrade is running. Watch it: journalctl -fu {JOB}"
        ));
    }
    if unfinished.is_empty() {
        if Path::new(RESTART).exists() {
            return err("updates wait for a restart: sudo reboot. Then run this again");
        }
        let held = run(Command::new("apt-mark").arg("showhold"))?;
        if !held.is_empty() {
            return err(format!(
                "these packages are kept at their version, which can break an upgrade: {}. To release them: sudo apt-mark unhold <name>",
                held.replace('\n', ", ")
            ));
        }
    }
    for (folder, need) in [("/usr", 5 * GB), ("/var", 5 * GB), ("/boot", GB * 3 / 10)] {
        let (free, _) = space(Path::new(folder))?;
        if free < need {
            let short = format!(
                "{folder} has {:.1} GB free, and a whole upgrade needs {:.1}",
                free as f64 / GB as f64,
                need as f64 / GB as f64
            );
            if unfinished.is_empty() {
                return err(short);
            }
            // The rest may need less, and halfway is the worst place to be stuck.
            println!("Careful: {short}. If this stops again, make room first.\n");
        }
    }
    if !yes {
        println!(
            "{name} -> {to}

  - Takes from ten minutes to an hour. Services stop and start meanwhile, so let agents finish first.
  - Your own versions of changed settings files stay.
  - Ubuntu switches package sources of other makers off. On Debian they must have {to_name} too, or nothing starts.
  - There is no way back except a backup.
  - It goes on if your connection drops. At the end you restart the machine yourself.

Nothing is changed yet. To start: sudo stellaros upgrade --yes"
        );
        return Ok(());
    }
    if !is_root() {
        return err("this changes the machine and needs root: sudo stellaros upgrade --yes");
    }
    fs::create_dir_all("/var/lib/stellaros")?;
    fs::write(SCRIPT_FILE, SCRIPT)?;
    println!("You can close this window, it goes on. To watch again: journalctl -fu {JOB}\n");
    let mut log = Command::new("journalctl")
        .args(["-f", "-n0", "-ocat", "-u", JOB])
        .spawn()?;
    // RefuseManualStop: whatever restarts services during an upgrade must leave this one alone.
    let end = Command::new("systemd-run")
        .args(["--quiet", "--wait", "--collect", "--unit", JOB])
        .args(["-p", "RefuseManualStop=yes"])
        .arg(format!("--setenv=DISTRO={distro}"))
        .arg(format!("--setenv=FROM_NAME={from_name}"))
        .arg(format!("--setenv=TO={to}"))
        .arg(format!("--setenv=TO_NAME={to_name}"))
        .arg(format!("--setenv=UNFINISHED={UNFINISHED}"))
        .arg(format!("--setenv=RESTART={RESTART}"))
        .args(["/bin/sh", SCRIPT_FILE])
        .status();
    std::thread::sleep(std::time::Duration::from_secs(1)); // the last lines
    let _ = log.kill();
    let _ = log.wait();
    match end?.code() {
        Some(0) => {
            println!("\nDone. Now restart: sudo reboot. Then: stellaros check");
            Ok(())
        }
        Some(75) => err("restart first: sudo reboot. Then run this again"),
        _ if fs::exists(UNFINISHED)? => Err(Error(
            "the upgrade stopped halfway. Do not restart yet. The reason is above; to go on, run this again".into(),
        )),
        _ => err("the upgrade did not start. The reason is above"),
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn one_release_at_a_time() {
        let to = |id, v, unfinished| step(id, v, unfinished).map(|s| (s.2, s.4));
        assert_eq!(to("ubuntu", "22.04", ""), Some(("jammy", "noble")));
        assert_eq!(to("ubuntu", "24.04", ""), Some(("noble", "resolute")));
        assert_eq!(to("debian", "12", ""), Some(("bookworm", "trixie")));
        // Halfway, the machine may already call itself by the new name.
        assert_eq!(to("ubuntu", "24.04", "24.04"), Some(("jammy", "noble")));
        assert_eq!(to("debian", "13", "13"), Some(("bookworm", "trixie")));
        for (id, v) in [
            ("ubuntu", "26.04"),
            ("ubuntu", "25.10"),
            ("debian", "13"),
            ("linuxmint", "22.04"),
        ] {
            assert_eq!(to(id, v, ""), None);
        }
    }
}
