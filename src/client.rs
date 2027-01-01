//! Opens the Steam program logged in to a chosen account, using the login Steam itself remembers, or else ours.
use crate::store::{self, Account};
use anyhow::{Context, Result, bail, ensure};
use std::{fs, path::{Path, PathBuf}, process::{Command, Stdio}, sync::Mutex, thread::sleep, time::{Duration, Instant}};
use windows_registry::CURRENT_USER;
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE, LocalFree},
    Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData},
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
    /// Steam logged in by itself.
    LoggedIn,
    /// Steam was started but hasn't logged in. It may be updating, or asking for the password.
    Waiting,
}

/// Closes Steam if it is open and starts it with this account. Waits until Steam has logged in.
pub fn open_as(account: &Account) -> Result<Opened> {
    static LOCK: Mutex<()> = Mutex::new(());
    let Ok(_lock) = LOCK.try_lock() else { bail!("Steam is already being switched") };

    // Lets tests use a stand-in instead of the real Steam.
    let key = std::env::var("CS2_ACCOUNTS_STEAM_KEY").unwrap_or(r"Software\Valve\Steam".into());
    let steam = CURRENT_USER.open(&key).context("Steam was not found on this PC")?;
    let exe = PathBuf::from(steam.get_string("SteamExe").context("Steam was not found on this PC")?.replace('/', "\\"));
    ensure!(exe.exists(), "Steam was not found on this PC");

    let active = || CURRENT_USER.open(format!(r"{key}\ActiveProcess")).and_then(|k| k.get_u32("ActiveUser")).unwrap_or(0);
    if running(&exe) {
        if active() == account.steam_id as u32 {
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

    // Only now: Steam writes these files when it closes.
    let users = exe.with_file_name("config").join("loginusers.vdf");
    let logins = match std::env::var_os("CS2_ACCOUNTS_STEAM_KEY") {
        Some(_) => exe.with_file_name("local.vdf"),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?).join(r"Steam\local.vdf"),
    };
    let old_users = fs::read_to_string(&users).unwrap_or_default();
    let old_logins = fs::read_to_string(&logins).unwrap_or_default();
    let known = select(&old_users, account);
    // Steam's own saved login comes first. Without one, it gets ours.
    if !(known.remembered && old_logins.contains(&format!("\"{}\"", login_key(&known.name)))) {
        let entry = protect(account.refresh_token.as_bytes(), &known.name)?;
        if let Some(text) = add_login(&old_logins, &login_key(&known.name), &entry) {
            replace(&logins, &old_logins, &text)?;
        }
    }
    replace(&users, &old_users, &known.text)?;
    CURRENT_USER.create(&key)?.set_string("AutoLoginUser", &known.name)?;
    start(&exe, &[])?;

    let wait = std::env::var("CS2_ACCOUNTS_STEAM_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(45);
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(wait) {
        sleep(Duration::from_millis(500));
        if active() == account.steam_id as u32 && running(&exe) {
            return Ok(Opened::LoggedIn);
        }
    }
    Ok(Opened::Waiting)
}

/// Changes one of Steam's files, keeping a copy of the old one in our own folder.
fn replace(file: &Path, old: &str, new: &str) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if !old.is_empty() {
        let backup = store::path()?.with_file_name(format!("{}.backup", file.file_name().unwrap().to_string_lossy()));
        fs::create_dir_all(backup.parent().unwrap())?;
        fs::write(backup, old).context("could not back up Steam's login settings")?;
    }
    fs::create_dir_all(file.parent().unwrap())?;
    let tmp = file.with_extension("vdf.tmp");
    fs::write(&tmp, new).and_then(|_| fs::rename(&tmp, file)).context("could not change Steam's login settings")
}

struct Selected {
    text: String,
    /// The name as Steam spells it.
    name: String,
    remembered: bool,
}

/// Steam's account list with this account as the one to log in. Adds the account if Steam doesn't know it.
fn select(users: &str, account: &Account) -> Selected {
    fn field(line: &str) -> Option<(&str, &str)> {
        let mut parts = line.split('"');
        Some((parts.nth(1)?, parts.nth(1)?))
    }
    // Each account is a block: a line with only its ID, then its fields.
    let (mut block, mut ours, mut name, mut remembered) = (0, None, account.name.to_lowercase(), false);
    for line in users.lines() {
        match field(line) {
            None => block += line.contains('"') as usize,
            Some(("AccountName", v)) if v.eq_ignore_ascii_case(&account.name) => (ours, name) = (Some(block), v.to_owned()),
            _ => {}
        }
    }
    block = 0;
    let mut text = String::new();
    for line in users.split_inclusive('\n') {
        let mut set = |value: bool, old: &str| {
            let at = line.rfind(&format!("\"{old}\"")).unwrap();
            text += &format!("{}\"{}\"{}", &line[..at], value as u8, &line[at + old.len() + 2..]);
        };
        match field(line) {
            Some(("RememberPassword", v)) if Some(block) == ours => {
                remembered = v == "1";
                set(true, v);
            }
            // "MostRecent" in older versions of Steam.
            Some(("AutoLogin" | "MostRecent", v)) => set(Some(block) == ours, v),
            other => {
                block += (other.is_none() && line.contains('"')) as usize;
                text += line;
            }
        }
    }
    if ours.is_none() {
        if text.trim().is_empty() {
            text = "\"users\"\n{\n}\n".into();
        }
        let fields = [("AccountName", name.as_str()), ("RememberPassword", "1"), ("WantsOfflineMode", "0"), ("SkipOfflineModeWarning", "0"), ("AutoLogin", "1"), ("timestamp", "0")];
        let fields: String = fields.iter().map(|(k, v)| format!("\t\t\"{k}\"\t\t\"{v}\"\n")).collect();
        let end = text.rfind('}').unwrap_or(text.len());
        text.insert_str(end, &format!("\t\"{}\"\n\t{{\n{fields}\t}}\n", account.steam_id));
    }
    Selected { text, name, remembered }
}

/// What Steam files a saved login under: the CRC-32 of the account name, then a 1.
fn login_key(name: &str) -> String {
    let crc = name.bytes().fold(!0u32, |crc, b| (0..8).fold(crc ^ b as u32, |c, _| (c >> 1) ^ (0xEDB8_8320 * (c & 1))));
    format!("{:x}1", !crc)
}

/// Adds or replaces one saved login. None if the file doesn't look as expected, so that it is left alone.
fn add_login(logins: &str, key: &str, entry: &str) -> Option<String> {
    let line = format!("\t\t\t\t\t\"{key}\"\t\t\"{entry}\"\n");
    if logins.trim().is_empty() {
        let names = ["MachineUserConfigStore", "Software", "Valve", "Steam", "ConnectCache"];
        let tabs = |n| "\t".repeat(n);
        let open: String = names.iter().enumerate().map(|(i, n)| format!("{0}\"{n}\"\n{0}{{\n", tabs(i))).collect();
        let close: String = (0..names.len()).rev().map(|i| format!("{}}}\n", tabs(i))).collect();
        return Some(open + &line + &close);
    }
    let start = logins.find("\"ConnectCache\"")?;
    let start = start + logins[start..].find("{\n")? + 2;
    let end = start + logins[start..].find('}')?;
    let others: String = logins[start..end].split_inclusive('\n').filter(|l| !l.contains(&format!("\"{key}\""))).collect();
    Some(format!("{}{line}{others}{}", &logins[..start], &logins[end..]))
}

/// Encrypts a login the way Steam does: for this Windows user, with the account name as extra key.
fn protect(token: &[u8], name: &str) -> Result<String> {
    ensure!(!token.is_empty(), "this account has to be added again first");
    let blob = |b: &[u8]| CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 };
    let description: Vec<u16> = "BObfuscateBuffer\0".encode_utf16().collect();
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: the inputs outlive the call and are only read; the output is copied and then freed once.
    unsafe {
        let ok = CryptProtectData(&blob(token), description.as_ptr(), &blob(name.as_bytes()), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out);
        ensure!(ok != 0, "Windows could not encrypt the login");
        let hex = std::slice::from_raw_parts(out.pbData, out.cbData as usize).iter().map(|b| format!("{b:02x}")).collect();
        LocalFree(out.pbData.cast());
        Ok(hex)
    }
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

    fn account(name: &str) -> Account {
        Account { name: name.into(), steam_id: 3, ..Default::default() }
    }

    #[test]
    fn selects_one_account_and_changes_nothing_else() {
        let s = select(USERS, &account("SECOND"));
        assert_eq!((s.name.as_str(), s.remembered), ("second", true));
        let changed: Vec<_> = USERS.lines().zip(s.text.lines()).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (_, b))| (i, b.trim())).collect();
        assert_eq!(changed, [(7, "\"AutoLogin\"\t\t\"0\""), (14, "\"AutoLogin\"\t\t\"1\"")]);
        assert_eq!(s.text.len(), USERS.len());
        let s = select(&s.text, &account("first"));
        assert!(!s.remembered);
        assert_eq!(s.text, USERS.replacen("\"RememberPassword\"\t\t\"0\"", "\"RememberPassword\"\t\t\"1\"", 1));
    }

    #[test]
    fn adds_an_account_steam_does_not_know() {
        for users in [USERS, ""] {
            let s = select(users, &account("Third"));
            assert_eq!((s.name.as_str(), s.remembered), ("third", false));
            assert_eq!(s.text.matches("\"AutoLogin\"\t\t\"1\"").count(), 1);
            assert_eq!(s.text.matches('{').count(), s.text.matches('}').count());
            let again = select(&s.text, &account("third"));
            assert!(again.remembered && again.text == s.text);
        }
    }

    #[test]
    fn saves_logins_like_steam() {
        assert_eq!(login_key("123456789"), "cbf439261"); // the standard CRC-32 check value
        let one = add_login("", "aa1", "00").unwrap();
        let two = add_login(&one, "bb1", "11").unwrap();
        assert!(two.contains("\t\t\t\t\t\"aa1\"\t\t\"00\"\n") && two.contains("\"bb1\"\t\t\"11\""));
        let changed = add_login(&two, "aa1", "22").unwrap();
        assert!(changed.contains("\"aa1\"\t\t\"22\"") && !changed.contains("\"00\"") && changed.contains("\"bb1\"\t\t\"11\""));
        assert_eq!(changed.len(), two.len());
        assert!(add_login("something else", "aa1", "00").is_none());

        let hex = protect(b"a.b.c", "someone").unwrap();
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let open = |name: &[u8]| windows_dpapi::decrypt_data(&bytes, windows_dpapi::Scope::User, Some(name));
        assert_eq!(open(b"someone").unwrap(), b"a.b.c");
        assert!(open(b"other").is_err());
    }

    #[test]
    fn finds_running_programs() {
        let me = std::env::current_exe().unwrap();
        assert!(running(&me));
        assert!(!running(&Path::new(r"C:\elsewhere").join(me.file_name().unwrap())));
    }
}
