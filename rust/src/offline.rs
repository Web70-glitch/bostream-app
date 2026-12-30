//! Hors ligne : ce qu'on garde sur le téléphone, la file de téléchargement et l'écran qui les montre.
//!
//! Chaque morceau est demandé à part (4 Mo) : une coupure ne fait perdre que le morceau en cours, et on
//! reprend là où on s'était arrêté, même après avoir fermé l'application.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::app::{self, App, model, strings};
use crate::model::Item;
use crate::net::{self, Error};
use crate::{KeepOption, OfflineItem, platform, player, title, tmdb};

const CHUNK: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub id: String,
    /// Le profil qui l'a demandé : la préparation côté serveur lui appartient.
    pub profile: String,
    /// Visible aussi par un profil enfant.
    pub family: bool,
    /// Pris par un profil à code : montré à lui seul.
    pub lock: bool,
    /// Les autres profils qui l'ont demandé aussi.
    pub shared: Vec<String>,
    pub item: Item,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub label: String,
    /// Le fichier sur le serveur.
    pub file: String,
    pub q: String,
    pub q_label: String,
    pub size: u64,
    pub done: u64,
    pub duration: f64,
    /// queued, preparing, downloading, paused, error, ready.
    pub state: String,
    pub error: String,
    pub job: String,
    pub percent: u64,
    /// La langue de son préférée de la personne au moment de la demande.
    pub lang: String,
    /// Les pistes son contenues dans le fichier gardé.
    pub audio: Vec<Value>,
    pub position: f64,
    /// Regardé sans réseau : à dire au serveur au retour.
    pub unsynced: bool,
    pub added: u64,
    /// Distingue une demande de la suivante pour la même vidéo (supprimée puis remise).
    pub stamp: u64,
}

impl Entry {
    /// Celui qui regarde (ou le dernier à l'avoir fait, sans réseau) a-t-il le droit de le voir ?
    fn open_to(&self, viewer: &str) -> bool {
        !self.lock || self.profile == viewer || self.shared.iter().any(|p| p == viewer)
    }

    fn waiting(&self) -> bool {
        matches!(self.state.as_str(), "queued" | "preparing" | "downloading")
    }
}

#[derive(Default)]
struct Store {
    dir: PathBuf,
    list: Vec<Entry>,
    /// Le profil ouvert : seuls ses téléchargements peuvent avancer.
    active: String,
    /// Le dernier profil à avoir servi était-il un profil enfant ? Vaut sans réseau, avant de choisir qui regarde.
    kid: bool,
    /// Ce dernier profil : ses titres protégés par un code restent les siens, même sans réseau.
    last: String,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn save(s: &Store) {
    let Ok(text) = serde_json::to_string(&json!({ "kid": s.kid, "last": s.last, "list": s.list })) else { return };
    let temp = s.dir.join("index.tmp");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(temp, s.dir.join("index.json"));
    }
}

fn wake() {
    *WAKE.0.lock().unwrap() = true;
    WAKE.1.notify_all();
}

fn nap(time: Duration) {
    let guard = WAKE.0.lock().unwrap();
    let mut guard = WAKE.1.wait_timeout_while(guard, time, |woken| !*woken).unwrap().0;
    *guard = false;
}

