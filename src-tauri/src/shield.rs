//! Le bouclier : décide quelles requêtes bloquer et quoi cacher dans les pages.
//! Seules des listes de règles sont téléchargées (EasyList, uBlock Origin, Brave), jamais de code.
use adblock::{
    Engine, FilterSet,
    lists::ParseOptions,
    request::Request,
    resources::{MimeType, PermissionMask, Resource, ResourceType},
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::Serialize;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    time::{Duration, SystemTime},
};
use tauri::{AppHandle, Emitter, Manager, Url};

type List = (&'static str, &'static str);
const ADS: &[List] = &[
    ("easylist", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy", "https://easylist.to/easylist/easyprivacy.txt"),
    ("liste-fr", "https://easylist-downloads.adblockplus.org/liste_fr.txt"),
    ("filtres", "https://ublockorigin.github.io/uAssets/filters/filters.min.txt"),
    ("corrections", "https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt"),
    ("deblocage", "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt"),
    ("vie-privee", "https://ublockorigin.github.io/uAssets/filters/privacy.min.txt"),
    ("dangers", "https://ublockorigin.github.io/uAssets/filters/badware.min.txt"),
    ("brave-deblocage", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-unbreak.txt"),
    ("brave-sites", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-firstparty.txt"),
];
/// Les bannières de cookies : elles sont cachées, jamais acceptées.
const COOKIES: &[List] = &[
    ("cookies", "https://ublockorigin.github.io/uAssets/thirdparties/easylist-cookies.txt"),
    ("cookies-plus", "https://ublockorigin.github.io/uAssets/filters/annoyances-cookies.txt"),
];
const REFRESH: Duration = Duration::from_secs(12 * 3600);
const MAX_LIST: usize = 16 * 1024 * 1024;
pub const YOUTUBE: &str = include_str!("youtube.js");

struct Shield {
    /// Les pubs, puis les cookies : chacun s'allume à part.
    engines: [Option<Engine>; 2],
    on: [bool; 2],
    /// Les sites où la personne l'a coupé.
    allowed: HashSet<String>,
    /// Date des listes, en secondes.
    updated: u64,
}
thread_local! {
    static SHIELD: RefCell<Shield> = RefCell::new(Shield { engines: [None, None], on: [true; 2], allowed: HashSet::new(), updated: 0 });
}

pub fn host(url: &str) -> Option<String> {
    Url::parse(url).ok()?.host_str().map(str::to_owned)
}
fn site(url: &str) -> Option<String> {
    host(url).map(|host| host.trim_start_matches("www.").to_owned())
}

pub fn set(ads: bool, cookies: bool, allowed: Vec<String>) {
    SHIELD.with_borrow_mut(|s| (s.on, s.allowed) = ([ads, cookies], allowed.into_iter().collect()));
}
impl Shield {
    fn allows(&self, page: &str) -> bool {
        site(page).is_some_and(|site| self.allowed.contains(&site))
    }
    /// Les listes à appliquer sur cette page.
    fn engines(&self, page: &str) -> impl Iterator<Item = &Engine> {
        let off = self.allows(page);
        self.engines.iter().zip(self.on).filter(move |(_, on)| *on && !off).filter_map(|(engine, _)| engine.as_ref())
    }
}
/// Le bloqueur de pubs est-il allumé ici ?
pub fn active(page: &str) -> bool {
    SHIELD.with_borrow(|s| s.on[0] && !s.allows(page))
}
pub fn any(page: &str) -> bool {
    SHIELD.with_borrow(|s| s.engines(page).next().is_some())
}

/// Rien : on laisse passer. Sinon, ce qu'on répond à la place : le type et le contenu.
pub fn check(url: &str, page: &str, kind: &str, method: &str) -> Option<(String, Vec<u8>)> {
    if !url.starts_with("http") && !url.starts_with("ws") || !any(page) {
        return None;
    }
    let request = Request::new(url, page, kind, method).ok()?;
    SHIELD.with_borrow(|s| {
        let result = s.engines(page).map(|engine| engine.check_network_request(&request)).find(|result| result.should_block())?;
        Some({
            // Certains sites attendent un fichier vide plutôt qu'une erreur.
            let empty = result.redirect.as_deref().and_then(|data| {
                let (kind, data) = data.strip_prefix("data:")?.split_once(";base64,")?;
                Some((kind.to_owned(), BASE64_STANDARD.decode(data).ok()?))
            });
            empty.unwrap_or_default()
        })
    })
}

const HIDE: &str = "const sheet=new CSSStyleSheet();for(const one of list)try{sheet.insertRule(one)}catch{}\
                    document.adoptedStyleSheets=[...document.adoptedStyleSheets,sheet]";

/// Refuse les cookies quand leur fenêtre ne se laisse pas cacher.
const REFUSE: &str = include_str!("refuse.js");

fn hidden(selectors: impl IntoIterator<Item = String>) -> impl Iterator<Item = String> {
    selectors.into_iter().map(|one| one + "{display:none!important}")
}
/// Une règle qui change le style au lieu de cacher, par exemple pour rendre le défilement à la page.
fn restyle(action: &str) -> Option<String> {
    let action: serde_json::Value = serde_json::from_str(action).ok()?;
    let [step] = action["selector"].as_array()?.as_slice() else { return None };
    if step["type"] != "css-selector" || action["action"]["type"] != "style" {
        return None;
    }
    let (selector, style) = (step["arg"].as_str()?, action["action"]["arg"].as_str()?);
    let odd = |text: &str| text.contains(['{', '}', '\\', '@']) || text.to_lowercase().contains("url(");
    (!odd(selector) && !odd(style)).then(|| format!("{selector}{{{style}}}"))
}

/// Cache les emplacements connus d'un site, dès l'ouverture de la page.
pub fn hide(page: &str) -> Option<String> {
    let list = SHIELD.with_borrow(|s| {
        let mut list = Vec::new();
        for engine in s.engines(page) {
            let found = engine.url_cosmetic_resources(page);
            list.extend(found.procedural_actions.iter().filter_map(|action| restyle(action)));
            list.extend(hidden(found.hide_selectors));
        }
        list
    });
    let refuse = SHIELD.with_borrow(|s| s.on[1] && !s.allows(page));
    if list.is_empty() && !refuse {
        return None;
    }
    let refuse = if refuse { REFUSE } else { "" };
    let list = serde_json::to_string(&list).ok()?;
    let host = serde_json::to_string(&host(page)?).ok()?;
    Some(format!("(()=>{{if(location.hostname!=={host})return;const list={list};{HIDE}\n{refuse}}})()"))
}

/// Lit les noms présents dans la page, pour y chercher ceux des pubs.
pub const NAMES: &str = "(()=>{const names=new Set,ids=new Set;for(const one of document.querySelectorAll('[class],[id]')){\
    if(one.id)ids.add(String(one.id));for(const name of one.classList)names.add(name);if(names.size+ids.size>8000)break}\
    return[[...names],[...ids]]})()";

pub fn hide_named(page: &str, names: &str) -> Option<String> {
    if !any(page) || names.len() > 2_000_000 {
        return None;
    }
    let (classes, ids): (Vec<String>, Vec<String>) = serde_json::from_str(names).ok()?;
    let list: Vec<_> = SHIELD.with_borrow(|s| {
        let found = s.engines(page).filter_map(|engine| {
            let found = engine.url_cosmetic_resources(page);
            (!found.generichide).then(|| engine.hidden_class_id_selectors(&classes, &ids, &found.exceptions))
        });
        hidden(found.flatten()).collect()
    });
    if list.is_empty() {
        return None;
    }
    let list = serde_json::to_string(&list).ok()?;
    Some(format!("(()=>{{const list={list};{HIDE}}})()"))
}

#[derive(Serialize, Clone)]
pub struct Status {
    ready: bool,
    updated: u64,
}
pub fn status() -> Status {
    SHIELD.with_borrow(|s| Status { ready: s.engines[0].is_some(), updated: s.updated })
}

fn build(texts: &HashMap<&str, String>) -> Engine {
    let mut set = FilterSet::new(false);
    for text in texts.values() {
        set.add_filter_list(text.clone(), ParseOptions::default());
    }
    ready(Engine::new_with_filter_set(set))
}
/// Les fichiers vides à donner à la place de certaines pubs.
fn ready(mut engine: Engine) -> Engine {
    let file = |name: &str, aliases: &[&str], kind, content: &str| Resource {
        name: name.into(),
        aliases: aliases.iter().map(|&alias| alias.into()).collect(),
        kind: ResourceType::Mime(kind),
        content: BASE64_STANDARD.encode(content),
        dependencies: Vec::new(),
        permission: PermissionMask::default(),
    };
    engine.use_resources([
        file("noop.js", &["noopjs", "blank-js"], MimeType::ApplicationJavascript, "(function(){})();"),
        file("noop.txt", &["nooptext", "blank-text"], MimeType::TextPlain, " "),
        file("noop.html", &["noopframe", "blank-html"], MimeType::TextHtml, "<!doctype html>"),
        file("noop.css", &["noopcss", "blank-css"], MimeType::TextCss, " "),
        file("noop.json", &["noopjson"], MimeType::ApplicationJson, "{}"),
    ]);
    engine
}

fn give(app: &AppHandle, which: usize, engine: Engine, updated: u64) -> bool {
    let me = app.clone();
    app.run_on_main_thread(move || {
        SHIELD.with_borrow_mut(|s| {
            s.engines[which] = Some(engine);
            s.updated = updated;
        });
        let _ = me.emit_to("main", "shield", status());
    })
    .is_ok()
}

async fn download(client: &reqwest::Client, url: &str) -> Option<String> {
    let mut answer = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let mut data = Vec::new();
    while let Some(part) = answer.chunk().await.ok()? {
        data.extend_from_slice(&part);
        if data.len() > MAX_LIST {
            return None;
        }
    }
    let text = String::from_utf8(data).ok()?;
    // Une vraie liste, pas une page d'erreur.
    (text.len() > 1000 && !text.trim_start().starts_with('<')).then_some(text)
}

/// De quoi demander un fichier sur le web, avec le même chiffrement que pour les mises à jour de l'appli.
pub fn client(limit: Duration) -> Option<reqwest::Client> {
    #[allow(deprecated)]
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder().https_only(true).timeout(limit).build().ok()
}

async fn refresh(folder: &Path, lists: &'static [List]) -> Option<HashMap<&'static str, String>> {
    let client = client(Duration::from_secs(60))?;
    let jobs: Vec<_> = lists
        .iter()
        .map(|&(name, url)| {
            let client = client.clone();
            (name, tauri::async_runtime::spawn(async move { download(&client, url).await }))
        })
        .collect();
    let mut texts = HashMap::new();
    let mut fresh = 0;
    for (name, job) in jobs {
        let file = folder.join(name).with_extension("txt");
        if let Ok(Some(text)) = job.await {
            let _ = fs::write(file, &text);
            texts.insert(name, text);
            fresh += 1;
        } else if let Ok(text) = fs::read_to_string(file) {
            // Pas de réseau pour celle-ci : on garde la précédente.
            texts.insert(name, text);
        }
    }
    (fresh > 0).then_some(texts)
}

pub fn start(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let Ok(folder) = app.path().app_local_data_dir().map(|dir| dir.join("bouclier")) else { return };
        let _ = fs::create_dir_all(&folder);
        let sets = [("regles.dat", ADS), ("cookies.dat", COOKIES)].map(|(file, lists)| (folder.join(file), lists));
        let date = |file: &Path| fs::metadata(file).and_then(|file| file.modified()).ok();
        let seconds = |date: SystemTime| date.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let mut loaded = [false; 2];
        for (which, (saved, _)) in sets.iter().enumerate() {
            if let (Ok(data), Some(date)) = (fs::read(saved), date(saved)) {
                let mut engine = Engine::default();
                if engine.deserialize(&data).is_ok() {
                    loaded[which] = give(&app, which, ready(engine), seconds(date));
                }
            }
        }
        loop {
            for (which, (saved, lists)) in sets.iter().enumerate() {
                let old = date(saved).is_none_or(|date| date.elapsed().is_ok_and(|age| age > REFRESH));
                if (old || !loaded[which]) && let Some(texts) = tauri::async_runtime::block_on(refresh(&folder, lists)) {
                    let engine = build(&texts);
                    let _ = fs::write(saved, engine.serialize());
                    loaded[which] = true;
                    if !give(&app, which, engine, seconds(SystemTime::now())) {
                        return;
                    }
                }
            }
            // Sans réseau au premier lancement, on réessaie vite.
            std::thread::sleep(Duration::from_secs(if loaded == [true; 2] { 3600 } else { 60 }));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_hides_and_can_be_turned_off() {
        let rules = "||pub.example^\n||lent.example/a.js$script,redirect=noop.js\n@@||pub.example/ok.js\n##.banniere-pub\nsite.fr##.promo\n";
        let engine = build(&HashMap::from([("essai", rules.to_owned())]));
        // Comme au lancement suivant : relu depuis le fichier.
        let mut again = Engine::default();
        again.deserialize(&engine.serialize()).unwrap();
        SHIELD.with_borrow_mut(|s| s.engines[0] = Some(ready(again)));
        let go = |url: &str| check(url, "https://www.site.fr/page", "script", "GET");
        assert_eq!(go("https://pub.example/x.js"), Some(Default::default()));
        let (kind, body) = go("https://lent.example/a.js").unwrap();
        assert!(kind.contains("javascript") && !body.is_empty());
        assert!(go("https://pub.example/ok.js").is_none() && go("https://site.fr/x.js").is_none());
        assert!(go("data:text/plain,x").is_none());
        assert!(hide("https://www.site.fr/").unwrap().contains(".promo"));
        let named = hide_named("https://www.site.fr/", r#"[["banniere-pub","x"],[]]"#).unwrap();
        assert!(named.contains(".banniere-pub"));
        assert!(hide_named("https://www.site.fr/", "pas du json").is_none());
        set(true, true, vec!["site.fr".into()]);
        assert!(go("https://pub.example/x.js").is_none() && hide("https://www.site.fr/").is_none());
        set(false, true, vec![]);
        assert!(go("https://pub.example/x.js").is_none());
        // Les cookies s'allument à part, et rendent le défilement.
        let cookies = build(&HashMap::from([("essai", "site.fr##.cookies\nsite.fr##body:style(overflow: auto !important)\n".to_owned())]));
        SHIELD.with_borrow_mut(|s| s.engines[1] = Some(cookies));
        let script = hide("https://www.site.fr/").unwrap();
        assert!(script.contains(".cookies{display:none") && script.contains("body{overflow: auto"), "{script}");
        assert!(!script.contains(".promo"));
        set(false, false, vec![]);
        assert!(hide("https://www.site.fr/").is_none());
        assert!(restyle(r#"{"selector":[{"type":"css-selector","arg":"a"}],"action":{"type":"style","arg":"background:url(//x)"}}"#).is_none());
    }
}
