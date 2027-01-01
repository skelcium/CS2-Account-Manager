//! Steam's GDPR page for CS2: cooldowns, ranks, alias and avatar. Does not show the account as playing.
use crate::{cooldown::Cooldown, steam, store::{self, Account, Avatar, MapRank}};
use anyhow::{Context, Result};
use base64::{Engine, prelude::BASE64_STANDARD};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use scraper::{Html, Selector};
use std::time::Duration;
use steam_vent::ServerList;

/// Updates ranks, alias and avatar from the page.
pub async fn update_profile(html: &str, account: &mut Account) -> Result<()> {
    if let Some(maps) = map_ranks(html) {
        account.ranks.maps = maps;
    }
    if let Some((premier, wingman)) = mode_ranks(html, Timestamp::now()) {
        account.ranks.premier = premier;
        account.ranks.wingman = wingman;
    }
    let Persona { alias, avatar, animated } = persona(html);
    let found = avatar.is_some();
    account.alias = alias.or(account.alias.take());
    if let Some(url) = avatar.filter(|u| account.avatar.as_ref().is_none_or(|a| a.url != *u)) {
        let res = reqwest::Client::builder().timeout(Duration::from_secs(15)).build()?.get(&url).send().await?;
        let bytes = res.error_for_status()?.bytes().await?;
        anyhow::ensure!(bytes.starts_with(&[0xff, 0xd8]) && bytes.len() < 200_000, "unexpected avatar file");
        account.avatar = Some(Avatar { url, data: format!("data:image/jpeg;base64,{}", BASE64_STANDARD.encode(&bytes)) });
    }
    if found {
        // Only decoration, so a failure is not reported. The next check tries again.
        account.animated = match animated {
            Some(url) => save_animation(&url).await.ok(),
            None => None,
        };
    }
    Ok(())
}

/// Downloads an animated avatar unless we have it. Returns its file name.
async fn save_animation(url: &str) -> Result<String> {
    let file = url.rsplit('/').next().unwrap_or_default().to_owned();
    let path = store::animation_path(&file).context("unexpected file name")?;
    if !path.exists() {
        let res = reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?.get(url).send().await?.error_for_status()?;
        anyhow::ensure!(res.content_length().is_none_or(|n| n < 10_000_000), "too big");
        let bytes = res.bytes().await?;
        anyhow::ensure!(bytes.starts_with(b"GIF8") && bytes.len() < 10_000_000, "not an animated avatar");
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, bytes)?;
    }
    Ok(file)
}

/// Premier rating and Wingman rank. The page keeps listing ranks that ran out long ago, so old ones count as none.
fn mode_ranks(html: &str, now: Timestamp) -> Option<(u32, u32)> {
    let tables = tables(html);
    let (head, rows) = tables.iter().filter_map(|t| t.split_first())
        .find(|(h, _)| h.iter().any(|c| c == "Skill Group") && !h.iter().any(|c| c == "Map"))?;
    let col = |name: &str| head.iter().position(|c| c == name);
    let (mode, rank, last) = (col("Matchmaking Mode")?, col("Skill Group")?, col("Last Match")?);
    let get = |name: &str| {
        let row = rows.iter().find(|r| r.get(mode).is_some_and(|m| m == name))?;
        let played = parse_time(row.get(last)?)?;
        (now.as_second() - played.as_second() < 180 * 86400).then(|| row.get(rank)?.replace(',', "").parse().ok())?
    };
    Some((get("Premier").unwrap_or(0), get("Wingman").filter(|r| *r <= 18).unwrap_or(0)))
}