pub fn init(files: PathBuf) {
    let dir = files.join("hors-ligne");
    let _ = std::fs::create_dir_all(&dir);
    {
        let mut s = store();
        let saved: Value = std::fs::read_to_string(dir.join("index.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.kid = saved["kid"].as_bool().unwrap_or(false);
        s.last = saved["last"].as_str().unwrap_or_default().to_string();
        s.list = serde_json::from_value(saved["list"].clone()).unwrap_or_default();
        s.dir = dir;
    }
    std::thread::spawn(work);
}

pub fn path(id: &str, ext: &str) -> PathBuf {
    store().dir.join(format!("{id}.{ext}"))
}

pub fn entry(id: &str) -> Option<Entry> {
    store().list.iter().find(|e| e.id == id).cloned()
}

fn change(id: &str, f: impl FnOnce(&mut Entry)) -> bool {
    let mut s = store();
    let Some(e) = s.list.iter_mut().find(|e| e.id == id) else { return false };
    f(e);
    save(&s);
    true
}

pub fn id_of(item: &Item, season: Option<u32>, episode: Option<u32>) -> String {
    match (season, episode) {
        (Some(s), Some(e)) => format!("{}-s{s}e{e}", item.key()),
        _ => item.key(),
    }
}

/// 0 : pas gardé, 1 : en route, 2 : prêt.
pub fn kept(id: &str) -> i32 {
    let s = store();
    match s.list.iter().find(|e| e.id == id && e.open_to(&s.last)) {
        Some(e) if e.state == "ready" => 2,
        Some(_) => 1,
        None => 0,
    }
}

/* ---------- La file ---------- */

enum Stop {
    /// Supprimé ou mis en pause pendant qu'on travaillait.
    Gone,
    /// Réseau absent : on réessaiera.
    Offline,
    /// Le serveur est là mais ne peut pas pour l'instant : on réessaiera aussi.
    Busy,
    /// Session fermée : la file attend qu'un profil soit rouvert.
    Auth,
    Failed(String),
}

fn alive(id: &str, stamp: u64) -> Result<Entry, Stop> {
    let s = store();
    match s.list.iter().find(|e| e.id == id) {
        Some(e) if e.stamp == stamp && e.waiting() && e.profile == s.active => Ok(e.clone()),
        _ => Err(Stop::Gone),
    }
}

fn server(e: Error) -> Stop {
    match e {
        Error::Offline(_) => Stop::Offline,
        Error::Auth => Stop::Auth,
        Error::Server(code, _) if code >= 500 || code == 429 => Stop::Busy,
        Error::Server(_, m) => Stop::Failed(m),
    }
}

fn work() {
    let mut told = false;
    loop {
        let next = {
            let s = store();
            s.list.iter().filter(|e| e.waiting() && e.profile == s.active).min_by_key(|e| (e.state != "downloading", e.added)).map(|e| e.id.clone())
        };
        let Some(id) = next else {
            if told {
                told = false;
                platform::keeping("", 0);
            }
            nap(Duration::from_secs(60));
            continue;
        };
        told = true;
        match fetch(&id) {
            Ok(()) => {
                if let Some(e) = entry(&id) {
                    app::post(move |app| app.toast(&format!("{} est prêt à regarder sans réseau.", e.item.title)));
                }
            }
            Err(Stop::Gone) => {}
            Err(why @ (Stop::Offline | Stop::Busy)) => {
                let text = if matches!(why, Stop::Busy) { "Serveur occupé, nouvel essai bientôt" } else { "En attente du réseau" };
                change(&id, |e| e.error = text.into());
                refresh_ui();
                nap(Duration::from_secs(12));
            }
            Err(Stop::Auth) => suspend(),
            Err(Stop::Failed(why)) => {
                change(&id, |e| {
                    e.state = "error".into();
                    e.error = why;
                });
            }
        }
        refresh_ui();
    }
}

fn progress(e: &Entry) -> u64 {
    match e.state.as_str() {
        // La préparation compte pour le premier quart de la barre.
        "preparing" => e.percent / 4,
        _ => {
            let base = if e.q == "orig" { 0 } else { 25 };
            if e.size == 0 { base } else { base + (100 - base) * e.done.min(e.size) / e.size }
        }
    }
}

fn notice(e: &Entry) {
    platform::keeping(&format!("{}{}", e.item.title, if e.label.is_empty() { String::new() } else { format!(" · {}", e.label) }), progress(e) as i32);
}

pub fn preferred<'a>(tracks: &'a [Value], lang: &str) -> Option<&'a Value> {
    let same = |t: &&Value| {
        let l = t["lang"].as_str().unwrap_or("");
        match lang {
            "" | "fre" => matches!(l, "fre" | "fra"),
            other => l == other,
        }
    };
    tracks.iter().find(same).or_else(|| tracks.first())
}

/// Plus personne de connecté : rien n'avance avant le prochain `activate`.
pub fn suspend() {
    store().active.clear();
}

/// Comme `change`, mais seulement si la demande est toujours la même.
fn mine(id: &str, stamp: u64, f: impl FnOnce(&mut Entry)) {
    change(id, |e| {
        if e.stamp == stamp {
            f(e);
        }
    });
}

