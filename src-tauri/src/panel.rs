//! La petite fenêtre posée au-dessus des sites : le menu du clic droit et les téléchargements.
//! Les pages recouvrent l'interface, qui ne peut donc rien dessiner par-dessus elles-mêmes.
use crate::{downloads, tabs};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_APPS, VK_ESCAPE, VK_F10, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{
            GetCursorPos, GetForegroundWindow, GetWindowRect, HWND_TOP, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
        },
    },
};
use windows_core::{BOOL, Interface, Result};

/// Le vide autour du panneau, pour son ombre (le même que dans popup.css).
const MARGIN: f64 = 16.0;

struct Menu {
    args: ICoreWebView2ContextMenuRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    /// Demandé dans un site, ou dans l'interface.
    page: bool,
}
#[derive(Default)]
struct Panel {
    /// Prêt à dessiner : avant, on laisse le menu d'origine.
    ready: bool,
    menu: Option<Menu>,
    /// Numéro de ce qui est affiché, pour ne pas fermer le suivant à sa place.
    turn: u32,
    at: POINT,
    /// Les téléchargements s'accrochent par leur coin droit, et ne prennent pas toujours le clavier.
    corner: bool,
    /// Les propositions restent sous la barre d'adresse, sans jamais prendre le clavier.
    below: bool,
    focus: bool,
    open: bool,
}
thread_local! {
    static PANEL: RefCell<Panel> = RefCell::default();
}

/// Le panneau à refermer au prochain clic ailleurs (son numéro), ou zéro.
static WATCHED: AtomicU32 = AtomicU32::new(0);

/// Referme le panneau dès qu'on clique ailleurs, même dans une autre appli.
/// Windows ne prévient pas toujours d'un clic dans un site : on regarde donc la souris, seulement tant qu'il est ouvert.
fn watch(app: &AppHandle, handle: HWND, turn: u32, margin: i32) {
    if WATCHED.swap(turn, Ordering::SeqCst) == turn {
        return;
    }
    let app = app.clone();
    let handle = handle.0 as isize;
    std::thread::spawn(move || {
        let pressed = |key: u16| unsafe { GetAsyncKeyState(key.into()) } != 0;
        let buttons = [VK_LBUTTON.0, VK_RBUTTON.0, VK_MBUTTON.0];
        // Oublie le clic qui vient d'ouvrir le panneau.
        let mut before = buttons.map(pressed).contains(&true) | pressed(VK_ESCAPE.0);
        while WATCHED.load(Ordering::SeqCst) == turn {
            std::thread::sleep(Duration::from_millis(25));
            let click = buttons.map(pressed).contains(&true);
            let escape = pressed(VK_ESCAPE.0);
            let held = std::mem::replace(&mut before, click || escape);
            if held || !(click || escape) {
                continue;
            }
            let (mut at, mut area) = (POINT::default(), RECT::default());
            let known = unsafe { GetCursorPos(&mut at).and(GetWindowRect(HWND(handle as _), &mut area)) }.is_ok();
            let inside = known
                && (area.left + margin..area.right - margin).contains(&at.x)
                && (area.top + margin..area.bottom - margin).contains(&at.y);
            if escape || !inside {
                let _ = app.emit_to("popup", "close", ());
                // Une seule fois : un clic droit ailleurs va ouvrir le menu suivant.
                let _ = WATCHED.compare_exchange(turn, 0, Ordering::SeqCst, Ordering::SeqCst);
            }
        }
    });
}

