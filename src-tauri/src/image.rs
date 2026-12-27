//! Contrôle des images de profil. L'appli les réduit et les convertit avant l'envoi ;
//! le serveur vérifie quand même, car il ne peut pas faire confiance à ce qu'il reçoit.

pub const MAX_AVATAR: usize = 150 * 1024;
pub const MAX_BANNER: usize = 400 * 1024;
const MAX_SIDE: u32 = 1024;

/// Une image WebP fixe, de taille raisonnable.
pub fn acceptable(data: &[u8]) -> bool {
    size(data).is_some_and(|(width, height)| {
        (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height)
    })
}

fn size(data: &[u8]) -> Option<(u32, u32)> {
    if data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WEBP" {
        return None;
    }
    let b = |at: usize| data.get(at).map(|byte| u32::from(*byte));
    match data.get(12..16)? {
        b"VP8 " => Some(((b(26)? | b(27)? << 8) & 0x3fff, (b(28)? | b(29)? << 8) & 0x3fff)),
        b"VP8L" => {
            let bits = b(21)? | b(22)? << 8 | b(23)? << 16 | b(24)? << 24;
            Some(((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1))
        }
        // Le bit 2 annonce une animation : refusée pour l'instant.
        b"VP8X" if b(20)? & 2 == 0 => Some((
            (b(24)? | b(25)? << 8 | b(26)? << 16) + 1,
            (b(27)? | b(28)? << 8 | b(29)? << 16) + 1,
        )),
        _ => None,
    }
}