/// Demande au serveur de préparer le fichier dans la qualité voulue, et attend qu'il soit prêt.
fn prepare(id: &str, stamp: u64) -> Result<String, Stop> {
    let e = alive(id, stamp)?;
    let mut job = e.job.clone();
    let known = |job: &str| net::get().get_json(&format!("/api/dl/status?job={}", net::enc(job)));
    if !job.is_empty() {
        match known(&job) {
            Ok(v) if v["state"] != "error" => {}
            Err(Error::Offline(_)) => return Err(Stop::Offline),
            Err(Error::Server(code, _)) if code >= 500 => return Err(Stop::Busy),
            _ => job.clear(),
        }
    }
    if job.is_empty() {
        // La conversion ne garde qu'une piste : celle que la personne préfère.
        let info = net::get().get_json(&format!("/api/play/info?f={}", e.file)).map_err(server)?;
        let tracks = info["audio"].as_array().cloned().unwrap_or_default();
        let track = preferred(&tracks, &e.lang);
        let audio = track.and_then(|a| a["i"].as_u64()).unwrap_or(0);
        let kept: Vec<Value> = track.cloned().into_iter().collect();
        mine(id, stamp, |e| e.audio = kept);
        let made = net::get().post("/api/dl/prepare", json!({ "f": e.file, "q": e.q, "a": audio })).map_err(server)?;
        job = made["job"].as_str().unwrap_or_default().to_string();
        if job.is_empty() {
            return Err(Stop::Failed("Le serveur n’a pas pu préparer ce fichier.".into()));
        }
        // Un nouveau fichier : ce qui avait été reçu de l'ancien ne vaut plus rien.
        let _ = std::fs::remove_file(path(id, "part"));
        mine(id, stamp, |e| {
            e.job = job.clone();
            e.done = 0;
        });
    }
    loop {
        alive(id, stamp)?;
        let v = match known(&job) {
            // Le serveur a redémarré et ne connaît plus cette préparation : on la redemande.
            Err(Error::Server(404 | 410, _)) => {
                mine(id, stamp, |e| e.job.clear());
                nap(Duration::from_secs(3));
                return Err(Stop::Gone);
            }
            other => other.map_err(server)?,
        };
        match v["state"].as_str() {
            Some("ready") => {
                let size = v["size"].as_u64().unwrap_or(0);
                mine(id, stamp, |e| {
                    if size > 0 {
                        e.size = size;
                    }
                });
                return Ok(job);
            }
            Some("error") => return Err(Stop::Failed(v["error"].as_str().filter(|m| !m.is_empty()).unwrap_or("La préparation a échoué.").to_string())),
            _ => {
                let percent = v["percent"].as_u64().unwrap_or(0);
                mine(id, stamp, |e| {
                    if e.waiting() {
                        e.state = "preparing".into();
                        e.percent = percent;
                        e.error.clear();
                    }
                });
                if let Some(e) = entry(id) {
                    notice(&e);
                }
                refresh_ui();
                nap(Duration::from_secs(2));
            }
        }
    }
}

