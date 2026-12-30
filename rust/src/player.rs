//! Le cerveau du lecteur. L'écran Java (ExoPlayer) envoie son état toutes les 200 ms et les touches ;
//! il reçoit en retour ce qu'il doit charger, faire et afficher.

use std::io::{BufRead, BufReader};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::app::{self, App};
use crate::model::{Item, LibEntry, Profile};
use crate::net;
use crate::{home, offline, party, platform, tmdb};

type Cues = Arc<Mutex<Vec<(f64, f64, String)>>>;

#[derive(Default)]
struct Player {
    item: Item,
    file: String,
    season: Option<u32>,
    episode: Option<u32>,
    entry: LibEntry,
    me: Profile,
    live: Option<String>,
    /// La vidéo lue depuis le téléphone, sans serveur.
    offline: Option<String>,
    party: bool,
    path_version: u64,
    run: u64,
    info: Value,
    audio: usize,
    sub: i64,
    quality: String,
    direct: bool,
    offset: f64,
    hls_id: Option<String>,
    hls_end: f64,
    /// Position et durée locales, telles que l'écran les rapporte.
    t: f64,
    d: f64,
    playing: bool,
    buffering: bool,
    ready: bool,
    want: bool,
    buffering_since: Option<Instant>,
    told_buffering: bool,
    /// La séance est arrêtée parce qu'on attend quelqu'un.
    hold: bool,
    hellos_seen: u64,
    seeked_at: Option<Instant>,
    rate: f64,
    load: Option<Value>,
    commands: Vec<Value>,
    busy: String,
    error: String,
    notice: String,
    notice_until: Option<Instant>,
    news_seen: u64,
    cues: Cues,
    cue_stop: Arc<AtomicBool>,
    cue_from: f64,
    title: String,
    subtitle: String,
    meta: String,
    overview: String,
    logo: String,
    saved_at: Option<Instant>,
    was_playing: bool,
    retries: u32,
    ended: bool,
    /// Demandé au démarrage, avant que la vidéo soit prête.
    resume: f64,
}

static PLAYER: Mutex<Option<Player>> = Mutex::new(None);
static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_run() -> u64 {
    RUNS.fetch_add(1, Ordering::Relaxed)
}

pub fn is_open() -> bool {
    PLAYER.lock().unwrap().is_some()
}

/// Applique `f` au lecteur s'il montre toujours la même vidéo.
fn on_run(run: u64, f: impl FnOnce(&mut Player)) {
    if let Some(p) = PLAYER.lock().unwrap().as_mut()
        && p.run == run
    {
        f(p);
    }
}

