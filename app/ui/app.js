const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

let rows = [];
const checking = new Set();
const errors = new Map();
let confirming = null; // id of the account whose Remove button was pressed once

function make(tag, className, text) {
  const e = document.createElement(tag);
  if (className) e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
}

function countdown(ms) {
  const s = Math.ceil(ms / 1000), d = Math.floor(s / 86400);
  const two = (n) => String(n).padStart(2, "0");
  const clock = `${two(Math.floor(s / 3600) % 24)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
  return d ? `${d}d ${clock}` : clock;
}

function ago(time) {
  const m = Math.floor((Date.now() - Date.parse(time)) / 60000);
  if (m < 1) return "just now";
  if (m < 60) return `${m} min ago`;
  if (m < 1440) return `${Math.floor(m / 60)} h ago`;
  return new Date(time).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

const RANKS = ["No rank", "Silver I", "Silver II", "Silver III", "Silver IV", "Silver Elite", "Silver Elite Master", "Gold Nova I", "Gold Nova II", "Gold Nova III", "Gold Nova Master", "Master Guardian I", "Master Guardian II", "Master Guardian Elite", "Distinguished Master Guardian", "Legendary Eagle", "Legendary Eagle Master", "Supreme Master First Class", "Global Elite"];
const MAP_ICONS = { "Dust II": "de_dust2", Mirage: "de_mirage", Inferno: "de_inferno", Nuke: "de_nuke", Ancient: "de_ancient", Anubis: "de_anubis", Office: "cs_office", Italy: "cs_italy", Train: "de_train", Vertigo: "de_vertigo", Overpass: "de_overpass", Cache: "de_cache" };
const PREMIER = ["#b0c3d9", "#8cc6ff", "#6a7dff", "#c166ff", "#f03cff", "#eb4b4b", "#ffd700"]; // one per 5,000 rating, CS2's own colours
const COLORS = { Red: "#e5534b", Orange: "#e59a3c", Green: "#57b36f", Blue: "#4f8fe0", Purple: "#a56be0", Grey: "#8b959e" };
/** Tags offered in the tag window. They stay until deleted, even when no account has them. */
let tagList = [{ name: "Red Trust", color: COLORS.Red }];
try { tagList = JSON.parse(localStorage.getItem("tagList")) ?? tagList; } catch { /* keep the default */ }

function saveTagList(list) {
  tagList = list;
  try { localStorage.setItem("tagList", JSON.stringify(list)); } catch { /* only lasts until closing then */ }
}
const profileErrors = new Map();
let filter = "All", order = "";

const title = (row) => row.alias ?? row.name;
const sentence = (text) => `${text[0].toUpperCase()}${text.slice(1)}${/[.!?]$/.test(text) ? "" : "."}`;
const activeUntil = (row) => (row.last?.state.kind === "active" ? Date.parse(row.last.state.data.until) : 0);
/** Playable as far as we know. An account keeps this while it is being checked. */
const isReady = (row) => row.community_banned ? false : row.last?.state.kind === "clear" ? !errors.has(row.id) : activeUntil(row) > 0 && activeUntil(row) <= Date.now();
const isBanned = (row) => row.last?.state.kind === "vacBanned";

/** What to show in the cooldown column: [style, status, explanation, short reason]. */
function describe(row) {
  if (checking.has(row.id)) return ["dim", "Checking…", "Asking Steam about this account."];
  const checked = row.last ? `Checked ${ago(row.last.at)}.` : "";
  const error = errors.get(row.id);
  const { kind, data } = row.last?.state ?? {};
  // A failed check must not hide a countdown or a ban we already know about.
  if (error && kind !== "active" && kind !== "vacBanned") return ["bad", "Check failed", sentence(error)];
  switch (kind) {
    case undefined: return ["dim", "Not checked", "Press the check button to look for a cooldown."];
    case "active": {
      const left = activeUntil(row) - Date.now();
      if (left <= 0) return [row.community_banned ? "dim" : "clear", "Likely over", `The cooldown should have ended. Check again to make sure. ${checked}`];
      const until = new Date(data.until).toLocaleString(undefined, { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
      const why = data.reason ? ` Likely reason: ${data.reason.text} (code ${data.reason.code}).` : "";
      return ["active", countdown(left), `Cooldown until ${until}${data.detail ? `, ${data.detail}` : ""}.${why} ${checked}`, data.reason?.short];
    }
    case "clear": return row.community_banned ? ["dim", "No cooldown", `Banned from the Steam community. ${checked}`] : ["clear", "Ready", `No cooldown. ${checked}`];
    case "notListed": return ["dim", "Check again", `The last check used an older method that missed cooldowns. ${checked}`];
    case "vacBanned": return ["bad", "VAC banned", `Banned in CS2. ${checked}`];
    case "playing": return ["dim", data.app_id === 730 ? "In CS2 now" : "In a game now", `It can't be checked while it is playing. ${checked}`];
    default: return ["bad", "Unclear", `${sentence(String(data ?? kind))} ${checked}`];
  }
}

