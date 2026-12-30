//! Les affiches : téléchargées par quelques ouvriers, gardées sur le disque, décodées hors de l'écran.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{net, platform};

type Done = Box<dyn FnOnce(Image) + Send>;

struct Job {
    url: String,
    /// Une autre adresse à essayer si la première ne répond pas (logos de chaînes).
    spare: String,
    max: u32,
}

#[derive(Default)]
struct Queue {
    /// Pile : la dernière demandée est la plus visible.
    jobs: Vec<Job>,
    waiting: HashMap<String, Vec<Done>>,
}

struct Loader {
    queue: Mutex<Queue>,
    ready: Condvar,
    dir: PathBuf,
}

static LOADER: OnceLock<Arc<Loader>> = OnceLock::new();

thread_local! {
    /// Images déjà décodées (fil d'affichage seulement), les plus anciennes partent d'abord.
    static MEMORY: RefCell<(HashMap<String, Image>, Vec<String>)> = RefCell::new((HashMap::new(), Vec::new()));
}

const KEPT: usize = 160;
const DISK_LIMIT: u64 = 180 * 1024 * 1024;

pub fn init(cache: PathBuf) {
    let dir = cache.join("images");
    let _ = std::fs::create_dir_all(&dir);
    trim(&dir);
    let loader = Arc::new(Loader { queue: Mutex::new(Queue::default()), ready: Condvar::new(), dir });
    if LOADER.set(loader.clone()).is_ok() {
        for _ in 0..5 {
            let loader = loader.clone();
            std::thread::spawn(move || work(loader));
        }
    }
}

/// Vide les fichiers les plus vieux quand le cache déborde.
fn trim(dir: &PathBuf) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.metadata().ok().map(|m| (m.modified().ok(), m.len(), e.path())))
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= DISK_LIMIT {
        return;
    }
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= DISK_LIMIT / 2 {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

/// Donne l'image à `done` sur le fil d'affichage : tout de suite si elle est en mémoire.
pub fn load(url: String, max: u32, done: impl FnOnce(Image) + Send + 'static) {
    load_or(url, String::new(), max, done);
}

/// Comme `load`, avec une adresse de secours.
pub fn load_or(url: String, spare: String, max: u32, done: impl FnOnce(Image) + Send + 'static) {
    let (url, spare) = if url.is_empty() { (spare, String::new()) } else { (url, spare) };
    if url.is_empty() {
        return;
    }
    if let Some(image) = MEMORY.with(|m| m.borrow().0.get(&url).cloned()) {
        done(image);
        return;
    }
    let Some(loader) = LOADER.get() else { return };
    let mut queue = loader.queue.lock().unwrap();
    let list = queue.waiting.entry(url.clone()).or_default();
    let first = list.is_empty();
    list.push(Box::new(done));
    if first {
        queue.jobs.push(Job { url, spare, max });
        loader.ready.notify_one();
    }
}

fn work(loader: Arc<Loader>) {
    loop {
        let job = {
            let mut queue = loader.queue.lock().unwrap();
            loop {
                if let Some(job) = queue.jobs.pop() {
                    break job;
                }
                queue = loader.ready.wait(queue).unwrap();
            }
        };
        let mut pixels = fetch(&loader, &job.url, job.max);
        if pixels.is_none() && !job.spare.is_empty() {
            pixels = fetch(&loader, &job.spare, job.max);
        }
        let waiting = loader.queue.lock().unwrap().waiting.remove(&job.url).unwrap_or_default();
        let Some(pixels) = pixels else { continue };
        let url = job.url;
        let _ = slint::invoke_from_event_loop(move || {
            let image = Image::from_rgba8(pixels);
            MEMORY.with(|m| {
                let mut m = m.borrow_mut();
                m.0.insert(url.clone(), image.clone());
                m.1.push(url);
                while m.1.len() > KEPT {
                    let old = m.1.remove(0);
                    m.0.remove(&old);
                }
            });
            for done in waiting {
                done(image.clone());
            }
        });
    }
}

/// Un texte presque noir ne se lit pas sur le fond sombre : on le passe en blanc, sa transparence intacte.
/// Le logo est jugé bande par bande (les lignes vides les séparent) : un sous-titre noir sous un titre clair
/// est éclairci seul. Une bande qui a des parties claires (blanc cerné de noir, couleurs) reste telle quelle.
pub fn lighten(picture: &mut image::RgbaImage) -> bool {
    let (width, height) = picture.dimensions();
    let (mut changed, mut top) = (false, 0);
    let (mut seen, mut sum, mut bright) = (0u64, 0u64, 0u64);
    for y in 0..=height {
        let mut used = false;
        if y < height {
            for x in 0..width {
                let p = picture.get_pixel(x, y);
                if p[3] > 128 {
                    let l = (299 * p[0] as u64 + 587 * p[1] as u64 + 114 * p[2] as u64) / 1000;
                    (seen, sum, bright, used) = (seen + 1, sum + l, bright + u64::from(l > 110), true);
                }
            }
        }
        if used {
            continue;
        }
        if seen > 0 && sum / seen < 55 && bright * 100 / seen < 12 {
            for row in top..y {
                for x in 0..width {
                    let p = picture.get_pixel_mut(x, row);
                    (p[0], p[1], p[2]) = (244, 240, 232);
                }
            }
            changed = true;
        }
        (top, seen, sum, bright) = (y + 1, 0, 0, 0);
    }
    changed
}

fn fetch(loader: &Loader, url: &str, max: u32) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let mut hash = DefaultHasher::new();
    url.hash(&mut hash);
    let file = loader.dir.join(format!("{:016x}", hash.finish()));
    let decode = |bytes: &[u8]| image::load_from_memory(bytes).ok();
    let picture = match std::fs::read(&file).ok().and_then(|b| decode(&b)) {
        Some(p) => p,
        None => {
            // Le journal garde la raison d'une image manquante (sans les paramètres de l'adresse).
            let short = url.split('?').next().unwrap_or(url);
            let (status, bytes) = match net::get().raw("GET", url, None) {
                Ok(x) => x,
                Err(e) => {
                    platform::log(&format!("image {short} : {e}"));
                    return None;
                }
            };
            if status != 200 {
                platform::log(&format!("image {short} : réponse {status}"));
                return None;
            }
            let Some(p) = decode(&bytes) else {
                platform::log(&format!("image {short} : format illisible"));
                return None;
            };
            let _ = std::fs::write(&file, &bytes);
            p
        }
    };
    let picture = if picture.width() > max { picture.thumbnail(max, max * 3) } else { picture };
    let mut rgba = picture.into_rgba8();
    // Les logos de titres sont les seules images PNG en « w500 ».
    if url.contains("/w500/") && url.ends_with(".png") {
        lighten(&mut rgba);
    }
    Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}