fn fetch(id: &str) -> Result<(), Stop> {
    let stamp = entry(id).ok_or(Stop::Gone)?.stamp;
    let e = alive(id, stamp)?;
    notice(&e);
    let part = path(id, "part");
    let mp4 = path(id, "mp4");
    // La vidéo était déjà entière (coupure pendant les sous-titres) : ne rien redemander.
    if e.size > 0 && e.done == e.size && std::fs::metadata(&mp4).is_ok_and(|m| m.len() == e.size) {
        return finish(id, stamp);
    }
    let address = if e.q == "orig" { format!("/api/play/direct?f={}", e.file) } else { format!("/api/dl/file?job={}", net::enc(&prepare(id, stamp)?)) };
    mine(id, stamp, |e| {
        if e.waiting() {
            e.state = "downloading".into();
            e.error.clear();
        }
    });
    if e.q == "orig" {
        // Le fichier tel quel garde toutes ses pistes.
        if let Ok(info) = net::get().get_json(&format!("/api/play/info?f={}", e.file))
            && let Some(tracks) = info["audio"].as_array().cloned()
        {
            mine(id, stamp, |e| e.audio = tracks);
        }
    }
    let mut told = Instant::now() - Duration::from_secs(5);
    loop {
        let e = alive(id, stamp)?;
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if e.size > 0 && have >= e.size && e.done >= e.size {
            break;
        }
        let (status, total, bytes) = net::get().range(&address, have, have + CHUNK - 1).map_err(server)?;
        // Supprimé pendant que le morceau arrivait : ne rien recréer.
        alive(id, stamp)?;
        // Le fichier du serveur n'est plus le même qu'au début : on ne colle pas deux fichiers.
        let moved = have > 0 && e.done > 0 && total.is_some_and(|t| t != e.size);
        if moved || (status == 416 && have > 0 && have != e.size) {
            let _ = std::fs::remove_file(&part);
            mine(id, stamp, |e| {
                e.done = 0;
                if let Some(t) = total {
                    e.size = t;
                }
            });
            continue;
        }
        match status {
            206 => {}
            // Le serveur a ignoré la demande partielle : c'est tout le fichier, à écrire depuis le début.
            200 => {
                let _ = std::fs::remove_file(&part);
            }
            416 if have > 0 => break,
            404 | 410 if e.q != "orig" => {
                mine(id, stamp, |e| {
                    e.job.clear();
                    e.done = 0;
                    e.state = "queued".into();
                });
                let _ = std::fs::remove_file(&part);
                return Err(Stop::Gone);
            }
            429 | 500..=599 => return Err(Stop::Busy),
            other => return Err(Stop::Failed(format!("Le serveur refuse le fichier ({other})."))),
        }
        if bytes.is_empty() {
            return Err(Stop::Offline);
        }
        let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&part).map_err(|_| Stop::Failed("Impossible d’écrire sur le téléphone.".into()))?;
        out.write_all(&bytes).map_err(|_| Stop::Failed("Plus assez de place sur le téléphone.".into()))?;
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let total = total.unwrap_or(if status == 200 { have } else { 0 });
        mine(id, stamp, |e| {
            e.done = have;
            if total > 0 {
                e.size = total;
            }
        });
        if told.elapsed() > Duration::from_millis(700) {
            told = Instant::now();
            if let Some(e) = entry(id) {
                notice(&e);
            }
            refresh_ui();
        }
        if total > 0 && have >= total {
            break;
        }
    }
    std::fs::rename(&part, &mp4).map_err(|_| Stop::Failed("Fichier impossible à ranger.".into()))?;
    finish(id, stamp)
}

fn finish(id: &str, stamp: u64) -> Result<(), Stop> {
    let e = alive(id, stamp)?;
    subtitles(&e);
    alive(id, stamp)?;
    if !e.job.is_empty() {
        let _ = net::get().post("/api/dl/done", json!({ "job": e.job }));
    }
    mine(id, stamp, |e| {
        e.state = "ready".into();
        e.job.clear();
        e.error.clear();
    });
    Ok(())
}

/// Les sous-titres français en texte, gardés à côté de la vidéo. S'ils ne viennent pas, on s'en passe.
fn subtitles(e: &Entry) {
    let Ok(info) = net::get().get_json(&format!("/api/play/info?f={}", e.file)) else { return };
    let Some(subs) = info["subs"].as_array() else { return };
    let french: Vec<&Value> = subs.iter().filter(|s| s["text"].as_bool() != Some(false) && matches!(s["lang"].as_str(), Some("fre" | "fra"))).collect();
    let Some(sub) = french.iter().find(|s| s["forced"].as_bool() != Some(true)).or_else(|| french.first()) else { return };
    let Some(i) = sub["i"].as_i64() else { return };
    // Rangé seulement en entier : des sous-titres à moitié seraient pires qu'absents.
    if let Ok(bytes) = net::get().slow(&format!("/api/play/sub?f={}&i={i}&t=0", e.file))
        && !bytes.is_empty()
    {
        let temp = path(&e.id, "vtt.tmp");
        if std::fs::write(&temp, bytes).is_ok() {
            let _ = std::fs::rename(temp, path(&e.id, "vtt"));
        }
    }
}

/* ---------- Côté écran ---------- */

/// Déconnexion : plus personne n'est « le dernier à avoir regardé ».
pub fn forget_viewer() {
    let mut s = store();
    s.last.clear();
    save(&s);
}

