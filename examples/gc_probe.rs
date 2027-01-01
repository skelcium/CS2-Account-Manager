//! Debugging aid: shows the cooldown data in the Game Coordinator's greeting for every saved account.
use cs2_accounts::{steam, store};
use std::time::Duration;
use steam_vent::{ConnectionTrait, GameCoordinator};
use steam_vent_proto::csgo::{GCHandshake, cstrike15_gcmessages::CMsgGCCStrike15_v2_MatchmakingGC2ClientHello as Hello, gcsdk_gcmessages::CMsgClientHello};
use steam_vent_proto::{RpcMessage, steammessages_clientserver::CMsgClientGamesPlayed};
use tokio::time::{sleep, timeout};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let servers = steam::servers().await?;
    for (i, a) in store::load()?.iter().enumerate() {
        let s = steam::connect(&servers, a).await?;
        if s.playing.is_some() { println!("account {} is in a game", i + 1); continue; }
        let hello = CMsgClientHello { version: Some(2000955), ..Default::default() };
        let (_gc, w) = timeout(Duration::from_secs(20), GameCoordinator::with_handshake(&s.conn, &GCHandshake { hello })).await??;
        let m = <Hello as RpcMessage>::parse(&mut w.game_data2())?;
        let ends = m.penalty_seconds.map(|p| jiff::Timestamp::from_second(i64::from(w.rtime32_gc_welcome_timestamp() + p)).unwrap());
        println!("account {}: own {}, seconds {:?}, reason {:?}, ends {:?}, vac {:?}, sign-in list says CS2 ban {:?}, ranks {:?}", i + 1, m.account_id() == a.steam_id as u32,
            m.penalty_seconds, m.penalty_reason, ends, m.vac_banned, s.cs2_vac_ban, m.rankings.iter().map(|r| (r.rank_type_id(), r.rank_id())).collect::<Vec<_>>());
        s.conn.send(CMsgClientGamesPlayed::default()).await?;
        sleep(Duration::from_millis(300)).await;
    }
    Ok(())
}
