//! La mise à jour de l'application : la version publiée sur le serveur (onglet « Application » de l'admin).

use std::rc::Rc;
use std::sync::Mutex;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::app::{self, App, strings};
use crate::net;
use crate::platform;

/// La version proposée, quand elle est plus récente que la nôtre.
static OFFER: Mutex<Option<Value>> = Mutex::new(None);

fn check() -> Result<Option<Value>, String> {
    let (status, bytes) = net::get().raw("GET", "/bostream.json", None).map_err(|e| e.to_string())?;
    if status == 404 {
        return Ok(None);
    }
    if status != 200 {
        return Err(format!("Erreur {status} du serveur"));
    }
    serde_json::from_slice(&bytes).map(Some).map_err(|_| "Réponse illisible".to_string())
}

/// Au démarrage : on regarde sans rien dire, sauf s'il y a du neuf.
pub fn watch(app: &Rc<App>) {
    let current = app.s.borrow().config.code;
    app::bg(check, move |app, out| {
        if let Ok(Some(v)) = out
            && v["code"].as_u64().unwrap_or(0) > current
        {
            offer(app, v);
            app.toast("Une nouvelle version est prête (onglet Moi).");
        }
    });
}

fn offer(app: &Rc<App>, v: Value) {
    let ui = app.ui();
    let name = v["name"].as_str().unwrap_or("?").to_string();
    let notes = v["notes"].as_str().unwrap_or_default().to_string();
    ui.set_update_note(strings(if notes.is_empty() { format!("Version {name} disponible.") } else { format!("Version {name} : {notes}") }));
    ui.set_update_ready(true);
    *OFFER.lock().unwrap() = Some(v);
}

/// Le bouton : chercher, puis installer.
pub fn tap(app: &Rc<App>) {
    let ui = app.ui();
    if ui.get_update_busy() {
        return;
    }
    ui.set_update_busy(true);
    let wanted = OFFER.lock().unwrap().clone();
    if let Some(v) = wanted {
        ui.set_update_note("Téléchargement…".into());
        app::bg(move || download(&v), |app, out| {
            app.ui().set_update_busy(false);
            match out {
                Ok(path) => {
                    app.ui().set_update_note("Confirme l’installation quand Android le demande.".into());
                    platform::install(&path);
                }
                Err(e) => app.ui().set_update_note(strings(e)),
            }
        });
        return;
    }
    let current = app.s.borrow().config.code;
    app::bg(check, move |app, out| {
        app.ui().set_update_busy(false);
        match out {
            Ok(Some(v)) if v["code"].as_u64().unwrap_or(0) > current => offer(app, v),
            Ok(_) => app.ui().set_update_note("Tu as la dernière version.".into()),
            Err(e) => app.ui().set_update_note(strings(e)),
        }
    });
}

fn download(v: &Value) -> Result<String, String> {
    let bytes = net::get().slow("/bostream.apk").map_err(|e| match e {
        net::Error::Server(status, _) => format!("Téléchargement refusé ({status})"),
        e => e.to_string(),
    })?;
    // Le fichier doit être exactement celui qui a été publié.
    let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if v["sha256"].as_str() != Some(sum.as_str()) {
        return Err("Fichier abîmé pendant le transfert : réessaie.".into());
    }
    let path = std::path::Path::new(&platform::cache_dir()).join("mise-a-jour.apk");
    std::fs::write(&path, bytes).map_err(|_| "Plus assez de place sur le téléphone ?".to_string())?;
    Ok(path.to_string_lossy().into_owned())
}