fn same_lang(a: &str, b: &str) -> bool {
    let norm = |x: &str| match x {
        "fra" => "fre".to_string(),
        other => other.to_string(),
    };
    norm(a) == norm(b)
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn open(app: &Rc<App>, item: Item, file: String, season: Option<u32>, episode: Option<u32>, party: Option<()>) {
    let (me, entry, resume) = {
        let s = app.s.borrow();
        let entry = s.library.get(&item.key()).cloned().unwrap_or_default();
        // Reprise : même titre (et même épisode), pas presque fini.
        let resume = s
            .data
            .progress
            .get(&item.key())
            .filter(|p| p.season == season && p.episode == episode && p.d > 0.0 && p.t < p.d * 0.95 && p.t >= 30.0)
            .map(|p| p.t)
            .unwrap_or(0.0);
        (s.me.clone(), entry, resume)
    };
    let run = next_run();
    let p = Player {
        title: item.title.clone(),
        item,
        file,
        season,
        episode,
        entry,
        me,
        party: party.is_some(),
        // Les nouvelles d'avant l'ouverture ne sont plus des nouvelles.
        news_seen: party::ROOM.lock().unwrap().as_ref().and_then(|r| r.news.as_ref().map(|n| n.0)).unwrap_or(0),
        resume: if party.is_some() { 0.0 } else { resume },
        run,
        sub: -1,
        rate: 1.0,
        want: true,
        busy: "Chargement…".into(),
        ..Default::default()
    };
    *PLAYER.lock().unwrap() = Some(p);
    std::thread::spawn(move || prepare(run));
    platform::open_player();
}

pub fn open_tv(app: &Rc<App>, channel: String, name: String, now: String) {
    let me = app.s.borrow().me.clone();
    let run = next_run();
    let url = net::get().url(&format!("/api/tv/stream?c={}&n={}", net::enc(&channel), party::now_ms() as u64));
    let mut p = Player { title: name, subtitle: now, me, live: Some(channel), run, sub: -1, rate: 1.0, want: true, busy: "Connexion à la chaîne…".into(), ..Default::default() };
    p.direct = true;
    p.load = Some(spec(&p, url, false, 0.0, 0.0));
    *PLAYER.lock().unwrap() = Some(p);
    platform::open_player();
}

/// Une vidéo gardée sur le téléphone : rien n'est demandé au serveur pour la lire.
pub fn open_offline(app: &Rc<App>, e: offline::Entry) {
    let me = app.s.borrow().me.clone();
    let mut p = Player { me, sub: -1, rate: 1.0, want: true, ..Default::default() };
    p.take_offline(e);
    *PLAYER.lock().unwrap() = Some(p);
    platform::open_player();
}

/// La fiche technique d'une vidéo à charger par ExoPlayer.
fn spec(p: &Player, url: String, hls: bool, offset: f64, start: f64) -> Value {
    let base = net::get().base();
    let authority = base.split("://").nth(1).unwrap_or(&base).split('/').next().unwrap_or("").to_string();
    let audio = p.info["audio"].as_array().and_then(|a| a.iter().find(|x| x["i"].as_u64() == Some(p.audio as u64))).cloned().unwrap_or(Value::Null);
    json!({
        "url": url,
        "hls": hls,
        "live": p.live.is_some(),
        "offset": offset,
        "start": start,
        "play": p.want,
        "cookie": net::get().cookie(),
        "cookieHost": authority,
        "agent": net::AGENT,
        "audio": if p.direct && p.live.is_none() { p.audio as i64 } else { -1 },
        "audioLang": audio["lang"].as_str().unwrap_or(""),
        "imageSub": if p.direct { image_rank(p, p.sub) } else { -1 },
        "info": { "title": p.title, "subtitle": p.subtitle, "meta": p.meta, "overview": p.overview, "logo": p.logo }
    })
}

/// Rang d'un sous-titre « image » (Blu-ray) parmi ceux du fichier ; -1 sinon.
fn image_rank(p: &Player, sub: i64) -> i64 {
    let Some(subs) = p.info["subs"].as_array() else { return -1 };
    let Some(wanted) = subs.iter().find(|x| x["i"].as_i64() == Some(sub)) else { return -1 };
    if wanted["text"].as_bool() != Some(false) {
        return -1;
    }
    subs.iter().filter(|x| x["text"].as_bool() == Some(false) && x["i"].as_i64().unwrap_or(0) < sub).count() as i64
}

/// Lit la fiche du fichier, choisit pistes et qualité, va chercher le titre illustré, puis lance.
fn prepare(run: u64) {
    let Some((file, item, season, episode, me)) = PLAYER.lock().unwrap().as_ref().filter(|p| p.run == run).map(|p| (p.file.clone(), p.item.clone(), p.season, p.episode, p.me.clone()))
    else {
        return;
    };
    let info = match net::get().get_json(&format!("/api/play/info?f={file}")) {
        Ok(v) => v,
        Err(e) => {
            return on_run(run, |p| {
                p.busy.clear();
                p.error = e.to_string();
            });
        }
    };
    let audio = info["audio"].as_array().cloned().unwrap_or_default();
    let wanted = {
        let x = me.pref("audio");
        if x.is_empty() { "fre".to_string() } else { x }
    };
    let chosen = audio
        .iter()
        .find(|a| same_lang(a["lang"].as_str().unwrap_or(""), &wanted))
        .or_else(|| audio.iter().find(|a| a["default"].as_bool() == Some(true)))
        .or_else(|| audio.first());
    let audio_index = chosen.and_then(|a| a["i"].as_u64()).unwrap_or(0) as usize;
    let audio_lang = chosen.and_then(|a| a["lang"].as_str()).unwrap_or("").to_string();
    let subs = info["subs"].as_array().cloned().unwrap_or_default();
    let sub_pref = me.pref("sub");
    let sub = subs
        .iter()
        .find(|s| !sub_pref.is_empty() && s["forced"].as_bool() != Some(true) && same_lang(s["lang"].as_str().unwrap_or(""), &sub_pref))
        .or_else(|| subs.iter().find(|s| s["forced"].as_bool() == Some(true) && same_lang(s["lang"].as_str().unwrap_or(""), &audio_lang)))
        .and_then(|s| s["i"].as_i64())
        .unwrap_or(-1);
    let height = info["video"]["height"].as_u64().unwrap_or(1080);
    let max = info["transcodeMax"].as_u64().unwrap_or(1080);
    let quality = match me.pref("quality").as_str() {
        q @ ("720p" | "480p") => {
            let wanted: u64 = q.trim_end_matches('p').parse().unwrap_or(720);
            if height > wanted + 100 { wanted.min(max).to_string() } else { "copy".into() }
        }
        _ => "copy".into(),
    };

    // Ce qui habille l'écran de pause : titre illustré, épisode, résumé.
    let mut subtitle = String::new();
    let mut overview = item.overview.clone();
    let mut meta = vec![item.year.clone()];
    if let (Some(s), Some(e)) = (season, episode) {
        subtitle = format!("S{s} E{e}");
        meta.clear();
        if let Ok(v) = tmdb::get(&format!("/tv/{}/season/{s}", item.id), &[])
            && let Some(found) = v["episodes"].as_array().and_then(|a| a.iter().find(|x| x["episode_number"].as_u64() == Some(e as u64)))
        {
            if let Some(name) = found["name"].as_str().filter(|n| !n.is_empty()) {
                subtitle = format!("S{s} E{e} · {name}");
            }
            if let Some(o) = found["overview"].as_str().filter(|o| !o.is_empty()) {
                overview = o.to_string();
            }
            if let Some(m) = found["runtime"].as_u64() {
                meta.push(format!("{m} min"));
            }
        }
    }
    let duration = info["duration"].as_f64().unwrap_or(0.0);
    if season.is_none() && duration > 0.0 {
        let m = (duration / 60.0).round() as u64;
        meta.push(if m < 60 { format!("{m} min") } else { format!("{} h {:02}", m / 60, m % 60) });
    }
    if item.vote > 0.0 {
        meta.push(format!("★ {}", format!("{:.1}", item.vote).replace('.', ",")));
    }
    let logo = fetch_logo(&item);

    let ready = {
        let mut guard = PLAYER.lock().unwrap();
        let Some(p) = guard.as_mut().filter(|p| p.run == run) else { return };
        p.info = info;
        p.audio = audio_index;
        p.sub = sub;
        p.quality = quality;
        p.subtitle = subtitle;
        p.overview = overview;
        p.meta = meta.into_iter().filter(|m| !m.is_empty()).collect::<Vec<_>>().join("  ·  ");
        p.logo = logo;
        p.resume
    };
    load(run, ready);
}

fn fetch_logo(item: &Item) -> String {
    let Ok(v) = tmdb::get(&format!("/{}/{}/images", item.kind, item.id), &[("include_image_language", "fr,en,null")]) else { return String::new() };
    let logos = v["logos"].as_array().cloned().unwrap_or_default();
    let best = logos
        .iter()
        .filter(|l| l["file_path"].as_str().is_some_and(|p| p.ends_with(".png")))
        .max_by_key(|l| match l["iso_639_1"].as_str() {
            Some("fr") => 3,
            Some("en") => 2,
            _ => 1,
        });
    let Some(path) = best.and_then(|l| l["file_path"].as_str()) else { return String::new() };
    let Ok((200, bytes)) = net::get().raw("GET", &tmdb::image(path, "w500"), None) else { return String::new() };
    let file = std::path::Path::new(&platform::cache_dir()).join(format!("logo-{}.png", item.key()));
    // Le même éclaircissement que sur les fiches, pour l'écran de pause.
    let light = image::load_from_memory(&bytes).ok().and_then(|p| {
        let mut rgba = p.into_rgba8();
        if !crate::img::lighten(&mut rgba) {
            return None;
        }
        let mut out = std::io::Cursor::new(Vec::new());
        rgba.write_to(&mut out, image::ImageFormat::Png).ok()?;
        Some(out.into_inner())
    });
    if std::fs::write(&file, light.unwrap_or(bytes)).is_err() {
        return String::new();
    }
    file.to_string_lossy().into_owned()
}

/// Charge (ou recharge) la vidéo à la position `at`, en lecture directe ou convertie.
fn load(run: u64, at: f64) {
    let (file, quality, audio, old, sub) = {
        let mut guard = PLAYER.lock().unwrap();
        // Une vidéo gardée ne repart jamais vers le serveur.
        let Some(p) = guard.as_mut().filter(|p| p.run == run && p.offline.is_none()) else { return };
        let duration = p.info["duration"].as_f64().unwrap_or(0.0);
        let at = at.clamp(0.0, (duration - 2.0).max(0.0));
        p.direct = p.quality == "copy";
        p.ready = false;
        p.error.clear();
        p.busy = if p.direct { "Chargement…".into() } else { "Préparation de la vidéo…".into() };
        p.t = 0.0;
        p.offset = if p.direct { 0.0 } else { at };
        p.hls_end = 0.0;
        let old = p.hls_id.take();
        if p.direct {
            p.t = at;
            let url = net::get().url(&format!("/api/play/direct?f={}", p.file));
            let spec = spec(p, url, false, 0.0, at);
            p.load = Some(spec);
        }
        (p.file.clone(), p.quality.clone(), p.audio, old, p.sub)
    };
    if let Some(id) = old {
        let _ = net::get().post("/api/hls/stop", json!({ "s": id }));
    }
    follow_subs(run, at, sub);
    if quality == "copy" {
        return;
    }
    let started = net::get().get_json(&format!("/api/hls/start?f={file}&a={audio}&t={at:.3}&h={quality}"));
    match started {
        Ok(v) => {
            let id = v["id"].as_str().unwrap_or_default().to_string();
            let url = net::get().url(v["url"].as_str().unwrap_or_default());
            let mut taken = false;
            on_run(run, |p| {
                // Un autre saut est passé entre-temps : ce flux ne sert plus.
                if (p.offset - at).abs() > 0.01 || p.direct {
                    return;
                }
                p.hls_id = Some(id.clone());
                let spec = spec(p, url.clone(), true, at, 0.0);
                p.load = Some(spec);
                taken = true;
            });
            if !taken {
                let _ = net::get().post("/api/hls/stop", json!({ "s": id }));
            }
        }
        Err(e) => on_run(run, |p| {
            p.busy.clear();
            p.error = e.to_string();
        }),
    }
}

/// Lit les sous-titres texte du serveur au fil de l'eau, à partir de la position.
fn follow_subs(run: u64, at: f64, sub: i64) {
    let mut reader: Option<(String, Cues, Arc<AtomicBool>)> = None;
    on_run(run, |p| {
        p.cue_stop.store(true, Ordering::Relaxed);
        p.cue_stop = Arc::new(AtomicBool::new(false));
        p.cues = Cues::default();
        p.cue_from = at;
        let text = p.info["subs"].as_array().is_some_and(|a| a.iter().any(|x| x["i"].as_i64() == Some(sub) && x["text"].as_bool() != Some(false)));
        if text {
            let url = net::get().url(&format!("/api/play/sub?f={}&i={sub}&t={at:.3}", p.file));
            reader = Some((url, p.cues.clone(), p.cue_stop.clone()));
        }
    });
    let Some((url, cues, stop)) = reader else { return };
    std::thread::spawn(move || read_vtt(&url, cues, stop));
}

fn stamp(s: &str) -> Option<f64> {
    let mut total = 0.0;
    for part in s.trim().split(':') {
        total = total * 60.0 + part.replace(',', ".").parse::<f64>().ok()?;
    }
    Some(total)
}

fn read_vtt(url: &str, cues: Cues, stop: Arc<AtomicBool>) {
    let agent: ureq::Agent = ureq::Agent::config_builder().max_redirects(0).user_agent(net::AGENT).build().into();
    let cookie = net::get().cookie();
    let mut req = agent.get(url);
    if !cookie.is_empty() {
        req = req.header("Cookie", &format!("vs={cookie}"));
    }
    let Ok(res) = req.call() else { return };
    parse_vtt(BufReader::new(res.into_body().into_reader()), &cues, &stop);
}

fn parse_vtt(source: impl BufRead, cues: &Cues, stop: &AtomicBool) {
    let mut current: Option<(f64, f64, String)> = None;
    for line in source.lines() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(line) = line else { break };
        if let Some((from, to)) = line.split_once(" --> ") {
            if let (Some(a), Some(b)) = (stamp(from), stamp(to.split_whitespace().next().unwrap_or(""))) {
                current = Some((a, b, String::new()));
            }
        } else if line.trim().is_empty() {
            if let Some(cue) = current.take() {
                cues.lock().unwrap().push(cue);
            }
        } else if let Some(cue) = current.as_mut() {
            // Les balises de mise en forme (<i>, {\an8}) sont retirées.
            let mut clean = String::new();
            let mut inside = false;
            for c in line.chars() {
                match c {
                    '<' | '{' => inside = true,
                    '>' | '}' => inside = false,
                    c if !inside => clean.push(c),
                    _ => {}
                }
            }
            if !cue.2.is_empty() {
                cue.2.push('\n');
            }
            cue.2.push_str(&clean.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " "));
        }
    }
    if let Some(cue) = current.take() {
        cues.lock().unwrap().push(cue);
    }
}

