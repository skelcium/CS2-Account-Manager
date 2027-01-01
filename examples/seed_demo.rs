//! Fills a test folder with made-up accounts for the README picture. Refuses to touch the real accounts.
use base64::{Engine, prelude::BASE64_STANDARD as STANDARD};
use cs2_accounts::{cooldown::Cooldown, gc, store::{self, Account, Avatar, LastCheck, MapRank, Ranks, Tag}};
use jiff::{SignedDuration, Timestamp};

fn main() -> anyhow::Result<()> {
    anyhow::ensure!(std::env::var_os("CS2_ACCOUNTS_DIR").is_some(), "set CS2_ACCOUNTS_DIR to a test folder first");
    let now = Timestamp::now();
    let clear = || Cooldown::Clear { last: None };
    let active = |minutes, level, code| Cooldown::Active { until: now + SignedDuration::from_mins(minutes), detail: format!("level {level}"), reason: Some(gc::reason(code)) };
    let maps = |list: &[(&str, u32, u32, u32)]| list.iter().map(|&(map, rank, wins, losses)| MapRank { map: map.into(), rank, wins, losses }).collect::<Vec<_>>();
    let red = ("Red Trust", "#e5534b");
    let demo = [
        ("duck", "duck_main", &include_bytes!("avatars/duck.svg")[..], clear(), 18432, 14, maps(&[("Mirage", 16, 88, 61), ("Inferno", 15, 54, 40), ("Nuke", 14, 31, 27), ("Anubis", 13, 19, 12)]), vec![("Main", "#57b36f")]),
        ("bread", "bread_alt", &include_bytes!("avatars/bread.svg")[..], clear(), 9120, 9, maps(&[("Dust II", 11, 40, 38), ("Mirage", 10, 22, 19)]), vec![]),
        ("Kevin", "kevin_cs", &include_bytes!("avatars/kevin.jpg")[..], active(25, 1, 7), 12875, 11, maps(&[("Ancient", 13, 33, 20), ("Inferno", 12, 29, 24), ("Mirage", 11, 16, 23)]), vec![("Lent out", "#e59a3c")]),
        ("Greg", "greg_2", &include_bytes!("avatars/greg.svg")[..], active(6 * 1440 + 900, 3, 5), 0, 6, maps(&[("Office", 8, 15, 17)]), vec![red]),
        ("Skel", "skel_old", &include_bytes!("avatars/skel.svg")[..], Cooldown::VacBanned, 0, 0, maps(&[("Dust II", 7, 12, 10)]), vec![]),
    ];
    let all: Vec<_> = demo.into_iter().enumerate().map(|(i, (alias, name, avatar, state, premier, wingman, maps, tags))| Account {
        name: name.into(), steam_id: 76561197960265729 + i as u64,
        last: Some(LastCheck { state, at: now }),
        alias: Some(alias.into()),
        avatar: Some(Avatar { url: String::new(), data: format!("data:image/{};base64,{}", if avatar.starts_with(b"<svg") { "svg+xml" } else { "jpeg" }, STANDARD.encode(avatar)) }),
        ranks: Ranks { premier, wingman, maps },
        tags: tags.into_iter().map(|(n, c)| Tag { name: n.into(), color: c.into() }).collect(),
        ..Default::default()
    }).collect();
    store::save(&all)
}
