//! Les notifications de Windows, pour les messages et les appels.
use tauri::{AppHandle, Emitter, Manager};
use tauri_winrt_notification::{Sound, Toast};

/// Donne à Windows le nom à afficher, même pour une version lancée sans installation.
pub fn register(app: &AppHandle) {
    let (id, name) = (&app.config().identifier, app.package_info().name.clone());
    let path = format!("Software\\Classes\\AppUserModelId\\{id}");
    let done = windows_registry::CURRENT_USER.create(path).and_then(|key| key.set_string("DisplayName", name));
    if let Err(error) = done {
        eprintln!("notifications : {error}");
    }
}

/// Un clic ramène Palabre devant, sur la discussion de `user`. `quiet` : l'appel sonne déjà dans l'appli.
pub fn show(app: AppHandle, user: i64, title: &str, text: &str, quiet: bool) -> Result<(), String> {
    let short = |text: &str, max: usize| text.chars().take(max).collect::<String>();
    Toast::new(&app.config().identifier)
        .title(&short(title, 40))
        .text1(&short(text, 160))
        .sound(if quiet { None } else { Some(Sound::Default) })
        .on_activated(move |_| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
            let _ = app.emit("open-talk", user);
            Ok(())
        })
        .show()
        .map_err(|error| format!("Notification impossible : {error}"))
}
