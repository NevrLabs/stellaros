//! Postgres copies: one checked, stopped seed per refresh, and one small server per workspace.
//! Every server here runs without network, so a copy cannot act on the outside world.

use crate::{Database, Error, Result, err, run, sync};
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Replaces the original's settings completely: no listening, shipping, replicating or preloaded code.
const CONF: &str = "listen_addresses = ''
unix_socket_permissions = 0700
archive_mode = off
max_wal_senders = 0
max_logical_replication_workers = 0
shared_preload_libraries = ''
shared_buffers = 128MB
log_min_messages = warning
";

fn bin(d: &Database, name: &str) -> Result<Command> {
    let p = PathBuf::from(format!("/usr/lib/postgresql/{}/bin", d.version)).join(name);
    if !p.exists() {
        return err(format!("{} is missing. Install postgresql-{}", p.display(), d.version));
    }
    Ok(Command::new(p))
}

/// The program gets an empty network of its own. If the machine does not allow that, it does not start.
fn no_network(c: &mut Command) -> &mut Command {
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let (uid_map, gid_map) = (format!("{uid} {uid} 1"), format!("{gid} {gid} 1"));
    // SAFETY: runs in the forked child. It makes one system call and writes three small files.
    unsafe {
        c.pre_exec(move || {
            if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                return Err(io::Error::last_os_error());
            }
            fs::write("/proc/self/setgroups", "deny")?;
            fs::write("/proc/self/uid_map", &uid_map)?;
            fs::write("/proc/self/gid_map", &gid_map)
        })
    }
}
/// Can this user give a program a network of its own?
pub fn can_isolate() -> bool {
    run(no_network(&mut Command::new("true"))).is_ok()
}
fn isolated(c: &mut Command) -> Result<String> {
    run(no_network(c)).map_err(|e| {
        let hint = if can_isolate() { "" } else { ". This machine does not let us cut off its network; run: stelos doctor" };
        Error(format!("{e}{hint}"))
    })
}

