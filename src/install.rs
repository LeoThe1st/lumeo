//! Puts a downloaded release in place of the running program.
//!
//! Everything happens in a folder next to the program, so the last step is
//! only renaming, which Windows allows for running programs too. It is done
//! when the program exits; if anything goes wrong the old files go back.

use crate::update::Release;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const STAGING: &str = ".lumeo-update";
const PROGRAM: &str = if cfg!(windows) { "lumeo.exe" } else { "lumeo" };
/// An archive bigger than this isn't ours.
const MAX_SIZE: u64 = 1 << 30;

/// Folder of the running program. Remembered at the start: after the swap the
/// system may say that the program runs from the folder with the old files.
pub fn home() -> Option<PathBuf> {
    static HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    HOME.get_or_init(|| std::env::current_exe().ok()?.parent().map(Path::to_path_buf)).clone()
}

/// Releases are made for Windows only.
pub fn supported() -> bool {
    cfg!(windows) || std::env::var_os("LUMEO_UPDATE_URL").is_some()
}

fn say<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Download, check and unpack a release. `progress` gets values up to 1.
pub fn prepare(release: &Release, cancel: &AtomicBool, progress: impl Fn(f32)) -> Result<(), String> {
    let home = home().ok_or("no program folder")?;
    prepare_in(&home, release, cancel, &progress).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(home.join(STAGING));
    })
}

fn prepare_in(home: &Path, release: &Release, cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<(), String> {
    let want = release.sha256.as_deref().ok_or("no checksum")?;
    let staging = home.join(STAGING);
    let _ = std::fs::remove_dir_all(&staging);
    // fails where the user may not write, such as Program Files
    std::fs::create_dir(&staging).map_err(say("program folder"))?;
    let archive = staging.join("archive.zip");
    let mut file = std::fs::File::create(&archive).map_err(say("program folder"))?;
    let mut hash = Sha256::new();
    let mut done = 0u64;
    crate::platform::http_fetch(&release.archive, &mut |data| {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        done += data.len() as u64;
        if done > MAX_SIZE {
            return Err("the archive is too big".into());
        }
        hash.update(data);
        file.write_all(data).map_err(say("write"))?;
        progress((done as f32 / release.size.max(1) as f32).min(1.0));
        Ok(())
    })?;
    drop(file);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        return Err(format!("wrong checksum of the archive: {got}"));
    }
    unpack(&archive, &staging.join("new"))?;
    let _ = std::fs::remove_file(&archive);
    Ok(())
}

fn unpack(archive: &Path, to: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(say("archive"))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(say("archive"))?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(say("archive"))?;
        // no way out of the folder
        let name = f.enclosed_name().ok_or("bad name in the archive")?;
        let path = to.join(name);
        if f.is_dir() {
            std::fs::create_dir_all(&path).map_err(say("unpack"))?;
            continue;
        }
        std::fs::create_dir_all(path.parent().unwrap_or(to)).map_err(say("unpack"))?;
        let mut out = std::fs::File::create(&path).map_err(say("unpack"))?;
        std::io::copy(&mut f.by_ref().take(MAX_SIZE), &mut out).map_err(say("unpack"))?;
        out.sync_all().map_err(say("unpack"))?;
        #[cfg(unix)]
        if let Some(mode) = f.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
        }
    }
    if !to.join(PROGRAM).is_file() {
        return Err("no program in the archive".into());
    }
    Ok(())
}

fn files(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            files(&p, base, out)?;
        } else {
            out.push(p.strip_prefix(base).unwrap_or(&p).to_path_buf());
        }
    }
    Ok(())
}

/// Swap the files. For the very end, when nothing else is going on.
pub fn apply(version: &str) -> Result<(), String> {
    let home = home().ok_or("no program folder")?;
    swap(&home)?;
    crate::platform::set_installed_version(&home, version);
    Ok(())
}

