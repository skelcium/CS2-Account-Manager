//! Opens the Steam program logged in to a chosen account, using the logins Steam itself remembers.
use crate::store;
use anyhow::{Context, Result, bail, ensure};
use std::{fs, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Mutex, thread::sleep, time::{Duration, Instant}};
use windows_registry::CURRENT_USER;
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Opened {
    /// Steam was already using this account.
    Already,
    /// Steam should log in by itself.
    Remembered,
    /// Steam has no saved login for this account, so it will ask for the password.
    NeedsPassword,
}

/// Closes Steam if it is open and starts it with this account. Blocks until Steam has been started.
pub fn open_as(name: &str, steam_id: u64) -> Result<Opened> {
    static LOCK: Mutex<()> = Mutex::new(());
    let Ok(_lock) = LOCK.try_lock() else { bail!("Steam is already being switched") };

    // Lets tests use a stand-in instead of the real Steam.
    let key = std::env::var("CS2_ACCOUNTS_STEAM_KEY").unwrap_or(r"Software\Valve\Steam".into());
    let steam = CURRENT_USER.open(&key).context("Steam was not found on this PC")?;
    let exe = PathBuf::from(steam.get_string("SteamExe").context("Steam was not found on this PC")?.replace('/', "\\"));
    ensure!(exe.exists(), "Steam was not found on this PC");

    if running(&exe) {
        let active = CURRENT_USER.open(format!(r"{key}\ActiveProcess")).and_then(|k| k.get_u32("ActiveUser")).unwrap_or(0);
        if active == steam_id as u32 {
            start(&exe, &[])?; // brings its window to the front
            return Ok(Opened::Already);
        }
        ensure!(steam.get_u32("RunningAppID").unwrap_or(0) == 0, "close your game first");
        start(&exe, &["-shutdown"])?;
        let begun = Instant::now();
        while running(&exe) {
            ensure!(begun.elapsed() < Duration::from_secs(40), "Steam did not close. Close it yourself and try again");
            sleep(Duration::from_millis(200));
        }
    }

    // Only now: Steam writes this file when it closes.
    let users = exe.with_file_name("config").join("loginusers.vdf");
    let old = fs::read_to_string(&users).unwrap_or_default();
    let known = select(&old, name);
    if let Some(known) = &known {
        let backup = store::path()?.with_file_name("loginusers.backup.vdf");
        fs::create_dir_all(backup.parent().unwrap())?;
        fs::write(backup, &old).context("could not back up Steam's account list")?;
        let tmp = users.with_extension("vdf.tmp");
        fs::write(&tmp, &known.text).and_then(|_| fs::rename(&tmp, &users)).context("could not change Steam's account list")?;
    }
    CURRENT_USER.create(&key)?.set_string("AutoLoginUser", known.as_ref().map_or(name, |k| &k.name))?;
    start(&exe, &[])?;
    Ok(if known.is_some_and(|k| k.remembered) { Opened::Remembered } else { Opened::NeedsPassword })
}

struct Selected {
    text: String,
    /// The name as Steam spells it.
    name: String,
    remembered: bool,
}

/// Steam's account list with this account as the one to log in. None if Steam doesn't know the account.
fn select(users: &str, name: &str) -> Option<Selected> {
    fn field(line: &str) -> Option<(&str, &str)> {
        let mut parts = line.split('"');
        Some((parts.nth(1)?, parts.nth(1)?))
    }
    // Each account is a block: a line with only its ID, then its fields.
    let (mut block, mut ours, mut spelled, mut remembered) = (0, None, String::new(), false);
    for line in users.lines() {
        match field(line) {
            None => block += line.contains('"') as usize,
            Some((k, v)) if k == "AccountName" && v.eq_ignore_ascii_case(name) => (ours, spelled) = (Some(block), v.to_owned()),
            _ => {}
        }
    }
    let ours = ours?;
    block = 0;
    let mut text = String::new();
    for line in users.split_inclusive('\n') {
        match field(line) {
            None => block += line.contains('"') as usize,
            Some(("RememberPassword", v)) if block == ours => remembered = v == "1",
            // "MostRecent" in older versions of Steam.
            Some(("AutoLogin" | "MostRecent", v)) => {
                let end = line.rfind(&format!("\"{v}\"")).unwrap();
                text += &format!("{}\"{}\"{}", &line[..end], (block == ours) as u8, &line[end + v.len() + 2..]);
                continue;
            }
            _ => {}
        }
        text += line;
    }
    Some(Selected { text, name: spelled, remembered })
}

fn start(exe: &Path, args: &[&str]) -> Result<()> {
    Command::new(exe).args(args).current_dir(exe.parent().unwrap())
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().context("could not start Steam")?;
    Ok(())
}

/// Whether this very program is running. Other programs with the same file name don't count.
fn running(exe: &Path) -> bool {
    let (wanted, file) = (exe.to_string_lossy().to_lowercase(), exe.file_name().unwrap().to_string_lossy().to_lowercase());
    let text = |w: &[u16]| String::from_utf16_lossy(w).to_lowercase();
    // SAFETY: plain Win32 calls with buffers that outlive them; every opened handle is closed.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if list == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let (mut more, mut found) = (Process32FirstW(list, &mut entry), false);
        while more != 0 && !found {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            if text(&entry.szExeFile[..len]) == file {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if process.is_null() {
                    found = true; // can't look, so assume it is the one
                } else {
                    let (mut path, mut size) = ([0u16; 1024], 1024);
                    let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0;
                    found = ok && text(&path[..size as usize]) == wanted;
                    CloseHandle(process);
                }
            }
            more = Process32NextW(list, &mut entry);
        }
        CloseHandle(list);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USERS: &str = "\"users\"\r\n{\r\n\t\"1\"\r\n\t{\r\n\t\t\"AccountName\"\t\t\"first\"\r\n\t\t\"PersonaName\"\t\t\"AutoLogin \\\"1\\\" 猫\"\r\n\t\t\"RememberPassword\"\t\t\"0\"\r\n\t\t\"AutoLogin\"\t\t\"1\"\r\n\t\t\"timestamp\"\t\t\"1\"\r\n\t}\r\n\
        \t\"2\"\r\n\t{\r\n\t\t\"AccountName\"\t\t\"second\"\r\n\t\t\"RememberPassword\"\t\t\"1\"\r\n\t\t\"AutoLogin\"\t\t\"0\"\r\n\t\t\"timestamp\"\t\t\"0\"\r\n\t}\r\n}\r\n";

    #[test]
    fn selects_one_account_and_changes_nothing_else() {
        let s = select(USERS, "SECOND").unwrap();
        assert_eq!((s.name.as_str(), s.remembered), ("second", true));
        let changed: Vec<_> = USERS.lines().zip(s.text.lines()).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (_, b))| (i, b.trim())).collect();
        assert_eq!(changed, [(7, "\"AutoLogin\"\t\t\"0\""), (14, "\"AutoLogin\"\t\t\"1\"")]);
        assert_eq!(s.text.len(), USERS.len());
        let s = select(&s.text, "first").unwrap();
        assert!(!s.remembered);
        assert_eq!(s.text, USERS);
        assert!(select(USERS, "third").is_none());
        assert!(select("", "first").is_none());
    }

    #[test]
    fn finds_running_programs() {
        let me = std::env::current_exe().unwrap();
        assert!(running(&me));
        assert!(!running(&Path::new(r"C:\elsewhere").join(me.file_name().unwrap())));
    }
}
