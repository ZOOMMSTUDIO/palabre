//! Palabre vu par quelqu'un qui veut entrer ou tout casser. Chaque attaque doit échouer.
use crate::{
    net::{connect, read_frame, write_frame},
    tests::{ACCESS, App, Folder, befriend},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

async fn raw(stream: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin), request: Value) -> Value {
    write_frame(stream, &request).await.unwrap();
    read_frame(stream, 1 << 22).await.unwrap()
}

/// Un compte à soi ne doit pas servir à remettre à zéro le compteur d'essais ratés.
#[tokio::test]
async fn guessing_a_password_between_two_good_logins() {
    let folder = Folder::new();
    let server = folder.server().await;
    let _victim = App::new(&server, "Victime").await;
    let _pirate = App::new(&server, "Pirate").await;
    let mut tried = 0;
    for round in 0..4 {
        for n in 0..4 {
            let mut c = connect(&server.invite()).await.unwrap();
            let reply = raw(&mut c, json!({ "id": 1, "op": "login", "name": "Victime", "password": format!("essai-{round}-{n}") })).await;
            tried += usize::from(reply["error"].as_str().unwrap().contains("incorrect"));
        }
        let mut c = connect(&server.invite()).await.unwrap();
        raw(&mut c, json!({ "id": 1, "op": "login", "name": "Pirate", "password": "motdepasse" })).await;
    }
    assert!(tried <= 5, "{tried} mots de passe essayés sans blocage");
    server.stop().await;
}

/// Le temps de réponse ne doit pas dire si un pseudo existe.
#[tokio::test]
async fn finding_names_with_a_stopwatch() {
    let folder = Folder::new();
    let server = folder.server().await;
    let _a = App::new(&server, "Existe").await;
    let mut times = [Duration::MAX; 2];
    for (n, name) in ["Existe", "Nexistepas", "Existe", "Nexistepas"].into_iter().enumerate() {
        let mut c = connect(&server.invite()).await.unwrap();
        let start = Instant::now();
        raw(&mut c, json!({ "id": 1, "op": "login", "name": name, "password": "mauvais mot" })).await;
        times[n % 2] = times[n % 2].min(start.elapsed());
    }
    let ratio = times[0].as_secs_f64() / times[1].as_secs_f64();
    assert!((0.5..2.0).contains(&ratio), "pseudo connu {:?}, inconnu {:?}", times[0], times[1]);
    server.stop().await;
}

/// Le serveur ne doit pas renvoyer ce qu'on lui donne sans regarder, ni l'empiler en mémoire.
#[tokio::test]
async fn filling_memory_with_giant_ids() {
    let folder = Folder::new();
    let server = folder.server().await;
    let mut c = connect(&server.invite()).await.unwrap();
    let hello = json!({ "id": 1, "op": "register", "name": "Pirate", "password": "motdepasse", "access": ACCESS });
    raw(&mut c, hello).await;
    let reply = raw(&mut c, json!({ "id": "x".repeat(900_000), "op": "ping" })).await;
    assert!(reply.to_string().len() < 1000, "réponse de {} octets", reply.to_string().len());
    server.stop().await;
}

/// Deux pseudos qui se ressemblent à l'œil ne doivent pas pouvoir coexister.
#[tokio::test]
async fn pretending_to_be_a_friend() {
    let folder = Folder::new();
    let server = folder.server().await;
    let _a = App::new(&server, "Paco Bon").await;
    // Lettres cyrilliques, double espace, espaces autour de rien, lettres d'une autre écriture.
    for fake in ["Расо Bon", "Paco  Bon", "Pаco Bon", "Ｐaco Bon"] {
        let c = App::open(server.invite(), None).await;
        assert!(c.sign("register", fake, "motdepasse", ACCESS).await.is_err(), "« {fake} » accepté");
    }
    server.stop().await;
}

/// Un ami malveillant ne doit pas pouvoir inonder le disque.
#[tokio::test]
async fn flooding_messages() {
    let folder = Folder::new();
    let server = folder.server().await;
    let (a, b) = tokio::join!(App::new(&server, "Alix"), App::new(&server, "Bea"));
    befriend(&a, &b, "Bea").await;
    let ib = b.id().await;
    let start = Instant::now();
    let mut sent = 0;
    while start.elapsed() < Duration::from_secs(4) {
        let request = json!({ "op": "send", "user": ib, "text": "x".repeat(4000), "nonce": sent.to_string() });
        sent += usize::from(a.ask(request).await.is_ok());
    }
    assert!(sent < 150, "{sent} messages en 4 secondes");
    server.stop().await;
}