impl Player {
    fn take_offline(&mut self, e: offline::Entry) {
        self.run = next_run();
        self.offline = Some(e.id.clone());
        self.title = e.item.title.clone();
        self.subtitle = e.label.clone();
        self.overview = e.item.overview.clone();
        self.meta = [e.item.year.clone(), e.q_label.clone(), "Sur ce téléphone".to_string()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("  ·  ");
        self.season = e.season;
        self.episode = e.episode;
        self.file = e.file.clone();
        self.direct = true;
        self.quality = "copy".into();
        self.ended = false;
        self.ready = false;
        self.saved_at = None;
        self.d = 0.0;
        self.error.clear();
        self.busy = "Chargement…".into();
        let cues = std::fs::read(offline::path(&e.id, "vtt")).unwrap_or_default();
        self.cues = Cues::default();
        parse_vtt(std::io::Cursor::new(&cues), &self.cues, &self.cue_stop);
        let subs = if cues.is_empty() { json!([]) } else { json!([{ "i": 0, "lang": "fre", "text": true }]) };
        // La même piste que d'habitude, parmi celles du fichier gardé.
        let lang = self.me.pref("audio").to_string();
        let rank = offline::preferred(&e.audio, &lang).and_then(|t| e.audio.iter().position(|x| x == t)).unwrap_or(0);
        self.audio = e.audio.get(rank).and_then(|t| t["i"].as_u64()).unwrap_or(0) as _;
        self.info = json!({ "duration": e.duration, "audio": e.audio, "subs": subs });
        self.sub = if !cues.is_empty() && self.me.pref("sub") == "fre" { 0 } else { -1 };
        let at = if e.duration > 0.0 && e.position > e.duration * 0.95 { 0.0 } else { e.position };
        self.t = at;
        self.offset = 0.0;
        self.item = e.item.clone();
        let url = format!("file://{}", offline::path(&e.id, "mp4").display());
        self.load = Some(spec(self, url, false, 0.0, at));
    }

    fn position(&self) -> f64 {
        self.offset + self.t
    }

    fn duration(&self) -> f64 {
        // Hors ligne, le fichier lui-même fait foi : la durée gardée avec une saison est celle du premier épisode.
        if self.offline.is_some() && self.d > 0.0 {
            return self.d;
        }
        let known = self.info["duration"].as_f64().unwrap_or(0.0);
        if known > 0.0 { known } else { self.d + self.offset }
    }

    fn say(&mut self, text: impl Into<String>, seconds: u64) {
        self.notice = text.into();
        self.notice_until = Some(Instant::now() + Duration::from_secs(seconds));
    }

    fn command(&mut self, c: Value) {
        self.commands.push(c);
    }

    fn set_rate(&mut self, rate: f64) {
        if (self.rate - rate).abs() > 0.001 {
            self.rate = rate;
            self.command(json!({ "c": "rate", "v": rate }));
        }
    }

    /// L'épisode d'après, s'il est dans la bibliothèque.
    fn following(&self) -> Option<(String, u32, u32)> {
        if let Some(id) = &self.offline {
            let next = offline::following(id)?;
            return Some((next.id, next.season?, next.episode?));
        }
        let (s, e) = (self.season?, self.episode?);
        let prefer = self.me.pref("quality");
        let exists = |se: u32, ep: u32| self.entry.pick(Some(se), Some(ep), if prefer == "auto" { "" } else { &prefer }).filter(|f| f.season == Some(se));
        if let Some(f) = exists(s, e + 1) {
            return Some((f.file.clone(), s, e + 1));
        }
        exists(s + 1, 1).map(|f| (f.file.clone(), s + 1, 1))
    }

    fn skip_now(&self) -> Option<(&'static str, f64)> {
        let t = self.position();
        let found = self.info["skips"].as_array()?.iter().find(|x| t >= x["start"].as_f64().unwrap_or(0.0) - 0.5 && t < x["end"].as_f64().unwrap_or(0.0) - 1.5)?;
        let label = match found["kind"].as_str()? {
            "intro" => "Passer l’intro",
            "recap" => "Passer le récap",
            _ => "Passer le générique",
        };
        Some((label, found["end"].as_f64()?))
    }

    /// Vrai pendant le générique de fin (ou les quarante dernières secondes).
    fn near_end(&self) -> bool {
        let (t, d) = (self.position(), self.duration());
        let credits = self.info["skips"].as_array().is_some_and(|a| {
            a.iter().any(|x| x["kind"] == "credits" && x["start"].as_f64().is_some_and(|s| s > d * 0.7 && t >= s))
        });
        d > 120.0 && (credits || t > d - 40.0)
    }

    /// Ce qu'il faut enregistrer, avec les mêmes règles que le site.
    fn progress(&self) -> Option<Value> {
        if self.live.is_some() || !self.ready && !self.ended {
            return None;
        }
        let (t, d) = (self.position(), self.duration());
        if d <= 0.0 || (t < 30.0 && !self.ended) {
            return None;
        }
        if t > d * 0.95 || self.ended {
            return Some(match self.following() {
                Some((file, s, e)) => json!({ "item": self.item, "t": 0, "d": d.round(), "file": file, "season": s, "episode": e }),
                None => json!({ "item": self.item, "remove": true }),
            });
        }
        Some(json!({ "item": self.item, "t": t.round(), "d": d.round(), "file": self.file, "season": self.season, "episode": self.episode }))
    }

    fn save(&mut self) {
        self.saved_at = Some(Instant::now());
        if let Some(id) = &self.offline
            && (self.ready || self.ended)
        {
            offline::remember(id, if self.ended { self.duration() } else { self.position() }, self.duration());
        }
        if let Some(body) = self.sendable() {
            let id = self.offline.clone();
            std::thread::spawn(move || {
                if net::get().post("/api/data/progress", body).is_ok()
                    && let Some(id) = id
                {
                    offline::synced(&id);
                }
            });
        }
    }

    /// Hors ligne, le « suivant » est un autre fichier du téléphone : le compte reçoit seulement la position.
    fn sendable(&self) -> Option<Value> {
        let mut body = self.progress()?;
        if let Some(id) = &self.offline
            && body["t"] == 0
            && let Some(next) = offline::following(id)
        {
            body["file"] = json!(next.file);
        }
        // Sans profil ouvert, on ne saurait pas à qui l'attribuer : ce sera fait à l'ouverture du profil.
        (self.offline.is_none() || !self.me.id.is_empty()).then_some(body)
    }

    /// Saut à une position absolue.
    fn seek_to(&mut self, target: f64) {
        if self.live.is_some() || self.info.is_null() {
            return;
        }
        let target = target.clamp(0.0, (self.duration() - 1.0).max(0.0));
        self.seeked_at = Some(Instant::now());
        self.ended = false;
        if self.direct {
            self.command(json!({ "c": "seek", "t": target }));
            self.t = target;
        } else {
            let local = target - self.offset;
            // En HLS, ce qui est déjà fabriqué se rejoint sans rien relancer.
            if local >= 0.0 && local < self.hls_end - 2.0 {
                self.command(json!({ "c": "seek", "t": local }));
                self.t = local;
            } else {
                let run = self.run;
                self.offset = target;
                self.t = 0.0;
                std::thread::spawn(move || load(run, target));
                return;
            }
        }
        let (run, sub, from) = (self.run, self.sub, self.cue_from);
        let last = self.cues.lock().unwrap().last().map(|c| c.0).unwrap_or(from);
        if self.offline.is_none() && sub >= 0 && (target < from - 1.0 || target > last + 60.0) {
            std::thread::spawn(move || follow_subs(run, target, sub));
        }
    }

    fn switch_episode(&mut self, file: String, season: Option<u32>, episode: Option<u32>) {
        self.run = next_run();
        self.file = file;
        self.season = season;
        self.episode = episode;
        self.resume = 0.0;
        self.ended = false;
        self.ready = false;
        self.want = true;
        self.t = 0.0;
        self.offset = 0.0;
        self.info = Value::Null;
        self.saved_at = None;
        self.busy = "Chargement…".into();
        self.command(json!({ "c": "stop" }));
        self.cue_stop.store(true, Ordering::Relaxed);
        self.cues = Cues::default();
        let run = self.run;
        let old = self.hls_id.take();
        std::thread::spawn(move || {
            if let Some(id) = old {
                let _ = net::get().post("/api/hls/stop", json!({ "s": id }));
            }
            prepare(run);
        });
    }

    fn next_episode(&mut self) {
        let Some((file, season, episode)) = self.following() else { return };
        self.save();
        if self.offline.is_some() {
            if let Some(next) = offline::entry(&file) {
                // Le nouveau fichier remplace l'ancien : un « stop » passerait après et le couperait.
                self.take_offline(next);
            }
            return;
        }
        if self.party {
            // Le salon prévient tout le monde, nous compris.
            let path = format!("/lecture/{}/S{season:02}E{episode:02}", self.item.key());
            party::act("path", json!({ "path": path, "file": file, "item": {
                "type": self.item.kind, "id": self.item.id, "title": self.item.title, "poster": self.item.poster,
                "backdrop": self.item.backdrop, "season": season, "episode": episode } }));
        } else {
            self.switch_episode(file, Some(season), Some(episode));
        }
    }

    /// La synchronisation avec le salon, à chaque battement.
    fn follow_room(&mut self) -> String {
        party::revive_if_silent();
        let guard = party::ROOM.lock().unwrap();
        let Some(r) = guard.as_ref() else { return String::new() };
        if let Some((n, text)) = &r.news
            && *n != self.news_seen
        {
            self.news_seen = *n;
            let text = text.clone();
            self.say(text, 5);
        }
        let watchers = r.members.len();
        let badge = format!("Salon {} · {watchers}", r.code);
        if r.path_version != self.path_version {
            let first = self.path_version == 0;
            self.path_version = r.path_version;
            if !first && !r.file.is_empty() && r.file != self.file {
                let (file, season, episode) = (r.file.clone(), r.item["season"].as_u64().map(|x| x as u32), r.item["episode"].as_u64().map(|x| x as u32));
                drop(guard);
                self.switch_episode(file, season, episode);
                return badge;
            }
        }
        let server_now = r.server_now();
        let countdown = if r.live && server_now < r.start_at { Some(((r.start_at - server_now) / 1000.0).ceil() as u64) } else { None };
        // Pendant le chargement aussi, on voit le décompte.
        if let Some(n) = countdown {
            self.say(format!("La séance commence dans {n}"), 1);
        }
        if self.info.is_null() || !self.ready {
            return badge;
        }
        let expected = r.expected();
        let should = r.should_play();
        // Si c'est nous qu'on attend, la roue de chargement le dit déjà.
        let own = r.members.iter().find(|m| m["cid"].as_str() == Some(&r.cid)).and_then(|m| m["name"].as_str()).unwrap_or_default().to_string();
        // Son propre nom ne compte que si c'est bien cet appareil qui charge (le même profil peut être sur deux écrans).
        let mut waiting: Vec<String> = r.state.waiting.clone();
        if self.told_buffering
            && let Some(at) = waiting.iter().position(|n| *n == own)
        {
            waiting.remove(at);
        }
        let live = r.live;
        drop(guard);

        if !live {
            if self.playing {
                self.command(json!({ "c": "pause" }));
            }
            self.say("En attente du lancement par l’hôte", 2);
            return badge;
        }
        self.hold = countdown.is_none() && !waiting.is_empty();
        if self.hold {
            self.say(format!("On attend {}…", waiting.join(", ")), 2);
        }
        if self.playing != should {
            self.command(json!({ "c": if should { "play" } else { "pause" } }));
            self.want = should;
        }
        let drift = self.position() - expected;
        let recently = self.seeked_at.is_some_and(|at| at.elapsed() < Duration::from_millis(2500));
        if drift.abs() > 1.5 && !recently {
            self.seek_to(expected);
            self.set_rate(1.0);
        } else if should && !self.buffering && drift.abs() > 0.35 && !recently {
            self.set_rate(if drift > 0.0 { 0.95 } else { 1.05 });
        } else if drift.abs() < 0.12 || !should {
            self.set_rate(1.0);
        }
        badge
    }

    /// Prévient le salon quand on charge depuis plus d'une seconde.
    fn report_buffering(&mut self) {
        if !self.party {
            return;
        }
        // Après un rebranchement, le serveur ne sait plus qu'on charge : on le lui redira.
        if let Some(hellos) = party::ROOM.lock().unwrap().as_ref().map(|r| r.hellos)
            && hellos != self.hellos_seen
        {
            self.hellos_seen = hellos;
            self.told_buffering = false;
        }
        if self.buffering && self.want && self.ready {
            let since = *self.buffering_since.get_or_insert_with(Instant::now);
            if !self.told_buffering && since.elapsed() > Duration::from_millis(1200) {
                self.told_buffering = true;
                party::act("buffer", json!({ "buffering": true }));
            }
        } else {
            self.buffering_since = None;
            if self.told_buffering && !self.buffering {
                self.told_buffering = false;
                party::act("buffer", json!({ "buffering": false }));
            }
        }
    }

    /// Une action de la personne : dans un salon, elle vaut pour tout le monde.
    fn user(&mut self, playing: Option<bool>, seek: Option<f64>) {
        if self.party {
            let (allowed, state_playing) = {
                let guard = party::ROOM.lock().unwrap();
                match guard.as_ref() {
                    Some(r) => (r.can_control(), r.state.playing),
                    None => (true, self.playing),
                }
            };
            if !allowed {
                self.say("Seul l’hôte contrôle la lecture", 3);
                return;
            }
            let at = seek.unwrap_or_else(|| self.position());
            party::set_state(playing.unwrap_or(state_playing), at.clamp(0.0, self.duration().max(0.0)));
        }
        if let Some(t) = seek {
            self.seek_to(t);
        }
        if let Some(on) = playing {
            self.want = on;
            self.playing = on;
            self.command(json!({ "c": if on { "play" } else { "pause" } }));
            if !on {
                self.save();
            }
        }
    }

    fn panel(&self, name: &str) -> Value {
        let row = |id: String, label: String, on: bool, hint: &str| json!({ "id": id, "label": label, "on": on, "hint": hint });
        let language = |v: &Value| {
            let code = v["lang"].as_str().unwrap_or("");
            let name = match code {
                "fre" | "fra" => "Français",
                "eng" => "Anglais",
                "jpn" => "Japonais",
                "spa" => "Espagnol",
                "ger" | "deu" => "Allemand",
                "ita" => "Italien",
                "kor" => "Coréen",
                "" => "Inconnue",
                other => other,
            };
            // Un titre de piste qui ne fait que redire la langue n'apporte rien.
            let echo = ["english", "french", "français", "francais", "japanese", "spanish", "german", "italian", "korean"];
            match v["title"].as_str().filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case(name) && !echo.contains(&t.to_lowercase().as_str())) {
                Some(t) => format!("{name} · {t}"),
                None => name.to_string(),
            }
        };
        let mut sections = Vec::new();
        if name == "tracks" {
            let audio: Vec<Value> = self.info["audio"]
                .as_array()
                .map(|a| a.iter().map(|x| {
                    let i = x["i"].as_u64().unwrap_or(0);
                    let channels = x["channels"].as_u64().unwrap_or(2);
                    let hint = if channels > 2 { format!("{} canaux", channels) } else { String::new() };
                    row(format!("audio:{i}"), language(x), i as usize == self.audio, &hint)
                }).collect())
                .unwrap_or_default();
            if !audio.is_empty() {
                sections.push(json!({ "name": "Audio", "rows": audio }));
            }
            let mut subs = vec![row("sub:-1".into(), "Aucun".into(), self.sub < 0, "")];
            for x in self.info["subs"].as_array().map(Vec::as_slice).unwrap_or_default() {
                let i = x["i"].as_i64().unwrap_or(0);
                let image = x["text"].as_bool() == Some(false);
                if image && !self.direct {
                    continue;
                }
                let hint = if x["forced"].as_bool() == Some(true) { "forcés" } else { "" };
                subs.push(row(format!("sub:{i}"), language(x), self.sub == i, hint));
            }
            sections.push(json!({ "name": "Sous-titres", "rows": subs }));
        } else {
            let height = self.info["video"]["height"].as_u64().unwrap_or(1080);
            let max = self.info["transcodeMax"].as_u64().unwrap_or(1080);
            let bitrate = self.info["bitrate"].as_f64().unwrap_or(0.0);
            let source = if height >= 1500 { "4K".to_string() } else { format!("{height}p") };
            let mut rows = vec![row("quality:copy".into(), "Originale".into(), self.quality == "copy", &format!("{source} · {} Mbit/s", format!("{bitrate:.1}").replace('.', ",")))];
            for q in [1080u64, 720, 480] {
                if q <= max && q <= height {
                    let hint = if q == 480 { "pour la 4G" } else { "convertie par le serveur" };
                    rows.push(row(format!("quality:{q}"), format!("{q}p"), self.quality == q.to_string(), hint));
                }
            }
            sections.push(json!({ "name": "Qualité", "rows": rows }));
        }
        json!({ "name": name, "sections": sections })
    }

