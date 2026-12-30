//! Le chef d'orchestre : il vit sur le fil d'affichage, et envoie le travail lent ailleurs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use serde_json::json;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::model::{Item, LibEntry, Profile, UserData};
use crate::net::{self, Error, Res};
use crate::{AppWindow, Card, Face, Ui, account, editor, home, hub, party, platform, search, title, tmdb, tv, update, offline};

#[derive(Default)]
pub struct Session {
    pub me: Profile,
    pub profiles: Vec<Profile>,
    pub data: UserData,
    pub library: HashMap<String, LibEntry>,
    pub config: platform::Config,
    pub pin: String,
    pub toast_run: u64,
    /// Depuis quand le profil choisi s'avance (l'animation dure au moins un moment).
    pub entering: Option<std::time::Instant>,
    pub enter_run: u64,
    /// L'endroit où on a touché le visage.
    pub touched: (String, f32, f32),
    pub home: home::State,
    pub search: search::State,
    pub title: title::State,
    pub tv: tv::State,
    /// Les titres proposés sur l’écran du salon.
    pub editor: editor::State,
    pub picks: Vec<Item>,
    /// Surveille la liaison avec le salon (party.rs).
    pub party_watch: Rc<slint::Timer>,
    pub hub: hub::State,
}

pub struct App {
    pub window: AppWindow,
    pub s: RefCell<Session>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

impl App {
    pub fn ui(&self) -> Ui<'_> {
        self.window.global::<Ui>()
    }
}

/// Exécute quelque chose avec l'application (fil d'affichage seulement).
pub fn with(f: impl FnOnce(&Rc<App>)) {
    let app = APP.with(|a| a.borrow().clone());
    if let Some(app) = app {
        f(&app);
    }
}

/// Même chose, depuis n'importe quel fil.
pub fn post(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

/// Un travail lent hors de l'écran, puis la suite à l'écran.
pub fn bg<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&Rc<App>, T) + Send + 'static) {
    std::thread::spawn(move || {
        let out = work();
        post(move |app| done(app, out));
    });
}

pub fn strings(s: impl AsRef<str>) -> SharedString {
    s.as_ref().into()
}

pub fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

thread_local! {
    // Les pastilles des affiches (« 4K · DV »), refaites quand la bibliothèque arrive.
    static BADGES: RefCell<HashMap<String, SharedString>> = RefCell::default();
}

/// Sur une affiche, deux pastilles suffisent (comme sur le site).
pub fn index_badges(app: &Rc<App>) {
    let s = app.s.borrow();
    let mut found = HashMap::new();
    if s.me.flag("badges", true) {
        for (key, entry) in &s.library {
            let all = title::badges(&entry.files);
            let short: Vec<&str> = all.iter().filter(|x| *x != "Son 5.1").take(2).map(|x| if x == "Dolby Vision" { "DV" } else { x.as_str() }).collect();
            if !short.is_empty() {
                found.insert(key.clone(), strings(short.join(" · ")));
            }
        }
    }
    BADGES.with(|b| *b.borrow_mut() = found);
}

pub fn card(item: &Item) -> Card {
    Card {
        key: item.key().into(),
        title: strings(&item.title),
        sub: strings(&item.year),
        badge: BADGES.with(|b| b.borrow().get(&item.key()).cloned()).unwrap_or_default(),
        ..Default::default()
    }
}

/// Pose l'affiche d'une carte dès qu'elle arrive ; `pick` retrouve la rangée au moment voulu.
pub fn load_card(url: String, max: u32, key: SharedString, index: usize, pick: impl Fn(&Ui) -> Option<ModelRc<Card>> + Send + 'static) {
    crate::img::load(url, max, move |image| {
        with(|app| {
            let Some(cards) = pick(&app.ui()) else { return };
            if let Some(mut c) = cards.row_data(index)
                && c.key == key
            {
                c.image = image;
                c.has_image = true;
                cards.set_row_data(index, c);
            }
        });
    });
}

impl App {
    pub fn toast(self: &Rc<Self>, message: &str) {
        let run = {
            let mut s = self.s.borrow_mut();
            s.toast_run += 1;
            s.toast_run
        };
        self.ui().set_toast(strings(message));
        let long = Duration::from_millis(2200 + 35 * message.chars().count() as u64);
        slint::Timer::single_shot(long, move || {
            with(|app| {
                if app.s.borrow().toast_run == run {
                    app.ui().set_toast(SharedString::new());
                }
            });
        });
    }

