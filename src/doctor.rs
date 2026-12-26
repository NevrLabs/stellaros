//! Checks a machine for agent work, and with `fix` sets it up. Checking changes nothing and needs no root.

use crate::{Error, Result, Stellaros, err, free, fs_type, new_id, pg, run};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

const INSTALLED: &str = "/usr/local/bin/stellaros";
const SYSCTL: &str = "/etc/sysctl.d/90-stellaros.conf";
const APPARMOR: &str = "/etc/apparmor.d/stellaros";
const UNIT: &str = "/etc/systemd/system/stellaros-storage.service";
const GB: u64 = 1 << 30;

/// Kernel settings that agents run into at Ubuntu's defaults. Values already higher are left alone.
const SETTINGS: [(&str, u64, &str); 3] = [
    (
        "fs.inotify.max_user_watches",
        524_288,
        "dev servers and agents watch many files",
    ),
    (
        "fs.inotify.max_user_instances",
        1024,
        "every dev server and agent needs a few",
    ),
    (
        "vm.max_map_count",
        1_048_576,
        "browsers and databases side by side",
    ),
];

#[derive(Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

#[derive(Serialize)]
pub struct Check {
    pub name: &'static str,
    pub level: Level,
    pub found: String,
    /// What to do about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
}

fn ok(name: &'static str, found: impl Into<String>) -> Check {
    Check {
        name,
        level: Level::Ok,
        found: found.into(),
        advice: None,
    }
}
fn bad(
    name: &'static str,
    level: Level,
    found: impl Into<String>,
    advice: impl Into<String>,
) -> Check {
    Check {
        name,
        level,
        found: found.into(),
        advice: Some(advice.into()),
    }
}

/// The name of whoever runs this. `$USER` is not always set in a service.
pub fn me() -> Result<String> {
    run(Command::new("id").arg("-un"))
}
pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}
fn has(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p)
            .chain(["/usr/sbin".into(), "/sbin".into()])
            .any(|d| d.join(program).is_file())
    })
}
fn text(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap_or_default().trim().to_owned()
}
fn setting(name: &str) -> u64 {
    text(Path::new("/proc/sys").join(name.replace('.', "/")))
        .parse()
        .unwrap_or(0)
}
fn image(root: &Path) -> PathBuf {
    root.join("trees.btrfs")
}
/// The loop device under `trees`, if it is an image.
fn loop_of(trees: &Path) -> Option<String> {
    let source = run(Command::new("findmnt")
        .args(["-no", "SOURCE", "-T"])
        .arg(trees))
    .ok()?;
    source
        .strip_prefix("/dev/")
        .filter(|s| s.starts_with("loop"))
        .map(|s| s.split('[').next().unwrap_or(s).to_owned())
}
fn backing(l: &str) -> PathBuf {
    text(format!("/sys/block/{l}/loop/backing_file")).into()
}
fn home(user: &str) -> PathBuf {
    let line = run(Command::new("getent").args(["passwd", user])).unwrap_or_default();
    line.split(':').nth(5).unwrap_or("/nonexistent").into()
}

/// `user` is who the Stellarc daemon and its agents run as. `projects` must be ready for new workspaces, and so must
/// those in the daemon's settings.
pub fn check(root: &Path, user: &str, projects: &[String]) -> Vec<Check> {
    let mut v = vec![kernel(), tools()];
    v.extend(storage(root, user));
    v.push(isolation(user));
    v.push(postgres());
    v.push(settings());
    v.extend([memory(), clock(), awake(), updates(), browsers()]);
    let (daemon, mut names) = daemon(user);
    v.push(daemon);
    names.extend_from_slice(projects);
    names.sort();
    names.dedup();
    let s = Stellaros { root: root.into() };
    for n in names {
        v.push(match s.project(&n).and_then(|p| s.prepared(&n, &p)) {
            Ok(_) => ok("project", format!("{n} is ready")),
            Err(e) => bad(
                "project",
                Level::Fail,
                e.0,
                format!(
                    "describe it in {}/projects/{n}.toml, then: stellaros refresh {n}",
                    root.display()
                ),
            ),
        });
    }
    v
}

