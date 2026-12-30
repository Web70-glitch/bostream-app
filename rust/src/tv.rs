//! La télé en direct : la chaîne à l'affiche, ce qui passe, la soirée et le programme de chaque chaîne.

use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone, Timelike};
use serde_json::Value;
use slint::Model;

use crate::app::{self, App, model, strings};
use crate::net::{self, Error};
use crate::{Channel, Feature, Prog, Show, img, player};

/// Le programme ne donne pas de famille de chaîne : la TNT change peu, on la range ici (comme le site).
const CATS: [(&str, &[i64]); 7] = [
    ("Toutes", &[]),
    ("Généralistes", &[1, 2, 3, 5, 6, 7]),
    ("Info", &[8, 13, 14, 15, 16]),
    ("Divertissement", &[9, 10, 11, 17, 18, 19, 20, 22]),
    ("Découverte", &[5, 7, 23, 24]),
    ("Jeunesse", &[4, 12]),
    ("Sport", &[21]),
];

#[derive(Default)]
pub struct State {
    pub channels: Vec<Value>,
    fetched: Option<Instant>,
    loading: bool,
    ticking: bool,
    /// La famille choisie, par son rang dans les pastilles affichées.
    cat: usize,
    /// 0 : en ce moment, 1 : ce soir.
    mode: usize,
    featured: String,
}

#[derive(Clone, Default)]
struct Programme {
    start: f64,
    stop: f64,
    title: String,
    sub: String,
    kind: String,
    text: String,
    image: String,
}

fn now_ms() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64
}

fn clock(ms: f64) -> String {
    match Local.timestamp_millis_opt(ms as i64).single() {
        Some(t) => t.format("%H h %M").to_string(),
        None => String::new(),
    }
}

fn remain(stop: f64, now: f64) -> String {
    let m = (((stop - now) / 60000.0).ceil() as i64).max(1);
    if m < 60 { format!("encore {m} min") } else { format!("encore {} h {:02}", m / 60, m % 60) }
}

fn ratio(p: &Programme, now: f64) -> f32 {
    (((now - p.start) / (p.stop - p.start).max(1.0)) as f32).clamp(0.0, 1.0)
}

/// « Ce soir » vise 21 h 20 ; passé 22 h 30, c'est déjà la soirée du lendemain.
fn prime() -> (f64, &'static str) {
    let t = Local::now();
    let late = t.hour() * 60 + t.minute() > 22 * 60 + 30;
    let day = if late { t.date_naive().succ_opt().unwrap_or_else(|| t.date_naive()) } else { t.date_naive() };
    let at = day.and_hms_opt(21, 20, 0).and_then(|d| Local.from_local_datetime(&d).earliest()).map(|d| d.timestamp_millis() as f64).unwrap_or_else(now_ms);
    (at, if late { "Demain soir" } else { "Ce soir" })
}

/// Le programme contient parfois des doublons ou des chevauchements.
fn programmes(channel: &Value) -> Vec<Programme> {
    let text = |p: &Value, k: &str| p[k].as_str().unwrap_or_default().trim().to_string();
    let mut all: Vec<Programme> = channel["programmes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| Programme {
                    start: p["start"].as_f64().unwrap_or(0.0),
                    stop: p["stop"].as_f64().unwrap_or(0.0),
                    title: text(p, "title"),
                    sub: text(p, "sub"),
                    kind: text(p, "kind"),
                    text: text(p, "text"),
                    image: text(p, "image"),
                })
                .collect()
        })
        .unwrap_or_default();
    all.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut end = 0.0;
    let mut out = Vec::with_capacity(all.len());
    for mut p in all {
        if p.stop <= p.start || p.stop <= end {
            continue;
        }
        p.start = p.start.max(end);
        end = p.stop;
        out.push(p);
    }
    out
}

fn current(list: &[Programme], at: f64) -> Option<usize> {
    list.iter().position(|p| p.start <= at && at < p.stop)
}

fn after(list: &[Programme], at: f64) -> Option<usize> {
    list.iter().position(|p| p.start >= at)
}

