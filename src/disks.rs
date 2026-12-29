//! The disks of this machine: what is on them, and whether one may be wiped for the agents.

use crate::machine::{AGENTS, MOUNT_OPTIONS, text};
use crate::{Error, Result, err, run};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

const FSTAB: &str = "/etc/fstab";
/// O_EXCL on a disk: the kernel refuses if anybody uses it or a part of it, in a container or a storage pool too.
const EXCLUSIVE: i32 = 0o200;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wipe {
    /// Nothing on it that anybody could miss.
    Empty,
    /// Only after the person repeats [`Disk::id`].
    Asks,
    Never(String),
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub path: String,
    pub model: String,
    /// The serial number, or the path if it has none.
    pub id: String,
    pub size: u64,
    pub used: Option<u64>,
    pub holds: String,
    pub parts: Vec<String>,
    pub wipe: Wipe,
}

/// What the kernel and the first bytes say.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Free { blank: bool },
    Busy,
    NotRoot,
}

fn look(path: &str) -> Look {
    let open = fs::OpenOptions::new()
        .read(true)
        .custom_flags(EXCLUSIVE)
        .open(path);
    match open {
        Ok(mut f) => {
            // Data that no tool knows is still data. A disk that cannot be read is not blank either.
            let mut start = vec![0; 4 << 20];
            let blank = f.read_exact(&mut start).is_ok() && start.iter().all(|b| *b == 0);
            Look::Free { blank }
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Look::NotRoot,
        Err(_) => Look::Busy,
    }
}

fn word(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().trim().to_owned()
}
fn children(v: &Value) -> impl Iterator<Item = &Value> {
    v["children"].as_array().into_iter().flatten()
}
fn mounts(v: &Value) -> Vec<String> {
    let own = v["mountpoints"].as_array().into_iter().flatten();
    own.filter_map(|m| m.as_str().map(str::to_owned))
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
    let serial = word(v, "serial");
    let mounts = mounts(v);
    let parts: Vec<String> = children(v)
        .map(|c| {
            let gb = c["size"].as_u64().unwrap_or(0) as f64 / 1e9;
            format!("{}  {}  {gb:.1} GB", word(c, "name"), content(c))
        })
        .collect();
    let own = content(v);
    let known = !own.is_empty() || !parts.is_empty() || !word(v, "pttype").is_empty();
    let holds = if mounts.iter().any(|m| m == "/") {
        "this system runs from here".into()
    } else if let Some(m) = mounts.first() {
        format!("in use at {m}")
    } else if look == Look::Busy {
        "in use: a container, RAID, LVM or a storage pool".into()
    } else if !own.is_empty() {
        own
    } else if !parts.is_empty() {
        format!("{} partitions", parts.len())
    } else if known {
        "a partition table, no partitions".into()
    } else {
        match look {
            Look::Free { blank: true } => "empty".into(),
            Look::Free { blank: false } => "data of an unknown kind".into(),
            _ => "looks empty".into(),
        }
    };
    let wipe = if !mounts.is_empty() || look == Look::Busy {
        Wipe::Never(holds.clone())
    } else if v["ro"].as_bool() == Some(true) {
        Wipe::Never("read-only".into())
    } else if look == Look::NotRoot {
        Wipe::Never("only root can tell: start with sudo".into())
    } else if !known && look == (Look::Free { blank: true }) {
        Wipe::Empty
    } else {
        Wipe::Asks
    };
    Disk {
        id: if serial.is_empty() {
            path.clone()
        } else {
            serial
        },
        model: word(v, "model"),
        size: v["size"].as_u64().unwrap_or(0),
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
        "NAME,PATH,TYPE,SIZE,MODEL,SERIAL,FSTYPE,LABEL,MOUNTPOINTS,FSUSED,RO,PTTYPE,PARTTYPENAME",
    ]))?;
    let all: Value =
        serde_json::from_str(&out).map_err(|e| Error(format!("cannot read lsblk: {e}")))?;
    let all = all["blockdevices"].as_array().cloned().unwrap_or_default();
    Ok(all
        .iter()
        .filter(|v| v["type"] == "disk" && v["size"].as_u64() > Some(0))
        .filter(|v| !word(v, "name").starts_with("zram"))
        .map(|v| disk(v, look(&word(v, "path"))))
        .collect())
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
            "{path} ({}) is not empty: {}. Everything on it would be gone for good. If that is right: --wipe {}",
            d.model, d.holds, d.id
        )),
        _ => Ok(d),
    }
}