    /// Une erreur du serveur : la session expirée ramène à la connexion.
    pub fn fail(self: &Rc<Self>, error: &Error) {
        match error {
            Error::Auth => self.show_login("Ta session a expiré, reconnecte-toi."),
            e => self.toast(&e.to_string()),
        }
    }

    pub fn show_login(self: &Rc<Self>, message: &str) {
        net::get().forget();
        offline::suspend();
        self.end_entering();
        let ui = self.ui();
        ui.set_server(strings(net::get().base()));
        ui.set_login_error(strings(message));
        ui.set_login_busy(false);
        ui.set_password(SharedString::new());
        editor::close(self);
        ui.set_screen("login".into());
    }

    /// Au démarrage : qui suis-je pour ce serveur ?
    pub fn boot(self: &Rc<Self>) {
        // Premier lancement : aucun serveur n'est connu, on le demande.
        if net::get().base().is_empty() {
            return self.show_login("");
        }
        let ui = self.ui();
        ui.set_screen("boot".into());
        ui.set_offline(false);
        bg(
            || net::get().get_json("/api/me"),
            |app, me| match me {
                Ok(me) => match serde_json::from_value::<Profile>(me["profile"].clone()) {
                    Ok(p) if !p.id.is_empty() => app.enter(p),
                    _ => app.pick_profiles(),
                },
                Err(Error::Auth) => app.show_login(""),
                Err(e) => {
                    let ui = app.ui();
                    ui.set_boot_text(strings(e.to_string()));
                    ui.set_server(strings(net::get().base()));
                    ui.set_offline(true);
                }
            },
        );
    }

    pub fn login(self: &Rc<Self>) {
        let ui = self.ui();
        if ui.get_login_busy() {
            return;
        }
        let email = ui.get_email().trim().to_string();
        let password = ui.get_password().to_string();
        let server = ui.get_server().to_string();
        if !server.trim().is_empty() && net::clean_base(&server) != net::get().base() {
            net::get().set_base(&server);
            tmdb::reset();
        }
        ui.set_server(strings(net::get().base()));
        if net::get().base().is_empty() {
            ui.set_login_error(strings("Indique d'abord l'adresse de ton serveur"));
            return;
        }
        ui.set_login_busy(true);
        ui.set_login_error(SharedString::new());
        bg(
            move || -> Res<()> {
                // Sur le réseau du serveur, on entre sans compte.
                if let Ok(_me) = net::get().get_json("/api/me")
                    && email.is_empty()
                    && password.is_empty()
                {
                    return Ok(());
                }
                if email.is_empty() || password.is_empty() {
                    return Err(Error::Server(400, "Écris ton adresse e-mail et ton mot de passe.".into()));
                }
                net::get().post("/auth/login", json!({ "email": email, "password": password, "remember": true })).map(|_| ())
            },
            |app, out| {
                app.ui().set_login_busy(false);
                match out {
                    Ok(()) => {
                        app.ui().set_password(SharedString::new());
                        app.pick_profiles();
                    }
                    Err(Error::Auth) => app.ui().set_login_error("Adresse ou mot de passe incorrect.".into()),
                    Err(e) => app.ui().set_login_error(strings(e.to_string())),
                }
            },
        );
    }

    pub fn pick_profiles(self: &Rc<Self>) {
        bg(
            || net::get().get_json("/api/profiles"),
            |app, out| match out {
                Ok(v) => {
                    let list: Vec<Profile> = serde_json::from_value(v).unwrap_or_default();
                    app.show_profiles(list);
                }
                Err(e) => {
                    if matches!(e, Error::Auth) {
                        app.show_login("");
                    } else {
                        let ui = app.ui();
                        ui.set_screen("boot".into());
                        ui.set_boot_text(strings(e.to_string()));
                        ui.set_offline(true);
                    }
                }
            },
        );
    }

    fn show_profiles(self: &Rc<Self>, list: Vec<Profile>) {
        self.set_faces(list);
        let ui = self.ui();
        ui.set_pin_for(SharedString::new());
        ui.set_screen("profiles".into());
    }

