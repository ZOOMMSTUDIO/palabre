mod app;
mod db;
mod duckdns;
mod image;
mod link;
mod net;
mod server;
#[cfg(test)]
mod tests;

use tauri::{Manager, WindowEvent};

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| app::setup(app).map_err(Into::into))
        .invoke_handler(tauri::generate_handler![
            app::status,
            app::join,
            app::leave_server,
            app::sign_in,
            app::sign_out,
            app::request,
            app::host_start,
            app::host_stop,
            app::host_password,
            app::host_settings,
            app::open_link,
        ])
        .on_window_event(|window, event| {
            // Fenêtre réduite : on demande au moteur web de rendre la mémoire dont il n'a pas besoin.
            #[cfg(windows)]
            if matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(_)) {
                let low = window.is_minimized().unwrap_or(false);
                if let Some(webview) = window.get_webview_window(window.label()) {
                    let _ = webview.with_webview(move |view| set_low_memory(&view, low));
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("erreur au lancement de Palabre");
}

#[cfg(windows)]
fn set_low_memory(view: &tauri::webview::PlatformWebview, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    use windows_core::Interface;

    let level = if low {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    // Absent des très vieilles versions de WebView2 : dans ce cas on ne fait rien.
    unsafe {
        if let Ok(webview) = view.controller().CoreWebView2()
            && let Ok(webview) = webview.cast::<ICoreWebView2_19>()
        {
            let _ = webview.SetMemoryUsageTargetLevel(level);
        }
    }
}
