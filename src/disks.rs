//! The disks of this machine: what is on them, and whether one may be wiped for the agents.

use crate::machine::{AGENTS, MOUNT_OPTIONS, mounted};
use crate::{Error, Result, err, quote, run};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Command;

const FSTAB: &str = "/etc/fstab";
/// O_EXCL on a disk: the kernel refuses if anybody uses it or a part of it, in a container or a storage pool too.
const EXCLUSIVE: i32 = 0o200;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wipe {
    /// Only after the person repeats [`Disk::id`], also if it looks empty: no tool knows all kinds of data.
    Asks,
    Never(String),
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub path: String,
    pub model: String,
    /// The serial number, or else another name that goes with the disk. The path alone could be another disk by now.
    pub id: String,
    wwn: String,
    pub size: u64,
    pub used: Option<u64>,
    pub holds: String,
    pub parts: Vec<String>,
    pub wipe: Wipe,
}

#[cfg(test)]
impl Disk {
    pub fn example(path: &str, id: &str, wipe: Wipe) -> Disk {
        Disk {
            path: path.into(),
            model: "Example".into(),
            id: id.into(),
            wwn: String::new(),
            size: 2_000_000_000_000,
            used: Some(900_000_000_000),
            holds: "ext4 \"photos\"".into(),
            parts: vec!["sdb1  ext4".into()],
            wipe,
        }
    }
}

/// What the kernel says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Free,
    Busy,
    NotRoot,
}

fn look(path: &str) -> Look {
    let open = fs::OpenOptions::new()
        .read(true)
        .custom_flags(EXCLUSIVE)
        .open(path);
    match open {
        Ok(_) => Look::Free,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Look::NotRoot,
        Err(_) => Look::Busy,
    }
}

/// Whoever made the disk chose these names. They must not move the cursor.
fn clean(s: &str) -> String {
    s.replace(char::is_control, " ")
}
fn word(v: &Value, key: &str) -> String {
    clean(v[key].as_str().unwrap_or_default()).trim().to_owned()
}
fn children(v: &Value) -> impl Iterator<Item = &Value> {
    v["children"].as_array().into_iter().flatten()
}
fn mounts(v: &Value) -> Vec<String> {
    let own = v["mountpoints"].as_array().into_iter().flatten();
    own.filter_map(|m| m.as_str().map(clean))
        .chain(children(v).flat_map(mounts))
        .collect()
}
fn used(v: &Value) -> Option<u64> {
    let below: Vec<u64> = children(v).filter_map(used).collect();
    v["fsused"]
        .as_u64()
        .or_else(|| (!below.is_empty()).then(|| below.iter().sum()))
}
fn content(v: &Value) -> String {
    let (kind, label) = (word(v, "fstype"), word(v, "label"));
    match (kind.as_str(), label.as_str()) {
        ("", _) => word(v, "parttypename"),
        (_, "") => kind,
        _ => format!("{kind} \"{label}\""),
    }
}

fn disk(v: &Value, look: Look) -> Disk {
    let path = word(v, "path");
    let wwn = word(v, "wwn");
    let mounts = mounts(v);
    let parts: Vec<String> = children(v)
        .map(|c| {
            let gb = c["size"].as_u64().unwrap_or(0) as f64 / 1e9;
            format!("{}  {}  {gb:.1} GB", word(c, "name"), content(c))
        })
        .collect();
    let own = content(v);
    let holds = if mounts.iter().any(|m| m == "/") {
        "this system runs from here".into()
    } else if let Some(m) = mounts.first() {
        format!("in use at {m}")
    } else if look == Look::Busy {
        "in use: a container, RAID, LVM or a storage pool".into()
    } else if !own.is_empty() {
        own
    } else if parts.len() == 1 {
        match children(v).map(content).collect::<String>() {
            unknown if unknown.is_empty() => "a partition of an unknown kind".into(),
            known => known,
        }
    } else if !parts.is_empty() {
        format!("{} partitions", parts.len())
    } else if !word(v, "pttype").is_empty() {
        "a partition table, no partitions".into()
    } else {
        "looks empty".into()
    };
    let wipe = if !mounts.is_empty() || look == Look::Busy {
        Wipe::Never(holds.clone())
    } else if v["ro"].as_bool() == Some(true) {
        Wipe::Never("read-only".into())
    } else if look == Look::NotRoot {
        Wipe::Never("only root can tell: start with sudo".into())
    } else {
        Wipe::Asks
    };
    let size = v["size"].as_u64().unwrap_or(0);
    let names = ["serial", "wwn", "ptuuid", "uuid"].map(|k| word(v, k));
    Disk {
        id: names
            .into_iter()
            .find(|x| !x.is_empty())
            .unwrap_or_else(|| format!("{path}-{size}")),
        wwn,
        model: word(v, "model"),
        size,
        used: used(v),
        path,
        holds,
        parts,
        wipe,
    }
}