/// Un profil vient de s'ouvrir : ses téléchargements reprennent, et ce qu'il a vu sans réseau est envoyé.
pub fn activate(app: &Rc<App>) {
    let (id, kid, locked) = {
        let s = app.s.borrow();
        (s.me.id.clone(), s.me.kid, s.me.locked)
    };
    let late: Vec<Entry> = {
        let mut s = store();
        s.active = id.clone();
        s.kid = kid;
        s.last = id.clone();
        // Un code mis ou retiré depuis vaut aussi pour ce qui était déjà gardé.
        s.list.iter_mut().filter(|e| e.profile == id).for_each(|e| e.lock = locked);
        save(&s);
        s.list.iter().filter(|e| e.unsynced && e.profile == id).cloned().collect()
    };
    if !late.is_empty() {
        std::thread::spawn(move || {
            for e in late {
                if net::get().post("/api/data/progress", progress_of(&e)).is_ok() {
                    change(&e.id, |e| e.unsynced = false);
                }
            }
        });
    }
    wake();
    paint(app);
}

fn progress_of(e: &Entry) -> Value {
    if e.duration > 0.0 && e.position > e.duration * 0.95 && e.season.is_none() {
        return json!({ "item": e.item, "remove": true });
    }
    json!({ "item": e.item, "t": e.position.round(), "d": e.duration.round(), "file": e.file, "season": e.season, "episode": e.episode })
}

/// Où on en est d'une vidéo gardée.
pub fn remember(id: &str, position: f64, duration: f64) {
    change(id, |e| {
        e.position = position;
        if duration > 0.0 {
            e.duration = duration;
        }
        e.unsynced = true;
    });
}

pub fn synced(id: &str) {
    change(id, |e| e.unsynced = false);
}

/// L'épisode suivant, s'il est déjà sur le téléphone.
pub fn following(id: &str) -> Option<Entry> {
    let s = store();
    let here = s.list.iter().find(|e| e.id == id)?;
    let (season, episode) = (here.season?, here.episode?);
    let find = |se: u32, ep: u32| s.list.iter().find(|e| e.state == "ready" && e.open_to(&s.last) && e.item.key() == here.item.key() && e.season == Some(se) && e.episode == Some(ep)).cloned();
    find(season, episode + 1).or_else(|| find(season + 1, 1))
}

pub fn size_text(bytes: u64) -> String {
    title::size(bytes as f64)
}

thread_local! {
    static POSTERS: RefCell<HashMap<String, Image>> = RefCell::new(HashMap::new());
}

fn poster(id: &str) -> Option<Image> {
    if let Some(found) = POSTERS.with(|p| p.borrow().get(id).cloned()) {
        return Some(found);
    }
    let picture = image::load_from_memory(&std::fs::read(path(id, "jpg")).ok()?).ok()?.thumbnail(240, 360).into_rgba8();
    let image = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(picture.as_raw(), picture.width(), picture.height()));
    POSTERS.with(|p| p.borrow_mut().insert(id.to_string(), image.clone()));
    Some(image)
}

fn refresh_ui() {
    app::post(paint);
}

/// Ce que la personne devant l'écran a le droit de voir.
fn visible(app: &Rc<App>) -> Vec<Entry> {
    let (id, kid) = {
        let s = app.s.borrow();
        (s.me.id.clone(), s.me.kid)
    };
    let s = store();
    let kid = if id.is_empty() { s.kid } else { kid };
    let viewer = if id.is_empty() { &s.last } else { &id };
    let mut list: Vec<Entry> = s.list.iter().filter(|e| (!kid || e.family) && e.open_to(viewer)).cloned().collect();
    list.sort_by(|a, b| {
        (a.state == "ready").cmp(&(b.state == "ready")).then_with(|| a.item.title.cmp(&b.item.title)).then((a.season, a.episode).cmp(&(b.season, b.episode)))
    });
    list
}