    fn pick(&mut self, id: &str) {
        let Some((kind, value)) = id.split_once(':') else { return };
        let at = self.position();
        let run = self.run;
        match kind {
            "audio" => {
                self.audio = value.parse().unwrap_or(0);
                if self.direct {
                    let lang = self.info["audio"].as_array().and_then(|a| a.iter().find(|x| x["i"].as_u64() == Some(self.audio as u64))).and_then(|x| x["lang"].as_str()).unwrap_or("").to_string();
                    self.command(json!({ "c": "audio", "i": self.audio, "lang": lang }));
                } else {
                    std::thread::spawn(move || load(run, at));
                }
            }
            "sub" => {
                self.sub = value.parse().unwrap_or(-1);
                let rank = if self.direct { image_rank(self, self.sub) } else { -1 };
                self.command(json!({ "c": "imageSub", "i": rank }));
                let sub = self.sub;
                if self.offline.is_none() {
                    std::thread::spawn(move || follow_subs(run, at, sub));
                }
            }
            "quality" => {
                if self.quality != value {
                    self.quality = value.to_string();
                    if self.quality != "copy" && image_rank(self, self.sub) >= 0 {
                        self.sub = -1;
                        self.say("Sous-titres image : en qualité Originale seulement", 4);
                    }
                    self.command(json!({ "c": "stop" }));
                    std::thread::spawn(move || load(run, at));
                }
            }
            _ => {}
        }
    }

