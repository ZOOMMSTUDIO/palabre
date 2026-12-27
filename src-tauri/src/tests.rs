use crate::{
    link::{Host, Link},
    net::{ConnectError, Invite, connect, read_frame, write_frame},
    server::Server,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

pub const ACCESS: &str = "acces-de-test";

/// Un dossier vide, effacé à la fin du test.
pub struct Folder(PathBuf);
impl Folder {
    pub fn new() -> Self {
        let mut id = [0; 8];
        getrandom::fill(&mut id).unwrap();
        let path = std::env::temp_dir().join(format!("palabre-test-{:x}", u64::from_ne_bytes(id)));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    pub async fn server(&self) -> Server {
        Server::start(&self.0, 0, false, Some(ACCESS.into())).await.unwrap()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Seen {
    status: Mutex<Vec<&'static str>>,
    events: Mutex<Vec<Value>>,
    token: Mutex<Option<String>>,
}
impl Host for Seen {
    fn status(&self, status: &'static str) {
        self.status.lock().unwrap().push(status);
    }
    fn event(&self, event: Value) {
        self.events.lock().unwrap().push(event);
    }
    fn token(&self) -> Option<String> {
        self.token.lock().unwrap().clone()
    }
    fn set_token(&self, token: Option<&str>) {
        *self.token.lock().unwrap() = token.map(Into::into);
    }
}

/// Une appli complète, sans la fenêtre.
pub struct App {
    link: Arc<Link>,
    seen: Arc<Seen>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for App {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl App {
    pub async fn open(invite: Invite, token: Option<String>) -> Self {
        let (link, seen) = (Arc::new(Link::default()), Arc::new(Seen::default()));
        *seen.token.lock().unwrap() = token;
        let (l, s) = (link.clone(), seen.clone());
        let task = tokio::spawn(async move { l.run(invite, &*s).await });
        let app = Self { link, seen, task };
        app.until(|seen| !seen.status.lock().unwrap().is_empty()).await;
        app
    }
    pub async fn new(server: &Server, name: &str) -> Self {
        let app = Self::open(server.invite(), None).await;
        app.sign("register", name, "motdepasse", ACCESS).await.unwrap();
        app
    }
    pub async fn sign(&self, op: &str, name: &str, password: &str, access: &str) -> Result<(), String> {
        let request = json!({ "op": op, "name": name, "password": password, "access": access });
        self.link.sign_in(request, &*self.seen).await
    }
    pub async fn ask(&self, request: Value) -> Result<Value, String> {
        self.link.call(request).await
    }
    pub async fn state(&self) -> Value {
        self.ask(json!({ "op": "state" })).await.unwrap()
    }
    pub async fn id(&self) -> Value {
        self.state().await["me"]["id"].clone()
    }
    async fn until(&self, ready: impl Fn(&Seen) -> bool) {
        for _ in 0..800 {
            if ready(&self.seen) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("rien reçu : {:?} {:?}", self.seen.status, self.seen.events);
    }
    pub fn token(&self) -> Option<String> {
        self.seen.token.lock().unwrap().clone()
    }
    pub fn last_status(&self) -> &'static str {
        self.seen.status.lock().unwrap().last().unwrap()
    }
}

pub async fn befriend(a: &App, b: &App, b_name: &str) {
    a.ask(json!({ "op": "friend_ask", "name": b_name })).await.unwrap();
    b.ask(json!({ "op": "friend_accept", "user": a.id().await })).await.unwrap();
}

#[tokio::test]
async fn friends_and_live_messages() {
    let folder = Folder::new();
    let server = folder.server().await;
    let (a, b) = tokio::join!(App::new(&server, "Alix"), App::new(&server, "Béa"));
    let (ia, ib) = (a.id().await, b.id().await);
    let send = json!({ "op": "send", "user": ib, "text": "  Salut 👋 é\n<b>x</b> ", "nonce": "n1" });

    // Pas encore amis : rien ne passe, ni avant ni pendant la demande.
    assert!(a.ask(send.clone()).await.is_err());
    a.ask(json!({ "op": "friend_ask", "name": "BÉA" })).await.unwrap();
    assert!(a.ask(json!({ "op": "friend_ask", "name": "Béa" })).await.is_err());
    assert!(a.ask(json!({ "op": "friend_ask", "name": "Alix" })).await.is_err());
    assert!(a.ask(json!({ "op": "friend_ask", "name": "Personne" })).await.is_err());
    assert!(a.ask(json!({ "op": "friend_accept", "user": ib })).await.is_err(), "on n'accepte pas à la place de l'autre");
    assert!(a.ask(send.clone()).await.is_err());
    assert_eq!(a.state().await["outgoing"][0]["name"], "Béa");
    b.until(|s| s.events.lock().unwrap().iter().any(|e| e["data"]["incoming"][0]["name"] == "Alix")).await;
    b.ask(json!({ "op": "friend_accept", "user": ia })).await.unwrap();
    a.until(|s| s.events.lock().unwrap().iter().any(|e| e["data"]["friends"][0]["online"] == true)).await;

    // Le message arrive tout seul, et un renvoi ne fait pas de doublon.
    let first = a.ask(send.clone()).await.unwrap();
    assert_eq!(a.ask(send).await.unwrap()["id"], first["id"]);
    b.until(|s| s.events.lock().unwrap().iter().any(|e| e["event"] == "message")).await;
    let history = b.ask(json!({ "op": "history", "user": ia })).await.unwrap();
    assert_eq!(history["messages"].as_array().unwrap().len(), 1);
    assert_eq!(history["messages"][0]["text"], "Salut 👋 é\n<b>x</b>");

    // Non lus.
    assert_eq!(b.state().await["friends"][0]["unread"], 1);
    b.ask(json!({ "op": "read", "user": ia, "last": first["id"] })).await.unwrap();
    assert_eq!(b.state().await["friends"][0]["unread"], 0);

    // Présence.
    drop(b);
    a.until(|s| s.events.lock().unwrap().last().is_some_and(|e| e["data"]["friends"][0]["online"] == false)).await;

    let long = "a".repeat(4001);
    assert!(a.ask(json!({ "op": "send", "user": ib, "text": long, "nonce": "n2" })).await.is_err());
    a.ask(json!({ "op": "friend_remove", "user": ib })).await.unwrap();
    assert!(a.ask(json!({ "op": "history", "user": ib })).await.is_err());
    server.stop().await;
}

#[tokio::test]
async fn crossed_requests_and_strangers() {
    let folder = Folder::new();
    let server = folder.server().await;
    let (a, b, c) = tokio::join!(App::new(&server, "Alix"), App::new(&server, "Bea"), App::new(&server, "Cam"));
    a.ask(json!({ "op": "friend_ask", "name": "Bea" })).await.unwrap();
    b.ask(json!({ "op": "friend_ask", "name": "Alix" })).await.unwrap();
    assert_eq!(a.state().await["friends"][0]["name"], "Bea");
    a.ask(json!({ "op": "send", "user": b.id().await, "text": "secret", "nonce": "1" })).await.unwrap();
    // Une troisième personne ne voit rien de leur discussion.
    for other in [a.id().await, b.id().await] {
        assert!(c.ask(json!({ "op": "history", "user": other })).await.is_err());
        assert!(c.ask(json!({ "op": "friend_accept", "user": other })).await.is_err());
        assert!(c.ask(json!({ "op": "friend_remove", "user": other })).await.is_err());
    }
    assert!(!format!("{:?}", c.seen.events).contains("secret"));
    server.stop().await;
}

#[tokio::test]
async fn history_survives_restart_and_link_comes_back() {
    let folder = Folder::new();
    let server = folder.server().await;
    let port: u16 = server.invite().address.rsplit(':').next().unwrap().parse().unwrap();
    let (a, b) = tokio::join!(App::new(&server, "Alix"), App::new(&server, "Bea"));
    befriend(&a, &b, "Bea").await;
    let ib = b.id().await;
    for n in 0..95 {
        let text = format!("message {n}");
        a.ask(json!({ "op": "send", "user": ib, "text": text, "nonce": n.to_string() })).await.unwrap();
    }
    let invite = server.invite();
    server.stop().await;
    a.until(|s| s.status.lock().unwrap().last() == Some(&"offline")).await;
    assert!(a.ask(json!({ "op": "state" })).await.is_err());

    // Même port, même certificat, sans redonner le mot de passe d'accès.
    let server = Server::start(&folder.0, port, false, None).await.unwrap();
    assert_eq!(server.invite(), invite);
    a.link.wake.notify_one();
    a.until(|s| s.status.lock().unwrap().last() == Some(&"online")).await;

    let (mut before, mut all) = (Value::Null, vec![]);
    loop {
        let page = a.ask(json!({ "op": "history", "user": ib, "before": before })).await.unwrap();
        let messages = page["messages"].as_array().unwrap().clone();
        before = messages[0]["id"].clone();
        all.splice(0..0, messages);
        if page["more"] == false {
            break;
        }
    }
    let texts: Vec<_> = all.iter().map(|m| m["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(texts, (0..95).map(|n| format!("message {n}")).collect::<Vec<_>>());
    server.stop().await;
}

#[tokio::test]
async fn sign_in_rules() {
    let folder = Folder::new();
    let server = folder.server().await;
    let a = App::open(server.invite(), None).await;
    assert_eq!(a.last_status(), "login");
    assert!(a.ask(json!({ "op": "state" })).await.is_err(), "rien sans compte");
    assert!(a.sign("register", "A", "motdepasse", ACCESS).await.unwrap_err().contains("2 à 20"));
    assert!(a.sign("register", "Alix", "court", ACCESS).await.unwrap_err().contains("au moins 8"));
    a.sign("register", "Alix", "motdepasse", ACCESS).await.unwrap();
    let token = a.seen.token.lock().unwrap().clone();

    // Le jeton suffit à revenir, jusqu'à la déconnexion.
    let again = App::open(server.invite(), token.clone()).await;
    assert_eq!(again.last_status(), "online");
    again.ask(json!({ "op": "logout", "token": token })).await.unwrap();
    let gone = App::open(server.invite(), token).await;
    assert_eq!(gone.last_status(), "login");
    assert!(gone.seen.token.lock().unwrap().is_none());

    assert!(gone.sign("register", "ALIX", "motdepasse", ACCESS).await.unwrap_err().contains("déjà pris"));
    for _ in 0..4 {
        assert!(gone.sign("login", "Alix", "pas le bon", "").await.unwrap_err().contains("incorrect"));
    }
    assert!(gone.sign("register", "Bob", "motdepasse", "mauvais").await.unwrap_err().contains("d'accès"));
    // Bloqué, même avec le bon mot de passe.
    assert!(gone.sign("login", "Alix", "motdepasse", "").await.unwrap_err().contains("Trop d'essais"));

    // Aucun mot de passe ni jeton en clair sur le disque.
    server.stop().await;
    for file in std::fs::read_dir(&folder.0).unwrap() {
        let data = std::fs::read(file.unwrap().path()).unwrap();
        for secret in ["motdepasse", ACCESS] {
            assert!(!data.windows(secret.len()).any(|part| part == secret.as_bytes()));
        }
    }
}

#[tokio::test]
async fn refuses_strange_servers_and_bad_data() {
    let (one, two) = (Folder::new(), Folder::new());
    assert!(Server::start(&one.0, 0, false, None).await.is_err(), "mot de passe obligatoire");
    let (server, other) = (one.server().await, two.server().await);
    let good = server.invite();

    // La bonne adresse avec un autre certificat : refusé.
    let fake = Invite { address: other.invite().address, ..good.clone() };
    assert_eq!(connect(&fake).await.unwrap_err(), ConnectError::Wrong);
    let off = other.invite();
    other.stop().await;
    assert_eq!(connect(&off).await.unwrap_err(), ConnectError::Off);

    assert_eq!(Invite::decode(&format!(" {}\n", good.encode())), Some(good.clone()));
    for bad in ["", "palabre-", "palabre-AAAA", "autre", &good.encode()[..50]] {
        assert_eq!(Invite::decode(bad), None);
    }
    // Sans la bonne clé d'invitation, le serveur raccroche sans rien dire.
    let mut stranger = connect(&Invite { key: [0; 16], ..good.clone() }).await.unwrap();
    let _ = write_frame(&mut stranger, &json!({ "op": "login", "id": 1 })).await;
    assert!(read_frame(&mut stranger, 100).await.is_err());

    let port: u16 = good.address.rsplit(':').next().unwrap().parse().unwrap();
    assert!(Server::start(&two.0, port, false, None).await.err().unwrap().contains("déjà utilisé"));

    // Un message énorme ou illisible coupe la connexion, pas le serveur.
    let mut big = connect(&good).await.unwrap();
    big.write_u32(u32::MAX).await.unwrap();
    big.flush().await.unwrap();
    assert!(read_frame(&mut big, 100).await.is_err());
    let mut odd = connect(&good).await.unwrap();
    write_frame(&mut odd, &json!([1, "x"])).await.unwrap();
    assert_eq!(read_frame(&mut odd, 100).await.unwrap()["error"], "session");
    server.stop().await;
}

/// Un en-tête WebP suivi de remplissage : le serveur ne lit que le format et la taille.
fn webp(kind: &[u8; 4], flags: u8, width: u32, height: u32, weight: usize) -> Vec<u8> {
    let mut data = b"RIFF\0\0\0\0WEBP".to_vec();
    data.extend(kind);
    data.extend([10, 0, 0, 0, flags, 0, 0, 0]);
    data.extend(&(width - 1).to_le_bytes()[..3]);
    data.extend(&(height - 1).to_le_bytes()[..3]);
    data.resize(weight, 7);
    data
}

#[tokio::test]
async fn profiles() {
    use base64::{Engine, prelude::BASE64_STANDARD};
    let folder = Folder::new();
    let server = folder.server().await;
    let (a, b, c) = tokio::join!(App::new(&server, "Alix"), App::new(&server, "Bea"), App::new(&server, "Cam"));
    let image = BASE64_STANDARD.encode(webp(b"VP8X", 0, 256, 256, 90_000));
    let set = |bio: &str, avatar: &str| json!({ "op": "profile", "bio": bio, "avatar": avatar });
    a.ask(set(" Salut ", &image)).await.unwrap();
    let me = a.state().await["me"].clone();
    let id = me["avatar"].clone();
    assert_eq!((me["bio"].as_str(), me["banner"].is_null(), me["since"].as_i64() > Some(0)), (Some("Salut"), true, true));

    // Visible par les amis et pendant une demande, pas par les autres.
    let get = json!({ "op": "image", "image": id });
    assert!(b.ask(get.clone()).await.is_err());
    a.ask(json!({ "op": "friend_ask", "name": "Bea" })).await.unwrap();
    assert_eq!(b.ask(get.clone()).await.unwrap(), image.as_str());
    assert!(b.state().await["incoming"][0]["bio"].is_null(), "la bio est pour les amis");
    b.ask(json!({ "op": "friend_accept", "user": me["id"] })).await.unwrap();
    assert_eq!(b.state().await["friends"][0]["bio"], "Salut");
    assert!(c.ask(get.clone()).await.is_err());

    // Le changement arrive tout seul chez l'ami. Sans « avatar », la photo reste.
    a.ask(json!({ "op": "profile", "bio": "Nouvelle" })).await.unwrap();
    b.until(|s| s.events.lock().unwrap().last().is_some_and(|e| e["data"]["friends"][0]["bio"] == "Nouvelle")).await;
    assert_eq!(a.state().await["me"]["avatar"], id);

    let bad = [
        webp(b"VP8X", 2, 256, 256, 900),   // animée
        webp(b"VP8X", 0, 5000, 256, 900),  // trop grande
        webp(b"VP8X", 0, 256, 256, 200_000), // trop lourde
        b"GIF89a".to_vec(),
        b"RIFF".to_vec(),
    ];
    for data in bad {
        assert!(a.ask(set("x", &BASE64_STANDARD.encode(data))).await.is_err());
    }
    assert!(a.ask(set(&"b".repeat(301), &image)).await.is_err());
    assert_eq!(a.state().await["me"]["bio"], "Nouvelle", "un refus ne change rien");

    // Enlevée : elle est vraiment effacée.
    a.ask(json!({ "op": "profile", "bio": "", "avatar": null })).await.unwrap();
    assert!(a.state().await["me"]["avatar"].is_null());
    assert!(a.ask(get).await.is_err());
    server.stop().await;
}

/// Une base de la partie A garde ses comptes en recevant les profils.
#[test]
fn old_database_is_upgraded() {
    let folder = Folder::new();
    let path = folder.0.join("palabre.db");
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, name_key TEXT NOT NULL UNIQUE, pass TEXT NOT NULL);
         INSERT INTO users VALUES (1, 'Zoé', 'zoé', 'x');",
    )
    .unwrap();
    drop(old);
    for _ in 0..2 {
        let state = crate::db::Db::open(&path).unwrap().state(1, |_| false).unwrap();
        assert_eq!((state["me"]["name"].as_str(), state["me"]["bio"].as_str()), (Some("Zoé"), Some("")));
    }
}

#[test]
fn duckdns_names() {
    use crate::duckdns::name;
    for good in ["mon-nom", " Mon-Nom.duckdns.org ", "https://mon-nom.duckdns.org/"] {
        assert_eq!(name(good).unwrap(), "mon-nom");
    }
    for bad in ["a b", "a.b", "x&token=1", "é"] {
        assert!(name(bad).is_err());
    }
}

/// Interroge vraiment DuckDNS : à lancer à la main avec `cargo test -- --ignored`.
#[tokio::test]
#[ignore]
async fn duckdns_answers() {
    let refused = crate::duckdns::update("palabre-essai", "00000000-0000-0000-0000-000000000000").await;
    assert_eq!(refused.unwrap_err(), "DuckDNS refuse : vérifie le nom et le jeton.");
}

/// Attend un état d'appel et rend l'événement.
async fn call_state(app: &App, state: &str) -> Value {
    let find = |seen: &Seen| {
        let events = seen.events.lock().unwrap();
        events.iter().rev().find(|e| e["event"] == "call" && e["data"]["state"] == state).cloned()
    };
    app.until(|seen| find(seen).is_some()).await;
    let found = find(&app.seen).unwrap()["data"].take();
    app.seen.events.lock().unwrap().clear();
    found
}

#[tokio::test]
async fn calls() {
    use tokio::net::UdpSocket;
    const HERE: std::net::IpAddr = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    let folder = Folder::new();
    let server = folder.server().await;
    let (a, b, c) = tokio::join!(App::new(&server, "Alix"), App::new(&server, "Bea"), App::new(&server, "Chloe"));
    let (ia, ib) = (a.id().await, b.id().await);
    assert!(a.ask(json!({ "op": "call_start", "user": ib })).await.is_err(), "pas encore amis");
    befriend(&a, &b, "Bea").await;
    befriend(&c, &b, "Bea").await;

    // Refusé.
    let id = a.ask(json!({ "op": "call_start", "user": ib })).await.unwrap();
    assert_eq!(call_state(&b, "ring").await["user"], ia);
    assert!(c.ask(json!({ "op": "call_start", "user": ib })).await.unwrap_err().contains("déjà en appel"));
    b.ask(json!({ "op": "call_end", "call": id })).await.unwrap();
    call_state(&a, "ended").await;
    b.seen.events.lock().unwrap().clear();

    // Accepté : chacun reçoit son laissez-passer, et seulement les deux.
    let id = a.ask(json!({ "op": "call_start", "user": ib })).await.unwrap();
    call_state(&b, "ring").await;
    assert!(c.ask(json!({ "op": "call_accept", "call": id })).await.is_err());
    assert!(a.ask(json!({ "op": "call_accept", "call": id })).await.is_err());
    b.ask(json!({ "op": "call_accept", "call": id })).await.unwrap();
    let (pa, pb) = (call_state(&a, "active").await, call_state(&b, "active").await);
    assert_ne!(pa["pass"], pb["pass"]);
    assert!(b.ask(json!({ "op": "call_accept", "call": id })).await.is_err(), "déjà accepté");
    a.ask(json!({ "op": "call_signal", "call": id, "sdp": "bonjour" })).await.unwrap();
    assert_eq!(call_state(&b, "signal").await["sdp"], "bonjour");
    assert!(c.ask(json!({ "op": "call_signal", "call": id, "sdp": "x" })).await.is_err());
    c.ask(json!({ "op": "call_end", "call": id })).await.unwrap();

    // Le son passe dans les deux sens, par les prises locales.
    let pass = |event: &Value| event["pass"].as_str().unwrap().to_owned();
    let (porta, worka) = crate::media::open(&server.invite(), &pass(&pa), HERE).await.unwrap();
    let (portb, workb) = crate::media::open(&server.invite(), &pass(&pb), HERE).await.unwrap();
    let (worka, workb) = (tokio::spawn(worka), tokio::spawn(workb));
    let (web_a, web_b) = (UdpSocket::bind("127.0.0.1:0").await.unwrap(), UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let mut data = [0; 2048];
    let mut heard = [false; 2];
    for _ in 0..50 {
        web_a.send_to(b"de A", ("127.0.0.1", porta)).await.unwrap();
        web_b.send_to(b"de B", ("127.0.0.1", portb)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        heard[0] |= web_a.try_recv(&mut data).is_ok_and(|n| &data[..n] == b"de B");
        heard[1] |= web_b.try_recv(&mut data).is_ok_and(|n| &data[..n] == b"de A");
        if heard == [true; 2] { break; }
    }
    assert_eq!(heard, [true; 2]);

    // Un laissez-passer inventé ne donne rien.
    let (_, fake) = crate::media::open(&server.invite(), "AAAA", HERE).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), fake).await.expect("connexion encore ouverte");

    // Raccrocher ferme aussi le passage du son.
    a.ask(json!({ "op": "call_end", "call": id })).await.unwrap();
    call_state(&b, "ended").await;
    for work in [worka, workb] {
        tokio::time::timeout(Duration::from_secs(3), work).await.expect("son encore ouvert").unwrap();
    }

    // Partir pendant la sonnerie ou l'appel termine l'appel.
    let id = a.ask(json!({ "op": "call_start", "user": ib })).await.unwrap();
    call_state(&b, "ring").await;
    b.ask(json!({ "op": "call_accept", "call": id })).await.unwrap();
    call_state(&b, "active").await;
    drop(a);
    call_state(&b, "ended").await;
    c.ask(json!({ "op": "call_start", "user": ib })).await.unwrap();
    server.stop().await;
}
