//! Les téléchargements : ceux en cours, et les derniers terminés, gardés d'un lancement à l'autre.
use crate::tabs;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::Win32::UI::{
    Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW,
        ShellExecuteW,
    },
    WindowsAndMessaging::SW_SHOWNORMAL,
};
use windows_core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

const KEPT: usize = 40;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
enum State {
    #[default]
    Running,
    Paused,
    Done,
    Failed,
    Cancelled,
    /// Terminé, mais le fichier n'est plus là.
    Gone,
}
#[derive(Clone, Serialize, Deserialize, Default)]
struct Download {
    id: u64,
    name: String,
    path: String,
    received: i64,
    /// Zéro ou moins : le site n'a pas dit la taille.
    total: i64,
    state: State,
    /// Pris dans un onglet privé : la liste l'oublie à la fermeture de Palabre.
    #[serde(skip)]
    private: bool,
    #[serde(skip)]
    tab: u64,
    #[serde(skip)]
    work: Option<ICoreWebView2DownloadOperation>,
}
#[derive(Default)]
struct Downloads {
    list: Vec<Download>,
    next: u64,
    told: Option<Instant>,
}
thread_local! {
    static DOWNLOADS: RefCell<Downloads> = RefCell::default();
}
fn edit<T>(id: u64, work: impl FnOnce(&mut Download) -> T) -> Option<T> {
    DOWNLOADS.with_borrow_mut(|d| d.list.iter_mut().find(|one| one.id == id).map(work))
}

fn saved(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_local_data_dir().ok()?.join("telechargements.json"))
}
pub fn setup(app: &AppHandle) {
    let list = saved(app).and_then(|file| fs::read(file).ok());
    let list: Vec<Download> = list.and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
    DOWNLOADS.with_borrow_mut(|d| {
        d.next = list.iter().map(|one| one.id).max().unwrap_or(0);
        d.list = list;
    });
}
fn save(app: &AppHandle) {
    let done: Vec<_> = DOWNLOADS.with_borrow(|d| d.list.iter().filter(|one| one.work.is_none() && !one.private).cloned().collect());
    if let (Some(file), Ok(text)) = (saved(app), serde_json::to_vec(&done)) {
        let _ = fs::write(file, text);
    }
}

pub fn tell(app: &AppHandle) {
    // Le moteur n'annonce pas toujours les derniers octets : on les lui demande.
    let running: Vec<_> = DOWNLOADS.with_borrow(|d| d.list.iter().filter_map(|one| Some((one.id, one.work.clone()?))).collect());
    for (id, work) in running {
        let mut received = 0;
        if unsafe { work.BytesReceived(&mut received) }.is_ok() {
            edit(id, |one| one.received = received);
        }
    }
    let list: Vec<_> = DOWNLOADS.with_borrow_mut(|d| {
        d.told = Some(Instant::now());
        for one in &mut d.list {
            if matches!(one.state, State::Done | State::Gone) {
                one.state = if Path::new(&one.path).is_file() { State::Done } else { State::Gone };
            }
        }
        d.list.clone()
    });
    for window in ["main", "popup"] {
        let _ = app.emit_to(window, "downloads", &list);
    }
}

pub fn watch(app: &AppHandle, tab: u64, private: bool, page: &ICoreWebView2) -> Result<()> {
    let app = app.clone();
    let mut token = 0;
    unsafe {
        page.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let work = args.DownloadOperation()?;
                let path = tabs::read(|text| args.ResultFilePath(text));
                let name = Path::new(&path).file_name().unwrap_or_default().to_string_lossy().into_owned();
                let mut total = 0;
                work.TotalBytesToReceive(&mut total)?;
                let id = DOWNLOADS.with_borrow_mut(|d| {
                    d.next += 1;
                    let one = Download { id: d.next, name, path, total, tab, private, work: Some(work.clone()), ..Default::default() };
                    d.list.insert(0, one);
                    d.list.truncate(KEPT);
                    d.next
                });
                follow(&app, tab, id, &work)?;
                args.SetHandled(true)?;
                tell(&app);
                let _ = app.emit_to("main", "download", ());
                tabs::downloading(&app, tab);
                Ok(())
            })),
            &mut token,
        )
    }
}