#[derive(Serialize, Clone)]
struct Item {
    id: i32,
    name: String,
    label: String,
    keys: String,
    kind: &'static str,
    on: bool,
    checked: bool,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Action {
    Ready,
    /// Le contenu est dessiné : on montre la fenêtre à sa taille.
    Place { width: f64, height: f64 },
    Pick { id: i32 },
    Hidden { turn: u32 },
    Open { id: u64 },
    Folder { id: Option<u64> },
    Trash { id: u64 },
    Pause { id: u64 },
    Resume { id: u64 },
    Cancel { id: u64 },
    Clear,
    Refresh,
    /// Une proposition cliquée.
    Choose { index: u32 },
}
/// Le côté d'où le panneau grandit.
#[derive(Serialize, Default)]
pub struct Side {
    right: bool,
    bottom: bool,
}

pub fn setup(app: &AppHandle, main: &WebviewWindow) -> tauri::Result<()> {
    let mut popup = WebviewWindowBuilder::new(app, "popup", WebviewUrl::App("popup.html".into()))
        .title("Palabre")
        .parent(main)?
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .inner_size(300.0, 300.0);
    // Le même moteur que la fenêtre principale : il refuse des réglages différents.
    if let Some(args) = app.config().app.windows.first().and_then(|window| window.additional_browser_args.clone()) {
        popup = popup.additional_browser_args(&args);
    }
    popup.build()?;
    let me = app.clone();
    main.with_webview(move |ui| {
        if let Err(error) = menus(&me, &ui.controller(), false) {
            eprintln!("menu : {error}");
        }
    })
}

fn popup(app: &AppHandle) -> Option<(WebviewWindow, HWND)> {
    let window = app.get_webview_window("popup")?;
    let handle = HWND(window.hwnd().ok()?.0);
    Some((window, handle))
}

/// Remplace le menu du clic droit d'une page par le nôtre, avec les mêmes commandes.
pub fn menus(app: &AppHandle, view: &ICoreWebView2Controller, page: bool) -> Result<()> {
    let app = app.clone();
    let parent = view.clone();
    let mut token = 0;
    unsafe {
        view.CoreWebView2()?.cast::<ICoreWebView2_11>()?.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                if !PANEL.with_borrow(|p| p.ready) {
                    return Ok(());
                }
                let mut editable = BOOL::default();
                args.ContextMenuTarget()?.IsEditable(&mut editable)?;
                let mut items = read_items(&args.MenuItems()?)?;
                if !page {
                    // Dans l'interface, seulement de quoi écrire : « Actualiser » n'y a pas de sens.
                    items.retain(|item| {
                        let writing = ["undo", "redo", "cut", "copy", "paste", "pasteAndMatchStyle", "selectAll"];
                        editable.as_bool() && writing.contains(&item.name.as_str())
                    });
                }
                args.SetHandled(true)?;
                if items.is_empty() {
                    return Ok(());
                }
                let mut at = POINT::default();
                let held = |key: u16| GetKeyState(key.into()) < 0;
                if held(VK_APPS.0) || held(VK_F10.0) || GetCursorPos(&mut at).is_err() {
                    let (mut area, mut hwnd) = (RECT::default(), HWND::default());
                    args.Location(&mut at)?;
                    parent.Bounds(&mut area)?;
                    parent.ParentWindow(&mut hwnd)?;
                    at.x += area.left;
                    at.y += area.top;
                    let _ = ClientToScreen(hwnd, &mut at);
                }
                let menu = Menu { deferral: args.GetDeferral()?, args, page };
                let (old, turn) = PANEL.with_borrow_mut(|p| {
                    p.turn += 1;
                    (p.at, p.corner, p.focus, p.below) = (at, false, true, false);
                    (p.menu.replace(menu), p.turn)
                });
                finish(old, None);
                let _ = app.emit_to("popup", "menu", serde_json::json!({ "turn": turn, "items": items }));
                Ok(())
            })),
            &mut token,
        )
    }
}