fn kernel() -> Check {
    let release = text("/proc/sys/kernel/osrelease");
    let mut n = release
        .split(['.', '-'])
        .map(|x| x.parse::<u32>().unwrap_or(0));
    let version = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    // File::lock, id-mapped mounts and simple quotas are all there; older kernels are simply not tested.
    if version >= (6, 8) {
        ok("kernel", release)
    } else {
        bad(
            "kernel",
            Level::Warn,
            release,
            "tested on 7.0 (Ubuntu 26.04); 6.8 is the oldest we expect to work",
        )
    }
}

fn tools() -> Check {
    let missing: Vec<&str> = ["git", "btrfs"].into_iter().filter(|t| !has(t)).collect();
    if missing.is_empty() {
        ok("tools", "git, btrfs")
    } else {
        bad(
            "tools",
            Level::Fail,
            format!("missing: {}", missing.join(", ")),
            "sudo stellaros doctor --fix",
        )
    }
}

fn storage(root: &Path, user: &str) -> Vec<Check> {
    let trees = root.join("trees");
    let make = "sudo stellaros doctor --fix --size 50 (GB, for repos and their copies)";
    if fs_type(&trees).unwrap_or_default() != "btrfs" {
        return vec![bad(
            "storage",
            Level::Fail,
            format!("{} is not on btrfs", trees.display()),
            make,
        )];
    }
    let mut v = vec![];
    let owner = fs::metadata(&trees).map_or(0, |m| m.uid());
    let uid = run(Command::new("id").args(["-u", user])).unwrap_or_default();
    v.push(if owner.to_string() == uid {
        ok("storage", format!("{} is on btrfs", trees.display()))
    } else {
        bad(
            "storage",
            Level::Fail,
            format!(
                "{} belongs to user number {owner}, not to {user}",
                trees.display()
            ),
            "sudo stellaros doctor --fix",
        )
    });
    let options = run(Command::new("findmnt")
        .args(["-no", "OPTIONS", "-T"])
        .arg(&trees))
    .unwrap_or_default();
    if !options.contains("user_subvol_rm_allowed") {
        v.push(bad(
            "fast delete",
            Level::Warn,
            "copies are deleted file by file",
            "add the mount option user_subvol_rm_allowed",
        ));
    }
    if let Some(l) = loop_of(&trees) {
        v.push(image_check(root, &l));
    }
    let db = root.join("db");
    v.push(match reflinks(&db) {
        Some(true) => ok(
            "database copies",
            format!(
                "{} shares space between copies ({})",
                db.display(),
                fs_type(&db).unwrap_or_default()
            ),
        ),
        Some(false) => bad(
            "database copies",
            Level::Fail,
            format!("{} cannot share space between copies", db.display()),
            "put it on XFS, or: sudo stellaros doctor --fix",
        ),
        None => bad(
            "database copies",
            Level::Warn,
            format!("{} cannot be tried as this user", db.display()),
            format!("run the doctor as {user}"),
        ),
    });
    let mut space = [&trees, &db].map(|d| (free(d).unwrap_or(0.0) * 100.0) as u32);
    space.sort_unstable();
    v.push(if space[0] >= 20 {
        ok("space", format!("{}% free", space[0]))
    } else {
        // Only a warning: the daemon must still start, because its sweep is what frees space.
        bad(
            "space",
            Level::Warn,
            format!("{}% free", space[0]),
            "no new workspaces below 20%. See: stellaros list",
        )
    });
    v
}

