//! La connexion de l'appli au serveur : elle s'ouvre, se surveille et se rouvre toute seule.
use crate::net::{ConnectError, Invite, MAX_REPLY, connect, read_frame, write_frame};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Notify, mpsc, oneshot},
    time::{interval, timeout},
};

pub type Call = (Value, oneshot::Sender<Value>);

/// Ce que l'appli fait des nouvelles venues du serveur, et où elle range le jeton de connexion.
pub trait Host: Send + Sync + 'static {
    fn status(&self, status: &'static str);
    fn event(&self, event: Value);
    fn token(&self) -> Option<String>;
    fn set_token(&self, token: Option<&str>);
}

#[derive(Default)]
pub struct Link {
    calls: Mutex<Option<mpsc::Sender<Call>>>,
    /// Réveille la connexion sans attendre le prochain essai.
    pub wake: Notify,
}

const CUT: &str = "Serveur éteint ou injoignable.";

impl Link {
    pub async fn call(&self, request: Value) -> Result<Value, String> {
        let calls = self.calls.lock().unwrap().clone().ok_or(CUT)?;
        let (answer, wait) = oneshot::channel();
        calls.try_send((request, answer)).map_err(|_| CUT)?;
        let mut reply = timeout(Duration::from_secs(20), wait).await.map_err(|_| CUT)?.map_err(|_| CUT)?;
        match reply["error"].as_str() {
            Some(error) => Err(error.into()),
            None => Ok(reply["ok"].take()),
        }
    }

    /// Tourne tant que l'appli est liée à ce serveur.
    pub async fn run(&self, invite: Invite, host: &impl Host) {
        let mut pause = 1;
        loop {
            match connect(&invite).await {
                Ok(stream) => {
                    let (opened, heard) = (Instant::now(), AtomicBool::new(false));
                    let (calls, waiting) = mpsc::channel(64);
                    *self.calls.lock().unwrap() = Some(calls);
                    tokio::select! {
                        _ = pump(stream, waiting, &heard, |event| host.event(event)) => {}
                        _ = self.resume(host) => {}
                    }
                    *self.calls.lock().unwrap() = None;
                    // Coupé aussitôt : on n'insiste pas, le serveur nous prendrait pour une attaque.
                    if opened.elapsed() > Duration::from_secs(20) {
                        pause = 1;
                    }
                    // Raccroché sans un mot : la clé de l'invitation n'est plus la bonne.
                    let refused = !heard.load(Ordering::Relaxed) && opened.elapsed() < Duration::from_secs(5);
                    host.status(if refused { "refused" } else { "offline" });
                }
                Err(ConnectError::Off) => host.status("offline"),
                Err(ConnectError::Wrong) => host.status("wrong"),
            }
            let _ = timeout(Duration::from_secs(pause), self.wake.notified()).await;
            pause = (pause * 2).min(15);
        }
    }

    /// Reprend la session gardée sur ce PC, puis laisse la connexion ouverte.
    async fn resume(&self, host: &impl Host) {
        match host.token() {
            None => host.status("login"),
            Some(token) => match self.call(json!({ "op": "resume", "token": token })).await {
                Ok(_) => host.status("online"),
                Err(error) if error == "session" => {
                    host.set_token(None);
                    host.status("login");
                }
                // Coupure ou panne : on garde le jeton et on recommence.
                Err(_) => return,
            },
        }
        std::future::pending().await
    }

    pub async fn sign_in(&self, request: Value, host: &impl Host) -> Result<(), String> {
        let reply = self.call(request).await?;
        host.set_token(reply["token"].as_str());
        host.status("online");
        Ok(())
    }
}

async fn pump(
    stream: impl AsyncRead + AsyncWrite,
    mut calls: mpsc::Receiver<Call>,
    heard: &AtomicBool,
    on_event: impl Fn(Value),
) {
    let (mut input, mut output) = tokio::io::split(stream);
    let waiting = Mutex::new(HashMap::<u64, oneshot::Sender<Value>>::new());
    let writing = async {
        let mut next = 0;
        let mut beat = interval(Duration::from_secs(20));
        loop {
            let request = tokio::select! {
                call = calls.recv() => {
                    let Some((mut request, answer)) = call else { break };
                    next += 1;
                    request["id"] = next.into();
                    let mut waiting = waiting.lock().unwrap();
                    waiting.retain(|_, answer| !answer.is_closed());
                    waiting.insert(next, answer);
                    request
                }
                _ = beat.tick() => json!({ "op": "ping" }),
            };
            let sent = timeout(Duration::from_secs(20), write_frame(&mut output, &request)).await;
            if !matches!(sent, Ok(Ok(()))) {
                break;
            }
        }
    };
    let reading = async {
        // Le serveur répond à chaque « ping » : 50 secondes de silence veulent dire qu'il n'est plus là.
        while let Ok(Ok(mut frame)) = timeout(Duration::from_secs(50), read_frame(&mut input, MAX_REPLY)).await {
            heard.store(true, Ordering::Relaxed);
            if frame["event"].is_string() {
                on_event(frame);
            } else if let Some(answer) =
                frame["id"].as_u64().and_then(|id| waiting.lock().unwrap().remove(&id))
            {
                let _ = answer.send(frame.take());
            }
        }
    };
    tokio::select! { _ = writing => {}, _ = reading => {} }
}
