//! Les onglets. Chaque page a son propre moteur web, posé sur la fenêtre sous la barre d'adresse.
//! Les pages n'ont aucun accès à l'appli : elles ne passent pas par Tauri, et ont leur propre profil.
//!
//! Tout se passe sur le fil principal. Un appel au moteur web peut déclencher aussitôt un événement :
//! on ne garde donc jamais `BROWSER` emprunté pendant un de ces appels.
use crate::{address, downloads, mini, panel, shield, system};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::Win32::{
    Foundation::{E_POINTER, HWND, RECT},
    System::Com::{ISequentialStream, IStream},
    UI::{
        Shell::SHCreateMemStream,
        Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT},
        WindowsAndMessaging::{FindWindowExW, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos},
    },
};
use windows_core::{BOOL, HSTRING, Interface, PWSTR, Result, w};

/// Un onglet caché depuis ce temps, et silencieux, est mis en pause.
const PAUSE_AFTER: Duration = Duration::from_secs(5 * 60);
/// Ce qui laisse une vidéo continuer quand son onglet est caché.
const BACKGROUND: &str = include_str!("background.js");
const MAX_ICON: usize = 64 * 1024;

/// Le bouton son d'un onglet : rien, ça joue, ou mis en pause avec le bouton.
#[derive(Default, Clone, Copy, PartialEq, Serialize)]
enum Sound {
    #[default]
    #[serde(rename = "")]
    None,
    #[serde(rename = "on")]
    On,
    #[serde(rename = "off")]
    Off,
}

#[derive(Default, Clone, Serialize)]
struct Tab {
    id: u64,
    /// Rien n'est gardé : cookies et données disparaissent avec le dernier onglet privé.
    private: bool,
    sound: Sound,
    /// Les cadres de la page, où peuvent aussi se trouver des vidéos.
    #[serde(skip)]
    frames: Vec<ICoreWebView2Frame2>,
    /// Vide : la page d'accueil, dessinée par l'appli.
    url: String,
    title: String,
    icon: String,
    loading: bool,
    back: bool,
    forward: bool,
    /// Pubs et pisteurs bloqués sur cette page.
    blocked: u32,
    /// La page demandée, connue avant même qu'elle réponde.
    #[serde(skip)]
    going: String,
    /// Les scripts du bouclier déjà placés : (site, script), et celui de YouTube.
    #[serde(skip)]
    hiding: (String, String),
    #[serde(skip)]
    youtube: String,
    #[serde(skip)]
    view: Option<ICoreWebView2Controller>,
    /// La page a commencé à s'afficher : avant, on laisse voir la fenêtre plutôt qu'un carré blanc.
    #[serde(skip)]
    drawn: bool,
    /// Ouvert par un site, pas par la personne.
    #[serde(skip)]
    asked: bool,
    #[serde(skip)]
    hidden_since: Option<Instant>,
}

/// La place de la page dans la fenêtre, en pixels de l'interface.
#[derive(Default, Clone, Copy, Deserialize)]
pub struct Layout {
    top: f64,
    side: f64,
    bottom: f64,
    visible: bool,
}

#[derive(Default)]
struct Browser {
    engine: Option<ICoreWebView2Environment>,
    tabs: Vec<Tab>,
    active: u64,
    next: u64,
    layout: Layout,
    /// Une page a demandé le plein écran (une vidéo, par exemple).
    full: bool,
    /// L'onglet dont la vidéo est dans le mini-lecteur, et si elle le remplit déjà.
    mini: Option<(u64, bool)>,
    closed: Vec<String>,
    told: Option<Instant>,
    /// Les liens cliqués ailleurs dans Windows avant que l'interface soit prête. Vide ensuite.
    waiting: Option<Vec<String>>,
    ready: bool,
    /// Le moteur propose de garder les mots de passe.
    passwords: bool,
    /// Onglets fermés dont un téléchargement continue : gardés, cachés et muets, jusqu'à sa fin.
    parked: Vec<(u64, ICoreWebView2Controller)>,
}
thread_local! {
    static BROWSER: RefCell<Browser> = RefCell::default();
}
fn with<T>(work: impl FnOnce(&mut Browser) -> T) -> T {
    BROWSER.with_borrow_mut(work)
}
fn edit(id: u64, work: impl FnOnce(&mut Tab)) {
    with(|b| b.tabs.iter_mut().find(|tab| tab.id == id).map(work));
}
fn view(id: u64) -> Option<ICoreWebView2Controller> {
    with(|b| b.tabs.iter().find(|tab| tab.id == id)?.view.clone())
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Action {
    New { private: bool },
    /// Le bouton son : met en pause ce qui joue, ou le relance.
    Sound { id: u64 },
    /// La vidéo de l'onglet ouvert part dans le mini-lecteur.
    Mini,
    /// Rouvre le dernier onglet fermé.
    Reopen,
    Close { id: u64 },
    Show { id: u64 },
    /// Déplace un onglet à cette place.
    Move { id: u64, to: usize },
    /// Montre les téléchargements sous leur bouton.
    Downloads { right: f64, top: f64, focus: bool },
    Go { text: String, engine: String },
    Home,
    Back,
    Forward,
    Reload,
    Stop,
    Layout { layout: Layout },
    /// Les onglets de la dernière fois : ils ne se chargent que si on clique dessus.
    Restore { tabs: Vec<Saved> },
    /// Les propositions sous la barre d'adresse. Aucune : on les cache.
    Suggest { left: f64, top: f64, width: f64, items: serde_json::Value, at: i32 },
    /// Cherche un texte dans la page.
    Find { text: String },
    FindNext { back: bool },
    FindStop,
    Passwords { on: bool },
    ForgetPasswords,
    /// Est-on le navigateur par défaut ? `ask` ouvre le choix de Windows.
    Default { ask: bool },
    /// Le bouclier : allumé ou non, et les sites où il est coupé.
    Shield { on: bool, cookies: bool, allowed: Vec<String> },
    State,
}
#[derive(Deserialize)]
pub struct Saved {
    url: String,
    title: String,
    icon: String,
}

pub fn setup(window: &WebviewWindow) -> tauri::Result<()> {
    with(|b| add(b, String::new(), false));
    let app = window.app_handle().clone();
    window.with_webview(move |ui| {
        with(|b| b.engine = Some(ui.environment()));
        tell(&app);
    })?;
    // Un seul petit réveil par minute, pour mettre en pause les onglets oubliés.
    let app = window.app_handle().clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(60));
            if app.run_on_main_thread(pause_forgotten).is_err() {
                break;
            }
        }
    });
    Ok(())
}