pub fn list() -> Result<Vec<Disk>> {
    let out = run(Command::new("lsblk").args([
        "-J",
        "-b",
        "-o",
        "NAME,PATH,TYPE,SIZE,MODEL,SERIAL,WWN,FSTYPE,LABEL,MOUNTPOINTS,FSUSED,RO,PTTYPE,PARTTYPENAME,PTUUID,UUID",
    ]))?;
    let all: Value =
        serde_json::from_str(&out).map_err(|e| Error(format!("cannot read lsblk: {e}")))?;
    let all = all["blockdevices"].as_array().cloned().unwrap_or_default();
    let mut disks: Vec<Disk> = all
        .iter()
        .filter(|v| v["type"] == "disk" && v["size"].as_u64() > Some(0))
        .filter(|v| !word(v, "name").starts_with("zram"))
        .map(|v| disk(v, look(&word(v, "path"))))
        .collect();
    refuse_twins(&mut disks);
    Ok(disks)
}

/// One disk on two cables shows up as two, and the kernel does not know that the other one is in use.
fn refuse_twins(disks: &mut [Disk]) {
    let all = disks.to_vec();
    for d in disks.iter_mut().filter(|d| d.wipe == Wipe::Asks) {
        let twin = all
            .iter()
            .find(|o| o.path != d.path && (o.id == d.id || (!d.wwn.is_empty() && o.wwn == d.wwn)));
        if let Some(t) = twin {
            d.wipe = Wipe::Never(format!("{} says it is the same disk", t.path));
        }
    }
}

/// The disk at `path`, if it may be wiped now. `confirm` is what the person typed.
pub fn allowed(path: &str, confirm: Option<&str>) -> Result<Disk> {
    let Some(d) = list()?.into_iter().find(|d| d.path == path) else {
        return err(format!(
            "{path} is not a whole disk of this machine. See: sudo stellaros disks"
        ));
    };
    match &d.wipe {
        Wipe::Never(why) => err(format!("{path} is never wiped: {why}")),
        Wipe::Asks if confirm != Some(d.id.as_str()) => err(format!(
            "everything on {path} ({}, {}) would be gone for good. If that is right: --wipe {}",
            d.model,
            d.holds,
            quote(&d.id)
        )),
        _ => Ok(d),
    }
}

/// Wipes the disk, and mounts it for the agents now and at every start.
pub fn take(path: &str, confirm: Option<&str>) -> Result<()> {
    // While this is open, another disk cannot get the name, even if this one is pulled out.
    let _held = fs::File::open(path)?;
    // Again, right before: the disk may have got a use since the person looked.
    allowed(path, confirm)?;
    // What cannot be read must stop this now, not when the disk is wiped already.
    let fstab = fs::read_to_string(FSTAB)?;
    // Both refuse a disk in use themselves. mkfs leaves an old partition table standing, and its partitions with it.
    run(Command::new("wipefs").args(["-a", "-q", path]))?;
    let _ = run(Command::new("blockdev").args(["--rereadpt", path]));
    run(Command::new("mkfs.btrfs").args(["-q", "-f", "-L", "agents", path]))?;
    let uuid = run(Command::new("blkid").args(["-p", "-s", "UUID", "-o", "value", path]))?;
    if uuid.is_empty() {
        return err(format!(
            "{path} has no name after formatting, so it is not mounted"
        ));
    }
    // nofail: without this disk the machine must still start.
    let line = format!("UUID={uuid} {AGENTS} btrfs {MOUNT_OPTIONS},nofail 0 0");
    write_fstab(&new_fstab(&fstab, AGENTS, &line))?;
    let _ = run(Command::new("systemctl").arg("daemon-reload"));
    let _ = run(Command::new("udevadm").arg("settle"));
    run(Command::new("mount").arg(AGENTS)).map(drop)
}

/// Is this the line for that file or folder?
fn is_for(line: &str, what: &str) -> bool {
    match line.split_whitespace().collect::<Vec<_>>()[..] {
        [first, ..] if first.starts_with('#') => false,
        [file, _, "swap", ..] => file == what,
        [_, folder, ..] => folder == what,
        _ => false,
    }
}
pub fn add_to_fstab(what: &str, line: &str) -> Result<()> {
    write_fstab(&new_fstab(&fs::read_to_string(FSTAB)?, what, line))
}
/// An older line for the same file or folder, as from an interrupted try, stays as a comment.
fn new_fstab(old: &str, what: &str, line: &str) -> String {
    old.lines()
        .map(|l| {
            if is_for(l, what) {
                format!("# replaced by stellaros: {l}\n")
            } else {
                format!("{l}\n")
            }
        })
        .chain([format!("{line}\n")])
        .collect()
}
/// All of it or nothing: half a line here can keep a machine from starting.
fn write_fstab(text: &str) -> Result<()> {
    let real = fs::canonicalize(FSTAB)?;
    let mut tmp = real.clone().into_os_string();
    tmp.push(".stellaros-new");
    let tmp = PathBuf::from(tmp);
    let mut f = fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.set_permissions(fs::metadata(&real)?.permissions())?;
    f.sync_all()?;
    Ok(fs::rename(tmp, real)?)
}