/** Playable first, then the shortest cooldown, then community bans, then accounts banned in CS2. */
function sorted() {
  const key = (r) => (isBanned(r) ? 3 : r.community_banned ? 2 : activeUntil(r) > Date.now() ? 1 : 0);
  return [...rows].sort((a, b) => key(a) - key(b) || (key(a) === 1 ? activeUntil(a) - activeUntil(b) : 0));
}

function knownTags() {
  const all = new Map(tagList.map((t) => [t.name.toLowerCase(), t]));
  for (const r of rows) for (const t of r.tags) if (!all.has(t.name.toLowerCase())) all.set(t.name.toLowerCase(), t);
  return [...all.values()];
}

const SEARCH_FROM = 10; // accounts; fewer are easy to scan by eye
let query = "";

function matches(row) {
  const text = [row.alias ?? "", row.name, row.community_banned ? "Community ban" : "", ...row.tags.map((t) => t.name)].join("\n").toLowerCase();
  if (!query.split(/\s+/).every((word) => text.includes(word))) return false;
  if (filter === "All") return true;
  if (filter === "Ready") return isReady(row);
  return row.tags.some((t) => `tag:${t.name}` === filter);
}

function icon(src, alt, className) {
  const e = make("img", className);
  e.src = src;
  e.alt = e.title = alt;
  return e;
}
const badge = (rank, kind = "skillgroup", size = "") => icon(`icons/${kind}${rank || "_none"}.svg`, RANKS[rank] ?? "No rank", `rank ${size}`);

function button(className, label, onclick, content) {
  const e = make("button", className);
  e.setAttribute("aria-label", label);
  if (content.startsWith("<svg")) e.innerHTML = content; else e.textContent = content; // only ever our own constants
  e.onclick = onclick;
  return e;
}
const REFRESH = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9M13.5 1.5v3h-3"/></svg>';
const BIN = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 4h11M6 4V2.5h4V4M4 4l.7 9.5h6.6L12 4"/></svg>';

function tagPill(tag, element = "span") {
  const e = make(element, "tag", tag.name);
  e.style.setProperty("--c", tag.color);
  return e;
}

// --- The small card that explains a rank or status on hover and keyboard focus

function hint(element, content) {
  const show = () => {
    const pop = $("pop");
    pop.replaceChildren(...[content()].flat());
    pop.hidden = false;
    const at = element.getBoundingClientRect(), w = pop.offsetWidth, h = pop.offsetHeight;
    pop.style.left = `${Math.max(8, Math.min(at.left, innerWidth - w - 8))}px`;
    pop.style.top = `${at.bottom + 4 + h > innerHeight ? Math.max(8, at.top - h - 4) : at.bottom + 4}px`;
  };
  const hide = () => { $("pop").hidden = true; };
  element.onmouseenter = element.onfocus = element.onclick = show;
  element.onmouseleave = element.onblur = hide;
}

function mapCard(row) {
  const ranked = row.ranks.maps.filter((m) => m.rank), unranked = row.ranks.maps.length - ranked.length;
  const maps = make("div", "maps");
  for (const m of ranked) {
    const known = MAP_ICONS[m.map];
    maps.append(known ? icon(`icons/map_icon_${known}.svg`, "", "map") : make("span", "map"), make("span", "", m.map), make("small", "", `${m.wins}W ${m.losses}L`), badge(m.rank, "skillgroup", "small"));
  }
  const foot = make("div", "foot");
  foot.append(make("span", "", "Wingman"), badge(row.ranks.wingman, "wingman", "small"));
  if (unranked) foot.append(make("span", "", `${unranked} unranked map${unranked > 1 ? "s" : ""}`));
  return ranked.length ? [maps, foot] : [foot];
}

