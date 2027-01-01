//! What a check can find, and running checks for many accounts at once.
use crate::{gc, gdpr, steam, store::{self, Account, LastCheck}};
use anyhow::Result;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::{Duration, Instant}};
use steam_vent::ServerList;
use tokio::{sync::{Semaphore, mpsc}, task::JoinSet};

/// Accounts checked at the same time. Kept modest because Steam limits logins per IP address.
const PARALLEL: usize = 5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum Cooldown {
    Active {
        until: Timestamp,
        detail: String,
        #[serde(default)]
        reason: Option<Reason>,
    },
    /// No cooldown now. `last` is when the previous one ended, if the source says.
    Clear { last: Option<Timestamp> },
    /// VAC banned in CS2. Bans in other games are ignored.
    VacBanned,
    /// The account is in a game somewhere else, so the Game Coordinator can't be asked.
    Playing { app_id: u32 },
    /// Saved by early versions, which missed cooldowns. Says nothing about whether there is one.
    NotListed,
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reason {
    pub code: u32,
    pub short: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// Steam's GDPR page for cooldowns and ranks, and the sign-in for CS2 bans. Only a new cooldown also asks the
    /// Game Coordinator, once, for the reason. That shows the account as playing CS2 for a moment.
    Steam,
    /// Only the Game Coordinator, for debugging.
    GameCoordinator,
}

pub struct Checked {
    /// The account with any renewed tokens and, if the check worked, its new `last` result.
    pub account: Account,
    pub result: Result<Cooldown>,
    /// Why ranks, alias and avatar could not be refreshed, if they could not.
    pub profile_error: Option<String>,
    pub took: Duration,
}

async fn check(servers: &ServerList, account: &mut Account, profile_error: &mut Option<String>) -> Result<Cooldown> {
    let (ban, community) = match steam::bans(servers, account).await {
        Ok((ban, community)) => (ban, Some(community)),
        Err(e) if e.to_string().contains("log in again") => return Err(e),
        // The page may still work with the web token we have.
        Err(_) => (None, None),
    };
    let html = gdpr::fetch(servers, account).await;
    if let Some(community) = community {
        let mut banned = community.await.ok().flatten();
        // Steam leaves the answer out now and then, so ask once more.
        if banned.is_none() && let Ok((_, again)) = steam::bans(servers, account).await {
            banned = again.await.ok().flatten();
        }
        // If it still didn't say, what we already know stands.
        account.community_banned = banned.unwrap_or(account.community_banned);
    }
    let html = html?;
    *profile_error = gdpr::update_profile(&html, account).await.err().map(|e| crate::explain(&e));
    // If Steam didn't say, a ban we already know about still stands.
    let known = matches!(&account.last, Some(l) if l.state == Cooldown::VacBanned);
    if ban.unwrap_or(known) {
        return Ok(Cooldown::VacBanned);
    }
    let mut state = gdpr::parse(&html, Timestamp::now());
    if let Cooldown::Active { until, reason, .. } = &mut state {
        *reason = known_reason(account, *until);
        if reason.is_none() {
            // A missing reason is no reason to fail the check. It is asked for again next time.
            if let Ok(Cooldown::Active { until: same, reason: found, .. }) = gc::check(servers, account).await {
                if same_end(*until, same) {
                    *reason = found;
                }
            }
        }
    }
    Ok(state)
}

fn same_end(a: Timestamp, b: Timestamp) -> bool {
    (a.as_second() - b.as_second()).abs() < 120
}

/// The reason we already have for this very cooldown.
fn known_reason(account: &Account, until: Timestamp) -> Option<Reason> {
    match &account.last.as_ref()?.state {
        Cooldown::Active { until: old, reason, .. } if same_end(*old, until) => reason.clone(),
        _ => None,
    }
}

/// Checks accounts in parallel, saving and sending each result as soon as it is ready.
pub async fn check_all(accounts: Vec<Account>, source: Source) -> Result<mpsc::UnboundedReceiver<Checked>> {
    let servers = steam::servers().await?;
    let slots = Arc::new(Semaphore::new(PARALLEL));
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        for mut account in accounts {
            let (servers, slots, tx) = (servers.clone(), slots.clone(), tx.clone());
            tasks.spawn(async move {
                let _slot = slots.acquire_owned().await;
                let start = Instant::now();
                let mut profile_error = None;
                let result = match source {
                    Source::Steam => check(&servers, &mut account, &mut profile_error).await,
                    Source::GameCoordinator => gc::check(&servers, &mut account).await,
                };
                if let Ok(state) = &result {
                    account.last = Some(LastCheck { state: state.clone(), at: Timestamp::now() });
                }
                // Only touches an account that is still saved, so one removed meanwhile stays removed.
                let saved = store::update(|all| {
                    if let Some(a) = all.iter_mut().find(|a| a.steam_id == account.steam_id) {
                        // Tags may have been edited during the check, so keep the saved ones.
                        account.tags = std::mem::take(&mut a.tags);
                        *a = account.clone();
                    }
                });
                let result = result.and_then(|r| saved.map(|_| r));
                tx.send(Checked { account, result, profile_error, took: start.elapsed() }).ok();
            });
        }
        while tasks.join_next().await.is_some() {}
    });
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};

    #[test]
    fn asks_for_each_reason_once() {
        let t: Timestamp = "2027-01-01T12:30:00Z".parse().unwrap();
        let reason = gc::reason(7);
        let state = Cooldown::Active { until: t, detail: String::new(), reason: Some(reason.clone()) };
        let a = Account { last: Some(LastCheck { state, at: t }), ..Default::default() };
        assert_eq!(known_reason(&a, t), Some(reason));
        assert_eq!(known_reason(&a, t + jiff::SignedDuration::from_hours(3)), None);
        assert_eq!(known_reason(&Account::default(), t), None);
    }

    #[tokio::test]
    #[ignore = "uses the network"]
    async fn online_fake_sessions_fail_cleanly() {
        // No saved account has this ID, so the real store is left as it is.
        let exp = Timestamp::now().as_second() + 99 * 86400;
        let body = BASE64_URL_SAFE_NO_PAD.encode(format!(r#"{{"iss":"steam","sub":"76561197960265729","exp":{exp}}}"#));
        let fake = |n: &str| Account { name: n.into(), steam_id: 76561197960265729, refresh_token: format!("h.{body}.s"), ..Default::default() };
        let mut rx = check_all(vec![fake("zzfake1"), fake("zzfake2")], Source::GameCoordinator).await.unwrap();
        let mut seen = 0;
        while let Some(c) = rx.recv().await {
            println!("{}: {:#} [{:?}]", c.account.name, c.result.expect_err("must be refused"), c.took);
            seen += 1;
        }
        assert_eq!(seen, 2);
    }
}
