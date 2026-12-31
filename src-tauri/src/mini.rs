//! Le mini-lecteur : une petite fenêtre à nous, au-dessus de tout, où l'on pose la page de la vidéo.
use crate::tabs;
use serde::Deserialize;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// La bande de boutons sous la vidéo, et le bord qui sert à changer la taille (les mêmes que dans mini.css).
pub const STRIP: f64 = 46.0;
pub const EDGE: f64 = 6.0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Ready,
    Toggle,
    Back,
    Close,
}

pub fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("mini")
}

/// Crée la fenêtre en bas à droite, à la forme de la vidéo, puis y pose la page.
pub fn open(app: &AppHandle, tab: u64, wide: f64, high: f64) {
    let app = app.clone();
    // Pas sur le fil principal : créer une fenêtre pendant un de ses événements peut tout bloquer.
    std::thread::spawn(move || {
        if let Some(old) = window(&app) {
            let _ = old.destroy();
        }
        let shape = if wide > 0.0 && high > 0.0 { (wide / high).clamp(0.4, 2.4) } else { 16.0 / 9.0 };
        let width = if shape > 1.0 { 400.0 } else { 250.0_f64 };
        let (outer, tall) = (width + 2.0 * EDGE, (width / shape).round() + EDGE + STRIP);
        let mut new = WebviewWindowBuilder::new(&app, "mini", WebviewUrl::App("mini.html".into()))
            .title("Palabre, mini-lecteur")
            .decorations(false)
            .shadow(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .inner_size(outer, tall)
            .min_inner_size(210.0, 170.0)
            .background_color(tauri::window::Color(24, 24, 27, 255));
        if let Some(main) = app.get_webview_window("main")
            && let Ok(Some(screen)) = main.current_monitor()
        {
            let (area, scale) = (screen.work_area(), screen.scale_factor());
            let end = |start: i32, size: u32| (f64::from(start) + f64::from(size)) / scale;
            new = new.position(
                end(area.position.x, area.size.width) - outer - 20.0,
                end(area.position.y, area.size.height) - tall - 20.0,
            );
        }
        if let Some(args) = app.config().app.windows.first().and_then(|window| window.additional_browser_args.clone()) {
            new = new.additional_browser_args(&args);
        }
        let made = new.build().is_ok();
        tabs::later(&app, move |app| tabs::mini_ready(app, tab, made));
    });
}

/// Réservé à la fenêtre du mini-lecteur.
#[tauri::command]
pub async fn mini(app: AppHandle, window: tauri::Window, action: Action) {
    if window.label() == "mini" {
        let me = app.clone();
        let _ = app.run_on_main_thread(move || match action {
            Action::Ready => tabs::tell(&me),
            Action::Toggle => tabs::mini_toggle(&me),
            Action::Back => tabs::mini_end(&me, true),
            Action::Close => tabs::mini_end(&me, false),
        });
    }
}
