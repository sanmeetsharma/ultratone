use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
};
use windows::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
};

const API: &str = "https://api.github.com/repos/sanmeetsharma/ultratone/releases/latest";
const DOWNLOAD: &str = "https://github.com/sanmeetsharma/ultratone/releases/download";
const MAX_DOWNLOAD: u64 = 64 * 1024 * 1024;
const HIDDEN: u32 = 0x08000000;

#[derive(Clone)]
pub struct Release {
    tag: String,
    digest: String,
    size: u64,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: u64,
}

pub enum State {
    Checking,
    Available(Release),
    Current,
    Downloading,
    Restart,
    Failed(String),
}

impl State {
    pub fn label(&self) -> &str {
        match self {
            Self::Available(_) => "Install update",
            Self::Checking => "Checking…",
            Self::Downloading => "Downloading…",
            Self::Restart => "Restarting…",
            _ => "Check for update",
        }
    }

    pub fn status(&self) -> String {
        match self {
            Self::Available(release) => format!("{} is ready", release.tag),
            Self::Current => format!("{} is up to date", env!("CARGO_PKG_VERSION")),
            Self::Failed(message) => message.clone(),
            _ => format!("Ultratone {}", env!("CARGO_PKG_VERSION")),
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading | Self::Restart)
    }
}

fn version(tag: &str) -> Option<[u64; 4]> {
    let tag = tag.strip_prefix('v')?;
    let (core, build) = tag.split_once("-build.").unwrap_or((tag, "0"));
    let mut parts = core.split('.');
    let result = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        build.parse().ok()?,
    ];
    parts.next().is_none().then_some(result)
}

fn current_version() -> [u64; 4] {
    version(concat!(
        "v",
        env!("CARGO_PKG_VERSION"),
        "-build.",
        env!("ULTRATONE_BUILD")
    ))
    .expect("numeric build version")
}

fn latest() -> Result<Option<Release>, &'static str> {
    let mut reply = match crate::http_agent()
        .get(API)
        .header("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(reply) => reply,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(_) => return Err("Couldn’t check GitHub. Try again."),
    };
    let published: Published = reply
        .body_mut()
        .read_json()
        .map_err(|_| "GitHub returned invalid release data.")?;
    let tag = published.tag_name;
    if version(&tag).is_none_or(|new| new <= current_version()) {
        return Ok(None);
    }
    let asset = published
        .assets
        .into_iter()
        .find(|item| item.name == "Ultratone.exe")
        .ok_or("The release has no Windows installer yet.")?;
    let digest = asset
        .digest
        .as_deref()
        .and_then(|value| value.strip_prefix("sha256:"))
        .filter(|value| value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("GitHub hasn’t published the release checksum yet.")?;
    if !(1..=MAX_DOWNLOAD).contains(&asset.size) {
        return Err("The update size is invalid.");
    }
    Ok(Some(Release {
        tag,
        digest: digest.to_owned(),
        size: asset.size,
    }))
}

pub fn check() -> Receiver<State> {
    worker(|| match latest() {
        Ok(Some(release)) => State::Available(release),
        Ok(None) => State::Current,
        Err(message) => State::Failed(message.into()),
    })
}

pub fn install(release: Release) -> Receiver<State> {
    worker(move || match stage(release) {
        Ok(()) => State::Restart,
        Err(message) => State::Failed(message),
    })
}

fn worker(task: impl FnOnce() -> State + Send + 'static) -> Receiver<State> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(task());
    });
    receiver
}

