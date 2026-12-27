//! Le son d'un appel, côté appli. Le moteur web envoie et reçoit sur une prise locale de ce PC ;
//! les paquets passent par une connexion chiffrée à part vers le serveur, sur le même port que le reste.
use crate::net::{Invite, connect, read_packet, write_frame, write_packet};
use serde_json::json;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Mutex,
};
use tokio::net::UdpSocket;

/// `here` : une adresse de ce PC, celle que le moteur web utilise (il refuse 127.0.0.1).
/// Seuls les paquets partis de ce PC sont acceptés.
/// Rend le port de la prise locale, et le travail à faire tourner pendant l'appel.
pub async fn open(invite: &Invite, pass: &str, here: IpAddr) -> Result<(u16, impl Future<Output = ()> + Send + use<>), String> {
    const FAILED: &str = "Le son n'a pas pu se connecter.";
    if here.is_unspecified() || here.is_multicast() {
        return Err(FAILED.into());
    }
    let socket = UdpSocket::bind((here, 0)).await.map_err(|_| FAILED)?;
    let port = socket.local_addr().map_err(|_| FAILED)?.port();
    let mut tls = connect(invite).await.map_err(|_| FAILED)?;
    write_frame(&mut tls, &json!({ "op": "media", "token": pass })).await.map_err(|_| FAILED)?;
    let work = async move {
        let (mut input, mut output) = tokio::io::split(tls);
        // Le moteur web parle en premier : on apprend ainsi où lui répondre.
        let web = Mutex::new(None::<SocketAddr>);
        let sending = async {
            let mut data = [0; 2048];
            loop {
                // Windows signale ici un paquet précédent perdu : ce n'est pas une panne.
                let Ok((size, from)) = socket.recv_from(&mut data).await else {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    continue;
                };
                if from.ip() != here {
                    continue;
                }
                *web.lock().unwrap() = Some(from);
                if write_packet(&mut output, &data[..size]).await.is_err() {
                    break;
                }
            }
        };
        let receiving = async {
            while let Ok(packet) = read_packet(&mut input).await {
                let to = *web.lock().unwrap();
                if let Some(to) = to {
                    let _ = socket.send_to(&packet, to).await;
                }
            }
        };
        tokio::select! { _ = sending => {}, _ = receiving => {} }
    };
    Ok((port, work))
}
