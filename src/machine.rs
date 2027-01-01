//! Is this machine fit for agents, and what to change. Checking changes nothing and needs no root.

use crate::parts::{self, Part};
use crate::{Error, Result, disks, err, run, upgrade};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

const INSTALLED: &str = "/usr/local/bin/stellaros";
const SYSCTL: &str = "/etc/sysctl.d/90-stellaros.conf";
const UNIT: &str = "/etc/systemd/system/stellaros-storage.service";
/// The advice of every check that a plain `setup` puts right.
pub const SETUP: &str = "sudo stellaros setup";
/// Where the agents' disk is mounted. Any btrfs volume will do.
pub const AGENTS: &str = "/srv/agents";
pub const MOUNT_OPTIONS: &str = "noatime,nosuid,nodev,user_subvol_rm_allowed";
/// That disk, if there is no real one for it. In a folder of root's: whoever could swap it chooses what root mounts.
const IMAGE: &str = "/var/lib/stellaros/agents.btrfs";
pub const GB: u64 = 1 << 30;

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

pub fn ok(name: &'static str, found: impl Into<String>) -> Check {
    Check {
        name,
        level: Level::Ok,
        found: found.into(),
        advice: None,
    }
}
pub fn bad(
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
    run(Command::new("id").arg("-u")).is_ok_and(|n| n == "0")
}
fn has(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p)
            .chain(["/usr/sbin".into(), "/sbin".into()])
            .any(|d| d.join(program).is_file())
    })
}
pub fn text(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap_or_default().trim().to_owned()
}
fn setting(name: &str) -> u64 {
    text(Path::new("/proc/sys").join(name.replace('.', "/")))
        .parse()
        .unwrap_or(0)
}
pub fn mounted(what: &str) -> String {
    run(Command::new("findmnt").args(["-no", what, "-T", AGENTS])).unwrap_or_default()
}
/// Nothing, if there is no such folder yet.
pub fn fs_of(folder: &str) -> String {
    run(Command::new("stat").args(["-f", "-c", "%T", folder])).unwrap_or_default()
}
fn fs_type() -> String {
    fs_of(AGENTS)
}
/// The service that attaches the image runs an installed copy of this program: is it another one than this?
pub fn renews_itself() -> Result<bool> {
    // The one that is running, not what has its name by now.
    Ok(Path::new(IMAGE).exists()
        && fs::read("/proc/self/exe")? != fs::read(INSTALLED).unwrap_or_default())
}
/// Then there is nothing to choose. Without the folder, what it would be made on counts.
pub fn agents_have_disk() -> bool {
    Path::new(IMAGE).exists()
        || match fs_type().as_str() {
            "" => fs_of("/srv") == "btrfs",
            fs => fs == "btrfs",
        }
}
/// The program that is installing packages now. apt waits for it without a word, and `apt-get update` not at all.
fn apt_in_use() -> Option<String> {
    let locks = text("/proc/locks");
    let files = ["/var/lib/dpkg/lock-frontend", "/var/lib/apt/lists/lock"];
    files.iter().find_map(|file| {
        let inode = format!(":{}", fs::metadata(file).ok()?.ino());
        locks.lines().find_map(|l| {
            let l: Vec<_> = l.split_whitespace().collect();
            let [_, "POSIX", _, "WRITE", pid, id, ..] = l[..] else {
                return None;
            };
            // Another disk can have the same inode number.
            let has = |p: PathBuf| fs::read_link(p).is_ok_and(|p| p == Path::new(file));
            let mut open = fs::read_dir(format!("/proc/{pid}/fd")).ok()?.flatten();
            (id.ends_with(&inode) && open.any(|d| has(d.path())))
                .then(|| text(format!("/proc/{pid}/comm")))
        })
    })
}
pub fn install(packages: &[&str]) -> Result<()> {
    for second in 0..600 {
        let Some(who) = apt_in_use() else { break };
        if second == 0 {
            eprintln!(
                "waiting for {who}, which is installing packages now. This can take minutes ..."
            );
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    eprintln!("installing {} ...", packages.join(", "));
    run(Command::new("apt-get").args(["update", "-q"]))?;
    run(Command::new("apt-get")
        .args(["install", "-y", "-q", "--no-install-recommends"])
        .args(["-o", "DPkg::Lock::Timeout=600"])
        .args(packages)
        .env("DEBIAN_FRONTEND", "noninteractive"))
    .map(drop)
}
/// How much this system's disk can give away and keep 20% free, if `extra` is freed first.
pub fn room(extra: u64) -> Result<u64> {
    let ours = Path::new(IMAGE).parent().filter(|p| p.is_dir());
    let (avail, total) = space(ours.unwrap_or(Path::new("/var/lib")))?;
    Ok((avail + extra).saturating_sub(total / 5))
}
pub fn memory_gb(what: &str) -> f64 {
    text("/proc/meminfo")
        .lines()
        .find_map(|l| l.strip_prefix(what))
        .and_then(|l| l.split_whitespace().next())
        .and_then(|n| n.parse::<f64>().ok())
        .unwrap_or(0.0)
        / f64::from(1 << 20)
}
pub fn space(p: &Path) -> Result<(u64, u64)> {
    let out = run(Command::new("df")
        .args(["-B1", "--output=avail,size"])
        .arg(p))?;
    let n: Vec<u64> = out
        .lines()
        .last()
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    match n[..] {
        [avail, size] if size > 0 => Ok((avail, size)),
        _ => err(format!("cannot read the free space of {}", p.display())),
    }
}
/// The loop device under the agents' disk, if it is an image.
fn loop_device() -> Option<String> {
    mounted("SOURCE")
        .strip_prefix("/dev/")
        .filter(|s| s.starts_with("loop"))
        .map(|s| s.split('[').next().unwrap_or(s).to_owned())
}
/// The kernel names the file itself, also when a folder on the way is a link.
fn is_ours(l: &str) -> bool {
    fs::canonicalize(IMAGE).is_ok_and(|i| i == backing(l))
}
fn backing(l: &str) -> PathBuf {
    text(format!("/sys/block/{l}/loop/backing_file")).into()
}
/// `user` is who the agents run as.
pub fn check(user: &str) -> Vec<Check> {
    let mut v = vec![upgrade::check(), kernel(), tools()];
    v.extend(storage(user));
    v.extend([
        postgres(),
        settings(),
        memory(),
        clock(),
        awake(),
        updates(),
        browsers(),
    ]);
    v
}

fn kernel_version(release: &str) -> (u32, u32) {
    let mut n = release
        .split(['.', '-'])
        .map(|x| x.parse::<u32>().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0))
}
fn kernel() -> Check {
    let release = text("/proc/sys/kernel/osrelease");
    let version = kernel_version(&release);
    // File::lock, id-mapped mounts and simple quotas are all there; older kernels are simply not tested.
    if version >= (6, 8) {
        ok("kernel", release)
    } else {
        bad(
            "kernel",
            Level::Warn,
            release,
            "works, but 6.8 and later is tested more. A newer system brings it",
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
            SETUP,
        )
    }
}

fn storage(user: &str) -> Vec<Check> {
    // Also while it is not mounted: `setup` puts this right in any case.
    let start = (Path::new(IMAGE).exists() && !attached_at_start()).then(|| {
        bad(
            "at the start",
            Level::Warn,
            "nothing attaches the agents' disk, so it is gone after a restart",
            SETUP,
        )
    });
    if fs_type() != "btrfs" {
        let storage = bad(
            "storage",
            Level::Fail,
            format!("no btrfs at {AGENTS}, so agents cannot get instant copies"),
            "sudo stellaros setup --size 50 (GB, taken from this disk), or give them a disk of their own: sudo stellaros disks",
        );
        return [storage].into_iter().chain(start).collect();
    }
    let mut v = vec![];
    let owner = fs::metadata(AGENTS).map_or(0, |m| m.uid());
    let uid = run(Command::new("id").args(["-u", user])).unwrap_or_default();
    v.push(if owner.to_string() == uid {
        // The device too: a disk that is not mounted leaves an empty folder, perhaps on btrfs as well.
        ok(
            "storage",
            format!("{AGENTS}, btrfs on {}", mounted("SOURCE")),
        )
    } else {
        bad(
            "storage",
            Level::Fail,
            format!("{AGENTS} belongs to user number {owner}, not to {user}"),
            format!("sudo chown {user}: {AGENTS}"),
        )
    });
    if !mounted("OPTIONS").contains("user_subvol_rm_allowed") {
        v.push(bad(
            "fast delete",
            Level::Warn,
            "copies are deleted file by file",
            "add the mount option user_subvol_rm_allowed",
        ));
    }
    if let Some(l) = loop_device() {
        v.push(image_check(&l));
    } else if mounted("TARGET") == AGENTS && !disks::in_fstab() {
        v.push(bad(
            "at the start",
            Level::Warn,
            format!("{AGENTS} is mounted now, but /etc/fstab does not have this disk for it"),
            "correct it there, or it is gone after a restart",
        ));
    }
    v.extend(start);
    v.push(match space(Path::new(AGENTS)) {
        Ok((avail, size)) if avail >= size / 5 => ok(
            "space",
            format!("{}% free", avail.saturating_mul(100) / size),
        ),
        Ok((avail, size)) => bad(
            "space",
            Level::Warn,
            format!("{}% free", avail.saturating_mul(100) / size),
            "btrfs needs room to work: keep 20% free",
        ),
        Err(e) => bad("space", Level::Fail, e.0, "look at that disk"),
    });
    v
}

fn unit() -> String {
    format!(
        "[Unit]\nDescription=Disk for agents\nRequiresMountsFor={IMAGE}\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart={INSTALLED} mount\n\n[Install]\nWantedBy=multi-user.target\n"
    )
}
fn attached_at_start() -> bool {
    fs::read_to_string(UNIT).unwrap_or_default() == unit()
        && parts::units("is-enabled", "enabled", &["stellaros-storage.service"])
}

/// A full disk under the image, or one disk clean-up inside it, must not be able to break it.
fn image_check(l: &str) -> Check {
    let block = text(format!("/sys/block/{l}/queue/discard_max_bytes"));
    if !is_ours(l) {
        return bad(
            "image",
            Level::Warn,
            format!("{AGENTS} is on {}, not on {IMAGE}", backing(l).display()),
            "not set up by stellaros, so not checked further",
        );
    }
    // `cp` shares space by default, so a plain copy of the image undoes the reservation. Only root can look.
    let extents = if is_root() {
        run(Command::new("filefrag").args(["-v", IMAGE]))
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
            format!("delete the other copy of {IMAGE}"),
        );
    }
    let reserved = is_reserved();
    let old = kernel_version(&text("/proc/sys/kernel/osrelease")) < (5, 19);
    match (reserved, block == "0") {
        // Before 5.19, a limit of 0 does not stop fstrim. Of the systems we support, only Ubuntu 22.04 has such a kernel.
        (true, true) if old => bad(
            "image",
            Level::Warn,
            "this kernel cannot protect its reserved space: running fstrim on it by hand gives that away",
            "sudo apt install linux-generic-hwe-22.04, then restart",
        ),
        (true, true) if is_root() => {
            ok("image", "space reserved, and protected from disk clean-up")
        }
        (true, true) => ok(
            "image",
            "protected from disk clean-up. Only root can see whether a copy shares its space: sudo stellaros check",
        ),
        (true, false) => bad(
            "image",
            Level::Fail,
            "the next disk clean-up (fstrim) gives its reserved space away",
            SETUP,
        ),
        (false, _) => bad(
            "image",
            Level::Fail,
            "its space is not fully reserved: if the disk fills up, it turns read-only",
            SETUP,
        ),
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
            "only needed for copies of a database: install the version the live one runs",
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
        bad("kernel settings", Level::Warn, low.join("; "), SETUP)
    }
}

