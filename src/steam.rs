//! Login, connecting with a saved session, and session renewal.
use crate::store::Account;
use anyhow::{Context, Result, bail};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use jiff::Timestamp;
use serde::Deserialize;
use std::{convert::Infallible, io::{Read, Write}, sync::{Arc, Mutex}, time::Duration};
use steam_vent::auth::{AuthConfirmationHandler, GuardDataStore};
use steam_vent::connection::UnAuthenticatedConnection;
use steam_vent::{Connection, ConnectionTrait, ReadonlyConnection, ServerList};
use steam_vent_proto::{RpcMessage, RpcMessageWithKind, enums_clientserver::EMsg};
use steam_vent_proto::steammessages_auth_steamclient::{
    CAuthentication_AccessToken_GenerateForApp_Request, ETokenRenewalType,
};
use steam_vent_proto::steammessages_clientserver::CMsgClientIsLimitedAccount;
use steam_vent_proto::steammessages_clientserver_login::CMsgClientLogOff;
use steam_vent_proto::steammessages_clientserver_2::CMsgClientPlayingSessionState;
use tokio::{task::JoinHandle, time::timeout};

const TOO_MANY: &str = "Steam is refusing logins from here for now, after too many tries. Wait a while before trying again";
const LOST: &str = "the connection to Steam keeps dropping. Try again in a moment";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
const NET_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
struct Claims {
    sub: String,
    exp: i64,
}

fn claims(jwt: &str) -> Result<Claims> {
    let body = jwt.split('.').nth(1).context("malformed Steam token")?;
    Ok(serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(body)?)?)
}

/// True if the token is still good `margin` seconds from now.
fn valid_for(jwt: &str, margin: i64) -> bool {
    claims(jwt).is_ok_and(|c| c.exp > Timestamp::now().as_second() + margin)
}

/// Hands stored guard data to steam-vent and catches any replacement, so it ends up in our encrypted file.
#[derive(Clone)]
struct Guard(Arc<Mutex<Option<String>>>);

impl GuardDataStore for Guard {
    type Err = Infallible;
    async fn store(&mut self, _: &str, token: String) -> Result<(), Infallible> {
        if !token.is_empty() {
            *self.0.lock().unwrap() = Some(token);
        }
        Ok(())
    }
    async fn load(&mut self, _: &str) -> Result<Option<String>, Infallible> {
        Ok(self.0.lock().unwrap().clone())
    }
}

pub async fn servers() -> Result<ServerList> {
    Ok(timeout(NET_TIMEOUT, ServerList::discover()).await.context("could not reach Steam")??)
}

/// Opens a connection, moving on to the next server in the list when one doesn't answer.
async fn open(servers: &ServerList) -> Result<UnAuthenticatedConnection> {
    let mut last = anyhow::anyhow!("no answer");
    for _ in 0..4 {
        match timeout(Duration::from_secs(5), UnAuthenticatedConnection::connect(servers)).await {
            Ok(Ok(conn)) => return Ok(conn),
            Ok(Err(e)) => last = e.into(),
            Err(_) => last = anyhow::anyhow!("no answer"),
        }
    }
    Err(last.context("could not connect to any of 4 Steam servers"))
}

pub async fn login<H: AuthConfirmationHandler>(
    user: &str,
    password: &str,
    guard_data: Option<String>,
    confirm: H,
) -> Result<Account> {
    let guard = Guard(Arc::new(Mutex::new(guard_data)));
    let servers = servers().await?;
    let raw = open(&servers).await?;
    let refresh_token = timeout(LOGIN_TIMEOUT, raw.login_token(&servers, user, password, guard.clone(), confirm))
        .await
        .context("login was not confirmed in time")?
        .map_err(|e| {
            let text = e.to_string();
            // steam-vent only exposes these result codes as text.
            let hint = [
                ("InvalidPassword", "wrong username or password"),
                ("TwoFactorCodeMismatch", "wrong Steam Guard code"),
                ("InvalidLoginAuthCode", "wrong Steam Guard code"),
                ("RateLimitExceeded", TOO_MANY),
                ("AccountLoginDeniedThrottle", TOO_MANY),
                ("closed connection", LOST),
                ("timed out", LOST),
                ("end of stream", LOST),
                ("WebSocket", LOST),
            ];
            match hint.iter().find(|(code, _)| text.contains(code)) {
                Some((_, msg)) => anyhow::anyhow!(*msg),
                None => e.into(),
            }
        })?;
    let guard_data = guard.0.lock().unwrap().clone();
    Ok(Account {
        name: user.to_owned(),
        steam_id: claims(&refresh_token)?.sub.parse()?,
        refresh_token,
        access_token: String::new(),
        guard_data,
        ..Default::default()
    })
}