fn add(b: &mut Browser, url: String, private: bool) -> u64 {
    b.next += 1;
    let id = b.next;
    // À côté de l'onglet ouvert, comme partout.
    let at = b.tabs.iter().position(|tab| tab.id == b.active).map_or(b.tabs.len(), |at| at + 1);
    b.tabs.insert(at, Tab { id, private, title: url.clone(), url, ..Tab::default() });
    if b.active == 0 {
        b.active = id;
    }
    id
}

pub fn tell(app: &AppHandle) {
    let (state, mini) = with(|b| {
        let mini = b.mini.map(|(id, _)| id);
        let state = serde_json::json!({ "tabs": b.tabs, "active": b.active, "full": b.full, "mini": mini });
        let tab = b.tabs.iter().find(|tab| Some(tab.id) == mini);
        (state, tab.map(|tab| serde_json::json!({ "title": tab.title, "sound": tab.sound })))
    });
    let _ = app.emit_to("main", "tabs", state);
    if let Some(mini) = mini {
        let _ = app.emit_to("mini", "mini", mini);
    }
}

pub fn act(app: &AppHandle, action: Action) {
    let active = with(|b| b.active);
    let restored = matches!(action, Action::Restore { .. });
    let page = || view(active).and_then(|view| unsafe { view.CoreWebView2() }.ok());
    match action {
        Action::Sound { id } => {
            sound(app, id);
            return;
        }
        Action::Mini => {
            mini_start(app, active);
            return;
        }
        Action::New { private } => {
            let id = with(|b| add(b, String::new(), private));
            show(app, id);
        }
        Action::Reopen => {
            if let Some(url) = with(|b| b.closed.pop()) {
                let id = with(|b| add(b, url, false));
                show(app, id);
            }
        }
        Action::Close { id } => close(app, id),
        Action::Show { id } => show(app, id),
        Action::Move { id, to } => with(|b| {
            if let Some(from) = b.tabs.iter().position(|tab| tab.id == id) {
                let tab = b.tabs.remove(from);
                b.tabs.insert(to.min(b.tabs.len()), tab);
            }
        }),
        Action::Downloads { right, top, focus } => {
            panel::downloads(app, right, top, focus);
            return;
        }
        Action::Go { text, engine } => {
            if let Some(url) = address::resolve(&text, &engine) {
                go(app, active, &url);
            }
        }
        Action::Home => {
            mini_drop(app, active);
            let old = with(|b| {
                let tab = b.tabs.iter_mut().find(|tab| tab.id == active)?;
                let (id, private) = (tab.id, tab.private);
                std::mem::replace(tab, Tab { id, private, ..Tab::default() }).view
            });
            if let Some(old) = old {
                drop_view(active, old);
            }
        }
        Action::Back => _ = page().map(|page| unsafe { page.GoBack() }),
        Action::Forward => _ = page().map(|page| unsafe { page.GoForward() }),
        Action::Reload => _ = page().map(|page| unsafe { page.Reload() }),
        Action::Stop => _ = page().map(|page| unsafe { page.Stop() }),
        Action::Layout { layout } => {
            with(|b| b.layout = layout);
            place(app);
            return;
        }
        Action::Restore { tabs } => with(|b| {
            // Une seule fois, au lancement.
            if b.tabs.len() > 1 || b.next > 1 {
                return;
            }
            for saved in tabs.into_iter().take(100) {
                if address::resolve(&saved.url, "").is_some_and(|url| url == saved.url) {
                    b.next += 1;
                    let id = b.next;
                    b.tabs.insert(b.tabs.len() - 1, Tab {
                        id, url: saved.url, title: saved.title, icon: saved.icon, ..Tab::default()
                    });
                }
            }
        }),
        Action::Suggest { left, top, width, items, at } => {
            panel::suggest(app, left, top, width, items, at);
            return;
        }
        Action::Find { text } => {
            if let Some(page) = page()
                && let Err(error) = find(app, &page, &text)
            {
                eprintln!("recherche : {error}");
            }
            return;
        }
        Action::FindNext { back } => {
            if let Some(find) = page().and_then(|page| finder(&page)) {
                let _ = unsafe { if back { find.FindPrevious() } else { find.FindNext() } };
            }
            return;
        }
        Action::FindStop => {
            if let Some(find) = page().and_then(|page| finder(&page)) {
                let _ = unsafe { find.Stop() };
            }
            return;
        }
        Action::Passwords { on } => {
            with(|b| b.passwords = on);
            let views: Vec<_> = with(|b| b.tabs.iter().filter(|tab| !tab.private).filter_map(|tab| tab.view.clone()).collect());
            for view in views {
                if let Ok(page) = unsafe { view.CoreWebView2() } {
                    let _ = keep_passwords(&page, on);
                }
            }
            return;
        }
        Action::ForgetPasswords => {
            if let Err(error) = forget_passwords(app) {
                eprintln!("mots de passe : {error}");
                let _ = app.emit_to("main", "forgotten", false);
            }
            return;
        }
        Action::Default { ask } => {
            if ask {
                system::ask(app);
            }
            system::tell(app);
            return;
        }
        Action::Shield { on, cookies, allowed } => {
            shield::set(on, cookies, allowed);
            let ids: Vec<_> = with(|b| b.tabs.iter().map(|tab| tab.id).collect());
            for id in ids {
                edit(id, |tab| tab.hiding.0.clear());
                youtube(id);
            }
        }
        Action::State => {
            let _ = app.emit_to("main", "shield", shield::status());
            downloads::tell(app);
        }
    }
    tell(app);
    if restored && !with(|b| std::mem::replace(&mut b.ready, true)) {
        for url in with(|b| b.waiting.take()).unwrap_or_default() {
            open(app, url);
        }
    }
}

