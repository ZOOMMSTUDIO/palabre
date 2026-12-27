//! Le lien entre l'interface et le reste : réglages gardés, connexion et serveur.
use crate::{
    link::{Host, Link},
    media,
    duckdns,
    net::Invite,
    server::Server,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Notify;
use tauri::{AppHandle, Emitter, Manager, State, async_runtime::JoinHandle};

/// Gardé dans un fichier. Aucun mot de passe ici : le jeton de connexion est
/// dans le Gestionnaire d'identification de Windows.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    invite: Option<String>,
    /// Cette personne héberge : le serveur démarre avec l'appli.
    host: bool,
    port: u16,
    /// Joignable depuis l'extérieur. Fermé tant que la personne ne l'a pas choisi.
    open: bool,
    /// Le nom choisi chez DuckDNS, sans « .duckdns.org ».
    domain: String,
}
impl Default for Config {
    fn default() -> Self {
        Self { invite: None, host: false, port: 47820, open: false, domain: String::new() }
    }
}

pub struct Palabre {
    app: AppHandle,
    folder: PathBuf,
    config: Mutex<Config>,
    status: Mutex<&'static str>,
    link: Link,
    linked: Mutex<Option<JoinHandle<()>>>,
    /// Le son de l'appel en cours.
    voice: Mutex<Option<JoinHandle<()>>>,
    server: tokio::sync::Mutex<Option<Server>>,
    /// Ce que l'interface doit savoir du serveur, sans attendre le verrou du dessus.
    server_on: Mutex<bool>,
    server_error: Mutex<Option<String>>,
    /// Dernière arrivée depuis Internet, et résultat de la mise à jour de l'adresse.
    outside: Mutex<i64>,
    address: Mutex<Option<Result<(), String>>>,
    address_now: Notify,
}
type Shared<'a> = State<'a, Arc<Palabre>>;

pub fn setup(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let folder = app.path().app_local_data_dir()?;
    fs::create_dir_all(&folder)?;
    let config: Config = fs::read(folder.join("reglages.json"))
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default();
    let host = config.host;
    let palabre = Arc::new(Palabre {
        app: app.handle().clone(),
        folder,
        config: Mutex::new(config),
        status: Mutex::new("none"),
        link: Link::default(),
        linked: Mutex::default(),
        voice: Mutex::default(),
        server: Default::default(),
        server_on: Mutex::new(false),
        server_error: Mutex::default(),
        outside: Mutex::default(),
        address: Mutex::default(),
        address_now: Notify::new(),
    });
    app.manage(palabre.clone());
    let address = palabre.clone();
    tauri::async_runtime::spawn(async move { address.keep_address().await });
    tauri::async_runtime::spawn(async move {
        if host {
            // L'erreur est gardée et affichée dans l'interface.
            let _ = palabre.start_server(None).await;
        }
        palabre.follow();
    });
    Ok(())
}

impl Config {
    /// L'invitation à donner : celle de ce PC, avec l'adresse publique si le serveur est ouvert.
    fn friends_invite(&self) -> Option<String> {
        let mut invite = Invite::decode(self.invite.as_deref()?)?;
        if self.open && !self.domain.is_empty() {
            invite.address = format!("{}.duckdns.org:{}", self.domain, self.port);
        }
        Some(invite.encode())
    }
}

impl Palabre {
    fn save(&self, change: impl FnOnce(&mut Config)) -> Result<(), String> {
        let mut config = self.config.lock().unwrap();
        let mut next = config.clone();
        change(&mut next);
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        // Écrit à côté puis remplacé : une coupure ne peut pas laisser un fichier abîmé.
        let (new, path) = (self.folder.join("reglages.nouveau"), self.folder.join("reglages.json"));
        fs::write(&new, data)
            .and_then(|_| fs::rename(&new, &path))
            .map_err(|e| format!("Impossible d'enregistrer les réglages : {e}"))?;
        *config = next;
        Ok(())
    }

