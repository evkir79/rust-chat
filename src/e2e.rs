//! Ende-til-ende-kryptering av private meldinger (`/emsg`).
//!
//! Hver klient lager et X25519-nøkkelpar når den starter og sender den
//! offentlige nøkkelen til serveren med `/key`. For å sende en kryptert melding
//! henter avsenderen mottakerens nøkkel (`/pubkey navn`), regner ut en felles
//! hemmelighet med Diffie–Hellman og krypterer med ChaCha20-Poly1305.
//! Serveren videresender bare `e2e:…` og kan ikke lese innholdet.
//!
//! Formatet er `e2e:` + base64(avsenderens offentlige nøkkel ‖ nonce ‖ chiffertekst).
//!
//! Begrensning: serveren deler ut nøklene. En ond server kan gi deg en falsk
//! nøkkel. Sammenlign fingeravtrykkene (`/nøkkel`) for å være helt sikker.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::Aead;
use chacha20poly1305::{ChaCha20Poly1305, Key, KeyInit, Nonce};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

const PREFIX: &str = "e2e:";

/// Ser teksten ut som en kryptert melding?
pub fn is_sealed(text: &str) -> bool {
    text.starts_with(PREFIX)
}

/// Gjør en offentlig nøkkel i base64 om til bytes.
pub fn parse_key(b64: &str) -> Option<[u8; 32]> {
    STANDARD.decode(b64.trim()).ok()?.try_into().ok()
}

/// Kort, lesbart fingeravtrykk av en offentlig nøkkel, f.eks. `3f2a 91c0 7be4 05d1`.
pub fn fingerprint(public: &[u8; 32]) -> String {
    let hash = Sha256::digest(public);
    hash[..8]
        .chunks(2)
        .map(|c| format!("{:02x}{:02x}", c[0], c[1]))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Ditt nøkkelpar for denne økten.
pub struct Identity {
    secret: StaticSecret,
    public: PublicKey,
}

impl Default for Identity {
    fn default() -> Self {
        Self::new()
    }
}

impl Identity {
    pub fn new() -> Self {
        let secret = StaticSecret::from(rand::random::<[u8; 32]>());
        let public = PublicKey::from(&secret);
        Self { secret, public }
    }

    /// Gjenoppretter et lagret nøkkelpar, så krypterte meldinger kan leses på tvers av økter.
    pub fn from_secret(secret: [u8; 32]) -> Self {
        let secret = StaticSecret::from(secret);
        let public = PublicKey::from(&secret);
        Self { secret, public }
    }

    /// Den hemmelige nøkkelen, for lagring på egen maskin. Del den aldri.
    pub fn secret(&self) -> [u8; 32] {
        self.secret.to_bytes()
    }

    pub fn public(&self) -> [u8; 32] {
        self.public.to_bytes()
    }

    pub fn public_b64(&self) -> String {
        STANDARD.encode(self.public())
    }

    fn cipher(&self, peer: &[u8; 32]) -> ChaCha20Poly1305 {
        let shared = self.secret.diffie_hellman(&PublicKey::from(*peer));
        // Utled nøkkelen i stedet for å bruke DH-resultatet direkte.
        let mut h = Sha256::new();
        h.update(b"rust-chat e2e v1");
        h.update(shared.as_bytes());
        let key: [u8; 32] = h.finalize().into();
        ChaCha20Poly1305::new(&Key::from(key))
    }

    /// Krypterer `text` til mottakeren med offentlig nøkkel `peer`.
    pub fn seal(&self, peer: &[u8; 32], text: &str) -> String {
        let nonce: [u8; 12] = rand::random();
        let ciphertext = self
            .cipher(peer)
            .encrypt(&Nonce::from(nonce), text.as_bytes())
            .expect("kryptering av en vanlig melding feiler ikke");
        let mut out = Vec::with_capacity(32 + 12 + ciphertext.len());
        out.extend_from_slice(&self.public());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        format!("{PREFIX}{}", STANDARD.encode(out))
    }

    /// Dekrypterer en melding. For meldinger du selv sendte, oppgi mottakerens
    /// nøkkel i `peer`; ellers brukes avsenderens nøkkel fra meldingen.
    pub fn open(&self, text: &str, peer: Option<&[u8; 32]>) -> Option<String> {
        let raw = STANDARD.decode(text.strip_prefix(PREFIX)?).ok()?;
        if raw.len() < 32 + 12 + 16 {
            return None;
        }
        let (sender, rest) = raw.split_at(32);
        let (nonce, ciphertext) = rest.split_at(12);
        let sender: [u8; 32] = sender.try_into().ok()?;
        let nonce: [u8; 12] = nonce.try_into().ok()?;
        let peer = if sender == self.public() {
            *peer?
        } else {
            sender
        };
        let plain = self
            .cipher(&peer)
            .decrypt(&Nonce::from(nonce), ciphertext)
            .ok()?;
        String::from_utf8(plain).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper() {
        let alice = Identity::new();
        let bob = Identity::new();
        let eve = Identity::new();

        let sealed = alice.seal(&bob.public(), "hemmelig 🦀");
        assert!(is_sealed(&sealed));
        assert!(!sealed.contains("hemmelig"));
        assert_eq!(bob.open(&sealed, None).as_deref(), Some("hemmelig 🦀"));
        // Avsenderen kan lese sin egen melding med mottakerens nøkkel.
        assert_eq!(
            alice.open(&sealed, Some(&bob.public())).as_deref(),
            Some("hemmelig 🦀")
        );
        // Andre kan ikke.
        assert_eq!(eve.open(&sealed, None), None);

        // Endres ett tegn, avvises meldingen.
        let mut bytes = sealed.into_bytes();
        let last = bytes.len() - 3;
        bytes[last] = if bytes[last] == b'A' { b'B' } else { b'A' };
        assert_eq!(bob.open(&String::from_utf8(bytes).unwrap(), None), None);
    }

    #[test]
    fn keys_roundtrip() {
        let id = Identity::new();
        assert_eq!(parse_key(&id.public_b64()), Some(id.public()));
        assert_eq!(fingerprint(&id.public()).len(), 19);
    }
}