/// L'onglet a-t-il un téléchargement en cours ?
pub fn busy(tab: u64) -> bool {
    DOWNLOADS.with_borrow(|d| d.list.iter().any(|one| one.tab == tab && one.work.is_some()))
}

fn follow(app: &AppHandle, tab: u64, id: u64, work: &ICoreWebView2DownloadOperation) -> Result<()> {
    let mut token = 0;
    unsafe {
        let me = app.clone();
        work.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |work, _| {
                let Some(work) = work else { return Ok(()) };
                let mut received = 0;
                work.BytesReceived(&mut received)?;
                edit(id, |one| one.received = received);
                if DOWNLOADS.with_borrow(|d| d.told.is_none_or(|last| last.elapsed() > Duration::from_millis(120))) {
                    tell(&me);
                }
                Ok(())
            })),
            &mut token,
        )?;
        let me = app.clone();
        work.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |work, _| {
                let Some(work) = work else { return Ok(()) };
                let (mut state, mut reason) = Default::default();
                let mut received = 0;
                let mut again = BOOL::default();
                work.State(&mut state)?;
                work.InterruptReason(&mut reason)?;
                work.BytesReceived(&mut received)?;
                work.CanResume(&mut again)?;
                edit(id, |one| {
                    one.received = received;
                    one.state = match state {
                        COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => State::Done,
                        COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => match reason {
                            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => State::Paused,
                            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => State::Cancelled,
                            _ => State::Failed,
                        },
                        _ => State::Running,
                    };
                    if one.state == State::Done {
                        one.total = received;
                    }
                    if !matches!(one.state, State::Running | State::Paused) {
                        one.work = None;
                    }
                });
                save(&me);
                tell(&me);
                tabs::downloaded(&me, tab);
                Ok(())
            })),
            &mut token,
        )
    }
}

/// Le fichier d'un téléchargement terminé, s'il est encore là.
fn file(id: u64) -> Option<PathBuf> {
    let path = edit(id, |one| (one.work.is_none()).then(|| PathBuf::from(&one.path)))??;
    (path.is_absolute() && path.is_file()).then_some(path)
}
pub fn open(id: u64) {
    if let Some(path) = file(id) {
        // Comme un double-clic : Windows garde ses propres avertissements pour les programmes.
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_path()), None, None, SW_SHOWNORMAL) };
    }
}
pub fn folder(app: &AppHandle, id: Option<u64>) {
    let mut explorer = Command::new("explorer.exe");
    match id {
        Some(id) => match file(id) {
            Some(path) => _ = explorer.raw_arg(format!("/select,\"{}\"", path.display())),
            None => return,
        },
        None => match app.path().download_dir() {
            Ok(folder) => _ = explorer.arg(folder),
            Err(_) => return,
        },
    }
    let _ = explorer.spawn();
}
/// À la corbeille : on peut encore changer d'avis.
pub fn trash(app: &AppHandle, id: u64) {
    if let Some(path) = file(id) {
        let from: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0, 0]).collect();
        let mut work = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
            ..Default::default()
        };
        unsafe { SHFileOperationW(&mut work) };
    }
    tell(app);
}
fn work(id: u64) -> Option<ICoreWebView2DownloadOperation> {
    edit(id, |one| one.work.clone())?
}
pub fn pause(id: u64, on: bool) {
    if let Some(work) = work(id) {
        let _ = unsafe { if on { work.Pause() } else { work.Resume() } };
    }
}
pub fn cancel(id: u64) {
    if let Some(work) = work(id) {
        let _ = unsafe { work.Cancel() };
    }
}
/// Vide la liste, sans toucher aux fichiers.
pub fn clear(app: &AppHandle) {
    DOWNLOADS.with_borrow_mut(|d| d.list.retain(|one| one.work.is_some()));
    save(app);
    tell(app);
}