/// A full disk under the image, or one disk clean-up inside it, must not be able to break it.
fn image_check(root: &Path, l: &str) -> Check {
    let block = text(format!("/sys/block/{l}/queue/discard_max_bytes"));
    let backing = backing(l);
    if backing != image(root).canonicalize().unwrap_or_default() {
        return bad(
            "image",
            Level::Fail,
            format!(
                "the workspaces are on {}, not on {}",
                backing.display(),
                image(root).display()
            ),
            "unmount it, then: sudo stellaros mount",
        );
    }
    // `cp` shares space by default, so a plain copy of the image undoes the reservation. Only root can look.
    let extents = if is_root() {
        run(Command::new("filefrag").arg("-v").arg(image(root)))
    } else {
        Ok(String::new())
    };
    if let Err(e) = &extents {
        return bad(
            "image",
            Level::Warn,
            format!("cannot tell whether a copy shares its space: {e}"),
            "sudo apt install e2fsprogs",
        );
    }
    if extents.is_ok_and(|o| o.contains("shared")) {
        return bad(
            "image",
            Level::Fail,
            "a copy of it shares its space, so the space is no longer reserved",
            format!("delete the other copy of {}", image(root).display()),
        );
    }
    let reserved = is_reserved(&image(root));
    match (reserved, block == "0") {
        (true, true) => ok("image", "space reserved, and protected from disk clean-up"),
        (true, false) => bad(
            "image",
            Level::Fail,
            "the next disk clean-up (fstrim) gives its reserved space away",
            "sudo stellaros mount",
        ),
        (false, _) => bad(
            "image",
            Level::Fail,
            "its space is not fully reserved: if the disk fills up, all workspaces turn read-only",
            "sudo stellaros doctor --fix",
        ),
    }
}

fn reflinks(dir: &Path) -> Option<bool> {
    let a = dir.join(format!(".probe-{}", new_id().ok()?));
    let b = a.with_extension("copy");
    fs::write(&a, [1u8; 8192]).ok()?;
    let good = run(Command::new("cp").arg("--reflink=always").arg(&a).arg(&b)).is_ok();
    let _ = (fs::remove_file(a), fs::remove_file(b));
    Some(good)
}

fn isolation(user: &str) -> Check {
    let good = if is_root() {
        // The permission belongs to the installed copy, not to whichever one was started.
        let me = if Path::new(INSTALLED).exists() {
            Ok(INSTALLED.into())
        } else {
            std::env::current_exe()
        };
        me.is_ok_and(|me| {
            run(Command::new("runuser")
                .args(["-u", user, "--"])
                .arg(me)
                .arg("can-isolate"))
            .is_ok()
        })
    } else {
        pg::can_isolate()
    };
    if good {
        ok("isolation", "database copies can run without network")
    } else {
        bad(
            "isolation",
            Level::Fail,
            "database copies cannot be cut off from the network, so they will not start",
            "sudo stellaros doctor --fix",
        )
    }
}

fn postgres() -> Check {
    let mut v: Vec<String> = fs::read_dir("/usr/lib/postgresql")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("bin/pg_basebackup").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    if v.is_empty() {
        bad(
            "postgres",
            Level::Warn,
            "not installed",
            "only needed for projects with a database: install the version the live one runs",
        )
    } else {
        ok("postgres", v.join(", "))
    }
}

fn settings() -> Check {
    let low: Vec<String> = SETTINGS
        .iter()
        .filter(|(n, want, _)| setting(n) < *want)
        .map(|(n, want, why)| format!("{n} is {}, want {want} ({why})", setting(n)))
        .collect();
    if low.is_empty() {
        ok("kernel settings", "fit for many agents")
    } else {
        bad(
            "kernel settings",
            Level::Warn,
            low.join("; "),
            "sudo stellaros doctor --fix",
        )
    }
}

fn memory() -> Check {
    let info = text("/proc/meminfo");
    let gb = |k: &str| {
        info.lines()
            .find_map(|l| l.strip_prefix(k))
            .and_then(|l| l.split_whitespace().next())
            .and_then(|n| n.parse::<f64>().ok())
            .unwrap_or(0.0)
            / f64::from(1 << 20)
    };
    let (total, swap) = (gb("MemTotal:"), gb("SwapTotal:"));
    let found = format!("{total:.0} GB, {swap:.0} GB swap");
    if swap > 0.0 {
        ok("memory", found)
    } else {
        bad(
            "memory",
            Level::Warn,
            found,
            "without swap, one greedy build gets something killed at once. Add a few GB, or zram",
        )
    }
}

fn clock() -> Check {
    match run(Command::new("timedatectl").args(["show", "-p", "NTPSynchronized", "--value"]))
        .as_deref()
    {
        Ok("yes") => ok("clock", "synchronized"),
        _ => bad(
            "clock",
            Level::Warn,
            "not synchronized",
            "logins and certificates fail when the clock is off: sudo timedatectl set-ntp true",
        ),
    }
}

