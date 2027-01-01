#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod native;

use base64::{Engine, prelude::BASE64_STANDARD};
use cs2_accounts::{client, cooldown::{self, Source}, steam, store::{self, Account, LastCheck, Ranks, Tag}};
use serde::Serialize;
use std::{collections::HashSet, io::Cursor, sync::{Arc, Mutex}};
use steam_vent::auth::{
    AuthConfirmationHandler, ConfirmationAction, ConfirmationMethod, ConfirmationMethodClass,
    UserProvidedAuthConfirmationHandler,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{Notify, oneshot};

/// What the window gets to see of an account. Tokens stay on this side.
#[derive(Clone, Serialize)]
struct Row {
    id: String,
    name: String,
    alias: Option<String>,
    avatar: Option<String>,
    animated: Option<String>,
    tags: Vec<Tag>,
    ranks: Ranks,
    community_banned: bool,
    last: Option<LastCheck>,
}

impl From<&Account> for Row {
    fn from(a: &Account) -> Self {
        // As text: Steam IDs are too big for JavaScript numbers.
        Row {
            id: a.steam_id.to_string(),
            name: a.name.clone(),
            alias: a.alias.clone(),
            avatar: a.avatar.as_ref().map(|a| a.data.clone()),
            animated: a.animated.clone(),
            tags: a.tags.clone(),
            ranks: a.ranks.clone(),
            community_banned: a.community_banned,
            last: a.last.clone(),
        }
    }
}

#[derive(Clone, Serialize)]
struct CheckedEvent {
    row: Row,
    error: Option<String>,
    profile_error: Option<String>,
}

#[derive(Clone, Serialize)]
struct GuardEvent {
    code: bool,
    approve: bool,
}

#[derive(Default)]
struct Shared {
    checking: Mutex<HashSet<u64>>,
    login: Mutex<Option<Login>>,
}

struct Login {
    code: Option<oneshot::Sender<String>>,
    cancel: Arc<Notify>,
}

/// Tells the window what Steam Guard wants, then waits for a typed code. Phone approval ends the login by itself.
struct Confirm {
    app: AppHandle,
    code: oneshot::Receiver<String>,
}

impl AuthConfirmationHandler for Confirm {
    async fn handle_confirmation(self, methods: &[ConfirmationMethod]) -> Option<ConfirmationAction> {
        let approve = methods.iter().any(|m| m.class() == ConfirmationMethodClass::Confirmation);
        let code = methods.iter().any(|m| m.token_type().is_some());
        if code || approve {
            self.app.emit("guard", GuardEvent { code, approve }).ok();
        }
        if code {
            let typed = self.code.await.ok()?;
            let input = Cursor::new(format!("{}\n", typed.trim()).into_bytes());
            return UserProvidedAuthConfirmationHandler::new(input, tokio::io::sink()).handle_confirmation(methods).await;
        }
        approve.then_some(ConfirmationAction::None)
    }
}

fn text(e: anyhow::Error) -> String {
    cs2_accounts::explain(&e)
}

#[tauri::command]
fn accounts() -> Result<Vec<Row>, String> {
    Ok(store::load().map_err(text)?.iter().map(Row::from).collect())
}

#[tauri::command]
fn remove(id: String) -> Result<(), String> {
    store::update(|all| all.retain(|a| a.steam_id.to_string() != id)).map_err(text)?;
    store::clean_animations().ok();
    Ok(())
}

#[tauri::command]
fn set_tags(id: String, tags: Vec<Tag>) -> Result<(), String> {
    let fine = |t: &Tag| {
        (1..=24).contains(&t.name.trim().chars().count())
            && t.color.len() == 7 && t.color.starts_with('#') && t.color[1..].bytes().all(|b| b.is_ascii_hexdigit())
    };
    if tags.len() > 20 || !tags.iter().all(fine) {
        return Err("that tag can't be used".into());
    }
    store::update(|all| {
        if let Some(a) = all.iter_mut().find(|a| a.steam_id.to_string() == id) {
            a.tags = tags;
        }
    })
    .map_err(text)
}

/// Opens Steam logged in to this account.
#[tauri::command(async)]
fn play(id: String) -> Result<client::Opened, String> {
    let all = store::load().map_err(text)?;
    let a = all.iter().find(|a| a.steam_id.to_string() == id).ok_or("this account is no longer saved")?;
    client::open_as(a).map_err(text)
}

/// An animated avatar as a data: link. Asked for when the mouse is over the account.
#[tauri::command(async)]
fn animation(file: String) -> Result<String, String> {
    let path = store::animation_path(&file).ok_or("unknown file")?;
    Ok(format!("data:image/gif;base64,{}", BASE64_STANDARD.encode(std::fs::read(path).map_err(|e| e.to_string())?)))
}

/// Takes a tag off every account.
#[tauri::command]
fn delete_tag(name: String) -> Result<(), String> {
    let name = name.to_lowercase();
    store::update(|all| all.iter_mut().for_each(|a| a.tags.retain(|t| t.name.to_lowercase() != name))).map_err(text)
}

/// Checks the given accounts. Each result arrives as a "checked" event; returns when all are done.
#[tauri::command]
async fn check(app: AppHandle, shared: State<'_, Shared>, ids: Vec<String>) -> Result<(), String> {
    let mut chosen = store::load().map_err(text)?;
    {
        let mut busy = shared.checking.lock().unwrap();
        chosen.retain(|a| ids.contains(&a.steam_id.to_string()) && busy.insert(a.steam_id));
    }
    let started: Vec<u64> = chosen.iter().map(|a| a.steam_id).collect();
    let result = async {
        let mut results = cooldown::check_all(chosen, Source::Steam).await?;
        while let Some(c) = results.recv().await {
            shared.checking.lock().unwrap().remove(&c.account.steam_id);
            app.emit("checked", CheckedEvent { row: Row::from(&c.account), error: c.result.err().map(text), profile_error: c.profile_error })?;
        }
        anyhow::Ok(())
    }
    .await;
    let mut busy = shared.checking.lock().unwrap();
    started.iter().for_each(|id| _ = busy.remove(id));
    result.map_err(text)
}

/// Logs in and saves the session. The password is used for this one login and never stored.
#[tauri::command]
async fn login(app: AppHandle, shared: State<'_, Shared>, user: String, password: String) -> Result<(), String> {
    let user = user.trim().to_owned();
    if user.is_empty() || password.is_empty() {
        return Err("Enter a username and password.".into());
    }
    let (send, code) = oneshot::channel();
    let cancel = Arc::new(Notify::new());
    {
        let mut login = shared.login.lock().unwrap();
        if login.is_some() {
            return Err("Another login is still running.".into());
        }
        *login = Some(Login { code: Some(send), cancel: cancel.clone() });
    }
    let result = async {
        let guard = store::load()?.into_iter().find(|a| a.name.eq_ignore_ascii_case(&user)).and_then(|a| a.guard_data);
        tokio::select! {
            account = steam::login(&user, &password, guard, Confirm { app, code }) => store::add(account?),
            _ = cancel.notified() => Err(anyhow::anyhow!("cancelled")),
        }
    }
    .await;
    *shared.login.lock().unwrap() = None;
    result.map_err(text)
}

#[tauri::command]
fn submit_code(shared: State<'_, Shared>, code: String) {
    if let Some(send) = shared.login.lock().unwrap().as_mut().and_then(|l| l.code.take()) {
        send.send(code).ok();
    }
}

#[tauri::command]
fn cancel_login(shared: State<'_, Shared>) {
    if let Some(login) = shared.login.lock().unwrap().as_ref() {
        login.cancel.notify_one();
    }
}

fn main() {
    let Some(single) = native::claim() else { return };
    store::clean_animations().ok();
    tauri::Builder::default()
        .manage(Shared::default())
        .setup(move |app| {
            let window = app.get_webview_window("main").ok_or("no window")?;
            native::color_title_bar(&window);
            let test = std::env::var_os("CS2_ACCOUNTS_DIR").is_some();
            let same = window.clone();
            single.on_reopen(move || {
                same.unminimize().ok();
                if !test {
                    same.set_focus().ok();
                }
            });
            // Tests stay out of sight and never take focus from what the user is doing.
            if test {
                window.set_position(tauri::PhysicalPosition::new(-8000, 0))?;
                window.show()?;
            } else {
                window.show()?;
                window.set_focus()?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![accounts, remove, set_tags, delete_tag, animation, play, check, login, submit_code, cancel_login])
        .run(tauri::generate_context!())
        .expect("could not start the window");
}