pub fn paint(app: &Rc<App>) {
    let list = visible(app);
    let ui = app.ui();
    let active = store().active.clone();
    let ready: Vec<&Entry> = list.iter().filter(|e| e.state == "ready").collect();
    let weight: u64 = ready.iter().map(|e| e.size).sum();
    let coming = list.len() - ready.len();
    let mut words = Vec::new();
    if !ready.is_empty() {
        words.push(format!("{} vidéo{} · {}", ready.len(), if ready.len() > 1 { "s" } else { "" }, size_text(weight)));
    }
    if coming > 0 {
        words.push(format!("{coming} en cours"));
    }
    ui.set_offline_summary(strings(if words.is_empty() { "Rien pour l’instant".to_string() } else { words.join(" · ") }));
    ui.set_offline_count(list.len() as i32);
    ui.set_offline_space(strings(format!("{} libres sur le téléphone", size_text(platform::free_space()))));
    let rows: Vec<OfflineItem> = list
        .iter()
        .map(|e| {
            let status = match e.state.as_str() {
                "ready" => {
                    let mut t = vec![e.q_label.clone(), size_text(e.size)];
                    if e.position > 30.0 && e.duration > e.position {
                        t.push(format!("il reste {} min", ((e.duration - e.position) / 60.0).ceil() as u64));
                    }
                    t.join(" · ")
                }
                _ if !e.error.is_empty() => e.error.clone(),
                "paused" => "En pause : touche pour reprendre".into(),
                _ if e.profile != active => "Ouvre le profil qui l’a demandé pour continuer".into(),
                "preparing" => format!("Le serveur prépare la vidéo… {} %", e.percent),
                "downloading" if e.size > 0 => format!("{} sur {}", size_text(e.done), size_text(e.size)),
                _ => "Dans la file".into(),
            };
            let image = poster(&e.id);
            OfflineItem {
                id: strings(&e.id),
                title: strings(&e.item.title),
                sub: strings(&e.label),
                status: strings(status),
                progress: if e.state == "ready" { if e.duration > 0.0 { (e.position / e.duration) as f32 } else { 0.0 } } else { progress(e) as f32 / 100.0 },
                ready: e.state == "ready",
                paused: e.state == "paused" || e.state == "error",
                failed: e.state == "error",
                has_image: image.is_some(),
                image: image.unwrap_or_default(),
            }
        })
        .collect();
    let old = ui.get_offline_items();
    // La même liste : on met à jour ligne par ligne, sans faire sauter l'écran.
    use slint::Model;
    if old.row_count() == rows.len() && rows.iter().enumerate().all(|(i, r)| old.row_data(i).is_some_and(|o| o.id == r.id)) {
        for (i, row) in rows.into_iter().enumerate() {
            old.set_row_data(i, row);
        }
    } else {
        ui.set_offline_items(model(rows));
    }
    title::paint_kept(app);
}

pub fn open(app: &Rc<App>) {
    paint(app);
    app.ui().set_downloads_open(true);
}

pub fn play(app: &Rc<App>, id: String) {
    let Some(e) = entry(&id) else { return };
    if e.state != "ready" {
        return toggle(app, id);
    }
    player::open_offline(app, e);
}

pub fn toggle(app: &Rc<App>, id: String) {
    change(&id, |e| match e.state.as_str() {
        "paused" | "error" => {
            e.state = "queued".into();
            e.error.clear();
        }
        "ready" => {}
        _ => e.state = "paused".into(),
    });
    wake();
    paint(app);
}

pub fn remove(app: &Rc<App>, id: String) {
    let job = {
        let mut s = store();
        let job = s.list.iter().find(|e| e.id == id).map(|e| e.job.clone()).unwrap_or_default();
        s.list.retain(|e| e.id != id);
        save(&s);
        job
    };
    for ext in ["mp4", "part", "vtt", "jpg"] {
        let _ = std::fs::remove_file(path(&id, ext));
    }
    POSTERS.with(|p| p.borrow_mut().remove(&id));
    if !job.is_empty() {
        std::thread::spawn(move || net::get().post("/api/dl/done", json!({ "job": job })));
    }
    wake();
    paint(app);
}

/* ---------- La feuille « garder » ---------- */

/// Une vidéo qu'on propose de garder.
#[derive(Clone, Default)]
pub struct Want {
    pub item: Item,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub label: String,
    pub file: String,
}

thread_local! {
    static WANTED: RefCell<(Vec<Want>, Vec<(String, String, u64)>, f64)> = RefCell::new((Vec::new(), Vec::new(), 0.0));
}