fn awake() -> Check {
    // is-enabled answers "masked" with a failing exit code, so look at the output only.
    let out = Command::new("systemctl")
        .args(["is-enabled", "sleep.target"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    if out.starts_with("masked") {
        ok("sleep", "never")
    } else {
        bad(
            "sleep",
            Level::Warn,
            "this machine may fall asleep, and agents with it",
            "if it is a server: sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target",
        )
    }
}

fn updates() -> Check {
    let on = run(Command::new("apt-config").args(["dump", "APT::Periodic::Unattended-Upgrade"]))
        .is_ok_and(|o| o.contains("\"1\""))
        && Path::new("/usr/bin/unattended-upgrade").exists();
    if on {
        ok("security updates", "automatic")
    } else {
        bad(
            "security updates",
            Level::Warn,
            "not automatic",
            "sudo apt install unattended-upgrades && sudo dpkg-reconfigure -plow unattended-upgrades",
        )
    }
}

fn browsers() -> Check {
    if setting("kernel.apparmor_restrict_unprivileged_userns") == 0 {
        return ok("browser sandbox", "allowed");
    }
    bad(
        "browser sandbox",
        Level::Warn,
        "Ubuntu blocks the sandbox of downloaded browsers (Playwright, Electron)",
        "not changed for you, because it protects the whole machine. To allow it: sysctl kernel.apparmor_restrict_unprivileged_userns=0",
    )
}

/// The Stellarc daemon's own settings, and the projects they name.
fn daemon(user: &str) -> (Check, Vec<String>) {
    const NAME: &str = "stellarc daemon";
    let home = home(user);
    let file = std::env::var_os("STELLARC_NODE_CONFIG")
        .map_or_else(|| home.join(".config/stellarc/node.json"), PathBuf::from);
    let Ok(raw) = fs::read(&file) else {
        let advice = "set it up as in apps/stellarc-node/README.md in the Stellarc repo";
        return (
            bad(NAME, Level::Warn, format!("no {}", file.display()), advice),
            vec![],
        );
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return (
            bad(
                NAME,
                Level::Fail,
                format!("{} is not valid JSON", file.display()),
                "correct it",
            ),
            vec![],
        );
    };
    let projects = json["stellaros"]["projects"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, p)| p.as_str().map(str::to_owned))
        .collect();
    let open = fs::metadata(&file).is_ok_and(|m| m.permissions().mode() & 0o077 != 0);
    if json.get("token").is_some() && open {
        return (
            bad(
                NAME,
                Level::Fail,
                "other users can read the machine's token",
                format!("chmod 600 {}", file.display()),
            ),
            projects,
        );
    }
    let mut missing = vec![];
    for (name, spec) in json["harnesses"].as_object().into_iter().flatten() {
        let command = spec["command"].as_str().unwrap_or(match name.as_str() {
            "claude-code" | "codex" => "npx",
            other => other,
        });
        let there = if command.contains('/') {
            Path::new(command).exists()
        } else {
            has(command)
                || [".local/bin", ".bun/bin"]
                    .iter()
                    .any(|d| home.join(d).join(command).exists())
        };
        if !there {
            missing.push(format!("{name} ({command})"));
        }
    }
    let check = if missing.is_empty() {
        ok(NAME, "configured, and its agents are installed")
    } else {
        bad(
            NAME,
            Level::Warn,
            format!("not found: {}", missing.join(", ")),
            "install them, or take them out of node.json",
        )
    };
    (check, projects)
}

/// Sets up what [`check`] marks as fixable. Returns what was changed. Safe to repeat.
pub fn fix(root: &Path, user: &str, size_gb: Option<u64>) -> Result<Vec<String>> {
    if !is_root() {
        return err("--fix changes the machine and needs root: sudo stellaros doctor --fix");
    }
    if user == "root" || run(Command::new("id").args(["-u", user])).is_err() {
        return err("say who the agents run as: --user <name>, and not root");
    }
    if !root.is_absolute()
        || root.components().count() < 3
        || root.to_string_lossy().contains(char::is_whitespace)
    {
        return err("the folder must be an absolute path like /var/lib/stellaros, without spaces");
    }
    // One at a time: two would install and make the image over each other.
    let lock = fs::File::create("/run/stellaros-doctor.lock")?;
    lock.lock()?;
    // ponytail: one storage folder per machine. A second one needs its own unit name.
    let unit = text(UNIT);
    if !unit.is_empty()
        && !unit
            .lines()
            .any(|l| l == format!("RequiresMountsFor={}", root.display()))
    {
        return err(format!(
            "this machine already has its storage elsewhere, see {UNIT}"
        ));
    }
    let mut done = vec![];
    if !has("git") || !has("btrfs") {
        run(Command::new("apt-get")
            .args(["install", "-y", "-q", "git", "btrfs-progs"])
            .env("DEBIAN_FRONTEND", "noninteractive"))?;
        done.push("installed git and btrfs-progs".into());
    }

    // The storage service runs this program as root, so it must be a copy that only root can change.
    let me = std::env::current_exe()?;
    if me != Path::new(INSTALLED) && fs::read(&me)? != fs::read(INSTALLED).unwrap_or_default() {
        let tmp = format!("{INSTALLED}.new");
        fs::copy(&me, &tmp)?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        fs::rename(&tmp, INSTALLED)?;
        done.push(format!("installed {INSTALLED}"));
    }

    let trees = root.join("trees");
    fs::create_dir_all(&trees)?;
    fs::create_dir_all(root.join("db"))?;
    if fs_type(&trees)? != "btrfs" {
        if !image(root).exists() {
            let Some(size) = size_gb else {
                return err("say how much space repos and their copies may take: --size <GB>");
            };
            make_image(root, size)?;
            done.push(format!("reserved {size} GB in {}", image(root).display()));
        }
        fs::write(
            UNIT,
            format!(
                "[Unit]\nDescription=Storage for agent workspaces\nRequiresMountsFor={0}\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart={INSTALLED} --root {0} mount\n\n[Install]\nWantedBy=multi-user.target\n",
                root.display()
            ),
        )?;
        run(Command::new("systemctl").arg("daemon-reload"))?;
        run(Command::new("systemctl").args(["enable", "-q", "stellaros-storage.service"]))?;
        mount(root)?;
        run(Command::new("systemctl").args(["start", "stellaros-storage.service"]))?;
        done.push(format!(
            "mounted {}, now and at every start",
            trees.display()
        ));
    } else if image(root).exists() {
        mount(root)?;
    }
    // Databases go on the disk itself if copies can share space there, else into the btrfs volume: slower, but instant copies.
    let db = root.join("db");
    if reflinks(&db) == Some(false) {
        if fs::read_dir(&db)?.next().is_some() {
            return err(format!(
                "{} cannot share space between copies and is not empty; move it to XFS yourself",
                db.display()
            ));
        }
        fs::create_dir_all(trees.join("db"))?;
        fs::remove_dir(&db)?;
        std::os::unix::fs::symlink("trees/db", &db)?;
        done.push("database copies live in the btrfs volume (this disk cannot share space; XFS would be faster)".into());
    }
    // The folder itself stays root's: whoever owns it could swap the image that root mounts.
    run(Command::new("chown").args(["-h", "root:root"]).arg(root))?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o755))?;
    let mut given = false;
    for d in ["trees", "trees/db", "db", "state", "projects", "sock"].map(|d| root.join(d)) {
        if !d.exists() {
            if d.ends_with("trees/db") {
                continue;
            }
            fs::DirBuilder::new().mode(0o700).create(&d)?;
        }
        // -h and stat without -L: never follow a link that the user may have put there.
        if run(Command::new("stat").args(["-c", "%U"]).arg(&d))? != user {
            run(Command::new("chown")
                .args(["-h", &format!("{user}:")])
                .arg(&d))?;
            given = true;
        }
    }
    if given {
        done.push(format!(
            "the folders in {} belong to {user}",
            root.display()
        ));
    }

    let low: Vec<_> = SETTINGS
        .iter()
        .filter(|(n, want, _)| setting(n) < *want)
        .collect();
    if !low.is_empty() {
        // Keep lines from an earlier run: those settings look fine now only because of them.
        let mut lines = text(SYSCTL);
        for (n, want, why) in &low {
            lines += &format!("\n# {why}\n{n} = {want}");
        }
        fs::write(SYSCTL, lines.trim_start().to_owned() + "\n")?;
        run(Command::new("sysctl").args(["-q", "-p", SYSCTL]))?;
        done.push(format!(
            "raised {} in {SYSCTL}",
            low.iter().map(|(n, ..)| *n).collect::<Vec<_>>().join(", ")
        ));
    }
    if isolation(user).level != Level::Ok
        && setting("kernel.apparmor_restrict_unprivileged_userns") != 0
    {
        fs::write(
            APPARMOR,
            format!(
                "# Lets stellaros start database copies without network.\nabi <abi/4.0>,\ninclude <tunables/global>\nprofile stellaros {INSTALLED} flags=(unconfined) {{\n  userns,\n}}\n"
            ),
        )?;
        run(Command::new("apparmor_parser").args(["-r", APPARMOR]))?;
        done.push(format!(
            "allowed {INSTALLED} to cut programs off from the network ({APPARMOR})"
        ));
    }
    Ok(done)
}