const CS2: u32 = 730;

pub struct Session {
    pub conn: Connection,
    /// The app another session is playing, if there is one.
    pub playing: Option<u32>,
    /// Whether the account has a VAC ban that covers CS2. None if Steam didn't say.
    pub cs2_vac_ban: Option<bool>,
    /// Whether the account is banned from the Steam community. Steam takes up to 4 seconds to say, so it is
    /// waited for separately. None if Steam didn't say.
    pub community_ban: JoinHandle<Option<bool>>,
}

/// Steam's list of VAC bans: a count, then for each ban the first and last app it covers.
#[derive(Debug, Default, PartialEq)]
struct VacStatus(Vec<(u32, u32)>);

impl VacStatus {
    fn covers(&self, app: u32) -> bool {
        self.0.iter().any(|&(a, b)| (a.min(b)..=a.max(b)).contains(&app))
    }
}

impl RpcMessage for VacStatus {
    fn parse(reader: &mut dyn Read) -> protobuf::Result<Self> {
        let mut number = || {
            let mut b = [0; 4];
            reader.read_exact(&mut b).map(|_| u32::from_le_bytes(b))
        };
        let count = number()?;
        let mut bans = vec![];
        for _ in 0..count {
            bans.push((number()?, number()?));
            number()?; // always 0
        }
        Ok(VacStatus(bans))
    }
    fn write(&self, _: &mut dyn Write) -> protobuf::Result<()> {
        unreachable!("only ever received")
    }
    fn encode_size(&self) -> usize {
        0
    }
}

impl RpcMessageWithKind for VacStatus {
    type KindEnum = EMsg;
    const KIND: EMsg = EMsg::k_EMsgClientVACBanStatus;
}

/// Signs in with the saved session.
pub async fn connect(servers: &ServerList, account: &Account) -> Result<Session> {
    if !valid_for(&account.refresh_token, 0) {
        bail!("saved session expired, log in again");
    }
    let raw = open(servers).await?;
    timeout(NET_TIMEOUT, async {
        // Steam sends these right after sign-in, so start listening first.
        let vac = ReadonlyConnection::one::<VacStatus>(&raw);
        let state = ReadonlyConnection::one::<CMsgClientPlayingSessionState>(&raw);
        let limits = ReadonlyConnection::one::<CMsgClientIsLimitedAccount>(&raw);
        let conn = raw.access(&account.name, &account.refresh_token).await.map_err(|e| {
            if e.to_string().contains("AccessDenied") {
                return anyhow::anyhow!("Steam no longer accepts the saved session, log in again");
            }
            anyhow::Error::from(e).context("Steam refused the saved session")
        })?;
        let community_ban = tokio::spawn(async move {
            let limits = timeout(Duration::from_secs(8), limits).await.ok()?.ok()?;
            limits.bis_community_banned
        });
        let wait = Duration::from_secs(2);
        let (state, vac) = tokio::join!(timeout(wait, state), timeout(wait, vac));
        let playing = match state {
            Ok(Ok(s)) if s.playing_blocked() => Some(s.playing_app()),
            _ => None,
        };
        let cs2_vac_ban = vac.ok().and_then(Result::ok).map(|v| v.covers(CS2));
        Ok(Session { conn, playing, cs2_vac_ban, community_ban })
    })
    .await
    .context("Steam did not answer")?
}

