//! Le petit serveur qui tourne dans le Palabre de la personne qui héberge.
use crate::{
    calls::Calls,
    db::{Asked, Change, Db},
    guard::{Gate, Pace, Tries, good_name},
    image::{MAX_AVATAR, MAX_BANNER, acceptable},
    net::{self, Fingerprint, Invite, Key, MAX_REQUEST, MAX_STRANGER, read_frame, read_packet, sha256, write_frame, write_packet},
};
use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{SaltString, rand_core::OsRng},
};
use base64::{Engine, prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD}};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs, io,
    net::{IpAddr, Ipv4Addr},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite},
    net::{TcpListener, TcpStream},
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

const MAX_ACCOUNTS: i64 = 50;
/// Connexions en même temps pour un même compte.
const MAX_PEERS: usize = 4;
/// Réponses en attente d'envoi : au-delà, on ne lit plus les demandes.
const MAX_WAITING: usize = 4;
const MAX_MESSAGES_A_DAY: u32 = 5000;
const DAY: Duration = Duration::from_secs(24 * 3600);
const SILENCE: Duration = Duration::from_secs(60);
const MAX_TEXT: usize = 4000;
/// Description technique d'un appel, échangée une fois par les deux applis.
const MAX_SIGNAL: usize = 32 * 1024;
/// Le son prend environ 6 Ko par seconde. Au-delà de cette limite, on jette.
const MAX_SOUND: usize = 48 * 1024;
const MAX_BIO: usize = 300;
pub const MIN_PASSWORD: usize = 8;

pub struct Server {
    shared: Arc<Shared>,
    task: JoinHandle<()>,
    fingerprint: Fingerprint,
    key: Key,
    port: u16,
}

struct Shared {
    db: Mutex<Db>,
    online: Mutex<HashMap<i64, Vec<Peer>>>,
    tries: Mutex<Tries>,
    gate: Mutex<Gate>,
    calls: Mutex<Calls>,
    /// Messages envoyés par compte depuis le début de la journée.
    sent: Mutex<HashMap<i64, (u32, Instant)>>,
    /// Vérifié quand le pseudo n'existe pas : la réponse prend le même temps.
    decoy: String,
    /// La clé de l'invitation, demandée en premier.
    key: Key,
    /// Dernière fois que quelqu'un d'invité est arrivé d'Internet (0 : jamais).
    outside: watch::Sender<i64>,
    /// Un seul mot de passe vérifié à la fois : personne ne peut saturer le PC.
    checking: tokio::sync::Mutex<()>,
    next: AtomicU64,
}

#[derive(Clone)]
struct Peer {
    id: u64,
    out: mpsc::Sender<Waiting>,
    kick: Arc<Notify>,
}

/// Ce qui attend d'être envoyé. Une réponse garde sa place dans la file jusqu'à son départ.
type Waiting = (Value, Option<OwnedSemaphorePermit>);

/// Une erreur à montrer telle quelle à la personne.
struct Refused(String);
impl From<&str> for Refused {
    fn from(text: &str) -> Self {
        Self(text.into())
    }
}
impl From<rusqlite::Error> for Refused {
    fn from(error: rusqlite::Error) -> Self {
        eprintln!("base de données : {error}");
        Self("Le serveur n'a pas pu enregistrer. Réessaie.".into())
    }
}
type Reply = Result<Value, Refused>;