/** Which rank the column shows: "average", "top" or "map:Name". Remembered between starts. */
let rankView = "average";
try { rankView = localStorage.getItem("rankView") ?? rankView; } catch { /* keep the default */ }

function drawRankView() {
  const maps = [...new Set([...Object.keys(MAP_ICONS), ...rows.flatMap((r) => r.ranks.maps.filter((m) => m.rank).map((m) => m.map))])].sort();
  if (rankView.startsWith("map:") && !maps.includes(rankView.slice(4))) maps.push(rankView.slice(4));
  const option = (value, text) => new Option(text, value, false, value === rankView);
  const group = make("optgroup");
  group.label = "One map";
  group.append(...maps.map((m) => option(`map:${m}`, m)));
  $("rank-view").replaceChildren(option("average", "Average map rank"), option("top", "Top map rank"), group);
}

$("rank-view").onchange = (event) => {
  rankView = event.target.value;
  try { localStorage.setItem("rankView", rankView); } catch { /* only lasts until closing then */ }
  render();
};

/** The rank to show and the small text beside it. */
function chosenRank(row) {
  const ranked = row.ranks.maps.filter((m) => m.rank);
  if (rankView.startsWith("map:")) {
    const m = row.ranks.maps.find((x) => x.map === rankView.slice(4));
    return [m?.rank ?? 0, m ? `${m.wins} win${m.wins === 1 ? "" : "s"}` : "Not played"];
  }
  if (!ranked.length) return [0, ""];
  if (rankView === "top") {
    const best = ranked.reduce((a, b) => (b.rank > a.rank ? b : a));
    return [best.rank, best.map];
  }
  return [Math.round(ranked.reduce((sum, m) => sum + m.rank, 0) / ranked.length), `${ranked.length} map${ranked.length > 1 ? "s" : ""}`];
}

function rankCell(row) {
  const [rank, note] = chosenRank(row);
  const what = { average: "Average map rank", top: "Top map rank" }[rankView] ?? `${rankView.slice(4)} rank`;
  const e = make("button", "hint average");
  e.setAttribute("aria-label", `${what}: ${RANKS[rank]}. ${note}`);
  const img = badge(rank);
  img.removeAttribute("title");
  e.append(img, note);
  hint(e, () => mapCard(row));
  return e;
}

function premier(rating) {
  if (!rating) return make("span", "none", "None");
  const e = make("span", "premier", rating.toLocaleString("en"));
  e.style.backgroundColor = PREMIER[Math.min(6, Math.floor(rating / 5000))];
  return e;
}

const animations = new Map();

/** Plays the animated avatar while the mouse is over the row, unless Windows animations are off. */
function playOnHover(li, avatar, row) {
  let over = false;
  li.onmouseenter = async () => {
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    over = true;
    try {
      if (!animations.has(row.animated)) animations.set(row.animated, await invoke("animation", { file: row.animated }));
      if (over) avatar.src = animations.get(row.animated);
    } catch { /* the still one stays */ }
  };
  li.onmouseleave = () => { over = false; avatar.src = row.avatar; };
}