fn make_image(root: &Path, size_gb: u64) -> Result<()> {
    let out = run(Command::new("df")
        .args(["-B1", "--output=avail,size"])
        .arg(root))?;
    let n: Vec<u64> = out
        .lines()
        .last()
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    let [avail, total] = n[..] else {
        return err("cannot read the free space");
    };
    let size = size_gb.saturating_mul(GB);
    if size_gb == 0 || avail.saturating_sub(size) < total / 5 {
        return err(format!(
            "{size_gb} GB would leave less than 20% of this disk free. At most {} GB",
            avail.saturating_sub(total / 5) / GB
        ));
    }
    let tmp = root.join("trees.btrfs.new"); // only a finished image gets the real name
    let _ = fs::remove_file(&tmp);
    let made = run(Command::new("fallocate")
        .args(["-l", &size.to_string()])
        .arg(&tmp))
    .and_then(|_| run(Command::new("mkfs.btrfs").args(["-q", "-K"]).arg(&tmp)));
    if let Err(e) = made {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::File::open(&tmp)?.sync_all()?;
    Ok(fs::rename(tmp, image(root))?)
}

/// Attaches the image. Its protection from disk clean-up belongs to the attachment, so it is set here every time.
pub fn mount(root: &Path) -> Result<()> {
    if !is_root() {
        return err("mounting needs root");
    }
    let (img, trees) = (image(root), root.join("trees"));
    // Whoever can read the image can read every workspace in it.
    if img.try_exists()? {
        fs::set_permissions(&img, fs::Permissions::from_mode(0o600))?;
    }
    let mounted = fs_type(&trees)? == "btrfs";
    let device = match loop_of(&trees) {
        Some(l) if mounted && backing(&l) != img.canonicalize()? => {
            return err(format!(
                "{} is on {}, not on {}",
                trees.display(),
                backing(&l).display(),
                img.display()
            ));
        }
        Some(l) if mounted => format!("/dev/{l}"),
        _ if mounted => return Ok(()), // a real btrfs volume
        _ => run(Command::new("losetup")
            .args(["--find", "--show", "--nooverlap", "--direct-io=on"])
            .arg(&img))
        .or_else(|_| {
            run(Command::new("losetup")
                .args(["--find", "--show", "--nooverlap"])
                .arg(&img))
        })?,
    };
    let block =
        PathBuf::from(device.replacen("/dev", "/sys/block", 1)).join("queue/discard_max_bytes");
    fs::write(&block, "0")?;
    if text(&block) != "0" {
        return Err(Error(format!(
            "cannot protect {device} from disk clean-up, so it is not mounted"
        )));
    }
    if !mounted {
        run(Command::new("mount")
            .args(["-o", "noatime,nosuid,nodev,user_subvol_rm_allowed"])
            .arg(&device)
            .arg(&trees))?;
    }
    // Take back space given away before. Only then: fallocate wants free space even for a file that has all of its own.
    if is_reserved(&img) {
        return Ok(());
    }
    run(Command::new("fallocate")
        .args(["-l", &fs::metadata(&img)?.len().to_string()])
        .arg(&img))
    .map(drop)
}
fn is_reserved(img: &Path) -> bool {
    fs::metadata(img).is_ok_and(|m| m.blocks() * 512 >= m.len())
}