impl Server {
    /// `open` : joignable depuis l'extérieur. Sinon, le serveur n'écoute que ce PC.
    /// `password` : le mot de passe d'accès choisi dans l'appli, obligatoire la première fois.
    pub async fn start(folder: &Path, port: u16, open: bool, password: Option<String>) -> Result<Self, String> {
        let broken = |error: &dyn std::fmt::Display| format!("Le serveur ne peut pas démarrer : {error}");
        fs::create_dir_all(folder).map_err(|e| broken(&e))?;
        // Le port d'abord : s'il est pris, on ne touche à rien.
        let listen_on = if open { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
        let listener = TcpListener::bind((listen_on, port)).await.map_err(|error| {
            if error.kind() == io::ErrorKind::AddrInUse {
                format!("Le port {port} est déjà utilisé. Palabre est peut-être déjà ouvert.")
            } else {
                broken(&error)
            }
        })?;
        let port = listener.local_addr().map_err(|e| broken(&e))?.port();
        let db = Db::open(&folder.join("palabre.db")).map_err(|e| broken(&e))?;
        match password {
            Some(password) => {
                let hash = hash(password).await.map_err(|e| e.0)?;
                db.set_setting("access", &hash).map_err(|e| broken(&e))?;
            }
            None if db.setting("access").map_err(|e| broken(&e))?.is_none() => {
                return Err("Choisis d'abord un mot de passe d'accès.".into());
            }
            None => {}
        }
        db.end_old_sessions(now()).map_err(|e| broken(&e))?;
        let decoy = hash("personne n'a ce mot de passe".into()).await.map_err(|e| e.0)?;
        let invite_key = invite_key(&db).map_err(|e| broken(&e))?;
        let (cert, key) = identity(folder).map_err(|e| broken(&e))?;
        let fingerprint = sha256(&cert);
        let acceptor = net::acceptor(cert, key).map_err(|e| broken(&e))?;
        let shared = Arc::new(Shared {
            db: Mutex::new(db),
            online: Mutex::default(),
            tries: Mutex::default(),
            gate: Mutex::default(),
            calls: Mutex::default(),
            sent: Mutex::default(),
            decoy,
            key: invite_key,
            outside: watch::Sender::new(0),
            checking: Default::default(),
            next: AtomicU64::new(1),
        });
        let task = tokio::spawn(listen(listener, acceptor, shared.clone()));
        Ok(Self { shared, task, fingerprint, key: invite_key, port })
    }

    /// Coupe tout le monde et libère le port.
    pub async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }

    /// L'invitation pour ce PC. Pour les amis, l'appli remplace l'adresse.
    pub fn invite(&self) -> Invite {
        Invite { address: format!("127.0.0.1:{}", self.port), fingerprint: self.fingerprint, key: self.key }
    }

    /// Prévient quand quelqu'un d'invité arrive d'Internet.
    pub fn outside(&self) -> watch::Receiver<i64> {
        self.shared.outside.subscribe()
    }

    /// Oublie la clé de l'invitation : une autre sera créée au prochain démarrage.
    pub fn forget_invite(&self) -> Result<(), String> {
        self.shared.db.lock().unwrap().forget_setting("invite").map_err(|e| Refused::from(e).0)
    }

    pub fn accounts(&self) -> Result<Value, String> {
        self.shared.db.lock().unwrap().accounts().map_err(|e| Refused::from(e).0)
    }
    /// Un compte bloqué est coupé tout de suite et ne peut plus revenir.
    pub fn block(&self, user: i64, blocked: bool) -> Result<(), String> {
        self.shared.db.lock().unwrap().block(user, blocked).map_err(|e| Refused::from(e).0)?;
        if blocked {
            for peer in self.shared.online.lock().unwrap().get(&user).into_iter().flatten() {
                peer.kick.notify_one();
            }
        }
        Ok(())
    }

    pub async fn set_password(&self, password: String) -> Result<(), String> {
        let hash = hash(password).await.map_err(|e| e.0)?;
        self.shared.db.lock().unwrap().set_setting("access", &hash).map_err(|e| Refused::from(e).0)
    }
}

/// Créée une seule fois, comme le certificat.
fn invite_key(db: &Db) -> Result<Key, Box<dyn std::error::Error>> {
    if let Some(key) = db.setting("invite")? {
        return Ok(BASE64_URL_SAFE_NO_PAD.decode(key)?.as_slice().try_into()?);
    }
    let mut key = Key::default();
    getrandom::fill(&mut key).map_err(|e| e.to_string())?;
    db.set_setting("invite", &BASE64_URL_SAFE_NO_PAD.encode(key))?;
    Ok(key)
}