fn swap(home: &Path) -> Result<(), String> {
    let new = home.join(STAGING).join("new");
    let old = home.join(STAGING).join("old");
    let mut list = Vec::new();
    files(&new, &new, &mut list).map_err(say("update"))?;
    // the program itself last: until then nothing has changed for the user
    list.sort_by_key(|p| p == Path::new(PROGRAM));
    // (from, to) of every renamed file, to undo
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut run = || -> std::io::Result<()> {
        for f in &list {
            let (n, h, o) = (new.join(f), home.join(f), old.join(f));
            for d in [&h, &o].into_iter().filter_map(|p| p.parent()) {
                std::fs::create_dir_all(d)?;
            }
            if h.exists() {
                std::fs::rename(&h, &o)?;
                done.push((h.clone(), o));
            }
            std::fs::rename(&n, &h)?;
            done.push((n, h));
        }
        Ok(())
    };
    run().map_err(|e| {
        for (from, to) in done.iter().rev() {
            if let Err(e) = std::fs::rename(to, from) {
                log::error!("putting {} back: {e}", from.display());
            }
        }
        format!("replacing files: {e}")
    })
}

/// Clean up after an update. True: this is the first start of the new version.
pub fn finish() -> bool {
    let Some(staging) = home().map(|h| h.join(STAGING)).filter(|s| s.is_dir()) else { return false };
    let updated = staging.join("old").is_dir() && !staging.join("new").join(PROGRAM).exists();
    std::thread::spawn(move || {
        // the old program may need a moment to end
        for _ in 0..20 {
            if std::fs::remove_dir_all(&staging).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        log::warn!("could not remove {}", staging.display());
    });
    updated
}

/// Tabs to open again after a restart.
#[derive(Default, Serialize, Deserialize)]
pub struct Session {
    /// Files of every window, and which one was shown.
    pub windows: Vec<(Vec<PathBuf>, usize)>,
}

impl Session {
    fn file() -> PathBuf {
        crate::config::config_dir().join("restart.json")
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(crate::config::config_dir());
        if let Ok(b) = serde_json::to_vec(self) {
            let _ = std::fs::write(Self::file(), b);
        }
    }

    /// Only once.
    pub fn take() -> Option<Session> {
        let b = std::fs::read(Self::file()).ok()?;
        let _ = std::fs::remove_file(Self::file());
        serde_json::from_slice(&b).ok()
    }
}

/// Start the program again; the new one waits for this one to end.
pub fn restart() {
    let Some(exe) = home().map(|h| h.join(PROGRAM)) else { return };
    let r = std::process::Command::new(exe).arg("--after-update").arg(std::process::id().to_string()).spawn();
    if let Err(e) = r {
        log::error!("restart: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumeo-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(p: PathBuf, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }

    #[test]
    fn replaces_files() {
        let d = dir("swap");
        put(d.join(PROGRAM), "old");
        put(d.join("mine.txt"), "keep");
        let new = d.join(STAGING).join("new");
        put(new.join(PROGRAM), "new");
        put(new.join("sub/added.dll"), "added");
        swap(&d).unwrap();
        assert_eq!(read(d.join(PROGRAM)), "new");
        assert_eq!(read(d.join("sub/added.dll")), "added");
        assert_eq!(read(d.join("mine.txt")), "keep");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn puts_files_back_on_failure() {
        let d = dir("undo");
        put(d.join(PROGRAM), "old");
        put(d.join("a.dll"), "old a");
        let staging = d.join(STAGING);
        put(staging.join("new").join(PROGRAM), "new");
        put(staging.join("new/a.dll"), "new a");
        // a folder with something in it is in the way of the old program
        put(staging.join("old").join(PROGRAM).join("x"), "");
        assert!(swap(&d).is_err());
        assert_eq!(read(d.join(PROGRAM)), "old");
        assert_eq!(read(d.join("a.dll")), "old a");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn unpacks_only_programs() {
        let d = dir("zip");
        let zip = |name: &str| {
            let p = d.join("a.zip");
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"data").unwrap();
            z.finish().unwrap();
            p
        };
        unpack(&zip(PROGRAM), &d.join("ok")).unwrap();
        assert_eq!(read(d.join("ok").join(PROGRAM)), "data");
        assert!(unpack(&zip("readme.txt"), &d.join("none")).is_err());
        assert!(unpack(&zip("../out.txt"), &d.join("out")).is_err());
        assert!(!d.join("out.txt").exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