/// Les liens donnés au lancement, par exemple quand on clique sur un lien dans une autre appli.
pub fn outside(app: &AppHandle, args: Vec<String>, front: bool) {
    for url in args.iter().skip(1).filter_map(|arg| address::web(arg)) {
        if with(|b| b.ready) {
            open(app, url.into());
        } else {
            with(|b| b.waiting.get_or_insert_default().push(url.into()));
        }
    }
    if front && let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
        focus();
    }
}
/// Dans l'onglet ouvert s'il est vide, sinon dans un nouveau.
fn open(app: &AppHandle, url: String) {
    let _ = app.emit_to("main", "outside", ());
    full(app, false);
    let (active, empty) = with(|b| (b.active, b.tabs.iter().any(|tab| tab.id == b.active && tab.url.is_empty() && !tab.private)));
    if empty {
        go(app, active, &url);
        tell(app);
    } else {
        let id = with(|b| add(b, url, false));
        show(app, id);
    }
}

fn run(page: &ICoreWebView2, script: &str) {
    let nothing = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
    let _ = unsafe { page.ExecuteScript(&HSTRING::from(script), &nothing) };
}
/// Comme un vrai clic : certaines choses, comme remplir l'écran, sont refusées sans ça.
fn run_clicked(page: &ICoreWebView2, script: &str) {
    let ask = serde_json::json!({ "expression": script, "userGesture": true }).to_string();
    let nothing = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
    let _ = unsafe { page.CallDevToolsProtocolMethod(w!("Runtime.evaluate"), &HSTRING::from(ask), &nothing) };
}

const PAUSE: &str = "for(const one of document.querySelectorAll('video,audio'))if(!one.paused){one.dataset.palabre='';one.pause()}";
const PLAY: &str = "(()=>{let all=[...document.querySelectorAll('[data-palabre]')];\
    for(const one of all){delete one.dataset.palabre;one.play().catch(()=>{})}})()";

fn playing(page: &ICoreWebView2) -> bool {
    let mut on = BOOL::default();
    page.cast::<ICoreWebView2_8>().is_ok_and(|page| unsafe { page.IsDocumentPlayingAudio(&mut on) }.is_ok()) && on.as_bool()
}
fn mute(page: &ICoreWebView2, on: bool) {
    if let Ok(page) = page.cast::<ICoreWebView2_8>() {
        let _ = unsafe { page.SetIsMuted(on) };
    }
}

/// Met en pause tout ce qui joue dans l'onglet, ou le relance.
fn sound(app: &AppHandle, id: u64) {
    let Some(page) = view(id).and_then(|view| unsafe { view.CoreWebView2() }.ok()) else { return };
    let found = with(|b| {
        let tab = b.tabs.iter_mut().find(|tab| tab.id == id)?;
        let pause = tab.sound != Sound::Off;
        tab.sound = if pause { Sound::Off } else { Sound::On };
        Some((pause, tab.frames.clone()))
    });
    let Some((pause, frames)) = found else { return };
    if !pause {
        mute(&page, false);
        // L'onglet s'est peut-être endormi entre-temps.
        if let Ok(page) = page.cast::<ICoreWebView2_3>() {
            let _ = unsafe { page.Resume() };
        }
    }
    let script = if pause { PAUSE } else { PLAY };
    run(&page, script);
    for frame in frames {
        let nothing = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe { frame.ExecuteScript(&HSTRING::from(script), &nothing) };
    }
    tell(app);
    // Un lecteur trop bien caché pour être mis en pause : au moins, on ne l'entend plus.
    if pause {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            let _ = app.run_on_main_thread(move || {
                let off = with(|b| b.tabs.iter().any(|tab| tab.id == id && tab.sound == Sound::Off));
                if off
                    && let Some(page) = view(id).and_then(|view| unsafe { view.CoreWebView2() }.ok())
                    && playing(&page)
                {
                    mute(&page, true);
                }
            });
        });
    }
}

/// La plus grande vidéo de la page.
const VIDEO: &str = "[...document.querySelectorAll('video')].filter(one=>one.readyState>0)\
    .sort((a,b)=>b.offsetWidth*b.offsetHeight-a.offsetWidth*a.offsetHeight)\
    .sort((a,b)=>a.paused-b.paused)[0]";

fn mini_start(app: &AppHandle, id: u64) {
    if with(|b| b.mini.is_some_and(|(tab, _)| tab == id)) {
        return mini_end(app, true);
    }
    mini_end(app, false);
    let Some(page) = view(id).and_then(|view| unsafe { view.CoreWebView2() }.ok()) else { return };
    full(app, false);
    let me = app.clone();
    let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, size| {
        match serde_json::from_str::<Option<(f64, f64)>>(&size) {
            Ok(Some((wide, high))) => mini::open(&me, id, wide, high),
            _ => _ = me.emit_to("main", "noVideo", ()),
        }
        Ok(())
    }));
    let script = format!("(()=>{{const one={VIDEO};return one?[one.videoWidth,one.videoHeight]:null}})()");
    let _ = unsafe { page.ExecuteScript(&HSTRING::from(script), &done) };
}