pub fn start(d: &Database, dir: &Path, sock: &Path) -> Result<()> {
    if run(bin(d, "pg_ctl")?.args(["status", "-s", "-D"]).arg(dir)).is_ok() {
        return Ok(());
    }
    if sock.as_os_str().len() > 90 {
        return err(format!("{} is too long for a socket", sock.display()));
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(sock)?;
    let log = dir.join("server.log");
    isolated(
        bin(d, "pg_ctl")?
            .args(["start", "-s", "-w", "-t", "120", "-D"])
            .arg(dir)
            .arg("-l")
            .arg(&log)
            .arg("-o")
            .arg(format!("-k {}", sock.display())),
    )
    .map(drop)
    .map_err(|e| {
        let text = fs::read_to_string(&log).unwrap_or_default();
        let tail: Vec<&str> = text.lines().rev().take(3).collect();
        Error(format!("{e}; {}", tail.into_iter().rev().collect::<Vec<_>>().join(" / ")))
    })
}

pub fn stop(d: &Database, dir: &Path) -> Result<()> {
    if run(bin(d, "pg_ctl")?.args(["status", "-s", "-D"]).arg(dir)).is_err() {
        return Ok(());
    }
    run(bin(d, "pg_ctl")?.args(["stop", "-s", "-w", "-m", "fast", "-D"]).arg(dir)).map(drop)
}
/// Stops a server knowing only its folder, which says which version it is.
pub fn stop_dir(dir: &Path) -> Result<()> {
    let version =
        fs::read_to_string(dir.join("PG_VERSION"))?.trim().parse().map_err(|_| Error(format!("{}: strange PG_VERSION", dir.display())))?;
    stop(&Database { version, source: String::new(), name: String::new(), superuser: String::new(), mask: None }, dir)
}

/// The folders a refresh may leave behind if it is interrupted.
pub fn parts(seed: &Path) -> [PathBuf; 2] {
    [seed.to_owned(), seed.with_extension("raw")]
}

fn configure(dir: &Path) -> Result<()> {
    fs::write(dir.join("postgresql.conf"), CONF)?;
    fs::write(dir.join("postgresql.auto.conf"), "")?; // would override ours
    fs::write(dir.join("pg_hba.conf"), "local all all trust\n")?; // the socket's folder belongs to us alone
    fs::write(dir.join("pg_ident.conf"), "")?;
    for f in ["standby.signal", "recovery.signal"] {
        let _ = fs::remove_file(dir.join(f));
    }
    Ok(())
}

/// Copies the live database into `seed`: consistent, masked if asked for, checked and stopped.
pub fn prepare(d: &Database, seed: &Path, sock: &Path) -> Result<()> {
    let [_, raw] = parts(seed);
    let outside = run(bin(d, "psql")?
        .args(["-XAtw", "-d", &d.source, "-c"])
        .arg("select count(*) from pg_tablespace where spcname not in ('pg_default', 'pg_global')"))?;
    if outside != "0" {
        return err("this server keeps data outside its own folder (tablespaces), which is not supported");
    }
    run(bin(d, "pg_basebackup")?.args(["-w", "-X", "stream", "-c", "fast", "-d", &d.source, "-D"]).arg(&raw))?;
    run(bin(d, "pg_verifybackup")?.arg("-q").arg(&raw))?;
    configure(&raw)?;
    start(d, &raw, sock)?;
    let on = |c: Command| {
        let mut c = c;
        c.env("PGHOST", sock).env("PGUSER", &d.superuser).env("PGDATABASE", &d.name);
        c
    };
    if let Some(mask) = &d.mask {
        let mut sh = Command::new("sh");
        sh.args(["-c", mask]).env("PATH", format!("/usr/lib/postgresql/{}/bin:/usr/bin:/bin", d.version));
        isolated(&mut on(sh)).map_err(|e| Error(format!("mask: {e}")))?;
        // Old rows, other databases and logs stay in the copied files. So only the masked content moves on, into new ones.
        let new_sock = sock.join("new");
        run(bin(d, "initdb")?.args(["-U", "stelos", "-A", "trust", "-E", "UTF8", "--no-instructions", "-D"]).arg(seed))?;
        configure(seed)?;
        start(d, seed, &new_sock)?;
        let into = || -> Result<Command> {
            let mut c = bin(d, "psql")?;
            c.args(["-Xq", "-v", "ON_ERROR_STOP=1", "-U", "stelos", "-d", "template1", "-h"]).arg(&new_sock);
            Ok(c)
        };
        let mut roles = bin(d, "pg_dumpall")?;
        roles.args(["--roles-only", "--no-role-passwords"]);
        pipe(&mut on(roles), &mut into()?)?;
        let mut data = bin(d, "pg_dump")?;
        data.args(["--create", "--clean", "--if-exists"]);
        pipe(&mut on(data), &mut into()?)?;
        run(on(bin(d, "vacuumdb")?).args(["-q", "--analyze-only", "-h"]).arg(&new_sock))?;
        stop(d, &raw)?;
        check(d, &new_sock)?;
        stop(d, seed)?;
        fs::remove_dir_all(&raw)?;
    } else {
        check(d, sock)?;
        stop(d, &raw)?;
        fs::rename(&raw, seed)?;
    }
    sync(seed)
}

/// Reads every table and compares every index with its table.
fn check(d: &Database, sock: &Path) -> Result<()> {
    run(bin(d, "pg_amcheck")?.args(["--all", "--install-missing", "--heapallindexed", "-U", &d.superuser, "-h"]).arg(sock))
        .map(drop)
        .map_err(|e| Error(format!("the copy is damaged: {e}")))
}

fn pipe(from: &mut Command, to: &mut Command) -> Result<()> {
    let mut a = from.stdin(Stdio::null()).stdout(Stdio::piped()).spawn()?;
    let out = a.stdout.take().ok_or_else(|| Error("no output".into()))?;
    let b = to.stdin(out).stdout(Stdio::null()).stderr(Stdio::piped()).output()?;
    let a = a.wait()?;
    if a.success() && b.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&b.stderr);
    err(format!("moving the masked data failed: export {a}, import {}: {}", b.status, text.lines().next().unwrap_or_default()))
}