    /// Les visages du compte (choix du profil, salon).
    fn set_faces(self: &Rc<Self>, list: Vec<Profile>) {
        let tints = [0xf5b942u32, 0x8c99ff, 0xff8f6b, 0xb78cff, 0x7fb8ff, 0xffd27a, 0xe59ac6, 0xa9b4ff];
        let faces: Vec<Face> = list
            .iter()
            .enumerate()
            .map(|(i, p)| Face {
                id: strings(&p.id),
                name: strings(&p.name),
                initial: strings(p.name.trim().chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_else(|| "?".into())),
                image: Default::default(),
                has_image: false,
                locked: p.locked,
                kid: p.kid,
                tint: slint::Color::from_argb_encoded(0xff00_0000 | tints[i % tints.len()]),
            })
            .collect();
        let ui = self.ui();
        ui.set_faces(model(faces));
        for (i, p) in list.iter().enumerate() {
            let Some(avatar) = p.avatar.clone().filter(|a| !a.is_empty()) else { continue };
            let id = p.id.clone();
            let url = net::get().url(&format!("/avatars/{}", avatar.split('/').map(net::enc).collect::<Vec<_>>().join("/")));
            crate::img::load(url, 320, move |image| {
                with(|app| {
                    let faces = app.ui().get_faces();
                    if let Some(mut f) = faces.row_data(i)
                        && f.id == id.as_str()
                    {
                        f.image = image;
                        f.has_image = true;
                        faces.set_row_data(i, f);
                    }
                });
            });
        }
        self.s.borrow_mut().profiles = list;
    }

    pub fn pick_profile(self: &Rc<Self>, id: String) {
        let profile = self.s.borrow().profiles.iter().find(|p| p.id == id).cloned();
        let Some(profile) = profile else { return };
        if profile.locked {
            self.s.borrow_mut().pin.clear();
            let ui = self.ui();
            ui.set_pin_for(strings(&profile.id));
            ui.set_pin_name(strings(&profile.name));
            ui.set_pin_count(0);
            ui.set_pin_error(SharedString::new());
        } else {
            self.begin_entering(&profile.id);
            self.open_session(profile.id, String::new());
        }
    }

    /// Le visage choisi vient au centre pendant que l'accueil se prépare.
    fn begin_entering(self: &Rc<Self>, id: &str) {
        let ui = self.ui();
        let faces = ui.get_faces();
        let Some(face) = faces.iter().find(|f| f.id == id) else { return };
        let (from, x, y) = self.s.borrow().touched.clone();
        let size = self.window.window().size().to_logical(self.window.window().scale_factor());
        // Après un code, le visage n'est plus à l'écran : il part du milieu.
        let (x, y) = if from == id && ui.get_pin_for().is_empty() { (x, y) } else { (size.width / 2.0 - 56.0, size.height * 0.42 - 56.0) };
        ui.set_enter_name(face.name.clone());
        ui.set_enter_initial(face.initial.clone());
        ui.set_enter_image(face.image.clone());
        ui.set_enter_has_image(face.has_image);
        ui.set_enter_tint(face.tint);
        ui.set_enter_x(x);
        ui.set_enter_y(y);
        ui.set_enter_progress(0.0);
        ui.set_entering(true);
        let run = {
            let mut s = self.s.borrow_mut();
            s.entering = Some(std::time::Instant::now());
            s.enter_run += 1;
            s.enter_run
        };
        slint::Timer::single_shot(Duration::from_millis(60), move || {
            with(|app| {
                if app.s.borrow().enter_run == run && app.ui().get_enter_progress() == 0.0 {
                    app.ui().set_enter_progress(0.3);
                }
            });
        });
        // Un serveur muet ne doit pas laisser le visage au milieu pour toujours.
        slint::Timer::single_shot(Duration::from_secs(9), move || {
            with(|app| {
                if app.s.borrow().enter_run == run {
                    app.end_entering();
                }
            });
        });
    }

    /// L'accueil est prêt : la barre se remplit, puis le voile se lève.
    pub fn arrive(self: &Rc<Self>) {
        let (since, run) = {
            let s = self.s.borrow();
            let Some(since) = s.entering else { return };
            (since, s.enter_run)
        };
        let wait = Duration::from_millis(1250).saturating_sub(since.elapsed());
        slint::Timer::single_shot(wait, move || {
            with(|app| {
                if app.s.borrow().enter_run != run {
                    return;
                }
                app.ui().set_enter_progress(1.0);
                slint::Timer::single_shot(Duration::from_millis(620), move || {
                    with(|app| {
                        if app.s.borrow().enter_run == run {
                            app.end_entering();
                        }
                    });
                });
            });
        });
    }