    fn describe(&self) -> Value {
        let config = self.config.lock().unwrap().clone();
        json!({
            "link": *self.status.lock().unwrap(),
            "host": config.host,
            "server": {
                "on": *self.server_on.lock().unwrap(),
                "error": *self.server_error.lock().unwrap(),
                "invite": config.host.then(|| config.friends_invite()).flatten(),
                "port": config.port,
                "open": config.open,
                "domain": config.domain,
                "outside": *self.outside.lock().unwrap(),
                "address": match &*self.address.lock().unwrap() {
                    None => Value::Null,
                    Some(Ok(())) => json!({ "ok": true }),
                    Some(Err(error)) => json!({ "ok": false, "error": error }),
                },
            },
        })
    }
    fn tell(&self) {
        let _ = self.app.emit("status", self.describe());
    }

    /// (Re)lance la connexion vers le serveur de l'invitation gardée.
    fn follow(self: &Arc<Self>) {
        let invite = self.config.lock().unwrap().invite.as_deref().and_then(Invite::decode);
        let mut linked = self.linked.lock().unwrap();
        if let Some(old) = linked.take() {
            old.abort();
        }
        self.status(if invite.is_some() { "connecting" } else { "none" });
        if let Some(invite) = invite {
            let me = self.clone();
            *linked = Some(tauri::async_runtime::spawn(async move { me.link.run(invite, &*me).await }));
        }
    }

    /// Démarre le serveur et garde l'invitation de ce PC. Ne fait rien s'il tourne déjà.
    async fn start_server(self: &Arc<Self>, password: Option<String>) -> Result<(), String> {
        let mut server = self.server.lock().await;
        if let Some(server) = &*server {
            return self.host_here(server.invite());
        }
        let (port, open) = {
            let config = self.config.lock().unwrap();
            (config.port, config.open)
        };
        let started = Server::start(&self.folder.join("serveur"), port, open, password).await;
        *self.server_error.lock().unwrap() = started.as_ref().err().cloned();
        *self.server_on.lock().unwrap() = started.is_ok();
        self.tell();
        let started = started?;
        let invite = started.invite();
        let (me, mut outside) = (self.clone(), started.outside());
        tauri::async_runtime::spawn(async move {
            // S'arrête avec le serveur.
            while outside.changed().await.is_ok() {
                *me.outside.lock().unwrap() = *outside.borrow_and_update();
                me.tell();
            }
        });
        *server = Some(started);
        self.address_now.notify_one();
        self.host_here(invite)
    }
    fn host_here(&self, invite: Invite) -> Result<(), String> {
        let old = self.config.lock().unwrap().invite.as_deref().and_then(Invite::decode);
        if old.is_some_and(|old| old.fingerprint != invite.fingerprint) {
            self.set_token(None);
        }
        self.save(|config| {
            config.host = true;
            config.invite = Some(invite.encode());
        })
    }

    async fn stop_server(&self) {
        if let Some(server) = self.server.lock().await.take() {
            server.stop().await;
        }
        *self.server_on.lock().unwrap() = false;
    }

    /// Garde le nom DuckDNS à jour tant que le serveur est ouvert aux amis.
    async fn keep_address(&self) {
        loop {
            let (open, domain) = {
                let config = self.config.lock().unwrap();
                (config.open, config.domain.clone())
            };
            let on = open && *self.server_on.lock().unwrap();
            let next = match self.secret("duckdns") {
                Some(token) if on => Some(duckdns::update(&domain, &token).await),
                _ => None,
            };
            let failed = matches!(next, Some(Err(_)));
            let changed = {
                let mut address = self.address.lock().unwrap();
                let changed = *address != next;
                *address = next;
                changed
            };
            if changed {
                self.tell();
            }
            let pause = Duration::from_secs(if failed { 30 } else { 300 });
            let _ = tokio::time::timeout(pause, self.address_now.notified()).await;
        }
    }

