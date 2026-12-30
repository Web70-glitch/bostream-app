//! Regarder ensemble : le même protocole que le site (srv/party.js).
//! L'état du salon est partagé entre l'écran, le lecteur (fil Android) et le flux d'événements.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use slint::Model;

use crate::app::{self, App, model, strings};
use crate::model::Item;
use crate::net::{self, Error};
use crate::{Member, Message, home, platform, player, title, tmdb};

#[derive(Clone, Default)]
pub struct Shared {
    pub playing: bool,
    pub t: f64,
    pub at: f64,
    pub waiting: Vec<String>,
}

#[derive(Default)]
pub struct Room {
    pub code: String,
    pub cid: String,
    pub file: String,
    pub path: String,
    pub item: Value,
    pub live: bool,
    pub state: Shared,
    pub members: Vec<Value>,
    pub chat: Vec<Value>,
    pub host_only: bool,
    pub start_at: f64,
    /// Horloge du serveur moins la nôtre.
    offset: f64,
    /// Dernière nouvelle à montrer par-dessus la vidéo.
    pub news: Option<(u64, String)>,
    news_count: u64,
    pub path_version: u64,
    /// Une de plus à chaque (re)branchement : le serveur a alors oublié ce qu'on lui avait dit.
    pub hellos: u64,
    ready: bool,
    /// Dernier message reçu du salon.
    heard: Option<Instant>,
    stop: Arc<AtomicBool>,
}

pub static ROOM: Mutex<Option<Room>> = Mutex::new(None);
/// La dernière nouvelle déjà annoncée hors de la vidéo.
static SHOWN_NEWS: AtomicU64 = AtomicU64::new(0);

pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

impl Room {
    pub fn server_now(&self) -> f64 {
        now_ms() + self.offset
    }

    /// Où la lecture devrait en être, en secondes.
    pub fn expected(&self) -> f64 {
        let s = &self.state;
        if !s.waiting.is_empty() || !s.playing {
            s.t
        } else {
            s.t + (self.server_now() - s.at).max(0.0) / 1000.0
        }
    }

    pub fn should_play(&self) -> bool {
        self.live && self.state.playing && self.state.waiting.is_empty() && self.server_now() >= self.state.at - 50.0
    }

    pub fn is_host(&self) -> bool {
        self.members.iter().any(|m| m["cid"].as_str() == Some(&self.cid) && m["host"].as_bool() == Some(true))
    }

    pub fn can_control(&self) -> bool {
        !self.host_only || self.is_host()
    }

    fn tell(&mut self, text: String) {
        self.news_count += 1;
        self.news = Some((self.news_count, text));
    }

    fn take_state(&mut self, v: &Value) {
        if !v.is_object() {
            return;
        }
        self.state = Shared {
            playing: v["playing"].as_bool().unwrap_or(false),
            t: v["t"].as_f64().unwrap_or(0.0),
            at: v["at"].as_f64().unwrap_or(0.0),
            waiting: v["waiting"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
        };
    }
}

fn new_cid() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("and{:x}{:x}", nanos, std::process::id())
}

/// Envoie une action au salon, sans bloquer.
pub fn act(name: &'static str, mut body: Value) {
    let (code, cid) = match ROOM.lock().unwrap().as_ref() {
        Some(r) => (r.code.clone(), r.cid.clone()),
        None => return,
    };
    body["cid"] = json!(cid);
    std::thread::spawn(move || {
        // Partir d'un salon déjà fermé, ou signaler un chargement, n'a pas à déranger en cas d'échec.
        if let Err(e) = net::get().post(&format!("/api/party/{code}/{name}"), body)
            && !matches!(name, "leave" | "buffer")
        {
            let message = e.to_string();
            app::post(move |app| app.toast(&message));
        }
    });
}

/// Une action de lecture de cet appareil : appliquée tout de suite ici, puis envoyée.
pub fn set_state(playing: bool, t: f64) {
    {
        let mut room = ROOM.lock().unwrap();
        let Some(r) = room.as_mut() else { return };
        r.state.playing = playing;
        r.state.t = t;
        r.state.at = r.server_now();
        r.state.waiting.clear();
    }
    act("state", json!({ "playing": playing, "t": t }));
}