    pub fn end_entering(self: &Rc<Self>) {
        self.s.borrow_mut().entering = None;
        self.ui().set_entering(false);
    }

    pub fn pin_key(self: &Rc<Self>, key: &str) {
        let (pin, id) = {
            let mut s = self.s.borrow_mut();
            if key == "<" {
                s.pin.pop();
            } else if s.pin.len() < 4 {
                s.pin.push_str(key);
            }
            (s.pin.clone(), self.ui().get_pin_for().to_string())
        };
        self.ui().set_pin_count(pin.len() as i32);
        if pin.len() == 4 {
            self.open_session(id, pin);
        }
    }

    fn open_session(self: &Rc<Self>, id: String, pin: String) {
        bg(
            move || net::get().post("/api/session", json!({ "profile": id, "pin": pin })),
            |app, out| match out {
                Ok(v) => {
                    let profile: Profile = serde_json::from_value(v).unwrap_or_default();
                    // Après un code : le visage apparaît une fois le code accepté.
                    if app.s.borrow().entering.is_none() {
                        app.begin_entering(&profile.id);
                    }
                    app.ui().set_enter_progress(0.6);
                    app.ui().set_pin_for(SharedString::new());
                    app.enter(profile);
                }
                Err(e) => {
                    app.end_entering();
                    app.s.borrow_mut().pin.clear();
                    app.ui().set_pin_count(0);
                    match e {
                        Error::Auth => app.show_login(""),
                        e => {
                            app.ui().set_pin_error(strings(e.to_string()));
                            if app.ui().get_pin_for().is_empty() {
                                app.toast(&e.to_string());
                            }
                        }
                    }
                }
            },
        );
    }

    /// Profil choisi : on ouvre l'accueil.
    pub fn enter(self: &Rc<Self>, profile: Profile) {
        let ui = self.ui();
        {
            let mut s = self.s.borrow_mut();
            s.me = profile.clone();
            s.data = UserData::default();
            s.library.clear();
            s.home = Default::default();
            s.search = Default::default();
            s.title = Default::default();
            s.tv = Default::default();
            s.picks.clear();
        }
        index_badges(self);
        offline::activate(self);
        hub::reset(self);
        editor::close(self);
        // Ce qui était affiché pour le profil précédent ne doit pas rester.
        ui.set_follows(model(vec![]));
        ui.set_me_stats(model(vec![]));
        ui.set_downloads(model(vec![]));
        ui.set_me_name(strings(&profile.name));
        ui.set_me_kid(profile.kid);
        ui.set_me_has_image(false);
        ui.set_query(SharedString::new());
        ui.set_results(model(vec![]));
        ui.set_results_title(SharedString::new());
        ui.set_genre(-1);
        ui.set_channels(model(vec![]));
        ui.set_tv_shows(model(vec![]));
        ui.set_tv_cats(model(vec![]));
        ui.set_tv_feature(Default::default());
        ui.set_tv_sheet(SharedString::new());
        ui.set_tv_error(SharedString::new());
        ui.set_tv_loading(true);
        ui.set_my_list(model(vec![]));
        ui.set_party_picks(model(vec![]));
        // Entré directement (session gardée) : on n'est pas passé par le choix du profil.
        if self.s.borrow().profiles.is_empty() {
            bg(
                || net::get().get_json("/api/profiles"),
                |app, out| {
                    if let Ok(v) = out {
                        app.set_faces(serde_json::from_value(v).unwrap_or_default());
                    }
                },
            );
        }
        ui.set_downloads(model(vec![]));
        account::show_prefs(self);
        self.my_avatar(&profile);
        ui.set_tab(0);
        ui.set_screen("main".into());
        home::load(self);
        update::watch(self);
        // Essais seulement : ouvrir directement un écran, une fois l'accueil chargé.
        let demo = std::mem::take(&mut self.s.borrow_mut().config.demo);
        if !demo.is_empty() {
            slint::Timer::single_shot(std::time::Duration::from_secs(3), move || {
                with(|app| {
                    if let Some(key) = demo.strip_prefix("title:") {
                        title::open(app, key.to_string());
                    } else if let Some(tab) = demo.strip_prefix("tab:") {
                        app.go_tab(tab.parse().unwrap_or(0));
                    }
                });
            });
        }
    }

