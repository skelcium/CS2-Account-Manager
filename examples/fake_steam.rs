//! Stands in for Steam in the window test: runs until it is told to shut down, and writes down how it was started.
#![windows_subsystem = "windows"]
use std::{fs, io::Write, thread::sleep, time::Duration};

fn main() {
    let dir = std::env::current_exe().unwrap().with_file_name("");
    let args = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let mut log = fs::OpenOptions::new().create(true).append(true).open(dir.join("log.txt")).unwrap();
    writeln!(log, "start {args}").unwrap();
    let stop = dir.join("stop");
    if args == "-shutdown" {
        fs::write(stop, "").unwrap();
        return;
    }
    // Logs in the chosen account if it has a saved login.
    let read = |f: &str| fs::read_to_string(dir.join(f)).unwrap_or_default();
    let users = read("config/loginusers.vdf");
    let chosen = users.split("\t}").find(|b| b.contains("\"AutoLogin\"\t\t\"1\""));
    let id = chosen.and_then(|b| b.split('"').find_map(|p| p.parse::<u64>().ok().filter(|n| *n > 1 << 40)));
    if let (Some(id), true, false) = (id, read("local.vdf").contains("ConnectCache"), dir.join("refuse").exists()) {
        let key = std::env::var("CS2_ACCOUNTS_STEAM_KEY").unwrap();
        windows_registry::CURRENT_USER.create(format!(r"{key}\ActiveProcess")).unwrap().set_u32("ActiveUser", id as u32).unwrap();
    }
    for _ in 0..300 {
        if stop.exists() {
            sleep(Duration::from_millis(300)); // the real one takes a while too
            fs::remove_file(stop).unwrap();
            return;
        }
        sleep(Duration::from_millis(100));
    }
}