    fn failed(&mut self, kind: &str) {
        if self.offline.is_some() {
            self.busy.clear();
            self.error = "Ce téléphone n’arrive pas à lire ce fichier. Supprime-le et garde-le en 720p.".into();
            return;
        }
        if self.live.is_some() {
            if self.retries < 3 {
                self.retries += 1;
                let id = self.live.clone().unwrap_or_default();
                let url = net::get().url(&format!("/api/tv/stream?c={}&n={}", net::enc(&id), party::now_ms() as u64));
                self.load = Some(spec(self, url, false, 0.0, 0.0));
                self.busy = "Reconnexion à la chaîne…".into();
            } else {
                self.busy.clear();
                self.error = "Cette chaîne ne répond pas pour l’instant.".into();
            }
            return;
        }
        let at = self.position();
        let max = self.info["transcodeMax"].as_u64().unwrap_or(720);
        if kind == "video" && self.quality == "copy" {
            self.quality = max.min(720).to_string();
            self.say("Image illisible sur ce téléphone : conversion par le serveur", 4);
        } else if kind == "audio" && self.quality == "copy" {
            self.quality = max.min(1080).to_string();
            self.say("Son illisible sur ce téléphone : converti par le serveur", 4);
        } else if self.retries >= 2 {
            self.busy.clear();
            self.error = "La lecture a échoué. Vérifie ta connexion, ou choisis une autre qualité.".into();
            return;
        }
        self.retries += 1;
        let run = self.run;
        self.busy = "Nouvel essai…".into();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(900));
            load(run, at);
        });
    }

    fn view(&mut self, badge: String) -> Value {
        if self.notice_until.is_some_and(|t| t < Instant::now()) {
            self.notice.clear();
            self.notice_until = None;
        }
        let t = self.position();
        let d = self.duration();
        let cue = if self.sub >= 0 {
            let at = t;
            self.cues.lock().unwrap().iter().filter(|c| c.0 <= at && at < c.1).map(|c| c.2.clone()).collect::<Vec<_>>().join("\n")
        } else {
            String::new()
        };
        let next = if self.following().is_some() && (self.near_end() || self.ended) { "Épisode suivant" } else { "" };
        let skip = if next.is_empty() { self.skip_now().map(|s| s.0).unwrap_or("") } else { "" };
        json!({
            "position": t,
            "duration": d,
            "left": if d > 0.0 { format!("-{}", clock(d - t)) } else { String::new() },
            "now": clock(t),
            "playing": self.want,
            "busy": self.busy,
            "error": self.error,
            "notice": self.notice,
            "party": badge,
            "cue": cue,
            "skip": skip,
            "next": next,
            "more": self.following().is_some(),
            "live": self.live.is_some(),
            "offline": self.offline.is_some(),
            "hold": self.hold,
            "subtitle": self.subtitle,
        })
    }

    fn answer(&mut self) -> Value {
        let badge = if self.party { self.follow_room() } else { String::new() };
        let view = self.view(badge);
        let mut out = json!({ "view": view });
        if let Some(load) = self.load.take() {
            self.offset = load["offset"].as_f64().unwrap_or(0.0);
            self.t = load["start"].as_f64().unwrap_or(0.0);
            out["load"] = load;
        }
        if !self.commands.is_empty() {
            out["commands"] = Value::Array(std::mem::take(&mut self.commands));
        }
        out
    }
}