/// Competitive rank per map, best first. None if the page has no such table.
fn map_ranks(html: &str) -> Option<Vec<MapRank>> {
    let tables = tables(html);
    let (head, rows) = tables.iter().filter_map(|t| t.split_first())
        .find(|(h, _)| h.iter().any(|c| c == "Map") && h.iter().any(|c| c == "Skill Group"))?;
    let col = |name: &str| head.iter().position(|c| c == name);
    let (map, rank, wins, losses) = (col("Map")?, col("Skill Group")?, col("Wins")?, col("Losses")?);
    let number = |r: &[String], i: usize| r.get(i).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut maps: Vec<_> = rows.iter().filter(|r| r.len() == head.len()).map(|r| MapRank {
        map: r[map].clone(),
        rank: Some(number(r, rank)).filter(|n| *n <= 18).unwrap_or(0),
        wins: number(r, wins),
        losses: number(r, losses),
    }).collect();
    maps.sort_by_key(|m| std::cmp::Reverse((m.rank, m.wins)));
    Some(maps)
}

#[derive(Debug, Default, PartialEq)]
struct Persona {
    alias: Option<String>,
    /// Address of the still, 64 pixel avatar.
    avatar: Option<String>,
    /// Address of the animated avatar, for accounts that have one.
    animated: Option<String>,
}

fn persona(html: &str) -> Persona {
    let page = Html::parse_document(html);
    let sel = |s| Selector::parse(s).unwrap();
    let alias = page.select(&sel(".profile_small_header_name a")).next()
        .map(|e| e.text().collect::<String>().trim().to_owned()).filter(|s| !s.is_empty());
    let avatar = page.select(&sel("a.user_avatar img, .playerAvatar img")).filter_map(|e| e.value().attr("src")).find_map(|src| {
        let url = reqwest::Url::parse(src).ok()?;
        let ours = url.scheme() == "https" && url.host_str()?.ends_with(".steamstatic.com");
        let stem = url.path().strip_suffix(".jpg")?;
        let stem = stem.trim_end_matches("_full").trim_end_matches("_medium");
        let hash = stem.rsplit('/').next()?;
        (ours && hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| format!("https://{}{stem}_medium.jpg", url.host_str().unwrap()))
    });
    // The header's own avatar is the animated one. Frames sit in the same place and can be animated too.
    let animated = page.select(&sel(".playerAvatar img, .playerAvatar source"))
        .filter(|e| !e.ancestors().filter_map(scraper::ElementRef::wrap).any(|p| p.value().classes().any(|c| c == "profile_avatar_frame")))
        .flat_map(|e| [e.value().attr("srcset"), e.value().attr("src")]).flatten()
        .filter_map(|src| reqwest::Url::parse(src.split_whitespace().next()?.trim_end_matches(',')).ok())
        .find(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| h.ends_with(".steamstatic.com"))
            && u.path().contains("/items/") && u.path().rsplit('/').next().is_some_and(|f| store::animation_path(f).is_some()))
        .map(|mut u| { u.set_query(None); u.to_string() });
    Persona { alias, avatar, animated }
}

/// Gets the GDPR matchmaking page, renewing the session once if Steam rejects it.
pub async fn fetch(servers: &ServerList, account: &mut Account) -> Result<String> {
    fetch_tab(servers, account, "matchmaking").await
}

pub async fn fetch_tab(servers: &ServerList, account: &mut Account, tab: &str) -> Result<String> {
    steam::ensure_access_token(servers, account, false).await?;
    if let Some(html) = request(account, tab).await? {
        return Ok(html);
    }
    steam::ensure_access_token(servers, account, true).await?;
    request(account, tab).await?.context("Steam treated the web session as signed out")
}

/// None means Steam treated us as signed out: it redirects away from the GDPR page.
async fn request(a: &Account, tab: &str) -> Result<Option<String>> {
    let cookie = format!(
        "steamLoginSecure={}%7C%7C{}; sessionid={:024x}; Steam_Language=english",
        a.steam_id, a.access_token, rand::random::<u128>() >> 32
    );
    // Follow the redirect to a custom profile URL, but don't load the page signed-out requests get sent to.
    let stay = reqwest::redirect::Policy::custom(|next| {
        if next.previous().len() < 5 && next.url().path().contains("/gcpd/") { next.follow() } else { next.stop() }
    });
    let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).redirect(stay).build()?;
    let url = format!("https://steamcommunity.com/profiles/{}/gcpd/730?tab={tab}", a.steam_id);
    let res = client.get(url).header("Cookie", cookie).send().await?;
    if res.status().is_redirection() {
        return Ok(None);
    }
    if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        anyhow::bail!("Steam is rate limiting us, try again in a few minutes");
    }
    Ok(Some(res.error_for_status()?.text().await?))
}