fn stage(release: Release) -> Result<(), String> {
    let mut reply = crate::http_agent_with_timeout(60)
        .get(format!("{DOWNLOAD}/{}/Ultratone.exe", release.tag))
        .call()
        .map_err(|_| "Couldn’t download the update from GitHub.")?;
    let mut bytes = Vec::with_capacity(release.size as usize);
    reply
        .body_mut()
        .as_reader()
        .take(release.size + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "The update download was interrupted.")?;
    if bytes.len() as u64 != release.size
        || format!("{:x}", Sha256::digest(&bytes)) != release.digest
    {
        return Err("The update didn’t match the GitHub checksum.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let root = exe.parent().ok_or("Couldn’t find the Ultratone folder.")?;
    let mut random = [0_u8; 8];
    getrandom::fill(&mut random).map_err(|e| e.to_string())?;
    let ticket = root.join(format!(
        ".ultratone-update-{:016x}",
        u64::from_le_bytes(random)
    ));
    fs::create_dir(&ticket).map_err(|_| "Choose a writable folder for Ultratone and try again.")?;
    let result = (|| {
        let helper = ticket.join("helper.exe");
        fs::write(ticket.join("new.exe"), bytes)?;
        fs::copy(&exe, &helper)?;
        Command::new(helper)
            .creation_flags(HIDDEN)
            .arg("--apply-update")
            .arg(std::process::id().to_string())
            .arg(&exe)
            .spawn()?;
        Ok::<(), std::io::Error>(())
    })();
    if result.is_err() {
        cleanup(&ticket);
    }
    result.map_err(|e| format!("Couldn’t prepare the update. {e}"))
}

pub fn apply_args() -> Option<Result<(), String>> {
    let mut args = std::env::args_os().skip(1);
    match args.next()?.to_str()? {
        "--apply-update" => {
            let parent = args.next()?.to_str()?.parse().ok()?;
            let exe = PathBuf::from(args.next()?);
            Some(apply(parent, &exe))
        }
        "--finish-update" => {
            let helper = args.next()?.to_str()?.parse().ok()?;
            let ticket = PathBuf::from(args.next()?);
            if let Ok(exe) = std::env::current_exe() {
                if valid_ticket(&ticket, &exe) {
                    thread::spawn(move || {
                        if wait_for(helper) {
                            cleanup(&ticket);
                        }
                    });
                }
            }
            None
        }
        _ => None,
    }
}

fn valid_ticket(ticket: &Path, exe: &Path) -> bool {
    ticket.parent() == exe.parent()
        && ticket
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with(".ultratone-update-"))
}

fn wait_for(pid: u32) -> bool {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return true;
        };
        let done = WaitForSingleObject(handle, 25_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(handle);
        done
    }
}

fn apply(parent: u32, exe: &Path) -> Result<(), String> {
    let helper = std::env::current_exe().map_err(|e| e.to_string())?;
    let ticket = helper
        .parent()
        .filter(|dir| valid_ticket(dir, exe))
        .ok_or("Invalid update location.")?;
    if !wait_for(parent) {
        return Err("Ultratone is still running. Close it and try again.".into());
    }
    let ready = ticket.join("new.exe");
    let backup = ticket.join("backup.exe");
    fs::rename(exe, &backup).map_err(|e| e.to_string())?;
    if let Err(error) = fs::rename(&ready, exe) {
        fs::rename(&backup, exe)
            .map_err(|e| format!("Restore {} to recover Ultratone. {e}", backup.display()))?;
        return Err(error.to_string());
    }
    if let Err(error) = Command::new(exe)
        .arg("--finish-update")
        .arg(std::process::id().to_string())
        .arg(ticket)
        .spawn()
    {
        let _ = fs::rename(exe, &ready);
        fs::rename(&backup, exe)
            .map_err(|e| format!("Restore {} to recover Ultratone. {e}", backup.display()))?;
        return Err(error.to_string());
    }
    Ok(())
}

fn cleanup(ticket: &Path) {
    for name in ["new.exe", "helper.exe", "backup.exe"] {
        let _ = fs::remove_file(ticket.join(name));
    }
    let _ = fs::remove_dir(ticket);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_ordering_prefers_numeric_builds() {
        assert!(version("v2.2.2-build.12") > version("v2.2.2-build.9"));
        assert!(version("v2.3.0") > version("v2.2.9-build.40"));
        assert_eq!(version("v2.2.2/invalid"), None);
    }
}
