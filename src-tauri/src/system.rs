//! Palabre dans la liste des navigateurs de Windows. Le choix final se fait toujours dans les réglages de Windows.
use tauri::{AppHandle, Emitter};
use windows::Win32::{
    Foundation::ERROR_SUCCESS,
    System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW},
    UI::{
        Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellExecuteW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};
use windows_core::{HSTRING, PWSTR, w};

/// Les versions d'essai ont leur propre nom : elles ne prennent pas la place de la vraie.
fn name(app: &AppHandle) -> String {
    match app.config().identifier.rsplit('.').next() {
        None | Some("desktop") => "Palabre".into(),
        Some(other) => format!("Palabre-{other}"),
    }
}
fn exe() -> Option<String> {
    Some(std::env::current_exe().ok()?.to_string_lossy().into_owned())
}

/// Est-ce Palabre qui ouvre les liens ?
pub fn is_default() -> bool {
    let mut text = [0u16; 1024];
    let mut size = text.len() as u32;
    let found = unsafe {
        AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, w!("https"), w!("open"), Some(PWSTR(text.as_mut_ptr())), &mut size)
    };
    let found = found.is_ok().then(|| String::from_utf16_lossy(&text[..(size as usize).saturating_sub(1).min(text.len())]));
    found.zip(exe()).is_some_and(|(found, exe)| found.eq_ignore_ascii_case(&exe))
}

/// Inscrit Palabre auprès de Windows, seulement pour cette session Windows (rien pour les autres comptes du PC).
/// L'installeur enlève tout ça à la désinstallation (installer.nsh).
fn register(app: &AppHandle) -> bool {
    let Some(exe) = exe() else { return false };
    let name = name(app);
    let class = format!("{name}URL");
    let client = format!(r"Software\Clients\StartMenuInternet\{name}");
    let icon = format!("\"{exe}\",0");
    let keys = [
        (format!(r"Software\Classes\{class}"), "", "Page web".to_owned()),
        (format!(r"Software\Classes\{class}"), "URL Protocol", String::new()),
        (format!(r"Software\Classes\{class}\DefaultIcon"), "", icon.clone()),
        (format!(r"Software\Classes\{class}\shell\open\command"), "", format!("\"{exe}\" \"%1\"")),
        (client.clone(), "", name.clone()),
        (format!(r"{client}\DefaultIcon"), "", icon.clone()),
        (format!(r"{client}\shell\open\command"), "", format!("\"{exe}\"")),
        (format!(r"{client}\Capabilities"), "ApplicationName", name.clone()),
        (format!(r"{client}\Capabilities"), "ApplicationDescription", "Navigateur web léger".to_owned()),
        (format!(r"{client}\Capabilities"), "ApplicationIcon", icon),
        (format!(r"{client}\Capabilities\StartMenu"), "StartMenuInternet", name.clone()),
        (format!(r"{client}\Capabilities\URLAssociations"), "http", class.clone()),
        (format!(r"{client}\Capabilities\URLAssociations"), "https", class),
        (r"Software\RegisteredApplications".to_owned(), &name, format!(r"{client}\Capabilities")),
    ];
    let done = keys.iter().all(|(key, value, text)| {
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let size = (text.len() * 2) as u32;
        let result = unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(*value), REG_SZ.0, Some(text.as_ptr().cast()), size)
        };
        result == ERROR_SUCCESS
    });
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    done
}

/// Inscrit Palabre, puis ouvre la page de Windows où la personne choisit.
pub fn ask(app: &AppHandle) {
    let page = if register(app) {
        format!("ms-settings:defaultapps?registeredAppUser={}", name(app))
    } else {
        "ms-settings:defaultapps".into()
    };
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(page), None, None, SW_SHOWNORMAL) };
}

pub fn tell(app: &AppHandle) {
    let _ = app.emit_to("main", "default", is_default());
}
