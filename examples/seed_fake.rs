//! Fills a test folder with made-up accounts for the window test. Refuses to touch the real accounts.
use cs2_accounts::{cooldown::Cooldown, gc, store::{self, Account, Avatar, LastCheck, MapRank, Ranks, Tag}};
use jiff::{SignedDuration, Timestamp};

fn main() -> anyhow::Result<()> {
    anyhow::ensure!(std::env::var_os("CS2_ACCOUNTS_DIR").is_some(), "set CS2_ACCOUNTS_DIR to a test folder first");
    let now = Timestamp::now();
    let hours = |h: i64| now + SignedDuration::from_hours(h);
    let active = |h| Some(Cooldown::Active { until: hours(h), detail: "level 3".into(), reason: (h < 100).then(|| gc::reason(5)) });
    let states = [
        ("main_account", active(23)), ("fake_week_long", active(161)), ("fake_over", active(-1)),
        ("fake_clear", Some(Cooldown::Clear { last: None })), ("fake_not_listed", Some(Cooldown::NotListed)),
        ("fake_vac", Some(Cooldown::VacBanned)), ("fake_playing", Some(Cooldown::Playing { app_id: 730 })),
        ("fake_unknown", Some(Cooldown::Unknown("the Game Coordinator's answer was not for this account".into()))),
        ("fake_with_a_very_long_name_that_has_to_be_cut_off_somewhere_sensible", None),
    ];
    let rank = |map: &str, rank, wins, losses| MapRank { map: map.into(), rank, wins, losses };
    let maps = vec![rank("Office", 16, 214, 140), rank("Mirage", 15, 61, 48), rank("Italy", 14, 45, 30), rank("Anubis", 13, 17, 9), rank("Vertigo", 0, 3, 4)];
    let svg = |c: &str| format!("data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 2 2'><path fill='%23{c}' d='M0 0h2v2H0z'/><circle cx='1' cy='1' r='.6' fill='%23fff8'/></svg>");
    // Two frames of 1x1 pixel.
    let file = format!("{}.gif", "c".repeat(40));
    let path = store::animation_path(&file).unwrap();
    std::fs::create_dir_all(path.parent().unwrap())?;
    let frame = b"\x21\xf9\x04\x00\x14\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00";
    std::fs::write(path, [&b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\x00\x00\x00\x00\xff"[..], frame, frame, b"\x3b"].concat())?;
    let all: Vec<_> = states.into_iter().enumerate().map(|(i, (name, state))| Account {
        refresh_token: "not.a.token".into(),
        name: name.into(), steam_id: 76561197960265729 + i as u64,
        last: state.map(|state| LastCheck { state, at: hours(-3) }),
        alias: ["Northwind", "<b>Kettle</b> enjoyer", "Ünïcode 猫", "Tuesday team"].get(i).map(|s| s.to_string()),
        avatar: ["b5533c", "3c7ab5", "57b36f", "a56be0"].get(i).map(|c| Avatar { url: String::new(), data: svg(c) }),
        ranks: match i { 0 | 3 | 5 => Ranks { premier: 7000 * (i as u32 + 1), wingman: 12, maps: maps.clone() }, 1 => Ranks { premier: 0, wingman: 0, maps: maps[..1].to_vec() }, _ => Ranks::default() },
        community_banned: matches!(i, 1 | 3),
        animated: (i == 3).then(|| file.clone()),
        tags: if i == 3 { vec![Tag { name: "Red Trust".into(), color: "#e5534b".into() }, Tag { name: "Lent out".into(), color: "#e59a3c".into() }] } else { vec![] },
        ..Default::default()
    }).collect();
    store::save(&all)
}