    /// L'avatar du profil ouvert (en haut de l'accueil et de « Moi »).
    fn my_avatar(self: &Rc<Self>, profile: &Profile) {
        let Some(avatar) = profile.avatar.clone().filter(|a| !a.is_empty()) else { return };
        let url = net::get().url(&format!("/avatars/{}", avatar.split('/').map(net::enc).collect::<Vec<_>>().join("/")));
        let id = profile.id.clone();
        crate::img::load(url, 200, move |image| {
            with(|app| {
                if app.s.borrow().me.id == id {
                    app.ui().set_me_image(image);
                    app.ui().set_me_has_image(true);
                }
            });
        });
    }

    /// Mon profil vient d'être modifié : on rafraîchit ce qui l'affiche.
    pub fn me_changed(self: &Rc<Self>, saved: Profile) {
        {
            let mut s = self.s.borrow_mut();
            if saved.id != s.me.id {
                return;
            }
            s.me = saved.clone();
        }
        self.ui().set_me_name(strings(&saved.name));
        self.my_avatar(&saved);
        home::paint(self);
        bg(
            || net::get().get_json("/api/profiles"),
            |app, out| {
                if let Ok(v) = out {
                    app.set_faces(serde_json::from_value(v).unwrap_or_default());
                }
            },
        );
    }

    pub fn switch_profile(self: &Rc<Self>) {
        party::leave(self);
        offline::suspend();
        bg(
            || net::get().post("/api/session/close", json!({})),
            |app, _| app.pick_profiles(),
        );
    }

    pub fn logout(self: &Rc<Self>) {
        if self.ui().get_screen() == "boot" {
            // « Changer d'adresse » depuis l'écran hors ligne.
            self.show_login("");
            return;
        }
        party::leave(self);
        offline::suspend();
        bg(
            || {
                offline::forget_viewer();
                net::get().post("/auth/logout", json!({}))
            },
            |app, _| app.show_login(""),
        );
    }

    pub fn go_tab(self: &Rc<Self>, tab: i32) {
        self.ui().set_pref_sheet(SharedString::new());
        self.ui().set_tab(tab);
        match tab {
            1 => search::shown(self),
            2 => party::shown(self),
            3 => tv::shown(self),
            4 => account::shown(self),
            _ => {}
        }
    }

    /// Le bouton retour d'Android : on remonte d'un cran, et à la racine on range l'application.
    pub fn back(self: &Rc<Self>) {
        let ui = self.ui();
        if ui.get_keep_open() {
            ui.set_keep_open(false);
            return;
        }
        if ui.get_downloads_open() {
            ui.set_downloads_open(false);
            return;
        }
        if !ui.get_pref_sheet().is_empty() {
            ui.set_pref_sheet(SharedString::new());
            return;
        }
        if !ui.get_editor().is_empty() {
            editor::close(self);
            return;
        }
        match ui.get_screen().as_str() {
            "title" => title::back(self),
            "hub" => hub::back(self),
            "main" => {
                if ui.get_tab() == 3 && !ui.get_tv_sheet().is_empty() {
                    tv::close_guide(self);
                } else if ui.get_tab() == 2 && !ui.get_party_code().is_empty() {
                    party::leave(self);
                } else if ui.get_tab() == 1 && (!ui.get_query().is_empty() || ui.get_genre() >= 0) {
                    search::clear(self);
                } else if ui.get_tab() != 0 {
                    ui.set_tab(0);
                } else if ui.get_orb() > 0 {
                    home::pick_orb(self, 0);
                } else {
                    platform::to_back();
                }
            }
            "profiles" if !ui.get_pin_for().is_empty() => ui.set_pin_for(SharedString::new()),
            _ => platform::to_back(),
        }
    }

    /// L'application revient au premier plan (souvent : on sort du lecteur).
    pub fn resumed(self: &Rc<Self>) {
        if matches!(self.ui().get_screen().as_str(), "main" | "title") && !self.s.borrow().me.id.is_empty() {
            home::refresh_data(self);
        }
    }
}

/// Construit la fenêtre, branche les boutons et lance la boucle d'affichage.
pub fn run(config: platform::Config) -> Result<(), slint::PlatformError> {
    let window = AppWindow::new()?;
    let app = Rc::new(App { window, s: RefCell::new(Session { config: config.clone(), ..Default::default() }) });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    wire(&app);
    offline::init(std::path::PathBuf::from(&config.files));
    offline::paint(&app);
    app.ui().set_version(strings(format!("Bostream {} (version {})", config.name, config.code)));
    app.boot();
    let out = app.window.run();
    APP.with(|a| *a.borrow_mut() = None);
    out
}