/// Tout ce que dit l'écran du lecteur passe par ici (fil d'interface d'Android).
pub fn event(input: &str) -> String {
    let v: Value = serde_json::from_str(input).unwrap_or(Value::Null);
    let mut guard = PLAYER.lock().unwrap();
    let Some(p) = guard.as_mut() else { return json!({ "close": true }).to_string() };
    match v["e"].as_str().unwrap_or("") {
        "tick" => {
            p.playing = v["playing"].as_bool().unwrap_or(false);
            p.buffering = v["buffering"].as_bool().unwrap_or(false);
            let loaded = v["loaded"].as_bool().unwrap_or(false);
            if loaded && p.load.is_none() {
                p.t = v["t"].as_f64().unwrap_or(0.0);
                p.d = v["d"].as_f64().unwrap_or(0.0);
                p.hls_end = if p.direct { 0.0 } else { v["d"].as_f64().unwrap_or(0.0) };
                if v["ready"].as_bool() == Some(true) {
                    if !p.ready {
                        p.ready = true;
                        p.saved_at = Some(Instant::now());
                    }
                    p.busy.clear();
                    p.error.clear();
                    if p.playing && !p.buffering {
                        p.retries = 0;
                    }
                }
            }
            if v["ended"].as_bool() == Some(true) && !p.ended && p.ready && p.live.is_none() {
                p.ended = true;
                // Un flux converti « fini » avant la vraie fin : on reprend.
                if p.offline.is_none() && p.duration() - p.position() > 15.0 {
                    p.ended = false;
                    let (run, at) = (p.run, p.position());
                    std::thread::spawn(move || load(run, at));
                } else {
                    p.save();
                    if p.following().is_some() && p.me.flag("autoNext", true) {
                        p.next_episode();
                    }
                }
            }
            p.report_buffering();
            if p.playing && p.saved_at.is_some_and(|at| at.elapsed() > Duration::from_secs(10)) {
                p.save();
            }
            p.was_playing = p.playing;
        }
        "toggle" => {
            let on = !p.want;
            if on && p.ended {
                p.user(Some(true), Some(0.0));
            } else {
                p.user(Some(on), None);
            }
        }
        "seek" => {
            if let Some(t) = v["v"].as_f64() {
                p.user(None, Some(t));
            }
        }
        "jump" => {
            let target = p.position() + v["v"].as_f64().unwrap_or(0.0);
            p.user(None, Some(target.max(0.0)));
        }
        "skip" => {
            if let Some((_, end)) = p.skip_now() {
                p.user(None, Some(end));
            }
        }
        "next" => p.next_episode(),
        "pick" => p.pick(v["id"].as_str().unwrap_or("")),
        "panel" => {
            let panel = p.panel(v["name"].as_str().unwrap_or("tracks"));
            let mut out = p.answer();
            out["panel"] = panel;
            return out.to_string();
        }
        "chat" => {
            let text = v["v"].as_str().unwrap_or("").trim().to_string();
            if !text.is_empty() {
                party::act("say", json!({ "text": text }));
                p.say(format!("Toi : {text}"), 4);
            }
        }
        "react" => {
            let emoji = v["v"].as_str().unwrap_or("").to_string();
            party::act("react", json!({ "emoji": emoji }));
        }
        "background" => {
            p.save();
            // Lecture directe ou gardée : ExoPlayer s'est mis en pause, le bouton doit le dire.
            if p.live.is_none() && !p.party {
                p.want = false;
            }
        }
        "foreground" => {
            // Un flux converti ne survit pas à une longue absence : on le redemande.
            if !p.direct && p.live.is_none() && p.hls_id.is_some() {
                p.want = false;
                let (run, at) = (p.run, p.position());
                std::thread::spawn(move || load(run, at));
            } else if p.live.is_some() {
                p.retries = 0;
                p.failed("network");
            }
        }
        "error" => {
            let kind = v["kind"].as_str().unwrap_or("network").to_string();
            p.failed(&kind);
        }
        "close" => {
            drop(guard);
            close();
            return json!({ "close": true }).to_string();
        }
        _ => {}
    }
    p.answer().to_string()
}

/// Fin de la séance : on enregistre, on arrête la conversion, on rafraîchit l'accueil.
pub fn close() {
    let Some(mut p) = PLAYER.lock().unwrap().take() else { return };
    p.cue_stop.store(true, Ordering::Relaxed);
    if p.told_buffering {
        party::act("buffer", json!({ "buffering": false }));
    }
    let kept = p.offline.clone();
    if let Some(id) = &kept
        && p.ready
    {
        offline::remember(id, p.position(), p.duration());
    }
    let body = p.sendable();
    let hls = p.hls_id.take();
    std::thread::spawn(move || {
        if let Some(body) = body
            && net::get().post("/api/data/progress", body).is_ok()
            && let Some(id) = &kept
        {
            offline::synced(id);
        }
        if let Some(id) = hls {
            let _ = net::get().post("/api/hls/stop", json!({ "s": id }));
        }
        app::post(|app| {
            offline::paint(app);
            if !app.s.borrow().me.id.is_empty() && matches!(app.ui().get_screen().as_str(), "main" | "title") {
                home::refresh_data(app);
            }
        });
    });
}