/// La fenêtre est prête : la page y passe, et la vidéo la remplit.
pub fn mini_ready(app: &AppHandle, id: u64, made: bool) {
    let parent = mini::window(app).and_then(|window| window.hwnd().ok()).map(|window| HWND(window.0));
    let (Some(parent), Some(view), true) = (parent, view(id), made) else {
        if let Some(window) = mini::window(app) {
            let _ = window.destroy();
        }
        return;
    };
    with(|b| b.mini = Some((id, false)));
    let moved = unsafe { view.SetParentWindow(parent).and_then(|()| view.SetIsVisible(true)).and_then(|()| view.CoreWebView2()) };
    let Ok(page) = moved else { return mini_end(app, true) };
    mini_place(app);
    place(app);
    tell(app);
    run_clicked(&page, &format!("{VIDEO}?.requestFullscreen()"));
    // Le site a refusé : mieux vaut tout remettre en place qu'une page minuscule.
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2500));
        let _ = app.clone().run_on_main_thread(move || {
            if with(|b| b.mini == Some((id, false))) {
                mini_end(&app, true);
                let _ = app.emit_to("main", "noVideo", ());
            }
        });
    });
}

pub fn mini_place(app: &AppHandle) {
    let Some(view) = with(|b| b.mini).and_then(|(id, _)| view(id)) else { return };
    let Some(window) = mini::window(app) else { return };
    let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) else { return };
    let px = |value: f64| (value * scale).round() as i32;
    let area = RECT {
        left: px(mini::EDGE),
        top: px(mini::EDGE),
        right: size.width as i32 - px(mini::EDGE),
        bottom: size.height as i32 - px(mini::STRIP),
    };
    if let Ok(parent) = window.hwnd() {
        behind(HWND(parent.0));
    }
    if area.right > area.left && area.bottom > area.top {
        let _ = unsafe { view.SetBounds(area) };
        let _ = unsafe { view.NotifyParentWindowPositionChanged() };
    }
}
pub fn mini_toggle(app: &AppHandle) {
    if let Some((id, _)) = with(|b| b.mini) {
        sound(app, id);
    }
}
/// La page revient dans son onglet. `show` : on y va ; sinon la vidéo se met en pause.
pub fn mini_end(app: &AppHandle, show_it: bool) {
    let Some((id, _)) = with(|b| b.mini) else { return };
    let on = with(|b| b.tabs.iter().any(|tab| tab.id == id && tab.sound != Sound::Off));
    if !show_it && on {
        sound(app, id);
    }
    mini_drop(app, id);
    if show_it {
        show(app, id);
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.set_focus();
            focus();
        }
    }
    place(app);
    tell(app);
}
/// Sort la page du mini-lecteur, puis ferme sa fenêtre.
fn mini_drop(app: &AppHandle, id: u64) {
    if with(|b| b.mini.take_if(|(tab, _)| *tab == id)).is_none() {
        return;
    }
    if let (Some(view), Some(parent)) = (view(id), app.get_webview_window("main").and_then(|window| window.hwnd().ok())) {
        unsafe {
            let _ = view.SetIsVisible(false);
            let _ = view.SetParentWindow(HWND(parent.0));
            if let Ok(page) = view.CoreWebView2() {
                run(&page, "document.fullscreenElement&&document.exitFullscreen()");
            }
        }
    }
    if let Some(window) = mini::window(app) {
        let _ = window.destroy();
    }
}
/// L'interface d'une fenêtre reste derrière : sans ça, elle recouvre les pages.
fn behind(parent: HWND) {
    unsafe {
        if let Ok(ui) = FindWindowExW(Some(parent), None, w!("WRY_WEBVIEW"), None) {
            let _ = SetWindowPos(ui, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

fn finder(page: &ICoreWebView2) -> Option<ICoreWebView2Find> {
    unsafe { page.cast::<ICoreWebView2_28>().ok()?.Find() }.ok()
}
fn find(app: &AppHandle, page: &ICoreWebView2, text: &str) -> Result<()> {
    let finder = finder(page).ok_or(E_POINTER)?;
    let engine: ICoreWebView2Environment15 = with(|b| b.engine.clone()).ok_or(E_POINTER)?.cast()?;
    let me = app.clone();
    let found = finder.clone();
    unsafe {
        let options = engine.CreateFindOptions()?;
        options.SetFindTerm(&HSTRING::from(text))?;
        options.SetSuppressDefaultFindDialog(true)?;
        options.SetShouldHighlightAllMatches(true)?;
        finder.Start(&options, &FindStartCompletedHandler::create(Box::new(move |_| {
            tell_found(&me, &found);
            Ok(())
        })))
    }
}
fn tell_found(app: &AppHandle, find: &ICoreWebView2Find) {
    let (mut at, mut count) = (0, 0);
    unsafe {
        let _ = find.ActiveMatchIndex(&mut at);
        let _ = find.MatchCount(&mut count);
    }
    let _ = app.emit_to("main", "found", serde_json::json!({ "at": at, "count": count }));
}

fn keep_passwords(page: &ICoreWebView2, on: bool) -> Result<()> {
    unsafe { page.Settings()?.cast::<ICoreWebView2Settings4>()?.SetIsPasswordAutosaveEnabled(on) }
}
/// Les mots de passe sont rangés avec les données des sites. Si aucun site n'est ouvert, on ouvre une page vide cachée.
fn forget_passwords(app: &AppHandle) -> Result<()> {
    fn clear(app: AppHandle, view: ICoreWebView2Controller, close: bool) -> Result<()> {
        unsafe {
            let profile = view.CoreWebView2()?.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile2>()?;
            let done = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
                let _ = app.emit_to("main", "forgotten", result.is_ok());
                if close {
                    let _ = view.Close();
                }
                Ok(())
            }));
            profile.ClearBrowsingData(COREWEBVIEW2_BROWSING_DATA_KINDS_PASSWORD_AUTOSAVE, &done)
        }
    }
    if let Some(view) = with(|b| b.tabs.iter().filter(|tab| !tab.private).find_map(|tab| tab.view.clone())) {
        return clear(app.clone(), view, false);
    }
    let window = app.get_webview_window("main").ok_or(E_POINTER)?;
    let me = app.clone();
    let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, view| {
        result?;
        let view = view.ok_or(E_POINTER)?;
        unsafe { view.SetIsVisible(false)? };
        clear(me, view, true)
    }));
    new_view(HWND(window.hwnd().map_err(|_| E_POINTER)?.0), false, &done)
}