fn read_items(list: &ICoreWebView2ContextMenuItemCollection) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    unsafe {
        let mut count = 0;
        list.Count(&mut count)?;
        for index in 0..count {
            let item = list.GetValueAtIndex(index)?;
            let (mut id, mut kind) = (0, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default());
            let (mut on, mut checked) = (BOOL::default(), BOOL::default());
            item.CommandId(&mut id)?;
            item.Kind(&mut kind)?;
            item.IsEnabled(&mut on)?;
            item.IsChecked(&mut checked)?;
            let submenu = kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU;
            items.push(Item {
                id,
                name: tabs::read(|text| item.Name(text)),
                label: tabs::read(|text| item.Label(text)).replace('&', ""),
                keys: tabs::read(|text| item.ShortcutKeyDescription(text)),
                kind: match kind {
                    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR => "separator",
                    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU => "submenu",
                    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_CHECK_BOX | COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_RADIO => "check",
                    _ => "command",
                },
                on: on.as_bool(),
                checked: checked.as_bool(),
                items: if submenu { read_items(&item.Children()?)? } else { Vec::new() },
            });
        }
    }
    Ok(items)
}

/// Rend la main au site, avec la commande choisie s'il y en a une.
fn finish(menu: Option<Menu>, chosen: Option<i32>) {
    let Some(menu) = menu else { return };
    unsafe {
        if let Some(id) = chosen {
            let _ = menu.args.SetSelectedCommandId(id);
        }
        let _ = menu.deferral.Complete();
    }
}

/// Ouvre les téléchargements sous leur bouton : `right` et `top` en pixels de l'interface.
pub fn downloads(app: &AppHandle, right: f64, top: f64, focus: bool) {
    let Some(main) = app.get_webview_window("main") else { return };
    let (Ok(corner), Ok(scale)) = (main.inner_position(), main.scale_factor()) else { return };
    let old = PANEL.with_borrow_mut(|p| {
        // Un menu ouvert ne doit pas être remplacé par un téléchargement qui commence.
        if !p.ready || (!focus && p.open) {
            return None;
        }
        p.turn += 1;
        p.at = POINT { x: corner.x + (right * scale) as i32, y: corner.y + (top * scale) as i32 };
        (p.corner, p.focus, p.below) = (true, focus, false);
        Some((p.menu.take(), p.turn))
    });
    let Some((menu, turn)) = old else { return };
    finish(menu, None);
    let _ = app.emit_to("popup", "panel", serde_json::json!({ "turn": turn, "focus": focus }));
    downloads::tell(app);
}

/// Montre les propositions sous la barre d'adresse, ou les cache s'il n'y en a pas.
pub fn suggest(app: &AppHandle, left: f64, top: f64, width: f64, items: serde_json::Value, at: i32) {
    if items.as_array().is_none_or(Vec::is_empty) {
        // Un menu a pu les remplacer entre-temps : lui reste.
        if PANEL.with_borrow_mut(|p| std::mem::take(&mut p.below)) {
            let _ = app.emit_to("popup", "close", ());
        }
        return;
    }
    let Some(main) = app.get_webview_window("main") else { return };
    let (Ok(corner), Ok(scale)) = (main.inner_position(), main.scale_factor()) else { return };
    let (menu, turn) = PANEL.with_borrow_mut(|p| {
        p.turn += 1;
        p.at = POINT { x: corner.x + (left * scale) as i32, y: corner.y + (top * scale) as i32 };
        (p.corner, p.focus, p.below) = (false, false, true);
        (p.menu.take(), p.turn)
    });
    WATCHED.store(0, Ordering::SeqCst);
    finish(menu, None);
    let _ = app.emit_to("popup", "suggest", serde_json::json!({ "turn": turn, "width": width, "items": items, "at": at }));
}

/// Demande au panneau de se refermer, avec son animation.
pub fn close(app: &AppHandle) {
    if PANEL.with_borrow(|p| p.open) {
        let _ = app.emit_to("popup", "close", ());
    }
}