    fn entry(&self, name: &str) -> Option<keyring::Entry> {
        keyring::Entry::new(&self.app.config().identifier, name).ok()
    }
    fn secret(&self, name: &str) -> Option<String> {
        self.entry(name)?.get_password().ok()
    }
    fn set_secret(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        let entry = self.entry(name).ok_or("Gestionnaire d'identification indisponible.")?;
        match value.map_or_else(|| entry.delete_credential(), |value| entry.set_password(value)) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("Windows n'a pas pu garder ce réglage : {error}")),
        }
    }
}

impl Host for Palabre {
    fn status(&self, status: &'static str) {
        let changed = std::mem::replace(&mut *self.status.lock().unwrap(), status) != status;
        if changed {
            self.tell();
        }
    }
    fn event(&self, event: Value) {
        let _ = self.app.emit("server-event", event);
    }
    fn token(&self) -> Option<String> {
        self.secret("connexion")
    }
    fn set_token(&self, token: Option<&str>) {
        if let Err(error) = self.set_secret("connexion", token) {
            eprintln!("{error}");
        }
    }
}

#[tauri::command]
pub fn status(palabre: Shared) -> Value {
    palabre.describe()
}

/// Rejoindre un serveur avec une invitation.
#[tauri::command]
pub fn join(palabre: Shared, invite: String) -> Result<(), String> {
    let invite = Invite::decode(&invite)
        .ok_or("Cette invitation n'est pas valable. Copie-la en entier, puis réessaie.")?;
    let old = palabre.config.lock().unwrap().invite.as_deref().and_then(Invite::decode);
    // Même serveur, nouvelle adresse : on reste connecté.
    if old.is_none_or(|old| old.fingerprint != invite.fingerprint) {
        palabre.set_token(None);
    }
    palabre.save(|config| config.invite = Some(invite.encode()))?;
    palabre.follow();
    Ok(())
}

/// Oublier le serveur et revenir au premier choix. Rien n'est effacé sur le serveur.
#[tauri::command]
pub async fn leave_server(palabre: Shared<'_>) -> Result<(), String> {
    palabre.stop_server().await;
    *palabre.server_error.lock().unwrap() = None;
    palabre.set_token(None);
    palabre.set_secret("duckdns", None)?;
    palabre.save(|config| *config = Config::default())?;
    palabre.follow();
    palabre.tell();
    Ok(())
}

#[tauri::command]
pub async fn sign_in(
    palabre: Shared<'_>,
    register: bool,
    name: String,
    password: String,
    access: String,
) -> Result<(), String> {
    let op = if register { "register" } else { "login" };
    let request = json!({ "op": op, "name": name, "password": password, "access": access });
    palabre.link.sign_in(request, &**palabre).await
}

#[tauri::command]
pub async fn sign_out(palabre: Shared<'_>) -> Result<(), String> {
    palabre.link.call(json!({ "op": "logout", "token": palabre.token() })).await?;
    palabre.set_token(None);
    palabre.follow();
    Ok(())
}

/// Les demandes courantes de l'interface. L'identification passe par `sign_in`.
#[tauri::command]
pub async fn request(palabre: Shared<'_>, body: Value) -> Result<Value, String> {
    if !body.is_object() {
        return Err("Demande mal formée.".into());
    }
    palabre.link.call(body).await
}

#[tauri::command]
pub async fn host_start(palabre: Shared<'_>, password: Option<String>) -> Result<(), String> {
    let new = !palabre.config.lock().unwrap().host;
    palabre.start_server(password).await?;
    if new {
        palabre.follow();
    }
    palabre.link.wake.notify_one();
    palabre.tell();
    Ok(())
}

/// Arrête jusqu'au prochain lancement de Palabre.
#[tauri::command]
pub async fn host_stop(palabre: Shared<'_>) -> Result<(), String> {
    palabre.stop_server().await;
    palabre.tell();
    Ok(())
}