/// Place le script anti-pubs de YouTube dans l'onglet, ou l'enlève si le bouclier y est coupé.
fn youtube(id: u64) {
    let Some(page) = view(id).and_then(|view| unsafe { view.CoreWebView2() }.ok()) else { return };
    let mut old = String::new();
    edit(id, |tab| old = std::mem::take(&mut tab.youtube));
    if !old.is_empty() {
        let _ = unsafe { page.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(old)) };
    }
    if shield::active("https://www.youtube.com/") {
        inject(&page, shield::YOUTUBE, move |script| edit(id, |tab| tab.youtube = script));
    }
}

/// Un script lancé avant ceux de la page. `done` reçoit son nom, pour l'enlever plus tard.
fn inject(page: &ICoreWebView2, script: &str, done: impl FnOnce(String) + 'static) {
    let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |result, name| {
        result?;
        done(name);
        Ok(())
    }));
    let _ = unsafe { page.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script), &done) };
}

/// Prépare ce qu'il faut cacher sur le site qui va s'ouvrir.
fn hide_ads(id: u64, page: &ICoreWebView2, url: &str) {
    let site = shield::host(url).unwrap_or_default();
    let old = with(|b| {
        let tab = b.tabs.iter_mut().find(|tab| tab.id == id)?;
        (tab.hiding.0 != site).then(|| std::mem::replace(&mut tab.hiding, (site, String::new())).1)
    });
    let Some(old) = old else { return };
    if !old.is_empty() {
        let _ = unsafe { page.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(old)) };
    }
    if let Some(script) = shield::hide(url) {
        inject(page, &script, move |script| edit(id, |tab| tab.hiding.1 = script));
    }
}

fn kind(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> &'static str {
    match context {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "sub_frame",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "xhr",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
        _ => "other",
    }
}

fn go(app: &AppHandle, id: u64, url: &str) {
    edit(id, |tab| {
        tab.url = url.into();
        tab.loading = true;
    });
    match view(id).and_then(|view| unsafe { view.CoreWebView2() }.ok()) {
        Some(page) => {
            let _ = unsafe { page.Navigate(&HSTRING::from(url)) };
            focus();
        }
        None => create(app, id, None),
    }
}

pub fn focus() {
    if let Some(view) = view(with(|b| b.active)) {
        let _ = unsafe { view.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
    }
}

fn show(app: &AppHandle, id: u64) {
    // Revenir à l'onglet d'une vidéo la ramène avec.
    mini_drop(app, id);
    let sleeping = with(|b| {
        let tab = b.tabs.iter().find(|tab| tab.id == id)?;
        b.active = id;
        Some(tab.view.is_none() && !tab.url.is_empty())
    });
    match sleeping {
        None => return,
        Some(true) => {
            edit(id, |tab| tab.loading = true);
            create(app, id, None);
        }
        Some(false) => {}
    }
    place(app);
    focus();
    tell(app);
}

fn close(app: &AppHandle, id: u64) {
    mini_drop(app, id);
    let (old, next) = with(|b| {
        let Some(at) = b.tabs.iter().position(|tab| tab.id == id) else { return (None, None) };
        let old = b.tabs.remove(at);
        if !old.url.is_empty() && !old.private {
            b.closed.push(old.url.clone());
            if b.closed.len() > 20 {
                b.closed.remove(0);
            }
        }
        if b.tabs.is_empty() {
            add(b, String::new(), false);
        }
        let next = (b.active == id).then(|| b.tabs[at.min(b.tabs.len() - 1)].id);
        (old.view, next)
    });
    if let Some(old) = old {
        drop_view(id, old);
    }
    if let Some(next) = next {
        full(app, false);
        show(app, next);
    }
    tell(app);
}

/// Montre la page de l'onglet ouvert à sa place, et cache les autres.
pub fn place(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else { return };
    let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) else { return };
    let small = window.is_minimized().unwrap_or(false);
    let (tabs, active, layout, full) = with(|b| {
        let tabs: Vec<_> = b.tabs.iter().filter_map(|tab| Some((tab.id, tab.view.clone()?, tab.drawn))).collect();
        (tabs, b.active, b.layout, b.full)
    });
    let edge = |value: f64| if full { 0 } else { (value * scale).round() as i32 };
    let area = RECT {
        left: edge(layout.side),
        top: edge(layout.top),
        right: size.width as i32 - edge(layout.side),
        bottom: size.height as i32 - edge(layout.bottom),
    };
    if let Ok(parent) = window.hwnd() {
        behind(HWND(parent.0));
    }
    let mini = with(|b| b.mini.map(|(id, _)| id));
    for (id, view, drawn) in tabs {
        if Some(id) == mini {
            edit(id, |tab| tab.hidden_since = None);
            continue;
        }
        let on = id == active && drawn && !small && (layout.visible || full);
        unsafe {
            if on && area.right > area.left && area.bottom > area.top {
                let _ = view.SetBounds(area);
            }
            let mut was = BOOL::default();
            let _ = view.IsVisible(&mut was);
            if was.as_bool() != on {
                let _ = view.SetIsVisible(on);
                // Un onglet caché rend la mémoire dont il n'a pas besoin.
                if let Ok(page) = view.CoreWebView2().and_then(|page| page.cast::<ICoreWebView2_19>()) {
                    let _ = page.SetMemoryUsageTargetLevel(if on {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    });
                }
            }
        }
        edit(id, |tab| tab.hidden_since = if on { None } else { tab.hidden_since.or(Some(Instant::now())) });
    }
}