/// Le certificat est créé une seule fois, puis gardé : l'invitation reste valable.
fn identity(folder: &Path) -> Result<(Vec<u8>, Vec<u8>), Box<dyn std::error::Error>> {
    let (cert_path, key_path) = (folder.join("serveur.cert"), folder.join("serveur.cle"));
    if cert_path.exists() && key_path.exists() {
        return Ok((fs::read(cert_path)?, fs::read(key_path)?));
    }
    let made = rcgen::generate_simple_self_signed(vec!["palabre".to_string()])?;
    let (cert, key) = (made.cert.der().to_vec(), made.signing_key.serialize_der());
    fs::write(key_path, &key)?;
    fs::write(cert_path, &cert)?;
    Ok((cert, key))
}

async fn hash(password: String) -> Result<String, Refused> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(Refused(format!("Le mot de passe doit faire au moins {MIN_PASSWORD} caractères.")));
    }
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
            .map(|hash| hash.to_string())
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or("Impossible de protéger ce mot de passe.".into())
}

async fn matches(password: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .is_ok_and(|hash| Argon2::default().verify_password(password.as_bytes(), &hash).is_ok())
    })
    .await
    .unwrap_or(false)
}

async fn listen(listener: TcpListener, acceptor: TlsAcceptor, shared: Arc<Shared>) {
    // Quand cette tâche s'arrête, toutes les connexions s'arrêtent avec elle.
    let mut connections = JoinSet::new();
    loop {
        while connections.try_join_next().is_some() {}
        match listener.accept().await {
            Ok((tcp, from)) => {
                // Sans place, la connexion est fermée aussitôt.
                if let Some(place) = Place::take(&shared, from.ip().to_canonical()) {
                    connections.spawn(serve(tcp, place, acceptor.clone()));
                }
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

/// Une place à l'entrée, rendue toute seule à la fin de la connexion.
struct Place {
    shared: Arc<Shared>,
    ip: IpAddr,
    invited: bool,
}
impl Place {
    fn take(shared: &Arc<Shared>, ip: IpAddr) -> Option<Self> {
        let free = shared.gate.lock().unwrap().enter(ip, Instant::now());
        free.then(|| Self { shared: shared.clone(), ip, invited: false })
    }
    fn invited(&mut self) {
        self.invited = true;
        self.shared.gate.lock().unwrap().invited(self.ip);
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        self.shared.gate.lock().unwrap().leave(self.ip, self.invited);
    }
}

fn from_internet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !(ip.is_loopback() || ip.is_private() || ip.is_link_local()),
        IpAddr::V6(ip) => !(ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()),
    }
}

async fn serve(tcp: TcpStream, mut place: Place, acceptor: TlsAcceptor) {
    let (shared, ip) = (&place.shared.clone(), place.ip);
    let _ = tcp.set_nodelay(true);
    // Sans la clé de l'invitation, on ne va pas plus loin.
    let welcome = async {
        let mut tls = acceptor.accept(tcp).await.ok()?;
        let mut key = Key::default();
        tls.read_exact(&mut key).await.ok()?;
        // Comparer les empreintes : le temps de réponse ne dit rien sur la clé.
        (sha256(&key) == sha256(&shared.key)).then_some(tls)
    };
    let Ok(Some(tls)) = timeout(Duration::from_secs(6), welcome).await else { return };
    let mut tls = tls;
    place.invited();
    if from_internet(ip) {
        shared.outside.send_replace(now());
    }
    let Ok(Ok(first)) = timeout(SILENCE, read_frame(&mut tls, MAX_STRANGER)).await else { return };
    if text(&first, "op") == "media" {
        return shared.sound(tls, text(&first, "token")).await;
    }
    let mut first = Some(first);
    let (mut input, mut output) = tokio::io::split(tls);
    let (out, mut waiting) = mpsc::channel::<Waiting>(256);
    let peer = Peer { id: shared.next.fetch_add(1, Ordering::Relaxed), out, kick: Arc::default() };
    let mut user = None;

    let reading = async {
        // Le temps d'identification est limité, sinon n'importe qui pourrait garder la place.
        let opened = Instant::now();
        let mut pace = Pace::new(opened);
        let replies = Arc::new(Semaphore::new(MAX_WAITING));
        loop {
            let max = if user.is_some() { MAX_REQUEST } else { MAX_STRANGER };
            let request = match first.take() {
                Some(request) => request,
                None => match timeout(SILENCE, read_frame(&mut input, max)).await {
                    Ok(Ok(request)) => request,
                    _ => break,
                },
            };
            let cost = match text(&request, "op") {
                "profile" | "call_start" => 10.0,
                "image" | "history" => 2.0,
                _ => 1.0,
            };
            tokio::time::sleep(pace.take(cost, Instant::now())).await;
            let Ok(place) = replies.clone().acquire_owned().await else { break };
            // Seulement un nombre : le serveur ne renvoie jamais tel quel ce qu'on lui envoie.
            let id = request["id"].as_u64();
            let result = match user {
                Some(me) => shared.answer(me, peer.id, &request),
                None if opened.elapsed() > Duration::from_secs(15 * 60) => break,
                None => shared.identify(ip, &request).await.map(|(me, reply)| {
                    user = Some(me);
                    shared.enter(me, &peer);
                    reply
                }),
            };
            let reply = match result {
                Ok(data) => json!({ "id": id, "ok": data }),
                Err(Refused(text)) => json!({ "id": id, "error": text }),
            };
            if peer.out.send((reply, Some(place))).await.is_err() {
                break;
            }
        }
    };
    let writing = async {
        while let Some((value, _place)) = waiting.recv().await {
            let sent = timeout(Duration::from_secs(20), write_frame(&mut output, &value)).await;
            if !matches!(sent, Ok(Ok(()))) {
                break;
            }
        }
    };
    tokio::select! {
        _ = reading => {}
        _ = writing => {}
        _ = peer.kick.notified() => {}
    }
    if let Some(me) = user {
        shared.leave(me, peer.id);
    }
}

fn text<'a>(request: &'a Value, key: &str) -> &'a str {
    request[key].as_str().unwrap_or_default()
}