struct Station {
    id: String,
    num: i64,
    name: String,
    logo: String,
    spare: String,
    live: bool,
    list: Vec<Programme>,
}

fn station(v: &Value) -> Station {
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Station {
        id: text("id"),
        num: v["num"].as_i64().unwrap_or(0),
        name: text("name"),
        logo: text("logo"),
        spare: text("alt"),
        live: v["live"].as_bool().unwrap_or(false),
        list: programmes(v),
    }
}

pub fn shown(app: &Rc<App>) {
    if app.s.borrow().me.kid {
        // La télé n'est pas pour un profil enfant : on ne la demande même pas.
        let ui = app.ui();
        ui.set_tv_loading(false);
        ui.set_tv_error("Réservée aux profils adultes.".into());
        return;
    }
    let stale = {
        let s = app.s.borrow();
        !s.tv.loading && s.tv.fetched.is_none_or(|t| t.elapsed() > Duration::from_secs(600))
    };
    if stale {
        load(app);
    } else {
        paint(app);
    }
    tick(app);
}

/// Toutes les trente secondes tant que la télé est à l'écran : les barres avancent.
fn tick(app: &Rc<App>) {
    if app.s.borrow().tv.ticking {
        return;
    }
    app.s.borrow_mut().tv.ticking = true;
    slint::Timer::single_shot(Duration::from_secs(30), || {
        app::with(|app| {
            app.s.borrow_mut().tv.ticking = false;
            if app.ui().get_tab() == 3 && app.ui().get_screen() == "main" {
                shown(app);
            }
        });
    });
}

fn load(app: &Rc<App>) {
    app.s.borrow_mut().tv.loading = true;
    let ui = app.ui();
    ui.set_tv_error(Default::default());
    ui.set_tv_loading(app.s.borrow().tv.channels.is_empty());
    let profile = app.s.borrow().me.id.clone();
    app::bg(
        || net::get().get_json("/api/tv"),
        move |app, out| {
            if app.s.borrow().me.id != profile {
                return;
            }
            app.s.borrow_mut().tv.loading = false;
            app.ui().set_tv_loading(false);
            match out {
                Ok(v) => {
                    {
                        let mut s = app.s.borrow_mut();
                        s.tv.channels = v.as_array().cloned().unwrap_or_default();
                        s.tv.fetched = Some(Instant::now());
                    }
                    paint(app);
                }
                Err(Error::Auth) => app.show_login("Ta session a expiré, reconnecte-toi."),
                Err(e) => app.ui().set_tv_error(strings(e.to_string())),
            }
        },
    );
}

/// Les familles qui ont au moins une chaîne, avec les numéros qu'elles gardent.
fn families(stations: &[Station]) -> Vec<(&'static str, &'static [i64])> {
    CATS.iter().filter(|(_, nums)| nums.is_empty() || stations.iter().any(|s| nums.contains(&s.num))).map(|&(name, nums)| (name, nums)).collect()
}