/// Wipes the disk, and mounts it for the agents now and at every start.
pub fn take(path: &str, confirm: Option<&str>) -> Result<()> {
    // Again, right before: the disk may have got a use since the person looked.
    allowed(path, confirm)?;
    let names = run(Command::new("lsblk").args(["-n", "-r", "-o", "PATH", path]))?;
    // Partitions first, the disk last. Both programs refuse a disk in use themselves.
    let mut names: Vec<&str> = names.lines().collect();
    names.reverse();
    run(Command::new("wipefs").args(["-a", "-q"]).args(names))?;
    let _ = run(Command::new("udevadm").arg("settle"));
    run(Command::new("mkfs.btrfs").args(["-q", "-f", "-L", "agents", path]))?;
    let uuid = run(Command::new("blkid").args(["-p", "-s", "UUID", "-o", "value", path]))?;
    let before = fs::read_to_string(FSTAB).unwrap_or_default();
    let gap = if before.is_empty() || before.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    // nofail: without this disk the machine must still start.
    let line = format!("{gap}UUID={uuid} {AGENTS} btrfs {MOUNT_OPTIONS},nofail 0 0\n");
    let mut f = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(FSTAB)?;
    f.write_all(line.as_bytes())?;
    f.sync_all()?;
    let _ = run(Command::new("systemctl").arg("daemon-reload"));
    let _ = run(Command::new("udevadm").arg("settle"));
    run(Command::new("mount").arg(AGENTS)).map(drop)
}

/// Will the agents' disk be there after a restart?
pub fn in_fstab() -> bool {
    text(FSTAB)
        .lines()
        .any(|l| !l.trim_start().starts_with('#') && l.split_whitespace().nth(1) == Some(AGENTS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FREE: Look = Look::Free { blank: false };
    const BLANK: Look = Look::Free { blank: true };

    #[test]
    fn what_may_be_wiped() {
        let part = |m: Value| json!({"path": "/dev/sda", "size": 9, "children": [{"name": "sda1", "fstype": "ext4", "label": "photos", "mountpoints": m}]});
        let never = |v: &Value, l| matches!(disk(v, l).wipe, Wipe::Never(_));
        let bare = json!({"path": "/dev/sdb", "size": 9, "serial": " S1 ", "mountpoints": [null]});

        assert_eq!(disk(&bare, BLANK).wipe, Wipe::Empty);
        assert_eq!(disk(&bare, BLANK).id, "S1");
        // Bytes that no tool can name.
        assert_eq!(disk(&bare, FREE).wipe, Wipe::Asks);
        // Unmounted files, and no serial number.
        assert_eq!(disk(&part(json!([null])), BLANK).wipe, Wipe::Asks);
        assert_eq!(disk(&part(json!([null])), FREE).id, "/dev/sda");
        // Mounted, swap, deep below: whatever the kernel says.
        assert!(never(&part(json!(["/"])), FREE));
        assert!(never(&part(json!(["[SWAP]"])), BLANK));
        assert!(never(
            &json!({"path": "/dev/sdc", "children": [{"children": [{"mountpoints": ["/data"]}]}]}),
            BLANK
        ));
        // Used by a container: lsblk shows no mount, only the kernel knows.
        assert!(never(
            &json!({"path": "/dev/rbd0", "fstype": "ext4", "mountpoints": [null]}),
            Look::Busy
        ));
        assert!(never(&bare, Look::NotRoot));
        assert!(never(&json!({"path": "/dev/sdd", "ro": true}), BLANK));
    }
}