function accountRow(row) {
  const li = make("li", isBanned(row) || row.community_banned ? "row banned" : "row");
  li.dataset.id = row.id;
  const who = make("div", "who"), names = make("div"), line = make("div", "title"), tags = make("div", "tag-line");
  const avatar = make(row.avatar ? "img" : "div", "avatar");
  if (row.avatar) { avatar.src = row.avatar; avatar.alt = ""; li.style.setProperty("--avatar", `url("${row.avatar}")`); }
  if (row.avatar && row.animated) playOnHover(li, avatar, row);
  line.append(make("span", "alias", title(row)));
  if (row.alias) line.append(make("span", "name", row.name));
  if (row.community_banned) {
    const ban = make("button", "hint community", "Community ban");
    hint(ban, () => "Steam has banned this account from its community. This is not a VAC ban in CS2.");
    tags.append(ban);
  }
  tags.append(...row.tags.map((t) => tagPill(t)), button("add-tag", `Edit tags of ${title(row)}`, () => openTags(row.id), "+"));
  names.append(line, tags);
  who.append(avatar, names);

  const status = make("button", "hint status");
  status.append(make("span", "state"), make("span", "why"));
  hint(status, () => describe(rows.find((r) => r.id === row.id) ?? row)[2]);

  const buttons = make("div", "buttons"), sure = confirming === row.id;
  const expired = errors.get(row.id)?.includes("log in again");
  const check = expired ? button("check", `Log in to ${title(row)}`, () => openLogin(row.name), "Log in")
    : button("check", `Check ${title(row)}`, () => runCheck([row.id]), REFRESH);
  check.disabled = checking.has(row.id);
  check.classList.toggle("busy", check.disabled);
  const play = button(describe(row)[0] === "clear" ? "play ready" : "play", `Open Steam as ${title(row)}`, () => openSteam(row), opening === row.id ? "…" : "Play");
  play.title = "Open Steam logged in to this account";
  play.disabled = opening !== null;
  buttons.append(play, check, button(sure ? "remove danger" : "remove", `${sure ? "Really remove" : "Remove"} ${title(row)}`, () => (sure ? removeAccount(row.id) : askRemove(row.id)), sure ? "Sure?" : BIN));

  li.append(who, status, rankCell(row), premier(row.ranks.premier), buttons);
  const failure = errors.get(row.id) ? `Check failed: ${errors.get(row.id)}` : profileErrors.get(row.id) && `Ranks not updated: ${profileErrors.get(row.id)}`;
  if (failure) li.append(make("div", "failure", sentence(failure)));
  return li;
}

function render() {
  $("pop").hidden = true;
  $("empty").hidden = rows.length > 0;
  $("head").hidden = $("filters").hidden = !rows.length;
  $("search").hidden = rows.length < SEARCH_FROM;
  if ($("search").hidden) $("search").value = query = "";
  $("check-all").disabled = !rows.length || rows.every((r) => checking.has(r.id));
  const used = knownTags().filter((t) => rows.some((r) => r.tags.some((x) => x.name === t.name)));
  const filters = [["All", "All"], ["Ready", "Ready"], ...used.map((t) => [`tag:${t.name}`, t.name])];
  if (!filters.some(([id]) => id === filter)) filter = "All";
  // Kept when nothing changed, so that a click doesn't swap the button under the mouse and lose the focus.
  const same = filters.map(([id]) => id).join("\n");
  if ($("filters").dataset.ids !== same) $("filters").replaceChildren(...filters.map(([id, name]) => {
    const b = make("button", "", name);
    b.dataset.id = id;
    if (id === "Ready") b.append(make("b"));
    b.onclick = () => { filter = id; render(); };
    return b;
  }));
  $("filters").dataset.ids = same;
  for (const b of $("filters").children) b.setAttribute("aria-pressed", b.dataset.id === filter);
  if (document.activeElement !== $("rank-view")) drawRankView();
  const list = sorted();
  order = list.map((r) => r.id).join();
  const shown = list.filter(matches);
  $("no-match").hidden = !rows.length || shown.length > 0;
  $("list").replaceChildren(...shown.map(accountRow));
  tick();
}

/** Updates the texts only, so the countdown never steals focus from a button. */
function tick() {
  const count = document.querySelector("#filters b"), ready = String(rows.filter(isReady).length);
  if (count && count.textContent !== ready) count.textContent = ready;
  for (const li of $("list").children) {
    const [style, status, , why = ""] = describe(rows.find((r) => r.id === li.dataset.id));
    const s = li.querySelector(".status");
    s.className = `hint status ${style}`;
    const [state, reason] = s.children;
    if (state.textContent !== status) state.textContent = status;
    if (reason.textContent !== why) reason.textContent = why;
  }
}

$("search").oninput = () => { query = $("search").value.trim().toLowerCase(); render(); };
document.addEventListener("keydown", (event) => {
  if (!event.ctrlKey || event.key.toLowerCase() !== "f") return;
  event.preventDefault(); // the browser's own search bar
  if (!$("search").hidden && !document.querySelector("dialog[open]")) $("search").select();
});

let opening = null; // id of the account Steam is being opened with