pub fn create(app: &Rc<App>, item: Item, file: String, season: Option<u32>, episode: Option<u32>) {
    let slug = item.key();
    let path = match (season, episode) {
        (Some(s), Some(e)) => format!("/lecture/{slug}/S{s:02}E{e:02}"),
        _ => format!("/lecture/{slug}"),
    };
    let body = json!({
        "path": path, "file": file, "lobby": true,
        "item": { "type": item.kind, "id": item.id, "title": item.title, "poster": item.poster, "backdrop": item.backdrop, "season": season, "episode": episode }
    });
    // En créer un ferme nos anciens côté serveur : on quitte d'abord celui où l'on est.
    leave(app);
    app.toast("Ouverture du salon…");
    app::bg(
        move || net::get().post("/api/party", body),
        |app, out| match out {
            Ok(v) => {
                title::close_all(app);
                crate::hub::reset(app);
                app.ui().set_screen("main".into());
                app.go_tab(2);
                enter(app, v["code"].as_str().unwrap_or_default().to_string());
            }
            Err(e) => app.fail(&e),
        },
    );
}

/// L'écran d'accueil du salon propose les titres qu'on peut lancer tout de suite.
pub fn shown(app: &Rc<App>) {
    if !app.ui().get_party_code().is_empty() {
        return;
    }
    let (known, missing, kid) = {
        let s = app.s.borrow();
        let mut seen = std::collections::HashSet::new();
        let mut known: Vec<Item> = Vec::new();
        let candidates = s
            .data
            .resume()
            .into_iter()
            .map(|p| p.item.clone())
            .chain(s.data.list.iter().cloned())
            .chain(s.home.heroes.iter().cloned())
            .chain(s.home.shelves.iter().flat_map(|shelf| shelf.items.iter().cloned()));
        for item in candidates {
            if item.id > 0 && s.library.contains_key(&item.key()) && seen.insert(item.key()) && known.len() < 14 {
                known.push(item);
            }
        }
        // Les autres titres de la bibliothèque : on ira chercher leur fiche.
        let mut missing: Vec<String> = s.library.keys().filter(|k| !seen.contains(*k)).cloned().collect();
        missing.sort();
        missing.truncate(14usize.saturating_sub(known.len()));
        (known, missing, s.me.kid)
    };
    paint_picks(app, &known);
    if missing.is_empty() {
        return;
    }
    app::bg(
        move || {
            std::thread::scope(|scope| {
                let jobs: Vec<_> = missing
                    .iter()
                    .map(|key| {
                        scope.spawn(move || {
                            let (kind, id) = key.split_once('-')?;
                            Item::from_tmdb(&tmdb::get(&format!("/{kind}/{id}"), &[]).ok()?, kind)
                        })
                    })
                    .collect();
                jobs.into_iter().filter_map(|j| j.join().ok().flatten()).collect::<Vec<_>>()
            })
        },
        move |app, found| {
            let mut all = known;
            all.extend(home::allowed(found, kid, &[]));
            paint_picks(app, &all);
        },
    );
}

fn paint_picks(app: &Rc<App>, items: &[Item]) {
    app.s.borrow_mut().picks = items.to_vec();
    app.ui().set_party_picks(model(items.iter().map(app::card).collect()));
    for (i, item) in items.iter().enumerate() {
        if let Some(path) = &item.poster {
            app::load_card(tmdb::image(path, "w342"), 342, item.key().into(), i, |ui| Some(ui.get_party_picks()));
        }
    }
}

/// Un titre proposé : un film ouvre le salon tout de suite, une série demande quel épisode.
pub fn pick(app: &Rc<App>, key: &str) {
    let Some(item) = app.s.borrow().picks.iter().find(|x| x.key() == key).cloned() else { return };
    if item.kind == "tv" {
        title::open(app, item.key());
        app.toast("Choisis un épisode, puis « Ensemble ».");
        return;
    }
    match title::file_for(app, &item, None) {
        Some((file, ..)) => create(app, item, file.file, None, None),
        None => title::open(app, item.key()),
    }
}

pub fn join(app: &Rc<App>) {
    let typed = app.ui().get_party_input().trim().to_string();
    // On accepte aussi le lien complet.
    let code: String = typed.rsplit('/').next().unwrap_or("").chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
    if code.len() != 5 {
        app.ui().set_party_error("Le code fait 5 caractères.".into());
        return;
    }
    enter(app, code);
}