/// Absente : on n'y touche pas. Vide : on l'enlève.
fn picture(value: &Value, given: bool, max: usize) -> Result<Change, Refused> {
    if !given {
        return Ok(None);
    }
    let Some(data) = value.as_str() else { return Ok(Some(None)) };
    let data = BASE64_STANDARD.decode(data).map_err(|_| "Image illisible.")?;
    if data.len() > max {
        return Err("Image trop lourde.".into());
    }
    if !acceptable(&data) {
        return Err("Ce format d'image n'est pas accepté.".into());
    }
    Ok(Some(Some((BASE64_URL_SAFE_NO_PAD.encode(sha256(&data)), data))))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

impl Shared {
    async fn identify(&self, ip: IpAddr, request: &Value) -> Result<(i64, Value), Refused> {
        match text(request, "op") {
            "resume" => {
                let token = BASE64_URL_SAFE_NO_PAD.decode(text(request, "token")).unwrap_or_default();
                let me = self.db.lock().unwrap().session(&sha256(&token), now())?;
                Ok((me.ok_or("session")?, Value::Null))
            }
            op @ ("login" | "register") => {
                let _one = self.checking.lock().await;
                let (name, password) = (text(request, "name").trim(), text(request, "password"));
                // Une empreinte, pour que le pseudo essayé ne prenne pas de place en mémoire.
                let who = [ip.to_string(), BASE64_STANDARD.encode(sha256(name.to_lowercase().as_bytes()))];
                let who = &who[..if op == "login" { 2 } else { 1 }];
                self.check_tries(who)?;
                let me = if op == "login" { self.login(name, password).await } else {
                    self.register(name, password, text(request, "access")).await
                }?;
                let Some(me) = me else {
                    let mut tries = self.tries.lock().unwrap();
                    who.iter().for_each(|who| tries.failed(who, Instant::now()));
                    return Err(if op == "login" { "Pseudo ou mot de passe incorrect." } else {
                        "Le mot de passe d'accès du serveur est incorrect."
                    }.into());
                };
                if self.db.lock().unwrap().is_blocked(me)? {
                    return Err("Ce compte a été bloqué par la personne qui héberge.".into());
                }
                let mut token = [0; 32];
                getrandom::fill(&mut token).map_err(|_| "Connexion impossible. Réessaie.")?;
                // Le serveur ne garde que l'empreinte du jeton.
                self.db.lock().unwrap().add_session(&sha256(&token), me, now())?;
                Ok((me, json!({ "token": BASE64_URL_SAFE_NO_PAD.encode(token) })))
            }
            "ping" => Err("ping".into()),
            _ => Err("session".into()),
        }
    }

    async fn login(&self, name: &str, password: &str) -> Result<Option<i64>, Refused> {
        let known = self.db.lock().unwrap().user_by_name(name)?;
        let (id, hash) = known.map_or((None, self.decoy.clone()), |(id, hash)| (Some(id), hash));
        Ok(if matches(password.into(), hash).await { id } else { None })
    }

    async fn register(&self, name: &str, password: &str, access: &str) -> Result<Option<i64>, Refused> {
        let expected = self.db.lock().unwrap().setting("access")?.unwrap_or_default();
        if !matches(access.into(), expected).await {
            return Ok(None);
        }
        if self.db.lock().unwrap().count_users()? >= MAX_ACCOUNTS {
            return Err("Ce serveur est complet.".into());
        }
        if !good_name(name) {
            return Err("Le pseudo doit faire 2 à 20 caractères : lettres, chiffres, espace, point ou tiret.".into());
        }
        let hash = hash(password.into()).await?;
        let added = self.db.lock().unwrap().add_user(name, &hash, now())?;
        Ok(Some(added.ok_or("Ce pseudo est déjà pris.")?))
    }

    fn check_tries(&self, who: &[String]) -> Result<(), Refused> {
        let mut tries = self.tries.lock().unwrap();
        match who.iter().filter_map(|who| tries.wait(who, Instant::now())).max() {
            Some(left) => {
                let minutes = left.as_secs().div_ceil(60);
                Err(Refused(format!("Trop d'essais ratés. Réessaie dans {minutes} min.")))
            }
            None => Ok(()),
        }
    }

    fn enter(&self, me: i64, peer: &Peer) {
        let first = {
            let mut online = self.online.lock().unwrap();
            let peers = online.entry(me).or_default();
            peers.push(peer.clone());
            if peers.len() > MAX_PEERS {
                peers[0].kick.notify_one();
            }
            peers.len() == 1
        };
        if first {
            self.refresh_friends(me);
        }
    }
    fn leave(&self, me: i64, peer: u64) {
        let last = {
            let mut online = self.online.lock().unwrap();
            let Some(peers) = online.get_mut(&me) else { return };
            peers.retain(|other| other.id != peer);
            peers.is_empty() && online.remove(&me).is_some()
        };
        let ended = self.calls.lock().unwrap().leave(me, peer, last);
        self.calls_ended(ended);
        if last {
            self.refresh_friends(me);
        }
    }

    fn calls_ended(&self, ended: impl IntoIterator<Item = (u64, [i64; 2])>) {
        for (id, users) in ended {
            users.into_iter().for_each(|user| self.push(user, "call", json!({ "id": id, "state": "ended" })));
        }
    }
    /// Une connexion à part, qui ne porte que le son d'un appel accepté.
    async fn sound(&self, tls: impl AsyncRead + AsyncWrite, pass: &str) {
        let Some((id, side, mut waiting)) = self.calls.lock().unwrap().join(pass) else { return };
        let (mut input, mut output) = tokio::io::split(tls);
        let reading = async {
            let (mut second, mut size) = (Instant::now(), 0);
            while let Ok(Ok(packet)) = timeout(Duration::from_secs(20), read_packet(&mut input)).await {
                if second.elapsed() >= Duration::from_secs(1) {
                    (second, size) = (Instant::now(), 0);
                }
                size += packet.len();
                if size <= MAX_SOUND && !self.calls.lock().unwrap().pass_on(id, side, packet) {
                    break;
                }
            }
        };
        let writing = async {
            // La file se ferme quand l'appel se termine.
            while let Some(packet) = waiting.recv().await {
                let sent = timeout(Duration::from_secs(5), write_packet(&mut output, &packet)).await;
                if !matches!(sent, Ok(Ok(()))) {
                    break;
                }
            }
        };
        tokio::select! { _ = reading => {}, _ = writing => {} }
    }

    fn push(&self, to: i64, event: &str, data: Value) {
        self.push_to(to, None, event, data);
    }
    /// `only` : une seule des connexions de cette personne.
    fn push_to(&self, to: i64, only: Option<u64>, event: &str, data: Value) {
        for peer in self.online.lock().unwrap().get(&to).into_iter().flatten() {
            if only.is_some_and(|only| only != peer.id) {
                continue;
            }
            // File pleine : cette connexion ne suit plus, on la coupe et elle se reconnectera.
            if peer.out.try_send((json!({ "event": event, "data": data }), None)).is_err() {
                peer.kick.notify_one();
            }
        }
    }
    fn state(&self, me: i64) -> Reply {
        let online: Vec<i64> = self.online.lock().unwrap().keys().copied().collect();
        Ok(self.db.lock().unwrap().state(me, |id| online.contains(&id))?)
    }
    fn refresh(&self, who: i64) {
        // Le verrou est rendu avant de lire l'état, qui le reprend.
        let here = self.online.lock().unwrap().contains_key(&who);
        if here && let Ok(state) = self.state(who) {
            self.push(who, "state", state);
        }
    }
    fn refresh_friends(&self, me: i64) {
        let friends = self.db.lock().unwrap().friend_ids(me).unwrap_or_default();
        friends.into_iter().for_each(|friend| self.refresh(friend));
    }

    /// Empêche un ami, ou son PC piraté, de remplir le disque.
    fn count_message(&self, me: i64) -> Result<(), Refused> {
        let mut sent = self.sent.lock().unwrap();
        let (count, since) = sent.entry(me).or_insert((0, Instant::now()));
        if since.elapsed() >= DAY {
            (*count, *since) = (0, Instant::now());
        }
        *count += 1;
        if *count > MAX_MESSAGES_A_DAY {
            *count = MAX_MESSAGES_A_DAY;
            return Err("Tu as envoyé trop de messages aujourd'hui.".into());
        }
        Ok(())
    }

    fn answer(&self, me: i64, peer: u64, request: &Value) -> Reply {
        let other = request["user"].as_i64().unwrap_or_default();
        match text(request, "op") {
            "ping" => {}
            "state" => return self.state(me),
            "logout" => {
                let token = BASE64_URL_SAFE_NO_PAD.decode(text(request, "token")).unwrap_or_default();
                self.db.lock().unwrap().end_session(&sha256(&token))?;
            }
            "friend_ask" => {
                let (other, asked) = {
                    let db = self.db.lock().unwrap();
                    let (other, _) = db
                        .user_by_name(text(request, "name").trim())?
                        .ok_or("Aucun compte avec ce pseudo sur ce serveur.")?;
                    if other == me {
                        return Err("C'est ton propre pseudo.".into());
                    }
                    (other, db.ask_friend(me, other)?)
                };
                if asked == Asked::Already {
                    return Err("C'est déjà fait : vous êtes amis, ou ta demande attend une réponse.".into());
                }
                self.refresh(me);
                self.refresh(other);
            }
            op @ ("friend_accept" | "friend_remove") => {
                let changed = {
                    let db = self.db.lock().unwrap();
                    if op == "friend_accept" { db.accept_friend(me, other)? } else { db.remove_friend(me, other)? }
                };
                if !changed {
                    return Err("Cette demande n'existe plus.".into());
                }
                if op == "friend_remove" {
                    let ended = self.calls.lock().unwrap().part(me, other);
                    self.calls_ended(ended);
                }
                self.refresh(me);
                self.refresh(other);
            }
            "send" => {
                let (text, nonce) = (text(request, "text").trim(), text(request, "nonce"));
                if text.is_empty() || nonce.is_empty() || nonce.len() > 64 {
                    return Err("Message vide.".into());
                }
                if text.chars().count() > MAX_TEXT {
                    return Err(Refused(format!("Message trop long : {MAX_TEXT} caractères au maximum.")));
                }
                let (message, new) = {
                    let db = self.db.lock().unwrap();
                    if !db.are_friends(me, other)? {
                        return Err("Vous n'êtes plus amis : le message n'est pas parti.".into());
                    }
                    self.count_message(me)?;
                    db.add_message(me, other, text, now(), nonce)?
                };
                if new {
                    self.push(me, "message", message.clone());
                    self.push(other, "message", message.clone());
                }
                return Ok(message);
            }
            op @ ("history" | "read") => {
                let db = self.db.lock().unwrap();
                if !db.are_friends(me, other)? {
                    return Err("Vous n'êtes plus amis.".into());
                }
                if op == "history" {
                    return Ok(db.history(me, other, request["before"].as_i64().unwrap_or(i64::MAX))?);
                }
                db.mark_read(me, other, request["last"].as_i64().unwrap_or_default())?;
            }
            "profile" => {
                let bio = text(request, "bio").trim();
                if bio.chars().count() > MAX_BIO {
                    return Err(Refused(format!("Bio trop longue : {MAX_BIO} caractères au maximum.")));
                }
                let avatar = picture(&request["avatar"], request.get("avatar").is_some(), MAX_AVATAR)?;
                let banner = picture(&request["banner"], request.get("banner").is_some(), MAX_BANNER)?;
                self.db.lock().unwrap().set_profile(me, bio, avatar, banner)?;
                self.refresh(me);
                self.refresh_friends(me);
            }
            "call_start" => {
                if !self.db.lock().unwrap().are_friends(me, other)? {
                    return Err("Vous n'êtes plus amis.".into());
                }
                if !self.online.lock().unwrap().contains_key(&other) {
                    return Err("Ton ami n'est pas connecté.".into());
                }
                let id = {
                    let mut calls = self.calls.lock().unwrap();
                    if calls.busy(me) {
                        return Err("Tu es déjà en appel.".into());
                    }
                    if calls.busy(other) {
                        return Err("Ton ami est déjà en appel.".into());
                    }
                    calls.start(me, peer, other)
                };
                self.push(other, "call", json!({ "id": id, "state": "ring", "user": me }));
                return Ok(id.into());
            }
            "call_accept" => {
                let id = request["call"].as_u64().unwrap_or_default();
                let sides = self.calls.lock().unwrap().accept(id, me, peer).ok_or("Cet appel est terminé.")?;
                for (user, peer, pass) in sides {
                    self.push_to(user, Some(peer), "call", json!({ "id": id, "state": "active", "pass": pass }));
                }
                // Mes autres fenêtres arrêtent de sonner.
                self.push(me, "call", json!({ "id": id, "state": "answered" }));
            }
            "call_signal" => {
                let (id, sdp) = (request["call"].as_u64().unwrap_or_default(), text(request, "sdp"));
                if sdp.len() > MAX_SIGNAL {
                    return Err("Appel impossible.".into());
                }
                let (user, peer) = self.calls.lock().unwrap().other(id, peer).ok_or("Cet appel est terminé.")?;
                self.push_to(user, Some(peer), "call", json!({ "id": id, "state": "signal", "sdp": sdp }));
            }
            "call_end" => {
                let id = request["call"].as_u64().unwrap_or_default();
                let users = self.calls.lock().unwrap().end(id, me, peer);
                self.calls_ended(users.map(|users| (id, users)));
            }
            "image" => {
                let data = self.db.lock().unwrap().image(me, text(request, "image"))?;
                return Ok(BASE64_STANDARD.encode(data.ok_or("Cette image n'existe plus.")?).into());
            }
            _ => return Err("Cette version de Palabre ne connaît pas cette demande.".into()),
        }
        Ok(Value::Null)
    }
}