/// Will the agents' disk that is mounted now be there after a restart?
pub fn in_fstab() -> bool {
    let real = |p: &str| fs::canonicalize(p.split('[').next().unwrap_or(p)).ok();
    let now = real(&mounted("SOURCE"));
    let lines = run(Command::new("findmnt").args([
        "--fstab",
        "--evaluate",
        "-rno",
        "SOURCE,OPTIONS",
        "-M",
        AGENTS,
    ]))
    .unwrap_or_default();
    now.is_some()
        && !lines.is_empty()
        && lines.lines().all(|l| {
            let (source, options) = l.split_once(' ').unwrap_or((l, ""));
            real(source) == now && !options.split(',').any(|o| o == "noauto")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_may_be_wiped() {
        let part = |m: Value| json!({"path": "/dev/sda", "size": 9, "children": [{"name": "sda1", "fstype": "ext4", "label": "photos", "mountpoints": m}]});
        let never = |v: &Value, l| matches!(disk(v, l).wipe, Wipe::Never(_));
        let bare = json!({"path": "/dev/sdb", "size": 9, "serial": " S1 ", "mountpoints": [null]});

        // Never without asking, also if it looks empty.
        assert_eq!(disk(&bare, Look::Free).wipe, Wipe::Asks);
        assert_eq!(disk(&bare, Look::Free).id, "S1");
        assert_eq!(disk(&part(json!([null])), Look::Free).wipe, Wipe::Asks);
        // Without a serial number: what is on it, or at least its size. Another disk can get the same path.
        assert_eq!(disk(&part(json!([null])), Look::Free).id, "/dev/sda-9");
        let old = json!({"path": "/dev/vdb", "ptuuid": "\u{1b}1a2b", "model": "a\n\u{1b}[2Jb"});
        assert_eq!(disk(&old, Look::Free).id, "1a2b");
        assert_eq!(disk(&old, Look::Free).model, "a  [2Jb");
        let odd = json!({"path": "/dev/sde", "children": [{"name": "sde1"}]});
        assert_eq!(
            disk(&odd, Look::Free).holds,
            "a partition of an unknown kind"
        );
        // Mounted, swap, deep below: whatever the kernel says.
        assert!(never(&part(json!(["/"])), Look::Free));
        assert!(never(&part(json!(["[SWAP]"])), Look::Free));
        assert!(never(
            &json!({"path": "/dev/sdc", "children": [{"children": [{"mountpoints": ["/data"]}]}]}),
            Look::Free
        ));
        // Used by a container: lsblk shows no mount, only the kernel knows.
        assert!(never(
            &json!({"path": "/dev/rbd0", "fstype": "ext4", "mountpoints": [null]}),
            Look::Busy
        ));
        assert!(never(&bare, Look::NotRoot));
        assert!(never(&json!({"path": "/dev/sdd", "ro": true}), Look::Free));
    }

    #[test]
    fn one_disk_on_two_cables() {
        let d = |path: &str, serial: &str, wwn: &str| {
            disk(
                &json!({"path": path, "serial": serial, "wwn": wwn}),
                Look::Free,
            )
        };
        let mut v = [
            d("/dev/sda", "S1", ""),
            d("/dev/sdb", "S1", ""),
            d("/dev/sdc", "S2", "w"),
            d("/dev/sdd", "S3", "w"),
            d("/dev/vda", "", ""),
            d("/dev/vdb", "", ""),
        ];
        refuse_twins(&mut v);
        let asks: Vec<bool> = v.iter().map(|d| d.wipe == Wipe::Asks).collect();
        assert_eq!(asks, [false, false, false, false, true, true]);
    }

    #[test]
    fn fstab_has_one_line_for_the_agents() {
        let old = "# /srv/agents was here\nUUID=a / ext4 defaults 0 1\nUUID=old /srv/agents btrfs nofail 0 0";
        let new = new_fstab(old, AGENTS, "UUID=new /srv/agents btrfs nofail 0 0");
        assert_eq!(
            new.lines()
                .filter(|l| is_for(l, AGENTS))
                .collect::<Vec<_>>(),
            ["UUID=new /srv/agents btrfs nofail 0 0"]
        );
        // Another mount that only starts from this folder is not ours.
        let bind = "/srv/agents /mnt/b none bind 0 0\n";
        assert_eq!(new_fstab(bind, AGENTS, ""), format!("{bind}\n"));
        assert!(
            new.contains("UUID=a / ext4 defaults 0 1\n")
                && new.contains("# replaced by stellaros: UUID=old")
                && new.ends_with('\n')
        );
    }
}
