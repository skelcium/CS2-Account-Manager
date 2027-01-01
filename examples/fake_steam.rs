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
    for _ in 0..300 {
        if stop.exists() {
            sleep(Duration::from_millis(300)); // the real one takes a while too
            fs::remove_file(stop).unwrap();
            return;
        }
        sleep(Duration::from_millis(100));
    }
}
