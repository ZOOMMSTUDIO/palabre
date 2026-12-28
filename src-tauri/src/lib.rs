mod address;
mod shield;
#[cfg(windows)]
mod tabs;

use tauri::{Manager, WindowEvent};

/// Tout ce que l'interface demande aux onglets, dans l'ordre et sur le fil principal.
#[tauri::command]
async fn browse(app: tauri::AppHandle, action: tabs::Action) -> tauri::Result<()> {
    let me = app.clone();
    app.run_on_main_thread(move || tabs::act(&me, action))
}

/// Rend le clavier à l'interface, pour écrire dans la barre d'adresse.
#[tauri::command]
fn focus_ui(window: tauri::WebviewWindow) -> tauri::Result<()> {
    window.as_ref().set_focus()
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(only_our_pages())
        .setup(|app| {
            tabs::setup(&app.get_webview_window("main").ok_or("fenêtre absente")?)?;
            shield::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![browse, focus_ui])
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }) {
                tabs::place(window.app_handle());
            }
        })
        .run(tauri::generate_context!())
        .expect("erreur au lancement de Palabre");
}

/// La fenêtre de l'appli n'affiche que l'appli : les sites s'ouvrent dans les onglets, à part.
fn only_our_pages<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("pages")
        .on_navigation(|_, url| {
            url.scheme() == "tauri"
                || url.host_str() == Some("tauri.localhost")
                || (cfg!(debug_assertions) && url.host_str() == Some("localhost"))
        })
        .build()
}