async function openSteam(row) {
  opening = row.id;
  problem();
  notice(`Opening Steam as ${row.name}. If Steam is open, it closes first.`);
  render();
  try {
    const how = await invoke("play", { id: row.id });
    notice(how === "already" ? `Steam is already logged in as ${row.name}.`
      : how === "loggedIn" ? `Steam is logged in as ${row.name}.`
      : `Steam is open, but not logged in as ${row.name} yet. If it asks for a password, log in there once.`);
  } catch (e) {
    notice();
    problem(`Could not open Steam as ${row.name}: ${e}.`);
  }
  opening = null;
  render();
}

function notice(text) {
  $("notice").textContent = text ?? "";
  $("notice").hidden = !text;
}

function problem(text) {
  $("problem").textContent = text ?? "";
  $("problem").hidden = !text;
}

async function load() {
  try { rows = await invoke("accounts"); } catch (e) { problem(`Could not open the saved accounts: ${e}`); }
  render();
}

async function runCheck(ids) {
  ids = ids.filter((id) => !checking.has(id));
  if (!ids.length) return;
  problem();
  ids.forEach((id) => { checking.add(id); errors.delete(id); profileErrors.delete(id); });
  render();
  try { await invoke("check", { ids }); } catch (e) { problem(`Could not check: ${e}`); }
  ids.forEach((id) => checking.delete(id));
  render();
}

function askRemove(id) {
  confirming = id;
  render();
  document.querySelector(`li[data-id="${id}"] .danger`)?.focus();
  setTimeout(() => { if (confirming === id) { confirming = null; render(); } }, 4000);
}

async function removeAccount(id) {
  confirming = null;
  try { await invoke("remove", { id }); } catch (e) { problem(`Could not remove the account: ${e}`); }
  await load();
}

listen("checked", ({ payload: { row, error, profile_error } }) => {
  checking.delete(row.id);
  if (error) errors.set(row.id, error);
  if (profile_error) profileErrors.set(row.id, profile_error);
  rows = rows.map((r) => (r.id === row.id ? row : r));
  render();
});

// --- Tag window

const tagDialog = $("tags"), tagError = tagDialog.querySelector(".error");
let tagging = null; // id of the account whose tags are being edited

$("tag-colors").append(...Object.entries(COLORS).map(([name, color], i) => {
  const e = make("input");
  Object.assign(e, { type: "radio", name: "color", value: color, checked: i === 0 });
  e.setAttribute("aria-label", name);
  e.style.setProperty("--c", color);
  return e;
}));

function openTags(id) {
  tagging = id;
  $("tags-title").textContent = `Tags for ${title(rows.find((r) => r.id === id))}`;
  $("tag-name").value = "";
  tagError.hidden = true;
  drawTags();
  tagDialog.showModal();
}

function drawTags() {
  const row = rows.find((r) => r.id === tagging);
  $("tag-choices").replaceChildren(...knownTags().map((tag) => {
    const on = row.tags.some((t) => t.name === tag.name), e = tagPill(tag, "button");
    e.setAttribute("aria-pressed", on);
    e.onclick = () => saveTags(on ? row.tags.filter((t) => t.name !== tag.name) : [...row.tags, tag], tag.name);
    const choice = make("span", "choice");
    choice.append(e, button("delete", `Delete tag ${tag.name}`, () => askDeleteTag(tag), "×"));
    return choice;
  }));
  $("tag-confirm").hidden = true;
}

/** Asks first only when accounts would lose the tag. */
function askDeleteTag(tag) {
  const users = rows.filter((r) => r.tags.some((t) => t.name.toLowerCase() === tag.name.toLowerCase())).length;
  if (!users) return deleteTag(tag);
  $("tag-confirm").querySelector("p").textContent = `Delete “${tag.name}”? ${users === 1 ? "1 account has" : `${users} accounts have`} it.`;
  $("tag-confirm").hidden = false;
  $("delete-tag").onclick = () => deleteTag(tag);
  $("keep-tag").focus();
}
$("keep-tag").onclick = () => { $("tag-confirm").hidden = true; $("tag-name").focus(); };

