//! Asks CS2's Game Coordinator for the cooldown. The account shows as playing CS2 for a few seconds.
use crate::{cooldown::{Cooldown, Reason}, steam, store::Account};
use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};
use std::time::Duration;
use steam_vent::{Connection, ConnectionTrait, GameCoordinator, ServerList};
use steam_vent_proto::csgo::{
    GCHandshake,
    cstrike15_gcmessages::{
        CMsgGCCStrike15_v2_MatchmakingGC2ClientHello as Answer,
    },
    gcsdk_gcmessages::CMsgClientHello,
};
use steam_vent_proto::{
    RpcMessage,
    steammessages_clientserver::CMsgClientGamesPlayed, steammessages_clientserver_login::CMsgClientLogOff,
};
use tokio::time::{sleep, timeout};

/// ClientVersion from CS2's steam.inf (patch 1.42.0.2). Raise it if the Game Coordinator stops answering.
const CLIENT_VERSION: u32 = 2000955;
const GC_TIMEOUT: Duration = Duration::from_secs(25);

pub async fn check(servers: &ServerList, account: &mut Account) -> Result<Cooldown> {
    let steam::Session { conn, playing, cs2_vac_ban, .. } = steam::connect(servers, account).await?;
    // Steam ignores our request to play while another session is in a game, and we never kick that session.
    let result = match playing {
        _ if cs2_vac_ban == Some(true) => Ok(Cooldown::VacBanned),
        Some(app_id) => Ok(Cooldown::Playing { app_id }),
        None => {
            let answer = timeout(GC_TIMEOUT, ask(&conn)).await;
            conn.send(CMsgClientGamesPlayed::default()).await.ok();
            answer
                .context("CS2's Game Coordinator did not answer, it may be busy or down")
                .and_then(|r| r)
                .map(|a| {
                    interpret(&a, account.steam_id as u32, Timestamp::now())
                })
        }
    };
    steam::renew_if_ageing(&conn, account).await;
    conn.send(CMsgClientLogOff::default()).await.ok();
    // Let the goodbye leave before the connection drops.
    sleep(Duration::from_millis(200)).await;
    result
}

/// CS2's greeting carries our account data in `game_data2`. Asking for it separately gets no answer, and the
/// player profile leaves the cooldown out.
async fn ask(conn: &Connection) -> Result<Answer> {
    let hello = CMsgClientHello { version: Some(CLIENT_VERSION), ..Default::default() };
    let (_gc, welcome) = GameCoordinator::with_handshake(conn, &GCHandshake { hello }).await?;
    Ok(<Answer as RpcMessage>::parse(&mut welcome.game_data2())?)
}

fn interpret(a: &Answer, account_id: u32, now: Timestamp) -> Cooldown {
    // An empty or foreign answer must not read as "no cooldown".
    if a.account_id() != account_id {
        return Cooldown::Unknown("the Game Coordinator's answer was not for this account".into());
    }
    if a.vac_banned() != 0 {
        return Cooldown::VacBanned;
    }
    match a.penalty_seconds() {
        0 => Cooldown::Clear { last: None },
        s => Cooldown::Active { until: now + SignedDuration::from_secs(s.into()), detail: String::new(), reason: Some(reason(a.penalty_reason())) },
    }
}

/// The codes and texts follow CS2's own table (GetCooldownReason in client.dll, read 2027-01-01).
/// 7 and 22 were also confirmed against what CS2 showed.
pub fn reason(code: u32) -> Reason {
    let (short, text) = match code {
        1 => ("Kicked", "kicked from the last match"),
        2 => ("Team kills", "killed too many teammates"),
        3 => ("Team kill", "killed a teammate at round start"),
        4 => ("No reconnect", "failed to reconnect to the last match"),
        5 => ("Abandoned", "abandoned the last match"),
        6 => ("Team damage", "did too much damage to teammates"),
        7 => ("Team damage", "did too much damage to teammates at round start"),
        8 => ("Untrusted", "permanently Untrusted"),
        9 => ("Kicked often", "kicked from too many recent matches"),
        10 => ("Overwatch", "convicted by Overwatch, majorly disruptive"),
        11 => ("Overwatch", "convicted by Overwatch, minorly disruptive"),
        12 => ("Checking", "CS2 is still resolving the matchmaking state of the account"),
        13 => ("Checking", "CS2 is still resolving the matchmaking state after the last match"),
        14 => ("Untrusted", "permanently Untrusted"),
        16 => ("No connect", "failed to connect by match start"),
        17 => ("Kick abuse", "kicked too many teammates in recent matches"),
        18 => ("Calibrating", "waiting for the Skill Group to be calibrated after recent wins"),
        19 | 20 => ("Server token", "a server using the account's game server login token was banned"),
        21 => ("Griefing", "received significantly more griefing reports than most players"),
        22 => ("Irregular play", "VAC has flagged the gameplay as irregular"),
        23 => ("Irregular party", "partied with a player whose gameplay VAC has flagged as irregular"),
        _ => return Reason { code, short: format!("Reason {code}"), text: "unknown".into() },
    };
    Reason { code, short: short.into(), text: text.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(seconds: u32, vac: i32) -> Answer {
        Answer { account_id: Some(7), penalty_seconds: Some(seconds), penalty_reason: Some(5), vac_banned: Some(vac), ..Default::default() }
    }

    #[test]
    fn reads_answers() {
        let now: Timestamp = "2027-01-01T12:00:00Z".parse().unwrap();
        assert_eq!(interpret(&answer(1800, 0), 7, now), Cooldown::Active {
            until: "2027-01-01T12:30:00Z".parse().unwrap(),
            detail: String::new(),
            reason: Some(reason(5)),
        });
        assert_eq!(interpret(&answer(0, 0), 7, now), Cooldown::Clear { last: None });
        assert_eq!(interpret(&Answer { account_id: Some(7), ..Default::default() }, 7, now), Cooldown::Clear { last: None });
        assert_eq!(interpret(&answer(0, 1), 7, now), Cooldown::VacBanned);
        assert!(matches!(interpret(&Answer::default(), 7, now), Cooldown::Unknown(_)));
    }
}