fn memory() -> Check {
    let (total, swap) = (memory_gb("MemTotal:"), memory_gb("SwapTotal:"));
    let found = format!("{total:.0} GB, {swap:.0} GB swap");
    if swap > 0.0 {
        ok("memory", found)
    } else {
        bad(
            "memory",
            Level::Warn,
            found,
            "without swap, one greedy build gets something killed at once: sudo stellaros setup --with swap",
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
    if parts::sleeps_never() {
        ok("sleep", "never")
    } else {
        bad(
            "sleep",
            Level::Warn,
            "this machine may fall asleep, and agents with it",
            "if it is a server: sudo stellaros setup --with awake",
        )
    }
}

fn updates() -> Check {
    if parts::updates_itself() {
        ok("security updates", "automatic")
    } else {
        bad(
            "security updates",
            Level::Warn,
            "not automatic",
            "sudo stellaros setup --with updates",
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

/// Sets up what [`check`] marks as fixable. Says what it changed, as it goes. Safe to repeat.
/// `disk` is a whole disk to wipe for the agents, with what the person typed to confirm it.
pub fn setup(
    user: &str,
    size_gb: Option<u64>,
    disk: Option<(&str, Option<&str>)>,
    parts: &[&Part],
) -> Result<()> {
    if !is_root() {
        return err("this changes the machine and needs root: sudo stellaros setup");
    }
    let uid = run(Command::new("id").args(["-u", user]));
    if uid.as_deref().unwrap_or("0") == "0" {
        return err("say who the agents run as: --user <name>, and not root");
    }
    if disk.is_some() && size_gb.is_some() {
        return err(
            "--size is for a part of this system's disk, --disk for a whole one: choose one",
        );
    }
    // One at a time: two would install and make the image over each other.
    let lock = fs::File::create("/run/stellaros.lock")?;
    lock.lock()?;
    if let Some((path, confirm)) = disk {
        if fs_type() == "btrfs" || Path::new(IMAGE).exists() {
            return err(format!(
                "agents have a disk already, so {path} is left alone"
            ));
        }
        disks::allowed(path, confirm)?;
    }
    if parts
        .iter()
        .any(|p| p.id == "swap" && p.state(user) != parts::State::On)
    {
        let planned = size_gb.filter(|_| !Path::new(IMAGE).exists());
        parts::swap_gb(planned.unwrap_or(0))?;
    }
    if !has("git") || !has("btrfs") {
        install(&["git", "btrfs-progs"])?;
        changed("installed git and btrfs-progs");
    }

    // On a system disk with btrfs, a folder is all it takes.
    fs::create_dir_all(AGENTS)?;
    if let Some((path, confirm)) = disk {
        nothing_in_the_way()?;
        disks::take(path, confirm)?;
        changed(format!(
            "{path} is the agents' disk, mounted at every start"
        ));
    }
    if fs_type() == "btrfs" && !Path::new(IMAGE).exists() && size_gb.is_some() {
        return err(format!(
            "{AGENTS} is on btrfs already ({}), so --size cannot limit what agents take. If that is fine, leave it out",
            mounted("SOURCE")
        ));
    }
    if fs_type() != "btrfs" || Path::new(IMAGE).exists() {
        if fs_type() != "btrfs" {
            nothing_in_the_way()?;
        }
        if !Path::new(IMAGE).exists() {
            let Some(size) = size_gb else {
                return err("say how much space agents may take from this disk: --size <GB>");
            };
            make_image(size)?;
            changed(format!("reserved {size} GB in {IMAGE}"));
        }
        // The service below runs this program as root, so it must be a copy that only root can change.
        if renews_itself()? {
            let tmp = format!("{INSTALLED}.new");
            fs::copy("/proc/self/exe", &tmp)?;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
            fs::rename(&tmp, INSTALLED)?;
            changed(format!("installed {INSTALLED}"));
        }
        if !attached_at_start() {
            fs::write(UNIT, unit())?;
            run(Command::new("systemctl").arg("daemon-reload"))?;
            run(Command::new("systemctl").args(["enable", "-q", "stellaros-storage.service"]))?;
            changed(format!("{AGENTS} is mounted at every start"));
        }
        mount()?;
        run(Command::new("systemctl").args(["start", "stellaros-storage.service"]))?;
    }
    let owner = fs::metadata(AGENTS)?.uid();
    if owner == 0 {
        run(Command::new("chown").arg(format!("{user}:")).arg(AGENTS))?;
        changed(format!("{AGENTS} belongs to {user}"));
    } else if uid.is_ok_and(|u| u != owner.to_string()) {
        return err(format!(
            "{AGENTS} belongs to user number {owner}, not to {user}. If that is wrong: sudo chown {user}: {AGENTS}"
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
        changed(format!(
            "raised {} in {SYSCTL}",
            low.iter().map(|(n, ..)| *n).collect::<Vec<_>>().join(", ")
        ));
    }
    for p in parts {
        p.add(user)?;
    }
    Ok(())
}
pub fn changed(what: impl std::fmt::Display) {
    println!("changed  {what}");
}

fn make_image(size_gb: u64) -> Result<()> {
    fs::create_dir_all("/var/lib/stellaros")?;
    let room = room(0)?;
    let size = size_gb.saturating_mul(GB);
    if size_gb == 0 || size > room {
        return err(format!(
            "{size_gb} GB would leave less than 20% of this disk free. At most {} GB",
            room / GB
        ));
    }
    let tmp = format!("{IMAGE}.new"); // only a finished image gets the real name
    let _ = fs::remove_file(&tmp);
    // From the start: who has opened it once can read on, whatever its mode is later.
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let made = run(Command::new("fallocate").args(["-l", &size.to_string(), &tmp]))
        .and_then(|_| run(Command::new("mkfs.btrfs").args(["-q", "-K", &tmp])));
    if let Err(e) = made {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::File::open(&tmp)?.sync_all()?;
    Ok(fs::rename(tmp, IMAGE)?)
}

/// Mounting over files would hide them.
fn nothing_in_the_way() -> Result<()> {
    if fs::read_dir(AGENTS)?.next().is_some() {
        return err(format!(
            "there are files in {AGENTS}, and it is not on btrfs. Move them away first"
        ));
    }
    Ok(())
}

/// Attaches the image. Its protection from disk clean-up belongs to the attachment, so it is set here every time.
pub fn mount() -> Result<()> {
    if !is_root() {
        return err("mounting needs root");
    }
    // Whoever can read the image can read everything in it.
    fs::set_permissions(IMAGE, fs::Permissions::from_mode(0o600))?;
    let on = loop_device().filter(|l| is_ours(l));
    let already = on.is_some();
    let device = match on {
        Some(l) => format!("/dev/{l}"),
        None if fs_type() == "btrfs" => {
            return err(format!(
                "{AGENTS} is on {}, not on {IMAGE}. Keep one of the two",
                mounted("SOURCE")
            ));
        }
        None => {
            nothing_in_the_way()?;
            let attach = ["--find", "--show", "--nooverlap", IMAGE];
            run(Command::new("losetup").arg("--direct-io=on").args(attach))
                .or_else(|_| run(Command::new("losetup").args(attach)))?
        }
    };
    let block =
        PathBuf::from(device.replacen("/dev", "/sys/block", 1)).join("queue/discard_max_bytes");
    fs::write(&block, "0")?;
    if text(&block) != "0" {
        return Err(Error(format!(
            "cannot protect {device} from disk clean-up, so it is not mounted"
        )));
    }
    if !already {
        run(Command::new("mount")
            .args(["-o", MOUNT_OPTIONS])
            .arg(&device)
            .arg(AGENTS))?;
    }
    // Take back space given away before. Only then: fallocate wants free space even for a file that has all of its own.
    if is_reserved() {
        return Ok(());
    }
    let size = fs::metadata(IMAGE)?.len().to_string();
    run(Command::new("fallocate").args(["-l", &size, IMAGE])).map(drop)
}
fn is_reserved() -> bool {
    fs::metadata(IMAGE).is_ok_and(|m| m.blocks() * 512 >= m.len())
}