pub fn ask(app: &Rc<App>, wants: Vec<Want>) {
    let Some(first) = wants.first().cloned() else { return };
    let ui = app.ui();
    let count = wants.len();
    ui.set_keep_title(strings(if count > 1 {
        format!("{count} épisodes")
    } else if first.label.is_empty() {
        first.item.title.clone()
    } else {
        first.label.clone()
    }));
    ui.set_keep_options(model(vec![]));
    ui.set_keep_error(Default::default());
    ui.set_keep_free(strings(format!("{} libres sur le téléphone", size_text(platform::free_space()))));
    ui.set_keep_loading(true);
    ui.set_keep_open(true);
    WANTED.with(|w| *w.borrow_mut() = (wants, Vec::new(), 0.0));
    let file = first.file.clone();
    app::bg(
        move || net::get().get_json(&format!("/api/dl/options?f={file}")),
        move |app, out| {
            let same = WANTED.with(|w| w.borrow().0.first().is_some_and(|x| x.file == first.file));
            if !same || !app.ui().get_keep_open() {
                return;
            }
            app.ui().set_keep_loading(false);
            let v = match out {
                Ok(v) => v,
                Err(e) => return app.ui().set_keep_error(strings(e.to_string())),
            };
            let options: Vec<(String, String, u64)> = v["options"]
                .as_array()
                .map(|a| a.iter().map(|o| (o["q"].as_str().unwrap_or("").to_string(), o["label"].as_str().unwrap_or("").to_string(), o["size"].as_u64().unwrap_or(0))).collect())
                .unwrap_or_default();
            let free = platform::free_space();
            let rows: Vec<KeepOption> = v["options"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|o| {
                            let size = o["size"].as_u64().unwrap_or(0);
                            let total = size.saturating_mul(count as u64);
                            KeepOption {
                                q: strings(o["q"].as_str().unwrap_or("")),
                                label: strings(o["label"].as_str().unwrap_or("")),
                                detail: strings(o["detail"].as_str().unwrap_or("")),
                                size: strings(if size == 0 { String::new() } else { format!("≈ {}", size_text(total)) }),
                                fits: total < free,
                                best: o["q"] == "720",
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            app.ui().set_keep_options(model(rows));
            let duration = v["duration"].as_f64().unwrap_or(0.0);
            WANTED.with(|w| {
                let mut w = w.borrow_mut();
                w.1 = options;
                w.2 = duration;
            });
        },
    );
}

pub fn choose(app: &Rc<App>, q: String) {
    let (wants, options, duration) = WANTED.with(|w| w.borrow().clone());
    let Some((_, label, size)) = options.into_iter().find(|o| o.0 == q) else { return };
    let (profile, kid, locked, lang) = {
        let s = app.s.borrow();
        (s.me.id.clone(), s.me.kid, s.me.locked, s.me.pref("audio").to_string())
    };
    let mut posters = Vec::new();
    {
        let mut s = store();
        s.active = profile.clone();
        for (n, want) in wants.iter().enumerate() {
            let id = id_of(&want.item, want.season, want.episode);
            if let Some(e) = s.list.iter_mut().find(|e| e.id == id) {
                // Déjà là sous le code d'un autre : il passe à celui qui le demande, l'ancien le garde aussi.
                if !e.open_to(&profile) {
                    let before = std::mem::replace(&mut e.profile, profile.clone());
                    e.shared.push(before);
                    e.lock = locked;
                    if e.state != "ready" {
                        e.job.clear();
                        e.error.clear();
                        e.state = "queued".into();
                    }
                }
                continue;
            }
            for ext in ["mp4", "part", "vtt", "vtt.tmp"] {
                let _ = std::fs::remove_file(s.dir.join(format!("{id}.{ext}")));
            }
            posters.push((s.dir.join(format!("{id}.jpg")), want.item.poster.clone()));
            s.list.push(Entry {
                id,
                profile: profile.clone(),
                lang: lang.clone(),
                family: kid || want.item.for_kids(),
                lock: locked,
                item: want.item.clone(),
                season: want.season,
                episode: want.episode,
                label: want.label.clone(),
                file: want.file.clone(),
                q: q.clone(),
                q_label: label.clone(),
                size,
                duration,
                state: "queued".into(),
                added: now() * 1000 + n as u64,
                stamp: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) + n as u64,
                ..Default::default()
            });
        }
        save(&s);
    }
    // L'affiche reste avec la vidéo, pour la liste sans réseau.
    std::thread::spawn(move || {
        for (file, path) in posters {
            let Some(path) = path else { continue };
            if let Ok((200, bytes)) = net::get().raw("GET", &tmdb::image(&path, "w342"), None) {
                let _ = std::fs::write(file, bytes);
                refresh_ui();
            }
        }
    });
    platform::ask_notify();
    app.ui().set_keep_open(false);
    app.toast("Ajouté à tes téléchargements (onglet Moi).");
    wake();
    paint(app);
}