fn pause_forgotten() {
    let forgotten: Vec<_> = with(|b| {
        let old = |tab: &&Tab| tab.hidden_since.is_some_and(|since| since.elapsed() > PAUSE_AFTER);
        b.tabs.iter().filter(old).filter_map(|tab| tab.view.clone()).collect()
    });
    for view in forgotten {
        unsafe {
            let Ok(page) = view.CoreWebView2() else { continue };
            let mut playing = BOOL::default();
            if let Ok(page) = page.cast::<ICoreWebView2_8>() {
                let _ = page.IsDocumentPlayingAudio(&mut playing);
            }
            // La page reprend toute seule là où elle en était quand on la remontre.
            if !playing.as_bool() && let Ok(page) = page.cast::<ICoreWebView2_3>() {
                let _ = page.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
            }
        }
    }
}

/// La vidéo remplit la fenêtre, quelle que soit sa taille. Agrandir la fenêtre reste au choix de la personne.
fn full(app: &AppHandle, on: bool) {
    if with(|b| std::mem::replace(&mut b.full, on)) == on {
        return;
    }
    place(app);
    tell(app);
}

/// Une page demande une nouvelle fenêtre : elle devient un onglet, relié à la page d'origine.
struct Asked(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral);

fn create(app: &AppHandle, id: u64, asked: Option<Asked>) {
    if let Err(error) = try_create(app, id, asked) {
        eprintln!("onglet : {error}");
        edit(id, |tab| tab.loading = false);
    }
}
fn try_create(app: &AppHandle, id: u64, asked: Option<Asked>) -> Result<()> {
    let window = app.get_webview_window("main").ok_or(E_POINTER)?;
    let hwnd = HWND(window.hwnd().map_err(|_| E_POINTER)?.0);
    let app = app.clone();
    let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, view| {
        let ready = result.and_then(|()| view.ok_or_else(|| E_POINTER.into())).and_then(|view| {
            // Fermé pendant la création.
            if !with(|b| b.tabs.iter().any(|tab| tab.id == id && tab.view.is_none())) {
                return unsafe { view.Close() };
            }
            unsafe { view.SetIsVisible(false)? };
            let page = unsafe { view.CoreWebView2()? };
            prepare(&app, id, &view, &page)?;
            edit(id, |tab| tab.view = Some(view));
            youtube(id);
            match &asked {
                Some(Asked(args, _)) => unsafe { args.SetNewWindow(&page) },
                None => {
                    let url = with(|b| b.tabs.iter().find(|tab| tab.id == id).map(|tab| tab.url.clone()));
                    unsafe { page.Navigate(&HSTRING::from(url.unwrap_or_default())) }
                }
            }
        });
        if let Some(Asked(args, deferral)) = &asked {
            unsafe {
                let _ = args.SetHandled(true);
                let _ = deferral.Complete();
            }
        }
        if ready.is_err() {
            edit(id, |tab| tab.loading = false);
        }
        place(&app);
        focus();
        tell(&app);
        Ok(())
    }));
    new_view(hwnd, with(|b| b.tabs.iter().any(|tab| tab.id == id && tab.private)), &done)
}
fn new_view(hwnd: HWND, private: bool, done: &ICoreWebView2CreateCoreWebView2ControllerCompletedHandler) -> Result<()> {
    let engine: ICoreWebView2Environment10 = with(|b| b.engine.clone()).ok_or(E_POINTER)?.cast()?;
    unsafe {
        let options = engine.CreateCoreWebView2ControllerOptions()?;
        // Cookies et données des sites à part de ceux de l'appli.
        options.SetProfileName(&HSTRING::from("web"))?;
        options.SetIsInPrivateModeEnabled(private)?;
        engine.CreateCoreWebView2ControllerWithOptions(hwnd, &options, done)
    }
}

pub fn read(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut text = PWSTR::null();
    if get(&mut text).is_ok() { take_pwstr(text) } else { String::new() }
}