fn enter(app: &Rc<App>, code: String) {
    leave(app);
    let stop = Arc::new(AtomicBool::new(false));
    let cid = new_cid();
    *ROOM.lock().unwrap() = Some(Room { code: code.clone(), cid: cid.clone(), stop: stop.clone(), ..Default::default() });
    let ui = app.ui();
    ui.set_party_error(Default::default());
    ui.set_party_busy(true);
    // Le code saisi a servi : au retour sur cet écran, le champ est vide.
    ui.set_party_input(Default::default());
    std::thread::spawn(move || listen(code, cid, stop, false));
    watch_silence(app.s.borrow().party_watch.clone());
}

/// Le serveur rappelle l'état toutes les dix secondes : un long silence veut dire que la liaison
/// est morte sans le dire (passage du Wi-Fi à la 4G, par exemple). On en ouvre alors une autre.
pub fn revive_if_silent() {
    let mut guard = ROOM.lock().unwrap();
    let Some(r) = guard.as_mut() else { return };
    if r.heard.is_none_or(|h| h.elapsed() < Duration::from_secs(35)) {
        return;
    }
    r.stop.store(true, Ordering::Relaxed);
    r.stop = Arc::new(AtomicBool::new(false));
    r.heard = Some(Instant::now());
    let (code, cid, stop) = (r.code.clone(), r.cid.clone(), r.stop.clone());
    drop(guard);
    std::thread::spawn(move || listen(code, cid, stop, true));
}

/// Dans le salon (hors vidéo), la vérification se fait toutes les cinq secondes.
fn watch_silence(timer: Rc<slint::Timer>) {
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(5), revive_if_silent);
}