/// Le port, l'ouverture aux amis et l'adresse DuckDNS. `token` vide : on garde celui déjà enregistré.
#[tauri::command]
pub async fn host_settings(
    palabre: Shared<'_>,
    port: u16,
    open: bool,
    domain: String,
    token: String,
) -> Result<(), String> {
    if port < 1024 {
        return Err("Choisis un port entre 1024 et 65535.".into());
    }
    let domain = duckdns::name(&domain)?;
    if !token.trim().is_empty() {
        palabre.set_secret("duckdns", Some(token.trim()))?;
    }
    if open && (domain.is_empty() || palabre.secret("duckdns").is_none()) {
        return Err("Remplis d'abord ton nom et ton jeton DuckDNS.".into());
    }
    let before = palabre.config.lock().unwrap().clone();
    let restart = (before.port, before.open) != (port, open) && *palabre.server_on.lock().unwrap();
    palabre.save(|config| (config.port, config.open, config.domain) = (port, open, domain))?;
    let mut result = Ok(());
    if restart {
        palabre.stop_server().await;
        result = palabre.start_server(None).await;
        if result.is_err() {
            // On revient aux réglages qui marchaient.
            palabre.save(|config| *config = before.clone())?;
            palabre.start_server(None).await?;
        }
    }
    if before.port != palabre.config.lock().unwrap().port {
        palabre.follow();
    }
    palabre.link.wake.notify_one();
    palabre.address_now.notify_one();
    palabre.tell();
    result
}

/// Ouvre une adresse web dans le navigateur, et rien d'autre.
#[tauri::command]
pub fn open_link(url: String) -> Result<(), String> {
    let url = tauri::Url::parse(&url).map_err(|_| "Ce lien n'est pas valable.")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Seuls les liens web peuvent s'ouvrir.".into());
    }
    // « https://banque.fr@pirate.fr » mène chez pirate.fr : un vrai lien n'a pas besoin de ça.
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Ce lien cache sa vraie adresse.".into());
    }
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| format!("Impossible d'ouvrir le lien : {e}"))
}

#[tauri::command]
pub async fn host_password(palabre: Shared<'_>, password: String) -> Result<(), String> {
    match &*palabre.server.lock().await {
        Some(server) => server.set_password(password).await,
        None => Err("Démarre d'abord le serveur.".into()),
    }
}

/// Change la clé de l'invitation : l'ancienne ne sert plus à rien. Les amis recollent la nouvelle.
#[tauri::command]
pub async fn host_renew(palabre: Shared<'_>) -> Result<(), String> {
    match &*palabre.server.lock().await {
        Some(server) => server.forget_invite()?,
        None => return Err("Démarre d'abord le serveur.".into()),
    }
    palabre.stop_server().await;
    palabre.start_server(None).await?;
    palabre.follow();
    palabre.tell();
    Ok(())
}

#[tauri::command]
pub async fn host_accounts(palabre: Shared<'_>) -> Result<Value, String> {
    match &*palabre.server.lock().await {
        Some(server) => server.accounts(),
        None => Err("Démarre d'abord le serveur.".into()),
    }
}

#[tauri::command]
pub async fn host_block(palabre: Shared<'_>, user: i64, blocked: bool) -> Result<(), String> {
    match &*palabre.server.lock().await {
        Some(server) => server.block(user, blocked),
        None => Err("Démarre d'abord le serveur.".into()),
    }
}

/// Ouvre le passage du son d'un appel, et rend le port local où le moteur web doit l'envoyer.
#[tauri::command]
pub async fn voice_open(palabre: Shared<'_>, pass: String, here: std::net::IpAddr) -> Result<u16, String> {
    let invite = palabre.config.lock().unwrap().invite.as_deref().and_then(Invite::decode);
    let (port, work) = media::open(&invite.ok_or("Pas de serveur.")?, &pass, here).await?;
    let old = palabre.voice.lock().unwrap().replace(tauri::async_runtime::spawn(work));
    if let Some(old) = old {
        old.abort();
    }
    Ok(port)
}

#[tauri::command]
pub fn voice_close(palabre: Shared) {
    if let Some(voice) = palabre.voice.lock().unwrap().take() {
        voice.abort();
    }
}

#[tauri::command]
pub async fn notify(app: AppHandle, user: i64, title: String, text: String, quiet: bool) -> Result<(), String> {
    #[cfg(windows)]
    crate::notify::show(app, user, &title, &text, quiet)?;
    Ok(())
}