/// Des milliers de demandes absurdes : le serveur doit toujours répondre aux autres.
#[tokio::test]
async fn garbage_does_not_break_the_server() {
    let folder = Folder::new();
    let server = folder.server().await;
    let a = App::new(&server, "Alix").await;
    let mut seed = 42u64;
    let mut dice = move |max: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % max
    };
    let odd = [
        Value::Null, json!(true), json!(-1), json!(i64::MIN), json!(i64::MAX), json!(u64::MAX), json!(1e300), json!(""),
        json!("' OR 1=1 --"), json!("\u{0}\u{202e}é"), json!([]), json!([[{}]]), json!({}), json!("UklGRg=="), json!("====")
    ];
    let ops = ["state", "send", "history", "read", "profile", "image", "friend_ask", "friend_accept", "friend_remove",
        "call_start", "call_accept", "call_signal", "call_end", "logout", "login", "register", "resume", "ping", "", "x"];
    let keys = ["user", "text", "nonce", "before", "last", "bio", "avatar", "banner", "image", "name", "token", "call", "sdp", "id", "access", "password"];
    for signed in [false, true] {
        for _ in 0..6 {
            let mut c = connect(&server.invite()).await.unwrap();
            if signed {
                write_frame(&mut c, &json!({ "id": 0, "op": "resume", "token": a.token() })).await.unwrap();
            }
            for _ in 0..if signed { 50 } else { 25 } {
                let mut request = json!({ "op": ops[dice(ops.len())] });
                // « login » et « register » coûtent cher exprès : on les teste ailleurs.
                if !signed && dice(4) > 0 { request["op"] = json!("resume"); }
                for _ in 0..dice(6) {
                    request[keys[dice(keys.len())]] = odd[dice(odd.len())].clone();
                }
                if dice(12) == 0 { request = odd[dice(odd.len())].clone(); }
                if write_frame(&mut c, &request).await.is_err() { break; }
            }
            // Puis des octets au hasard, sans respecter le format.
            let noise: Vec<u8> = (0..300).map(|_| dice(256) as u8).collect();
            let _ = c.write_all(&noise).await;
            let _ = c.flush().await;
            let _ = tokio::time::timeout(Duration::from_millis(300), async { while read_frame(&mut c, 1 << 22).await.is_ok() {} }).await;
        }
    }
    // Des images abîmées de toutes les tailles.
    for size in 0..60 {
        let mut data = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        data.resize(size, dice(256) as u8);
        crate::image::acceptable(&data);
        if size > 15 {
            for kind in [b"VP8 ", b"VP8L"] {
                data[12..16].copy_from_slice(kind);
                crate::image::acceptable(&data);
            }
        }
    }
    let b = App::open(server.invite(), a.token()).await;
    assert_eq!(b.last_status(), "online");
    assert_eq!(b.state().await["me"]["name"], "Alix");
    server.stop().await;
}

/// Bloqué : coupé tout de suite, et ni son jeton ni son mot de passe ne marchent plus.
#[tokio::test]
async fn blocked_people_stay_out() {
    let folder = Folder::new();
    let server = folder.server().await;
    let (a, b) = tokio::join!(App::new(&server, "Alix"), App::new(&server, "Pirate"));
    let (id, token) = (b.id().await.as_i64().unwrap(), b.token());
    let mut old = connect(&server.invite()).await.unwrap();
    raw(&mut old, json!({ "id": 1, "op": "resume", "token": token })).await;
    server.block(id, true).unwrap();
    assert!(read_frame(&mut old, 1 << 20).await.is_err(), "connexion encore ouverte");
    let mut c = connect(&server.invite()).await.unwrap();
    assert_eq!(raw(&mut c, json!({ "id": 1, "op": "resume", "token": token })).await["error"], "session");
    assert!(b.sign("login", "Pirate", "motdepasse", "").await.is_err());
    assert_eq!(a.state().await["me"]["name"], "Alix");
    server.block(id, false).unwrap();
    let back = App::open(server.invite(), None).await;
    back.sign("login", "Pirate", "motdepasse", "").await.unwrap();
    server.stop().await;
}

/// Une invitation qui a fuité ne doit plus rien ouvrir une fois renouvelée.
#[tokio::test]
async fn leaked_invitation_can_be_cancelled() {
    let folder = Folder::new();
    let server = folder.server().await;
    let a = App::new(&server, "Alix").await;
    let old = server.invite();
    server.forget_invite().unwrap();
    server.stop().await;
    let server = folder.server().await;
    assert_eq!(server.invite().fingerprint, old.fingerprint);
    let leaked = crate::net::Invite { address: server.invite().address, ..old };
    let mut c = connect(&leaked).await.unwrap();
    let _ = write_frame(&mut c, &json!({ "op": "ping" })).await;
    assert!(read_frame(&mut c, 1000).await.is_err());
    assert_eq!(App::open(leaked, a.token()).await.last_status(), "refused");
    // Avec la nouvelle, les amis gardent leur compte sans se reconnecter.
    assert_eq!(App::open(server.invite(), a.token()).await.last_status(), "online");
    server.stop().await;
}
