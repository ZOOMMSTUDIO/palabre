//! Les appels en cours sur le serveur : qui appelle qui, et le passage du son entre les deux.
//! Le son est chiffré d'un Palabre à l'autre : le serveur transmet des paquets sans les lire.
use crate::net::{Fingerprint, sha256};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use std::collections::HashMap;
use tokio::sync::mpsc;

/// Paquets en attente vers quelqu'un : au-delà on les jette, un son en retard ne sert à rien.
const QUEUE: usize = 32;

#[derive(Default)]
pub struct Calls {
    next: u64,
    list: HashMap<u64, Call>,
}
struct Call {
    /// Celui qui appelle, puis celui qui est appelé. La connexion de l'appelé est connue quand il accepte.
    sides: [Side; 2],
}
struct Side {
    user: i64,
    peer: Option<u64>,
    pass: Option<Fingerprint>,
    out: Option<mpsc::Sender<Vec<u8>>>,
}
impl Side {
    fn new(user: i64, peer: Option<u64>) -> Self {
        Self { user, peer, pass: None, out: None }
    }
}

impl Calls {
    pub fn busy(&self, user: i64) -> bool {
        self.list.values().any(|call| call.sides.iter().any(|side| side.user == user))
    }
    pub fn start(&mut self, me: i64, peer: u64, other: i64) -> u64 {
        self.next += 1;
        self.list.insert(self.next, Call { sides: [Side::new(me, Some(peer)), Side::new(other, None)] });
        self.next
    }
    /// Rend les deux connexions et leur laissez-passer pour le son.
    pub fn accept(&mut self, id: u64, me: i64, peer: u64) -> Option<[(i64, u64, String); 2]> {
        let call = self.list.get_mut(&id)?;
        if call.sides[1].user != me || call.sides[1].peer.is_some() {
            return None;
        }
        let mut passes = [[0; 32]; 2];
        for pass in &mut passes {
            getrandom::fill(pass).ok()?;
        }
        call.sides[1].peer = Some(peer);
        let mut given = call.sides.iter_mut().zip(passes).map(|(side, pass)| {
            side.pass = Some(sha256(&pass));
            Some((side.user, side.peer?, BASE64_URL_SAFE_NO_PAD.encode(pass)))
        });
        Some([given.next()??, given.next()??])
    }
    /// L'autre côté d'un appel accepté, vu depuis cette connexion.
    pub fn other(&self, id: u64, peer: u64) -> Option<(i64, u64)> {
        let [a, b] = &self.list.get(&id)?.sides;
        let other = if a.peer == Some(peer) { b } else if b.peer == Some(peer) { a } else { return None };
        Some((other.user, other.peer?))
    }
    /// Raccrocher ou refuser. Rend les deux personnes à prévenir.
    pub fn end(&mut self, id: u64, me: i64, peer: u64) -> Option<[i64; 2]> {
        let mine = |side: &Side| side.user == me && side.peer.is_none_or(|p| p == peer);
        if !self.list.get(&id)?.sides.iter().any(mine) {
            return None;
        }
        self.list.remove(&id).map(|call| call.sides.map(|side| side.user))
    }
    /// Cette connexion est partie. `gone` : la personne n'en a plus aucune.
    pub fn leave(&mut self, me: i64, peer: u64, gone: bool) -> Vec<(u64, [i64; 2])> {
        self.end_where(|call| {
            call.sides.iter().any(|side| {
                side.peer == Some(peer) || (gone && side.user == me && side.peer.is_none())
            })
        })
    }
    pub fn part(&mut self, a: i64, b: i64) -> Vec<(u64, [i64; 2])> {
        self.end_where(|call| {
            let users = [call.sides[0].user, call.sides[1].user];
            users == [a, b] || users == [b, a]
        })
    }
    fn end_where(&mut self, over: impl Fn(&Call) -> bool) -> Vec<(u64, [i64; 2])> {
        let ended: Vec<_> = self
            .list
            .iter()
            .filter(|(_, call)| over(call))
            .map(|(id, call)| (*id, [call.sides[0].user, call.sides[1].user]))
            .collect();
        ended.iter().for_each(|(id, _)| _ = self.list.remove(id));
        ended
    }

    /// Entre dans le passage du son avec son laissez-passer. La file se ferme avec l'appel.
    pub fn join(&mut self, pass: &str) -> Option<(u64, usize, mpsc::Receiver<Vec<u8>>)> {
        let pass = sha256(&BASE64_URL_SAFE_NO_PAD.decode(pass).ok()?);
        self.list.iter_mut().find_map(|(id, call)| {
            let at = call.sides.iter().position(|side| side.pass == Some(pass))?;
            let (out, waiting) = mpsc::channel(QUEUE);
            call.sides[at].out = Some(out);
            Some((*id, at, waiting))
        })
    }
    /// Passe un paquet à l'autre. `false` : l'appel est fini.
    pub fn pass_on(&self, id: u64, from: usize, packet: Vec<u8>) -> bool {
        let Some(call) = self.list.get(&id) else { return false };
        if let Some(out) = &call.sides[1 - from].out {
            let _ = out.try_send(packet);
        }
        true
    }
}
