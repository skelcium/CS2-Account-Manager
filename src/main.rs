use anyhow::{Result, bail};
use cs2_accounts::{cooldown::{self, Cooldown, Source}, gdpr, steam, store};
use jiff::{Timestamp, tz::TimeZone};
use std::io::{IsTerminal, Write, stdin, stdout};
use steam_vent::auth::{
    AuthConfirmationHandler, ConfirmationAction, ConfirmationMethod, ConfirmationMethodClass,
    ConsoleAuthConfirmationHandler,
};

/// Asks for a code when Steam accepts one. Approving on the phone also works: steam-vent polls meanwhile.
struct Confirm;

impl AuthConfirmationHandler for Confirm {
    async fn handle_confirmation(self, methods: &[ConfirmationMethod]) -> Option<ConfirmationAction> {
        let phone = methods.iter().any(|m| m.class() == ConfirmationMethodClass::Confirmation);
        if methods.iter().any(|m| m.token_type().is_some()) {
            println!("Enter your Steam Guard code{}.", if phone { ", or approve the login in the Steam app" } else { "" });
            return ConsoleAuthConfirmationHandler::default().handle_confirmation(methods).await;
        }
        if phone {
            println!("Approve the login in the Steam app or email.");
            return Some(ConfirmationAction::None);
        }
        None
    }
}

#[tokio::main]
async fn main() {
    let code = match run().await {
        Ok(ok) => i32::from(!ok),
        Err(e) => {
            eprintln!("Error: {}", cs2_accounts::explain(&e));
            1
        }
    };
    // Exit directly: a code prompt skipped by phone approval leaves a stdin read that would block shutdown.
    std::process::exit(code);
}

async fn run() -> Result<bool> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let source = if args.iter().any(|a| a == "--gc") { Source::GameCoordinator } else { Source::Steam };
    args.retain(|a| a != "--gc");
    let name = args.get(1).map(String::as_str);
    let same = |a: &store::Account| name.is_none_or(|n| a.name.eq_ignore_ascii_case(n));
    match args.first().map(String::as_str) {
        Some("login") => login().await?,
        Some("check") => return check(same, source).await,
        Some("tables") if name.is_some() => {
            let mut all = store::load()?;
            let Some(a) = all.iter_mut().find(|a| same(a)) else { bail!("no such saved account") };
            let html = gdpr::fetch(&steam::servers().await?, a).await?;
            store::save(&all)?;
            for table in gdpr::tables(&html) {
                println!();
                table.iter().for_each(|row| println!("{}", row.join(" | ")));
            }
        }
        Some("list") => store::load()?.iter().for_each(|a| println!("{}", a.name)),
        Some("remove") if name.is_some() => {
            let mut all = store::load()?;
            let before = all.len();
            all.retain(|a| !same(a));
            if all.len() == before {
                bail!("no such saved account");
            }
            store::save(&all)?;
            store::clean_animations().ok();
            println!("Removed from this PC.");
        }
        _ => println!("login          add an account (or sign in again)\n\
                       check [name]   show cooldowns for one or all accounts (--gc: ask the Game Coordinator, for debugging)\n\
                       tables <name>  print the tables on the GDPR matchmaking page\n\
                       list           list saved accounts\n\
                       remove <name>  forget an account on this PC"),
    }
    Ok(true)
}

async fn login() -> Result<()> {
    if !stdin().is_terminal() {
        bail!("run login in a normal terminal window");
    }
    print!("Steam username: ");
    stdout().flush()?;
    let mut user = String::new();
    stdin().read_line(&mut user)?;
    let user = user.trim();
    let password = rpassword::prompt_password("Password (hidden, not saved): ")?;
    if user.is_empty() || password.is_empty() {
        bail!("username and password are required");
    }
    let all = store::load()?;
    let guard = all.iter().find(|a| a.name.eq_ignore_ascii_case(user)).and_then(|a| a.guard_data.clone());
    let account = steam::login(user, &password, guard, Confirm).await?;
    store::add(account)?;
    println!("Saved session for {user}.");
    Ok(())
}

async fn check(wanted: impl Fn(&store::Account) -> bool, source: Source) -> Result<bool> {
    let all = store::load()?;
    let chosen: Vec<_> = all.iter().filter(|a| wanted(a)).cloned().collect();
    if chosen.is_empty() {
        bail!("no matching saved account, use: login");
    }
    println!("Checking {} account(s)...", chosen.len());
    let mut results = cooldown::check_all(chosen, source).await?;
    let mut ok = true;
    while let Some(c) = results.recv().await {
        ok &= c.result.is_ok();
        let text = match c.result {
            Ok(state) => describe(state),
            Err(e) => format!("check failed: {}", cs2_accounts::explain(&e)),
        };
        let community = if c.account.community_banned { ", community banned" } else { "" };
        println!("{}: {text}{community} [{:.1}s]", c.account.name, c.took.as_secs_f32());
        if let Some(e) = c.profile_error {
            println!("    ranks and profile not refreshed: {e}");
        }
    }
    Ok(ok)
}

fn describe(state: Cooldown) -> String {
    let local = |t: Timestamp| t.to_zoned_datetime(TimeZone::system()).strftime("%a %d %b %Y %H:%M").to_string();
    match state {
        Cooldown::Active { until, detail, reason } => {
            let detail = match reason {
                Some(r) => format!("{detail} likely {}, code {}", r.text, r.code),
                None => detail,
            };
            let mins = (until.as_second() - Timestamp::now().as_second()).max(0) / 60;
            format!("COOLDOWN, {}h {}m left, until {} ({detail})", mins / 60, mins % 60, local(until))
        }
        Cooldown::Clear { last: Some(t) } => format!("clear (last one ended {})", local(t)),
        Cooldown::Clear { last: None } => "clear".into(),
        Cooldown::VacBanned => "VAC BANNED in CS2".into(),
        Cooldown::Playing { app_id: 730 } => "playing CS2 right now, not checked".into(),
        Cooldown::Playing { app_id } => format!("playing another game right now (app {app_id}), not checked"),
        Cooldown::NotListed => "the Game Coordinator does not say".into(),
        Cooldown::Unknown(why) => format!("unknown: {why}"),
    }
}