/// Signs in just long enough to learn whether the account is VAC banned in CS2 and whether it is banned from the
/// community, and renews tokens on the way. The second answer comes later, so other work can go on meanwhile.
pub async fn bans(servers: &ServerList, account: &mut Account) -> Result<(Option<bool>, JoinHandle<Option<bool>>)> {
    let Session { conn, cs2_vac_ban, community_ban, .. } = connect(servers, account).await?;
    renew_if_ageing(&conn, account).await;
    let community_ban = tokio::spawn(async move {
        let banned = community_ban.await.ok().flatten();
        conn.send(CMsgClientLogOff::default()).await.ok();
        tokio::time::sleep(Duration::from_millis(200)).await; // let the goodbye leave first
        banned
    });
    Ok((cs2_vac_ban, community_ban))
}

/// Gets a new web token if needed while we are signed in anyway, and extends a session with under 30 days left.
/// Failing is fine: both are tried again when they are really needed.
pub async fn renew_if_ageing(conn: &Connection, account: &mut Account) {
    if !valid_for(&account.refresh_token, 30 * 86400) || !valid_for(&account.access_token, 300) {
        renew_on(conn, account).await.ok();
    }
}

/// Makes sure there is a usable web access token, for the GDPR page.
pub async fn ensure_access_token(servers: &ServerList, account: &mut Account, force: bool) -> Result<()> {
    if !force && valid_for(&account.access_token, 300) {
        return Ok(());
    }
    let session = connect(servers, account).await?;
    renew_on(&session.conn, account).await
}

async fn renew_on(conn: &Connection, account: &mut Account) -> Result<()> {
    let mut req = CAuthentication_AccessToken_GenerateForApp_Request::new();
    req.set_refresh_token(account.refresh_token.clone());
    req.set_steamid(account.steam_id);
    req.set_renewal_type(ETokenRenewalType::k_ETokenRenewalType_Allow);
    let mut res = timeout(NET_TIMEOUT, conn.service_method(req))
        .await
        .context("Steam did not answer")?
        .context("could not get a web session")?;
    if res.access_token().is_empty() {
        bail!("Steam returned an empty web session");
    }
    account.access_token = res.take_access_token();
    if !res.refresh_token().is_empty() {
        account.refresh_token = res.take_refresh_token();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use steam_vent::auth::DeviceConfirmationHandler;

    fn jwt(exp: i64) -> String {
        format!("h.{}.s", BASE64_URL_SAFE_NO_PAD.encode(format!(r#"{{"sub":"1","exp":{exp}}}"#)))
    }

    #[test]
    fn token_expiry() {
        let now = Timestamp::now().as_second();
        assert!(valid_for(&jwt(now + 900), 300));
        assert!(!valid_for(&jwt(now + 100), 300));
        assert!(!valid_for("", 0));
    }

    #[test]
    fn vac_bans_are_per_game() {
        let msg = |bans: &[[u32; 3]]| {
            let words = std::iter::once(bans.len() as u32).chain(bans.iter().flatten().copied());
            let bytes: Vec<u8> = words.flat_map(u32::to_le_bytes).collect();
            VacStatus::parse(&mut &bytes[..]).unwrap()
        };
        assert!(!msg(&[]).covers(CS2));
        assert!(!msg(&[[10, 200, 0], [440, 440, 0]]).covers(CS2));
        assert!(msg(&[[440, 440, 0], [730, 730, 0]]).covers(CS2));
        assert!(msg(&[[740, 700, 0]]).covers(CS2));
        assert!(VacStatus::parse(&mut &[1u8, 0, 0, 0, 9][..]).is_err());
    }

    #[tokio::test]
    #[ignore = "uses the network"]
    async fn online_connects_to_steam() {
        let servers = ServerList::discover().await.unwrap();
        timeout(NET_TIMEOUT, Connection::anonymous(&servers)).await.unwrap().unwrap();
    }

    #[tokio::test]
    #[ignore = "uses the network"]
    async fn online_bad_login_is_an_error() {
        let user = format!("zz{:x}", rand::random::<u64>());
        let r = login(&user, "not-a-password", None, DeviceConfirmationHandler).await;
        // Steam throttles wrong logins, so running this often gets the second answer.
        let text = r.err().expect("must fail").to_string();
        assert!(text == "wrong username or password" || text == TOO_MANY, "{text}");
    }
}