/// Every table on the page, as rows of cell text.
pub fn tables(html: &str) -> Vec<Vec<Vec<String>>> {
    let sel = |s| Selector::parse(s).unwrap();
    let (table, tr, cell) = (sel("table"), sel("tr"), sel("th, td"));
    let text = |c: scraper::ElementRef| {
        c.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
    };
    Html::parse_document(html)
        .select(&table)
        .map(|t| t.select(&tr).map(|r| r.select(&cell).map(text).collect()).collect())
        .collect()
}

fn parse_time(s: &str) -> Option<Timestamp> {
    let s = s.trim_end_matches("GMT").trim_end_matches("UTC").trim();
    let t = DateTime::strptime("%Y-%m-%d %H:%M:%S", s).ok()?;
    Some(t.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())
}

pub fn parse(html: &str, now: Timestamp) -> Cooldown {
    let tables = tables(html);
    if tables.is_empty() {
        return Cooldown::Unknown("no tables on the page".into());
    }
    let has = |h: &str, w: &str| h.to_lowercase().contains(w);
    let mut latest: Option<(Timestamp, String)> = None;
    for table in &tables {
        let Some((head, rows)) = table.split_first() else { continue };
        if !head.iter().any(|h| has(h, "cooldown")) {
            continue;
        }
        let Some(col) = head.iter().position(|h| has(h, "cooldown") && has(h, "expir")) else {
            return Cooldown::Unknown(format!("no expiry column in: {}", head.join(" | ")));
        };
        for row in rows {
            let Some(value) = row.get(col).filter(|v| !v.is_empty() && *v != "-") else { continue };
            let Some(until) = parse_time(value) else {
                return Cooldown::Unknown(format!("unreadable expiry \"{value}\""));
            };
            if latest.as_ref().is_none_or(|(t, _)| until > *t) {
                let detail = head.iter().zip(row).find(|(h, _)| has(h, "level"))
                    .map(|(_, v)| format!("level {v}")).unwrap_or_default();
                latest = Some((until, detail));
            }
        }
    }
    match latest {
        Some((until, detail)) if until > now => Cooldown::Active { until, detail, reason: None },
        Some((t, _)) => Cooldown::Clear { last: Some(t) },
        // Accounts without a cooldown have no cooldown table at all.
        None => Cooldown::Clear { last: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RANKS: &str = "<table><tr><th>Matchmaking Mode</th><th>Wins</th></tr><tr><td>Premier</td><td>5</td></tr></table>";

    fn now() -> Timestamp {
        "2027-01-01T12:00:00Z".parse().unwrap()
    }
    fn page(when: &str) -> String {
        format!("{RANKS}<table><tr><th>Competitive Cooldown Expiration</th><th>Competitive Cooldown Level</th><th>Acknowledged</th></tr><tr><td>{when}</td><td>2</td><td>No</td></tr></table>")
    }

    #[test]
    fn active() {
        assert_eq!(parse(&page("2027-01-01 14:30:00 GMT"), now()), Cooldown::Active {
            until: "2027-01-01T14:30:00Z".parse().unwrap(),
            detail: "level 2".into(),
            reason: None,
        });
    }
    #[test]
    fn expired() {
        assert!(matches!(parse(&page("2026-12-31 14:30:00 GMT"), now()), Cooldown::Clear { last: Some(_) }));
    }
    #[test]
    fn no_cooldown_table() {
        assert_eq!(parse(RANKS, now()), Cooldown::Clear { last: None });
    }
    #[test]
    fn never_guesses() {
        for html in [page("soon"), "<p>hi</p>".into(), page("x").replace("Expiration", "End")] {
            assert!(matches!(parse(&html, now()), Cooldown::Unknown(_)), "{html}");
        }
    }
    #[test]
    fn reads_mode_ranks() {
        let row = |m: &str, rank: &str, day: &str| format!("<tr><td>{m}</td><td>{rank}</td><td>{day} 10:00:00 GMT</td></tr>");
        let page = |rows: String| format!("<table><tr><th>Matchmaking Mode</th><th>Skill Group</th><th>Last Match</th></tr>{rows}</table>");
        let html = page(row("Premier", "18,432", "2026-12-20") + &row("Wingman", "10", "2026-12-20"));
        assert_eq!(mode_ranks(&html, now()), Some((18432, 10)));
        let html = page(row("Premier", "", "2026-12-20") + &row("Wingman", "10", "2024-03-01"));
        assert_eq!(mode_ranks(&html, now()), Some((0, 0)));
    }
    #[test]
    fn reads_map_ranks() {
        let html = "<table><tr><th>Matchmaking Mode</th><th>Wins</th><th>Skill Group</th></tr></table>\
            <table><tr><th>Matchmaking Mode</th><th>Map</th><th>Wins</th><th>Ties</th><th>Losses</th><th>Skill Group</th></tr>\
            <tr><td>Ranked Competitive</td><td>Dust II</td><td>20</td><td>2</td><td>18</td><td></td></tr>\
            <tr><td>Ranked Competitive</td><td>Office</td><td>300</td><td>10</td><td>200</td><td>16</td></tr></table>";
        let m = |map: &str, rank, wins, losses| MapRank { map: map.into(), rank, wins, losses };
        assert_eq!(map_ranks(html), Some(vec![m("Office", 16, 300, 200), m("Dust II", 0, 20, 18)]));
        assert_eq!(map_ranks(RANKS), None);
    }
    #[test]
    fn reads_persona() {
        let h = "0123456789abcdef0123456789abcdef01234567";
        let page = |host: &str| format!("<div class=playerAvatar><img src='https://{host}/frame.png'><img src='https://{host}/{h}_full.jpg'></div>\
            <span class=profile_small_header_name><a> Some &lt;b&gt; One </a></span>");
        let p = persona(&page("avatars.fastly.steamstatic.com"));
        assert_eq!(p.alias.as_deref(), Some("Some <b> One"));
        assert_eq!(p.avatar, Some(format!("https://avatars.fastly.steamstatic.com/{h}_medium.jpg")));
        assert_eq!(p.animated, None);
        assert_eq!(persona(&page("evil.example")).avatar, None);
    }
    #[test]
    fn reads_animated_avatar() {
        // The layout seen on real accounts, with Steam's address for animated items filled in.
        let (still, frame, moving) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let items = "https://shared.fastly.steamstatic.com/community_assets/images/items/1970220";
        let page = |avatar: &str| format!("<div class='playerAvatar medium offline'><div class='profile_avatar_frame'><picture><img src='{items}/{frame}.gif'></picture></div>\
            <picture><source media='(prefers-reduced-motion: reduce)' srcset='https://avatars.fastly.steamstatic.com/{still}_medium.jpg'></source><img srcset='{avatar}' ></picture></div>");
        assert_eq!(persona(&page(&format!("{items}/{moving}.gif"))).animated, Some(format!("{items}/{moving}.gif")));
        assert_eq!(persona(&page(&format!("https://avatars.fastly.steamstatic.com/{still}_medium.jpg"))).animated, None);
        assert_eq!(persona(&page(&format!("https://evil.example/items/1/{moving}.gif"))).animated, None);
    }
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn online_downloads_animated_avatar() {
        let file = save_animation("https://shared.fastly.steamstatic.com/community_assets/images/items/2835780/b79fa7dca179878e268ee3b4eefa066132b5cdc6.gif").await.unwrap();
        let path = store::animation_path(&file).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 100_000);
        store::clean_animations().unwrap();
        assert!(!path.exists(), "unused files are deleted");
    }
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn online_signed_out_is_detected() {
        let a = Account { steam_id: 76561197960287930, access_token: "x".into(), ..Default::default() };
        assert!(request(&a, "matchmaking").await.unwrap().is_none());
    }
}