fn paint(app: &Rc<App>) {
    let now = now_ms();
    let stations: Vec<Station> = app.s.borrow().tv.channels.iter().map(station).collect();
    let families = families(&stations);
    let (cat, mode, featured) = {
        let s = app.s.borrow();
        (s.tv.cat.min(families.len().saturating_sub(1)), s.tv.mode, s.tv.featured.clone())
    };
    let nums = families.get(cat).map(|f| f.1).unwrap_or(&[]);
    let visible: Vec<&Station> = stations.iter().filter(|s| nums.is_empty() || nums.contains(&s.num)).collect();
    let feature = visible.iter().find(|s| s.id == featured).or_else(|| visible.iter().find(|s| s.live)).or_else(|| visible.first()).copied();
    let (soir, soir_label) = prime();

    let ui = app.ui();
    if ui.get_tv_cats().row_count() != families.len() {
        ui.set_tv_cats(model(families.iter().map(|f| strings(f.0)).collect()));
    }
    ui.set_tv_cat(cat as i32);
    ui.set_tv_mode(mode as i32);
    ui.set_tv_soir(soir_label.into());

    let rows: Vec<Channel> = visible
        .iter()
        .map(|s| {
            let on = current(&s.list, now);
            let next = match on {
                Some(i) => s.list.get(i + 1),
                None => after(&s.list, now).map(|i| &s.list[i]),
            };
            Channel {
                id: strings(&s.id),
                num: s.num as i32,
                name: strings(&s.name),
                logo: Default::default(),
                has_logo: false,
                now: strings(on.map(|i| s.list[i].title.clone()).unwrap_or_else(|| "En direct".into())),
                next: strings(next.map(|p| format!("Ensuite à {} · {}", clock(p.start), p.title)).unwrap_or_default()),
                time: strings(on.map(|i| format!("jusqu’à {}", clock(s.list[i].stop))).unwrap_or_default()),
                progress: on.map(|i| ratio(&s.list[i], now)).unwrap_or(0.0),
                live: s.live,
            }
        })
        .collect();
    ui.set_channels(model(rows));

    // La vignette du haut garde son image tant que la même émission passe.
    let mut picture = String::new();
    match feature {
        Some(s) => {
            let on = current(&s.list, now).or_else(|| after(&s.list, now));
            let p = on.map(|i| s.list[i].clone()).unwrap_or_default();
            let live = current(&s.list, now).is_some();
            let old = ui.get_tv_feature();
            let title = if p.title.is_empty() { format!("{} en direct", s.name) } else { p.title.clone() };
            let same = old.id == s.id.as_str() && old.title == title.as_str();
            let time = if p.start == 0.0 {
                "Programme indisponible".to_string()
            } else {
                let mut t = format!("{} – {}", clock(p.start), clock(p.stop));
                if live {
                    t.push_str(&format!(" · {}", remain(p.stop, now)));
                }
                t
            };
            let text = [p.sub.as_str(), p.text.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(". ");
            let text = if text.is_empty() { p.kind.clone() } else { text };
            ui.set_tv_feature(Feature {
                id: strings(&s.id),
                num: s.num as i32,
                name: strings(&s.name),
                logo: if old.id == s.id.as_str() { old.logo } else { Default::default() },
                has_logo: old.id == s.id.as_str() && old.has_logo,
                image: if same { old.image } else { Default::default() },
                has_image: same && old.has_image,
                title: strings(title),
                time: strings(time),
                text: strings(text),
                progress: if live { ratio(&p, now) } else { 0.0 },
                live: s.live,
            });
            if !same || !old.has_image {
                picture = p.image.clone();
            }
        }
        None => ui.set_tv_feature(Feature::default()),
    }

    // La rangée : ce qui passe maintenant, ou la soirée.
    let shows: Vec<(Show, String)> = visible
        .iter()
        .filter_map(|s| {
            let i = if mode == 0 {
                current(&s.list, now)?
            } else {
                // Une soirée déjà commencée montre la suite : jamais deux fois la même chose.
                let i = current(&s.list, soir)?;
                if s.list[i].start <= now { after(&s.list, s.list[i].stop)? } else { i }
            };
            let p = &s.list[i];
            let time = if mode == 0 { format!("{} · {}", s.name, remain(p.stop, now)) } else { format!("{} · {}", clock(p.start), s.name) };
            Some((
                Show {
                    id: strings(&s.id),
                    channel: strings(&s.name),
                    title: strings(&p.title),
                    time: strings(time),
                    image: Default::default(),
                    has_image: false,
                    logo: Default::default(),
                    has_logo: false,
                    progress: ratio(p, now),
                    live: mode == 0,
                },
                p.image.clone(),
            ))
        })
        .collect();
    ui.set_tv_shows(model(shows.iter().map(|x| x.0.clone()).collect()));

    // Les images en dernier : celles déjà en mémoire reviennent aussitôt, sans clignoter.
    for s in &visible {
        logo(s);
    }
    if !picture.is_empty()
        && let Some(s) = feature
    {
        let id = s.id.clone();
        let title = ui.get_tv_feature().title;
        img::load(picture, 960, move |image| {
            app::with(|app| {
                let mut f = app.ui().get_tv_feature();
                if f.id == id.as_str() && f.title == title {
                    f.image = image;
                    f.has_image = true;
                    app.ui().set_tv_feature(f);
                }
            });
        });
    }
    for (i, (show, url)) in shows.into_iter().enumerate() {
        if url.is_empty() {
            continue;
        }
        img::load(url, 420, move |image| {
            app::with(|app| {
                let list = app.ui().get_tv_shows();
                if let Some(mut x) = list.row_data(i)
                    && x.id == show.id
                    && x.title == show.title
                {
                    x.image = image;
                    x.has_image = true;
                    list.set_row_data(i, x);
                }
            });
        });
    }
}

/// Le logo d'une chaîne, posé partout où elle apparaît.
fn logo(s: &Station) {
    let id = s.id.clone();
    img::load_or(s.logo.clone(), s.spare.clone(), 160, move |image| {
        app::with(|app| {
            let ui = app.ui();
            let list = ui.get_channels();
            for i in 0..list.row_count() {
                if let Some(mut c) = list.row_data(i)
                    && c.id == id.as_str()
                {
                    c.logo = image.clone();
                    c.has_logo = true;
                    list.set_row_data(i, c);
                }
            }
            let shows = ui.get_tv_shows();
            for i in 0..shows.row_count() {
                if let Some(mut c) = shows.row_data(i)
                    && c.id == id.as_str()
                {
                    c.logo = image.clone();
                    c.has_logo = true;
                    shows.set_row_data(i, c);
                }
            }
            let mut f = ui.get_tv_feature();
            if f.id == id.as_str() {
                f.logo = image;
                f.has_logo = true;
                ui.set_tv_feature(f);
            }
        });
    });
}

pub fn pick_cat(app: &Rc<App>, cat: i32) {
    {
        let mut s = app.s.borrow_mut();
        s.tv.cat = cat.max(0) as usize;
        s.tv.featured.clear();
    }
    app.ui().set_tv_nonce(app.ui().get_tv_nonce() + 1);
    paint(app);
}

pub fn pick_mode(app: &Rc<App>, mode: i32) {
    app.s.borrow_mut().tv.mode = mode.clamp(0, 1) as usize;
    paint(app);
}

/// Met une chaîne à l'affiche (et remonte la montrer).
pub fn pick(app: &Rc<App>, id: String) {
    app.s.borrow_mut().tv.featured = id;
    paint(app);
    app.ui().set_tv_nonce(app.ui().get_tv_nonce() + 1);
}

/// Une vignette touchée : en direct on regarde, pour ce soir on ouvre le programme.
pub fn show(app: &Rc<App>, id: String) {
    if app.s.borrow().tv.mode == 0 {
        play(app, id);
    } else {
        guide(app, id);
    }
}

pub fn guide(app: &Rc<App>, id: String) {
    let channel = app.s.borrow().tv.channels.iter().find(|c| c["id"].as_str() == Some(&id)).map(station);
    let Some(channel) = channel else { return };
    let now = now_ms();
    let rows: Vec<Prog> = channel
        .list
        .iter()
        .filter(|p| p.stop > now)
        .take(30)
        .map(|p| {
            let on = p.start <= now;
            let sub = [p.sub.as_str(), p.kind.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
            Prog {
                time: strings(clock(p.start)),
                title: strings(&p.title),
                sub: strings(sub),
                text: strings(&p.text),
                now: on,
                progress: if on { ratio(p, now) } else { 0.0 },
            }
        })
        .collect();
    let ui = app.ui();
    ui.set_tv_guide(model(rows));
    ui.set_tv_sheet_name(strings(format!("{} · programme", channel.name)));
    ui.set_tv_sheet(strings(&channel.id));
}

pub fn close_guide(app: &Rc<App>) {
    app.ui().set_tv_sheet(Default::default());
}

pub fn play(app: &Rc<App>, id: String) {
    let channel = app.s.borrow().tv.channels.iter().find(|c| c["id"].as_str() == Some(&id)).map(station);
    let Some(channel) = channel else { return };
    if !channel.live {
        return app.toast("Pas de flux pour cette chaîne.");
    }
    let now = current(&channel.list, now_ms()).map(|i| channel.list[i].title.clone()).unwrap_or_else(|| "En direct".into());
    player::open_tv(app, id, channel.name, now);
}
