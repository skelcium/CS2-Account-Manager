//! Saved sessions, encrypted with DPAPI for the current Windows user. Never holds passwords.
use crate::cooldown::Cooldown;
use anyhow::{Context, Result};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::Mutex};
use windows_dpapi::{Scope, decrypt_data, encrypt_data};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub steam_id: u64,
    pub refresh_token: String,
    pub access_token: String,
    pub guard_data: Option<String>,
    #[serde(default)]
    pub last: Option<LastCheck>,
    /// The Steam profile name, which the owner can change at any time.
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub avatar: Option<Avatar>,
    /// File name of the animated avatar, if there is one. The files are big, so they are kept outside this one.
    #[serde(default)]
    pub animated: Option<String>,
    #[serde(default)]
    pub ranks: Ranks,
    /// Banned from the Steam community, which is not a ban in CS2.
    #[serde(default)]
    pub community_banned: bool,
    #[serde(default)]
    pub tags: Vec<Tag>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Avatar {
    pub url: String,
    /// The picture itself as a data: link, so the window loads nothing from the web.
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    pub color: String,
}

/// Ranks are 0 when there is none. Map and Wingman ranks run from 1 (Silver I) to 18 (Global Elite).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ranks {
    pub premier: u32,
    pub wingman: u32,
    pub maps: Vec<MapRank>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapRank {
    pub map: String,
    pub rank: u32,
    pub wins: u32,
    pub losses: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LastCheck {
    pub state: Cooldown,
    pub at: Timestamp,
}

pub fn path() -> Result<PathBuf> {
    // Lets tests run without touching the real accounts.
    if let Some(dir) = std::env::var_os("CS2_ACCOUNTS_DIR") {
        return Ok(PathBuf::from(dir).join("sessions.dat"));
    }
    let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(base).join("cs2-accounts").join("sessions.dat"))
}

/// Where an animated avatar is kept. None if the name isn't one of ours.
pub fn animation_path(file: &str) -> Option<PathBuf> {
    let hash = file.strip_suffix(".gif")?;
    let ours = hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    ours.then_some(path().ok()?.with_file_name("avatars").join(file))
}

/// Deletes animated avatars that no account uses any more.
pub fn clean_animations() -> Result<()> {
    let used = load()?;
    let Ok(files) = fs::read_dir(path()?.with_file_name("avatars")) else { return Ok(()) };
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if let Some(path) = animation_path(&name).filter(|_| !used.iter().any(|a| a.animated.as_ref() == Some(&name))) {
            fs::remove_file(path).ok();
        }
    }
    Ok(())
}

pub fn load() -> Result<Vec<Account>> {
    let path = path()?;
    if !path.exists() {
        return Ok(vec![]);
    }
    decode(&fs::read(path)?)
}

pub fn save(accounts: &[Account]) -> Result<()> {
    let path = path()?;
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, encode(accounts)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}

/// Loads, changes and saves in one step, so parallel results don't overwrite each other.
pub fn update<T>(change: impl FnOnce(&mut Vec<Account>) -> T) -> Result<T> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut accounts = load()?;
    let out = change(&mut accounts);
    save(&accounts)?;
    Ok(out)
}

/// Adds an account, or replaces its session if it is already saved.
pub fn add(account: Account) -> Result<()> {
    update(|all| match all.iter_mut().find(|a| a.steam_id == account.steam_id) {
        Some(old) => {
            old.name = account.name;
            old.refresh_token = account.refresh_token;
            old.access_token = account.access_token;
            old.guard_data = account.guard_data;
        }
        None => all.push(account),
    })
}

fn encode(accounts: &[Account]) -> Result<Vec<u8>> {
    encrypt_data(&serde_json::to_vec(accounts)?, Scope::User, None)
}

fn decode(data: &[u8]) -> Result<Vec<Account>> {
    let plain = decrypt_data(data, Scope::User, None).context("could not decrypt saved sessions")?;
    let mut all: Vec<Account> = serde_json::from_slice(&plain)?;
    // Saved reasons get today's texts, as codes become known over time.
    for account in &mut all {
        if let Some(LastCheck { state: Cooldown::Active { reason: Some(reason), .. }, .. }) = &mut account.last {
            *reason = crate::gc::reason(reason.code);
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_reasons_get_new_texts() {
        let old = crate::cooldown::Reason { code: 22, short: "Reason 22".into(), text: "unknown".into() };
        let state = Cooldown::Active { until: Timestamp::now(), detail: String::new(), reason: Some(old) };
        let saved = encode(&[Account { last: Some(LastCheck { state, at: Timestamp::now() }), ..Default::default() }]).unwrap();
        let Cooldown::Active { reason: Some(r), .. } = decode(&saved).unwrap().remove(0).last.unwrap().state else { panic!() };
        assert_eq!((r.short.as_str(), r.text.as_str()), ("Irregular play", "VAC has flagged the gameplay as irregular"));
    }

    #[test]
    fn animation_names_cannot_leave_the_folder() {
        let h = "0123456789abcdef0123456789abcdef01234567";
        assert!(animation_path(&format!("{h}.gif")).unwrap().ends_with(format!("avatars/{h}.gif")));
        for bad in ["../sessions.dat", "a.gif", "..\\..\\x.gif", ""] {
            assert_eq!(animation_path(bad), None);
        }
    }

    #[test]
    fn round_trips_encrypted() {
        let a = Account { name: "someone".into(), refresh_token: "secret-token".into(), ..Default::default() };
        let enc = encode(&[a]).unwrap();
        assert!(!enc.windows(12).any(|w| w == b"secret-token"));
        assert_eq!(decode(&enc).unwrap()[0].refresh_token, "secret-token");
    }
}