fn prepare(app: &AppHandle, id: u64, view: &ICoreWebView2Controller, page: &ICoreWebView2) -> Result<()> {
    let mut token = 0;
    unsafe {
        let settings = page.Settings()?;
        // Les pages ne peuvent pas parler à l'appli.
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        let private = with(|b| b.tabs.iter().any(|tab| tab.id == id && tab.private));
        keep_passwords(page, !private && with(|b| b.passwords))?;
        inject(page, BACKGROUND, |_| ());
        page.cast::<ICoreWebView2_4>()?.add_FrameCreated(
            &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                let Some(frame) = args.and_then(|args| args.Frame().ok()?.cast::<ICoreWebView2Frame2>().ok()) else { return Ok(()) };
                edit(id, |tab| {
                    tab.frames.retain(|frame| {
                        let mut gone = BOOL::default();
                        frame.IsDestroyed(&mut gone).is_ok() && !gone.as_bool()
                    });
                    tab.frames.push(frame);
                });
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.cast::<ICoreWebView2_8>()?.add_IsDocumentPlayingAudioChanged(
            &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |page, _| {
                let on = page.is_some_and(|page| playing(&page));
                edit(id, |tab| {
                    tab.sound = match (on, tab.sound) {
                        (true, _) => Sound::On,
                        (false, Sound::On) => Sound::None,
                        (false, other) => other,
                    }
                });
                tell(&me);
                Ok(())
            })),
            &mut token,
        )?;
        if let Some(find) = finder(page) {
            let me = app.clone();
            find.add_MatchCountChanged(&FindMatchCountChangedEventHandler::create(Box::new(move |find, _| {
                if let Some(find) = find && with(|b| b.active == id) {
                    tell_found(&me, &find);
                }
                Ok(())
            })), &mut token)?;
            let me = app.clone();
            find.add_ActiveMatchIndexChanged(&FindActiveMatchIndexChangedEventHandler::create(Box::new(move |find, _| {
                if let Some(find) = find && with(|b| b.active == id) {
                    tell_found(&me, &find);
                }
                Ok(())
            })), &mut token)?;
        }
        let profile = page.cast::<ICoreWebView2_13>()?.Profile()?;
        profile.SetPreferredColorScheme(COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK)?;

        panel::menus(app, view, true)?;
        let me = app.clone();
        let moved = FocusChangedEventHandler::create(Box::new(move |_, _| {
            panel::check_active(&me);
            Ok(())
        }));
        view.add_GotFocus(&moved, &mut token)?;
        view.add_LostFocus(&moved, &mut token)?;
        downloads::watch(app, id, private, page)?;
        // Chaque requête de la page passe par le bouclier.
        let me = app.clone();
        page.cast::<ICoreWebView2_22>()?.AddWebResourceRequestedFilterWithRequestSourceKinds(
            w!("*"),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
        )?;
        page.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let request = args.Request()?;
                let url = read(|text| request.Uri(text));
                let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut context)?;
                let (going, engine) = with(|b| {
                    let going = b.tabs.iter().find(|tab| tab.id == id).map(|tab| tab.going.clone());
                    (going.unwrap_or_default(), b.engine.clone())
                });
                let main = context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                    && url.split('#').next() == going.split('#').next();
                let Some(engine) = engine.filter(|_| !main) else { return Ok(()) };
                let method = read(|text| request.Method(text));
                let Some((kind, body)) = shield::check(&url, &going, kind(context), &method) else { return Ok(()) };
                let (code, headers, body) = if kind.is_empty() {
                    (403, String::new(), None)
                } else {
                    (200, format!("Content-Type: {kind}\r\nAccess-Control-Allow-Origin: *"), SHCreateMemStream(Some(&body)))
                };
                let answer = engine.CreateWebResourceResponse(body.as_ref(), code, w!("Bloque"), &HSTRING::from(headers))?;
                args.SetResponse(&answer)?;
                edit(id, |tab| tab.blocked += 1);
                // Le compteur n'a pas besoin de bouger cent fois par seconde.
                let now = Instant::now();
                if with(|b| b.told.is_none_or(|last| now - last > Duration::from_millis(300))) {
                    with(|b| b.told = Some(now));
                    tell(&me);
                }
                Ok(())
            })),
            &mut token,
        )?;
        page.cast::<ICoreWebView2_2>()?.add_DOMContentLoaded(
            &DOMContentLoadedEventHandler::create(Box::new(move |page, _| {
                if let Some(page) = page {
                    hide_named(&page);
                }
                Ok(())
            })),
            &mut token,
        )?;

        let me = app.clone();
        page.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |page, args| {
                let url = args.map(|args| read(|text| args.Uri(text))).unwrap_or_default();
                if let Some(page) = &page {
                    hide_ads(id, page, &url);
                }
                edit(id, |tab| {
                    tab.going = url.clone();
                    tab.blocked = 0;
                    if tab.sound == Sound::Off {
                        tab.sound = Sound::None;
                    }
                    tab.loading = true;
                    if tab.title.is_empty() {
                        tab.title = url;
                    }
                });
                tell(&me);
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_ContentLoading(
            &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                let first = with(|b| {
                    let tab = b.tabs.iter_mut().find(|tab| tab.id == id)?;
                    Some(!std::mem::replace(&mut tab.drawn, true))
                });
                if first == Some(true) {
                    place(&me);
                    if with(|b| b.active == id) {
                        focus();
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |page, _| {
                if let Some(page) = page {
                    hide_named(&page);
                }
                edit(id, |tab| {
                    tab.loading = false;
                    tab.drawn = true;
                });
                place(&me);
                tell(&me);
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |page, _| {
                let Some(page) = page else { return Ok(()) };
                let url = read(|text| page.Source(text));
                edit(id, |tab| {
                    let site = |url: &str| url.split('/').nth(2).map(str::to_owned);
                    if site(&tab.url) != site(&url) {
                        tab.icon.clear();
                    }
                    tab.url = url;
                });
                tell(&me);
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |page, _| {
                let Some(page) = page else { return Ok(()) };
                let (mut back, mut forward) = (BOOL::default(), BOOL::default());
                page.CanGoBack(&mut back)?;
                page.CanGoForward(&mut forward)?;
                edit(id, |tab| (tab.back, tab.forward) = (back.as_bool(), forward.as_bool()));
                tell(&me);
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |page, _| {
                let title = page.map(|page| read(|text| page.DocumentTitle(text))).unwrap_or_default();
                edit(id, |tab| tab.title = title.chars().take(200).collect());
                tell(&me);
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.cast::<ICoreWebView2_15>()?.add_FaviconChanged(
            &FaviconChangedEventHandler::create(Box::new(move |page, _| {
                let Some(page) = page.and_then(|page| page.cast::<ICoreWebView2_15>().ok()) else { return Ok(()) };
                let me = me.clone();
                page.GetFavicon(
                    COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG,
                    &GetFaviconCompletedHandler::create(Box::new(move |_, image| {
                        let data = image.map(|image| bytes(&image)).unwrap_or_default();
                        if !data.is_empty() {
                            let icon = format!("data:image/png;base64,{}", BASE64_STANDARD.encode(data));
                            edit(id, |tab| tab.icon = icon);
                            tell(&me);
                        }
                        Ok(())
                    })),
                )
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |page, _| {
                let Some(page) = page else { return Ok(()) };
                let mut on = BOOL::default();
                page.ContainsFullScreenElement(&mut on)?;
                match with(|b| b.mini) {
                    // La vidéo remplit le mini-lecteur ; si elle en sort (Échap), elle revient dans son onglet.
                    Some((tab, was)) if tab == id => {
                        if on.as_bool() {
                            with(|b| b.mini = Some((id, true)));
                        } else if was {
                            later(&me, |app| mini_end(app, true));
                        }
                    }
                    _ if with(|b| b.active == id) => full(&me, on.as_bool()),
                    _ => {}
                }
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                later(&me, move |app| close(app, id));
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut wanted = BOOL::default();
                args.IsUserInitiated(&mut wanted)?;
                let url = read(|text| args.Uri(text));
                // Une fenêtre que personne n'a demandée : c'est une pub.
                if !wanted.as_bool() || !(url.starts_with("http") || url.is_empty() || url == "about:blank") {
                    return args.SetHandled(true);
                }
                // Ctrl + clic : l'onglet s'ouvre derrière.
                let behind = GetKeyState(VK_CONTROL.0.into()) < 0;
                let asked = Asked(args.clone(), args.GetDeferral()?);
                let new = with(|b| {
                    let private = b.tabs.iter().any(|tab| tab.id == id && tab.private);
                    let new = add(b, if url.is_empty() { "about:blank".into() } else { url }, private);
                    b.tabs.iter_mut().filter(|tab| tab.id == new).for_each(|tab| tab.asked = true);
                    if !behind {
                        b.active = new;
                    }
                    new
                });
                // Après cet événement : créer une page pendant peut tout bloquer.
                HELD.with_borrow_mut(|held| held.push((new, asked)));
                later(&me, |app| {
                    for (id, asked) in HELD.take() {
                        create(app, id, Some(asked));
                    }
                    place(app);
                    tell(app);
                });
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        page.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(args) = args {
                    args.ProcessFailedKind(&mut kind)?;
                }
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                    edit(id, |tab| tab.title = "Cette page a planté : recharge-la".into());
                    tell(&me);
                }
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        view.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut kind, mut key) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0);
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
                let held = |key: u16| GetKeyState(key.into()) < 0;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                    return Ok(());
                }
                // Les mêmes raccourcis que dans l'interface, qui les traite.
                let (ctrl, shift) = (held(VK_CONTROL.0), held(VK_SHIFT.0));
                let name = match (ctrl, key) {
                    (false, 0x7A) => "F11".into(),
                    (false, 0x72) => "F3".into(),
                    (true, 0x09) => "Tab".into(),
                    (true, 0x4E) if shift => "n".into(),
                    (true, 0x31..=0x39 | 0x44 | 0x46 | 0x47 | 0x4A | 0x4C | 0x54 | 0x57) => {
                        char::from(key as u8).to_ascii_lowercase().to_string()
                    }
                    _ => return Ok(()),
                };
                args.SetHandled(true)?;
                let _ = me.emit_to("main", "shortcut", serde_json::json!({ "key": name, "shift": shift }));
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}
/// Cherche dans la page les emplacements de pub aux noms connus, et les cache.
fn hide_named(page: &ICoreWebView2) {
    let url = read(|text| unsafe { page.Source(text) });
    if !url.starts_with("http") || !shield::any(&url) {
        return;
    }
    let me = page.clone();
    let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, names| {
        if let Some(script) = shield::hide_named(&url, &names) {
            let nothing = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = unsafe { me.ExecuteScript(&HSTRING::from(script), &nothing) };
        }
        Ok(())
    }));
    let _ = unsafe { page.ExecuteScript(&HSTRING::from(shield::NAMES), &done) };
}

thread_local! {
    static HELD: RefCell<Vec<(u64, Asked)>> = RefCell::default();
}

fn drop_view(id: u64, view: ICoreWebView2Controller) {
    unsafe {
        if downloads::busy(id) {
            let _ = view.SetIsVisible(false);
            if let Ok(page) = view.CoreWebView2().and_then(|page| page.cast::<ICoreWebView2_8>()) {
                let _ = page.SetIsMuted(true);
            }
            with(|b| b.parked.push((id, view)));
        } else {
            let _ = view.Close();
        }
    }
}
/// Un téléchargement vient de finir : son onglet, s'il est déjà fermé, peut vraiment partir.
pub fn downloaded(app: &AppHandle, id: u64) {
    if !downloads::busy(id) {
        later(app, move |_| {
            let done: Vec<_> = with(|b| b.parked.extract_if(.., |(tab, _)| *tab == id).collect());
            for (_, view) in done {
                let _ = unsafe { view.Close() };
            }
        });
    }
}

/// Un onglet ouvert seulement pour télécharger n'a rien à montrer : il se referme.
pub fn downloading(app: &AppHandle, id: u64) {
    let empty = with(|b| b.tabs.len() > 1 && b.tabs.iter().any(|tab| tab.id == id && tab.asked && !tab.drawn));
    if empty {
        later(app, move |app| close(app, id));
    }
}

/// Au prochain tour du fil principal, jamais pendant l'événement en cours.
pub fn later(app: &AppHandle, work: impl FnOnce(&AppHandle) + Send + 'static) {
    let app = app.clone();
    std::thread::spawn(move || {
        let me = app.clone();
        let _ = app.run_on_main_thread(move || work(&me));
    });
}

fn bytes(stream: &IStream) -> Vec<u8> {
    let mut data = Vec::new();
    let mut part = [0u8; 4096];
    let Ok(stream) = stream.cast::<ISequentialStream>() else { return data };
    while data.len() < MAX_ICON {
        let mut size = 0;
        let read = unsafe { stream.Read(part.as_mut_ptr().cast(), part.len() as u32, Some(&mut size)) };
        if read.is_err() || size == 0 {
            return data;
        }
        data.extend(&part[..size as usize]);
    }
    // Trop grande pour une icône.
    Vec::new()
}

