mod address;
mod downloads;
mod ideas;
mod mini;
mod panel;
mod shield;
mod system;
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
        // En premier : si Palabre est déjà ouvert, c'est lui qui reçoit le lien et cette copie s'arrête.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            tabs::later(app, move |app| tabs::outside(app, args, true));
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(only_our_pages())
        .setup(|app| {
            let main = app.get_webview_window("main").ok_or("fenêtre absente")?;
            tabs::setup(&main)?;
            downloads::setup(app.handle());
            panel::setup(app.handle(), &main)?;
            shield::start(app.handle());
            tabs::outside(app.handle(), std::env::args().collect(), false);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![browse, focus_ui, ideas::ideas, mini::mini, panel::panel])
        .on_window_event(|window, event| {
            let app = window.app_handle();
            match (window.label(), event) {
                ("main", WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }) => {
                    panel::close(app);
                    tabs::place(app);
                }
                ("main", WindowEvent::Moved(_)) => panel::close(app),
                ("main", WindowEvent::Focused(_)) => panel::check_active(app),
                ("popup", WindowEvent::Focused(false)) => {
                    panel::close(app);
                    panel::check_active(app);
                }
                // Fermer la fenêtre sans en sortir la page la détruirait : on la ramène d'abord.
                ("mini", WindowEvent::CloseRequested { api, .. }) => {
                    api.prevent_close();
                    tabs::mini_end(app, false);
                }
                ("mini", WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Moved(_)) => {
                    tabs::mini_place(app);
                }
                ("main", WindowEvent::Destroyed) => app.exit(0),
                _ => {}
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