fn wire(app: &Rc<App>) {
    let ui = app.ui();
    macro_rules! on {
        ($setter:ident, $($arg:ident),* => $body:expr) => {
            ui.$setter(move |$($arg),*| with(|app| $body(app, $($arg),*)));
        };
    }
    on!(on_login, => |a: &Rc<App>| a.login());
    on!(on_retry, => |a: &Rc<App>| if a.ui().get_screen() == "main" { home::load(a) } else { a.boot() });
    on!(on_open_site, path => |a: &Rc<App>, path: SharedString| {
        let server = a.ui().get_server().to_string();
        let base = if server.trim().is_empty() { net::get().base() } else { net::clean_base(&server) };
        platform::open_url(&format!("{base}{path}"));
    });
    on!(on_pick_profile, id => |a: &Rc<App>, id: SharedString| a.pick_profile(id.into()));
    on!(on_open_downloads, => |a: &Rc<App>| offline::open(a));
    on!(on_keep, => |a: &Rc<App>| title::keep(a));
    on!(on_keep_episode, n => |a: &Rc<App>, n: i32| title::keep_episode(a, n.max(0) as u32));
    on!(on_keep_season, => |a: &Rc<App>| title::keep_season(a));
    on!(on_keep_choose, q => |a: &Rc<App>, q: SharedString| offline::choose(a, q.into()));
    on!(on_offline_play, id => |a: &Rc<App>, id: SharedString| offline::play(a, id.into()));
    on!(on_offline_remove, id => |a: &Rc<App>, id: SharedString| offline::remove(a, id.into()));
    on!(on_avatar_touched, id, x, y => |a: &Rc<App>, id: SharedString, x: f32, y: f32| a.s.borrow_mut().touched = (id.into(), x, y));
    app.window.global::<crate::Fx>().on_tick(platform::haptic);
    on!(on_pin_key, key => |a: &Rc<App>, key: SharedString| a.pin_key(&key));
    on!(on_pin_cancel, => |a: &Rc<App>| a.ui().set_pin_for(SharedString::new()));
    on!(on_switch_profile, => |a: &Rc<App>| a.switch_profile());
    on!(on_logout, => |a: &Rc<App>| a.logout());
    on!(on_go_tab, tab => |a: &Rc<App>, tab: i32| a.go_tab(tab));
    on!(on_back, => |a: &Rc<App>| a.back());
    on!(on_open, key => |a: &Rc<App>, key: SharedString| match key.strip_prefix("saga-").and_then(|id| id.parse().ok()) {
        Some(id) => hub::open(a, hub::Page::Saga(id)),
        None => title::open(a, key.into()),
    });
    on!(on_open_brand, slug => |a: &Rc<App>, slug: SharedString| hub::open(a, hub::Page::Platform(slug.into())));
    on!(on_open_sagas, => |a: &Rc<App>| hub::open(a, hub::Page::Sagas));
    on!(on_hub_scrolled, y => |a: &Rc<App>, y: f32| hub::scrolled(a, y));
    on!(on_hub_retry, => |a: &Rc<App>| hub::show(a));
    on!(on_home_scrolled, y, h => |a: &Rc<App>, y: f32, h: f32| home::scrolled(a, y, h));
    on!(on_pick_orb, i => |a: &Rc<App>, i: i32| home::pick_orb(a, i.max(0) as usize));
    on!(on_pick_sort, i => |a: &Rc<App>, i: i32| home::pick_sort(a, i.max(0) as usize));
    on!(on_grid_more, => |a: &Rc<App>| home::more(a));
    on!(on_row_slid, row, x => |a: &Rc<App>, row: i32, x: f32| home::slid(a, row as usize, x));
    on!(on_hero_play, => |a: &Rc<App>| home::hero_play(a));
    on!(on_hero_list, => |a: &Rc<App>| home::hero_list(a));
    on!(on_search_edited, text => |a: &Rc<App>, text: SharedString| search::edited(a, text.into()));
    on!(on_pick_kind, kind => |a: &Rc<App>, kind: i32| search::kind(a, kind));
    on!(on_pick_genre, id => |a: &Rc<App>, id: i32| search::genre(a, id));
    on!(on_search_more, => |a: &Rc<App>| search::more(a));
    on!(on_edit_profile, mode => |a: &Rc<App>, mode: SharedString| editor::open(a, &mode));
    on!(on_edit_name_changed, => |a: &Rc<App>| editor::name_changed(a));
    on!(on_pick_avatar_group, i => |a: &Rc<App>, i: i32| editor::group(a, i.max(0) as usize));
    on!(on_pick_avatar_sub, i => |a: &Rc<App>, i: i32| editor::sub(a, i.max(0) as usize));
    on!(on_pick_avatar, i => |a: &Rc<App>, i: i32| editor::pick(a, i.max(0) as usize));
    on!(on_more_avatars, => |a: &Rc<App>| editor::more(a));
    on!(on_editor_save, => |a: &Rc<App>| editor::save(a));
    on!(on_pick_genre_chip, i => |a: &Rc<App>, i: i32| search::genre_chip(a, i.max(0) as usize));
    on!(on_pick_search_sort, i => |a: &Rc<App>, i: i32| search::sort(a, i));
    on!(on_play, => |a: &Rc<App>| title::play(a));
    on!(on_play_episode, n => |a: &Rc<App>, n: i32| title::play_episode(a, n as u32));
    on!(on_toggle_list, => |a: &Rc<App>| title::toggle_list(a));
    on!(on_toggle_like, => |a: &Rc<App>| title::toggle_like(a));
    on!(on_toggle_follow, => |a: &Rc<App>| title::toggle_follow(a));
    on!(on_watch_together, => |a: &Rc<App>| title::together(a));
    on!(on_pick_season, n => |a: &Rc<App>, n: i32| title::season(a, n as u32));
    on!(on_pick_season_at, i => |a: &Rc<App>, i: i32| title::season_at(a, i.max(0) as usize));
    on!(on_pick_tab, i => |a: &Rc<App>, i: i32| title::pick_tab(a, i));
    on!(on_play_video, key => |a: &Rc<App>, key: SharedString| title::play_video(a, key.into()));
    on!(on_ask_download, => |a: &Rc<App>| title::ask_download(a, None));
    on!(on_download_episode, n => |a: &Rc<App>, n: i32| title::ask_download(a, Some(title::Want::Episode(n as u32))));
    on!(on_download_season, => |a: &Rc<App>| title::ask_download(a, Some(title::Want::Season)));
    on!(on_pick_version, token => |a: &Rc<App>, token: SharedString| title::pick_version(a, token.into()));
    on!(on_close_versions, => |a: &Rc<App>| title::close_versions(a));
    on!(on_party_join, => |a: &Rc<App>| party::join(a));
    on!(on_party_start, => |a: &Rc<App>| party::start(a));
    on!(on_party_toggle_ready, => |a: &Rc<App>| party::toggle_ready(a));
    on!(on_party_leave, => |a: &Rc<App>| party::leave(a));
    on!(on_party_send, => |a: &Rc<App>| party::send(a));
    on!(on_party_share, => |a: &Rc<App>| party::share(a));
    on!(on_party_react, emoji => |a: &Rc<App>, emoji: SharedString| party::react(a, &emoji));
    on!(on_party_lock, on => |a: &Rc<App>, on: bool| party::lock(a, on));
    on!(on_party_watch, => |a: &Rc<App>| party::watch(a));
    on!(on_party_pick, key => |a: &Rc<App>, key: SharedString| party::pick(a, &key));
    on!(on_tv_open, => |a: &Rc<App>| tv::shown(a));
    on!(on_tv_play, id => |a: &Rc<App>, id: SharedString| tv::play(a, id.into()));
    on!(on_tv_pick_cat, n => |a: &Rc<App>, n: i32| tv::pick_cat(a, n));
    on!(on_tv_pick_mode, n => |a: &Rc<App>, n: i32| tv::pick_mode(a, n));
    on!(on_tv_pick, id => |a: &Rc<App>, id: SharedString| tv::pick(a, id.into()));
    on!(on_tv_show, id => |a: &Rc<App>, id: SharedString| tv::show(a, id.into()));
    on!(on_tv_guide_open, id => |a: &Rc<App>, id: SharedString| tv::guide(a, id.into()));
    on!(on_tv_guide_close, => |a: &Rc<App>| tv::close_guide(a));
    on!(on_set_pref, name, value => |a: &Rc<App>, name: SharedString, value: SharedString| account::set_pref(a, name.into(), value.into()));
    on!(on_update, => |a: &Rc<App>| account::update(a));
}