fn place(app: &AppHandle, width: f64, height: f64) -> Option<Side> {
    let (window, handle) = popup(app)?;
    let scale = app.get_webview_window("main")?.scale_factor().ok()?;
    let (at, corner, focus, below) = PANEL.with_borrow(|p| (p.at, p.corner, p.focus, p.below));
    let px = |value: f64| (value * scale).round() as i32;
    let (width, height, margin) = (px(width.clamp(40.0, 4000.0)), px(height.clamp(40.0, 1200.0)), px(MARGIN));
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut screen);
    }
    let area = screen.rcWork;
    // Le panneau visible commence après la marge ; s'il dépasse de l'écran, il s'ouvre de l'autre côté.
    let side = Side {
        right: corner || at.x + width - 2 * margin > area.right,
        bottom: !corner && !below && at.y + height - 2 * margin > area.bottom,
    };
    let x = if side.right { at.x - width + margin } else { at.x - margin };
    let y = if side.bottom { at.y - height + margin } else { at.y - margin };
    let x = x.clamp(area.left - margin, (area.right - width + margin).max(area.left - margin));
    let y = y.clamp(area.top - margin, (area.bottom - height + margin).max(area.top - margin));
    let turn = PANEL.with_borrow_mut(|p| {
        p.open = true;
        p.turn
    });
    unsafe {
        let _ = SetWindowPos(handle, Some(HWND_TOP), x, y, width, height, SWP_SHOWWINDOW | SWP_NOACTIVATE);
    }
    // Un téléchargement qui s'est montré tout seul repart tout seul.
    if focus {
        watch(app, handle, turn, margin);
        let _ = window.set_focus();
        check_active(app);
    }
    Some(side)
}

/// Est-on toujours dans Palabre ? Le clavier peut être dans un site ou dans un menu : on demande à Windows.
pub fn check_active(app: &AppHandle) {
    tabs::later(app, |app| {
        let front = unsafe { GetForegroundWindow() };
        let ours = |label| app.get_webview_window(label).and_then(|window| window.hwnd().ok()).is_some_and(|w| w.0 == front.0);
        let _ = app.emit_to("main", "active", ours("main") || ours("popup"));
    });
}

fn hide(app: &AppHandle) {
    WATCHED.store(0, Ordering::SeqCst);
    let was = PANEL.with_borrow_mut(|p| std::mem::take(&mut p.open));
    if let (true, Some((_, handle))) = (was, popup(app)) {
        let _ = unsafe { ShowWindow(handle, SW_HIDE) };
        check_active(app);
    }
}

fn act(app: &AppHandle, action: Action) -> Side {
    match action {
        Action::Ready => PANEL.with_borrow_mut(|p| p.ready = true),
        Action::Place { width, height } => return place(app, width, height).unwrap_or_default(),
        Action::Pick { id } => {
            let menu = PANEL.with_borrow_mut(|p| p.menu.take());
            hide(app);
            // Le clavier revient où il était, pour que « Coller » aille au bon endroit.
            match &menu {
                Some(menu) if menu.page => tabs::focus(),
                _ => {
                    if let Some(main) = app.get_webview_window("main") {
                        let _ = main.as_ref().set_focus();
                    }
                }
            }
            finish(menu, Some(id));
        }
        Action::Hidden { turn } => {
            if PANEL.with_borrow(|p| p.turn == turn) {
                hide(app);
                finish(PANEL.with_borrow_mut(|p| p.menu.take()), None);
            }
        }
        Action::Open { id } => downloads::open(id),
        Action::Folder { id } => downloads::folder(app, id),
        Action::Trash { id } => downloads::trash(app, id),
        Action::Pause { id } => downloads::pause(id, true),
        Action::Resume { id } => downloads::pause(id, false),
        Action::Cancel { id } => downloads::cancel(id),
        Action::Clear => downloads::clear(app),
        Action::Choose { index } => {
            hide(app);
            let _ = app.emit_to("main", "suggested", index);
        }
        Action::Refresh => downloads::tell(app),
    }
    Side::default()
}

/// Réservé à la petite fenêtre. Répond une fois l'action faite.
#[tauri::command(async)]
pub fn panel(app: AppHandle, window: tauri::Window, action: Action) -> Side {
    if window.label() != "popup" {
        return Side::default();
    }
    let (done, answer) = mpsc::channel();
    let me = app.clone();
    let _ = app.run_on_main_thread(move || _ = done.send(act(&me, action)));
    answer.recv().unwrap_or_default()
}