async function deleteTag(tag) {
  const other = (t) => t.name.toLowerCase() !== tag.name.toLowerCase();
  try {
    await invoke("delete_tag", { name: tag.name });
    saveTagList(knownTags().filter(other));
    rows = rows.map((r) => ({ ...r, tags: r.tags.filter(other) }));
    tagError.hidden = true;
  } catch (e) {
    tagError.textContent = `Could not delete: ${e}.`;
    tagError.hidden = false;
  }
  render();
  drawTags();
  $("tag-name").focus();
}

async function saveTags(tags, focus) {
  saveTagList(knownTags());
  try {
    await invoke("set_tags", { id: tagging, tags });
    rows = rows.map((r) => (r.id === tagging ? { ...r, tags } : r));
    saveTagList(knownTags());
    tagError.hidden = true;
  } catch (e) {
    tagError.textContent = `Could not save: ${e}.`;
    tagError.hidden = false;
  }
  render();
  drawTags();
  if (focus) [...$("tag-choices").querySelectorAll(".tag")].find((e) => e.textContent === focus)?.focus();
}

$("new-tag").onsubmit = (event) => {
  event.preventDefault();
  const name = $("tag-name").value.trim();
  if (!name) return;
  $("tag-name").value = "";
  const tag = knownTags().find((t) => t.name.toLowerCase() === name.toLowerCase()) ?? { name, color: document.querySelector("#tag-colors input:checked").value };
  const { tags } = rows.find((r) => r.id === tagging);
  if (!tags.some((t) => t.name === tag.name)) saveTags([...tags, tag]);
};

tagDialog.onclick = (event) => { if (event.target === tagDialog) tagDialog.close(); };

// --- Login window

const dialog = $("login"), credentials = $("credentials"), guard = $("guard");
const loginError = credentials.querySelector(".error");
let attempt = 0;

function setBusy(busy) {
  for (const e of credentials.querySelectorAll("input, .primary")) e.disabled = busy;
  credentials.querySelector(".primary").textContent = busy ? "Logging in…" : "Log in";
}

function showCredentials(error) {
  guard.hidden = true;
  credentials.hidden = false;
  setBusy(false);
  loginError.textContent = error ?? "";
  loginError.hidden = !error;
  $("password").value = "";
  ($("user").value ? $("password") : $("user")).focus();
}

function openLogin(name = "") {
  $("user").value = name;
  $("login-title").textContent = name ? "Log in again" : "Add account";
  dialog.showModal();
  showCredentials();
}
$("add").onclick = () => openLogin();

credentials.onsubmit = async (event) => {
  event.preventDefault();
  const mine = ++attempt;
  const user = $("user").value, password = $("password").value;
  $("password").value = "";
  loginError.hidden = true;
  setBusy(true);
  try {
    await invoke("login", { user, password });
    rows.filter((r) => r.name.toLowerCase() === user.trim().toLowerCase()).forEach((r) => errors.delete(r.id));
    await load();
    if (mine === attempt) dialog.close();
  } catch (e) {
    if (mine === attempt && dialog.open) showCredentials(`Could not log in: ${e}.`);
  }
};

listen("guard", ({ payload: { code, approve } }) => {
  if (!dialog.open) return;
  credentials.hidden = true;
  guard.hidden = false;
  $("code-field").hidden = $("send-code").hidden = !code;
  $("code").value = "";
  $("code").disabled = $("send-code").disabled = false;
  $("guard-text").textContent = !code ? "Approve the login in the Steam app or the email from Steam."
    : approve ? "Enter your Steam Guard code, or approve the login in the Steam app."
    : "Enter the Steam Guard code.";
  if (code) $("code").focus();
});

guard.onsubmit = (event) => {
  event.preventDefault();
  const code = $("code").value.trim().toUpperCase();
  if (!code) return;
  $("code").disabled = $("send-code").disabled = true;
  $("guard-text").textContent = "Finishing the login…";
  invoke("submit_code", { code });
};

dialog.querySelectorAll(".cancel").forEach((b) => { b.onclick = () => dialog.close(); });
dialog.onclose = () => { attempt++; $("password").value = $("code").value = ""; invoke("cancel_login"); };

$("check-all").onclick = () => runCheck(rows.map((r) => r.id));
setInterval(() => {
  // A cooldown that just ended moves its account up the list.
  if (sorted().map((r) => r.id).join() !== order) render(); else tick();
}, 1000);
load();