/// Le fil qui écoute le salon, et se rebranche tant qu'on en fait partie.
fn listen(code: String, cid: String, stop: Arc<AtomicBool>, mut joined: bool) {
    let path = format!("/api/party/{code}/events?cid={cid}");
    let mut failures = 0;
    while !stop.load(Ordering::Relaxed) {
        let mut closed = false;
        let result = net::get().events(&path, stop.clone(), |event, data| {
            joined = true;
            failures = 0;
            closed |= receive(&stop, event, data);
        });
        if stop.load(Ordering::Relaxed) || closed {
            break;
        }
        let gone = match &result {
            Err(Error::Server(404 | 403 | 400, _)) | Err(Error::Auth) => true,
            _ => {
                failures += 1;
                failures > 15 || (!joined && failures > 2)
            }
        };
        if gone {
            let message = match result {
                Err(e) => e.to_string(),
                Ok(()) => "Le salon a fermé.".into(),
            };
            app::post(move |app| {
                clear(app);
                app.ui().set_party_error(strings(message));
            });
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Un message du salon ; renvoie vrai si le salon est fermé.
fn receive(stop: &Arc<AtomicBool>, event: &str, data: Value) -> bool {
    {
        let mut guard = ROOM.lock().unwrap();
        let Some(r) = guard.as_mut() else { return true };
        if !Arc::ptr_eq(&r.stop, stop) {
            return true;
        }
        r.heard = Some(Instant::now());
        if let Some(now) = data["now"].as_f64() {
            r.offset = now - now_ms();
        }
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        match event {
            "hello" => {
                r.file = text(&data["file"]);
                r.path = text(&data["path"]);
                r.item = data["item"].clone();
                r.live = data["phase"] == "live";
                r.take_state(&data["state"]);
                r.members = list(&data["members"]);
                r.chat = list(&data["chat"]);
                r.host_only = data["hostOnly"].as_bool().unwrap_or(false);
                r.start_at = data["startAt"].as_f64().unwrap_or(0.0);
                r.path_version += 1;
                r.hellos += 1;
            }
            "members" => {
                r.members = list(&data["members"]);
                if let Some(name) = data["joined"].as_str() {
                    r.tell(format!("{name} a rejoint le salon"));
                } else if let Some(name) = data["left"].as_str() {
                    r.tell(format!("{name} a quitté le salon"));
                }
            }
            // L'écho de nos propres gestes est déjà appliqué ici (le reprendre ferait hoqueter la lecture),
            // mais seul le serveur sait s'il faut encore attendre quelqu'un.
            "state" if data["state"]["cid"].as_str() == Some(&r.cid) => {
                r.state.waiting = data["state"]["waiting"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            }
            "state" | "sync" => r.take_state(&data["state"]),
            "phase" => {
                r.live = data["phase"] == "live";
                r.start_at = data["startAt"].as_f64().unwrap_or(0.0);
                r.take_state(&data["state"]);
            }
            "chat" => {
                let msg = data["msg"].clone();
                if msg["cid"].as_str() != Some(&r.cid) {
                    let line = format!("{} : {}", text(&msg["from"]), text(&msg["text"]));
                    r.tell(line);
                }
                r.chat.push(msg);
                if r.chat.len() > 50 {
                    r.chat.remove(0);
                }
            }
            "reaction" => {
                let line = format!("{}  {}", text(&data["emoji"]), text(&data["from"]));
                r.tell(line);
            }
            "path" => {
                r.path = text(&data["path"]);
                r.file = text(&data["file"]);
                if data["item"].is_object() {
                    r.item = data["item"].clone();
                }
                r.take_state(&data["state"]);
                r.path_version += 1;
            }
            "settings" => r.host_only = data["hostOnly"].as_bool().unwrap_or(false),
            "closed" => {}
            _ => return false,
        }
    }
    let event = event.to_string();
    app::post(move |app| {
        if event == "closed" {
            clear(app);
            app.toast("Le salon a fermé.");
        } else {
            paint(app, &event);
        }
    });
    false
}

/// Recopie le salon à l'écran.
fn paint(app: &Rc<App>, event: &str) {
    let ui = app.ui();
    let guard = ROOM.lock().unwrap();
    let Some(r) = guard.as_ref() else { return };
    let first = ui.get_party_code() != r.code.as_str();
    ui.set_party_code(strings(&r.code));
    ui.set_party_busy(false);
    ui.set_party_live(r.live);
    ui.set_party_host(r.is_host());
    ui.set_party_host_only(r.host_only);
    let title = r.item["title"].as_str().unwrap_or("Séance entre amis").to_string();
    let sub = match (r.item["season"].as_u64(), r.item["episode"].as_u64()) {
        (Some(s), Some(e)) => format!("Saison {s} · épisode {e}"),
        _ => if r.item["type"] == "tv" { "Série".into() } else { "Film".into() },
    };
    ui.set_party_title(strings(title));
    ui.set_party_sub(strings(sub));

    let avatars: Vec<(String, String)> = r.members.iter().map(|m| (m["cid"].as_str().unwrap_or_default().to_string(), m["avatar"].as_str().unwrap_or_default().to_string())).collect();
    let old = ui.get_members();
    let rows: Vec<Member> = r
        .members
        .iter()
        .map(|m| {
            let cid = m["cid"].as_str().unwrap_or_default();
            let kept = old.iter().find(|x| x.cid == cid);
            Member {
                cid: strings(cid),
                name: strings(m["name"].as_str().unwrap_or_default()),
                image: kept.as_ref().map(|x| x.image.clone()).unwrap_or_default(),
                has_image: kept.is_some_and(|x| x.has_image),
                host: m["host"].as_bool().unwrap_or(false),
                ready: m["ready"].as_bool().unwrap_or(false),
                me: cid == r.cid,
            }
        })
        .collect();
    let mine = rows.iter().find(|m| m.me).map(|m| m.ready).unwrap_or(false);
    ui.set_party_ready(mine);
    ui.set_members(model(rows));
    if event == "hello" || event == "chat" {
        let lines: Vec<Message> = r
            .chat
            .iter()
            .map(|c| Message {
                from: strings(c["from"].as_str().unwrap_or_default()),
                text: strings(c["text"].as_str().unwrap_or_default()),
                mine: c["cid"].as_str() == Some(&r.cid),
            })
            .collect();
        ui.set_chat(model(lines));
    }
    let backdrop = r.item["backdrop"].as_str().or_else(|| r.item["poster"].as_str()).map(String::from);
    let start = r.live && (event == "phase");
    // Hors de la vidéo, les réactions et les arrivées s'annoncent en bas de l'écran.
    let news = if event == "reaction" || event == "members" { r.news.clone() } else { None };
    drop(guard);
    if let Some((n, text)) = news
        && !player::is_open()
        && SHOWN_NEWS.swap(n, Ordering::Relaxed) != n
    {
        app.toast(&text);
    }

    if first {
        ui.set_party_has_backdrop(false);
    }
    if (first || event == "path")
        && let Some(path) = backdrop
    {
        crate::img::load(tmdb::image(&path, "w780"), 900, |image| {
            app::with(|app| {
                app.ui().set_party_backdrop(image);
                app.ui().set_party_has_backdrop(true);
            });
        });
    }
    for (cid, avatar) in avatars {
        if avatar.is_empty() {
            continue;
        }
        let url = net::get().url(&format!("/avatars/{}", avatar.split('/').map(net::enc).collect::<Vec<_>>().join("/")));
        crate::img::load(url, 160, move |image| {
            app::with(|app| {
                let list = app.ui().get_members();
                for i in 0..list.row_count() {
                    if let Some(mut m) = list.row_data(i)
                        && m.cid == cid.as_str()
                        && !m.has_image
                    {
                        m.image = image.clone();
                        m.has_image = true;
                        list.set_row_data(i, m);
                    }
                }
            });
        });
    }
    // La séance démarre : on ouvre la vidéo pour tout le monde.
    if start && !player::is_open() {
        watch(app);
    }
}

pub fn start(_app: &Rc<App>) {
    act("start", json!({}));
}

pub fn toggle_ready(app: &Rc<App>) {
    let next = {
        let mut guard = ROOM.lock().unwrap();
        let Some(r) = guard.as_mut() else { return };
        r.ready = !app.ui().get_party_ready();
        r.ready
    };
    app.ui().set_party_ready(next);
    act("ready", json!({ "ready": next }));
}

pub fn send(app: &Rc<App>) {
    let text = app.ui().get_say().trim().to_string();
    if text.is_empty() {
        return;
    }
    app.ui().set_say(Default::default());
    act("say", json!({ "text": text }));
}

pub fn react(_app: &Rc<App>, emoji: &str) {
    act("react", json!({ "emoji": emoji }));
}

pub fn lock(app: &Rc<App>, on: bool) {
    app.ui().set_party_host_only(on);
    act("settings", json!({ "hostOnly": on }));
}

pub fn share(_app: &Rc<App>) {
    let Some(code) = ROOM.lock().unwrap().as_ref().map(|r| r.code.clone()) else { return };
    platform::share(&format!("Rejoins ma séance Bostream : {}/salon/{code} (code {code})", net::get().base()));
}

fn clear(app: &Rc<App>) {
    if let Some(r) = ROOM.lock().unwrap().take() {
        r.stop.store(true, Ordering::Relaxed);
    }
    let ui = app.ui();
    ui.set_party_code(Default::default());
    ui.set_party_busy(false);
    ui.set_members(model(vec![]));
    ui.set_chat(model(vec![]));
    ui.set_party_live(false);
    ui.set_party_ready(false);
}

pub fn leave(app: &Rc<App>) {
    if ROOM.lock().unwrap().is_some() {
        act("leave", json!({}));
    }
    clear(app);
}

/// Ouvre la vidéo du salon.
pub fn watch(app: &Rc<App>) {
    let (item, file) = {
        let guard = ROOM.lock().unwrap();
        let Some(r) = guard.as_ref() else { return };
        let mut raw = r.item.clone();
        if !raw.is_object() {
            return app.toast("Ce salon n’annonce pas de titre lisible.");
        }
        raw["genres"] = json!([]);
        let item: Item = serde_json::from_value(clean(raw)).unwrap_or_default();
        (item, r.file.clone())
    };
    if item.id == 0 {
        return app.toast("Ce salon n’annonce pas de titre lisible.");
    }
    let season = ROOM.lock().unwrap().as_ref().and_then(|r| r.item["season"].as_u64()).map(|x| x as u32);
    let episode = ROOM.lock().unwrap().as_ref().and_then(|r| r.item["episode"].as_u64()).map(|x| x as u32);
    let file = if file.is_empty() {
        match title::file_for(app, &item, season.zip(episode)) {
            Some((f, ..)) => f.file,
            None => return app.toast("Ce titre n’est pas disponible pour ce profil."),
        }
    } else {
        file
    };
    player::open(app, item, file, season, episode, Some(()));
}

/// Les champs absents (null) du salon deviennent des champs vides.
fn clean(mut v: Value) -> Value {
    if let Some(map) = v.as_object_mut() {
        map.retain(|k, x| !x.is_null() && k != "season" && k != "episode");
    }
    v
}
