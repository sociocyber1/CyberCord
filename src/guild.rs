//! Your own servers ("guilds", like Discord's): a group of text and voice
//! channels for friends, family or a game — on the members' computers only.
//! No VPS, nobody to rent: history lives with every member and travels between
//! them; members find each other through the same network as everything else.
//!
//! * A server has a random id (`u.` + 16 letters), a name, an emoji and a
//!   colour, its channels, and an owner. Its description is signed by the
//!   owner; only a newer signed description (higher `rev`) replaces it.
//! * Everything said in it — messages, history, voice — is encrypted with the
//!   server key (XChaCha20-Poly1305), which only members have. Gossip carries
//!   it like any channel, but other users see only noise.
//! * Inviting = sending the description and the key in a sealed direct message
//!   (end-to-end encrypted to that person). Their CyberCord adds the server to
//!   the rail by itself; they can leave it any time.

use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};

const B64: base64::engine::general_purpose::GeneralPurpose = base64::engine::general_purpose::STANDARD_NO_PAD;

/// What a server is: signed by its owner.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Guild {
    pub id: String,
    pub name: String,
    /// An emoji or one letter, drawn on the rail tile.
    pub icon: String,
    /// Tile colour (r, g, b).
    pub color: [u8; 3],
    pub owner: String,
    pub text: Vec<String>,
    pub voice: Vec<String>,
    pub rev: u32,
    pub ts_ms: u64,
    #[serde(default)]
    pub sig: String,
}

/// A server I am in: its description and the key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Membership {
    pub guild: Guild,
    /// base64 of 32 random bytes.
    pub key: String,
    /// Who added me (peer id), empty if I created it.
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub joined_ms: u64,
    /// Other members I have met (peer ids): whom to connect to after a
    /// restart, so the server works even when nobody is "always online".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<String>,
}

/// At most this many remembered members per server.
pub const MAX_PEERS: usize = 256;

impl Membership {
    /// Remember a member; true when it is new.
    pub fn meet(&mut self, peer: &str) -> bool {
        if peer.is_empty() || self.peers.iter().any(|p| p == peer) {
            return false;
        }
        if self.peers.len() >= MAX_PEERS {
            self.peers.remove(0);
        }
        self.peers.push(peer.to_string());
        true
    }

    /// Everyone worth connecting to: the owner, who invited me, members met.
    pub fn contacts(&self) -> Vec<String> {
        let mut v = vec![self.guild.owner.clone()];
        if !self.by.is_empty() {
            v.push(self.by.clone());
        }
        for p in self.peers.iter().rev() {
            if !v.contains(p) {
                v.push(p.clone());
            }
        }
        v
    }
}

/// A member's "I'm here" inside a server (encrypted, on the server's own topic).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hello {
    pub peer: String,
    pub name: String,
    /// Voice room in this server, if any.
    #[serde(default)]
    pub voice: Option<String>,
    pub ts_ms: u64,
}

pub fn is_guild(id: &str) -> bool {
    id.starts_with("u.")
}

/// A channel name people can type: lowercase, dashes, ≤ 32 characters.
pub fn clean_channel(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if (c.is_whitespace() || c == '-' || c == '_') && !out.ends_with('-') {
            out.push('-');
        }
        if out.chars().count() >= 32 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

impl Guild {
    fn signing_bytes(&self) -> Vec<u8> {
        format!(
            "cybercord/guild/v1\n{}\n{}\n{}\n{:?}\n{}\n{}\n{}\n{}\n{}",
            self.id,
            self.name,
            self.icon,
            self.color,
            self.owner,
            self.text.join(","),
            self.voice.join(","),
            self.rev,
            self.ts_ms
        )
        .into_bytes()
    }

    pub fn sign(&mut self, key: &libp2p::identity::Keypair) {
        self.owner = key.public().to_peer_id().to_base58();
        if let Ok(s) = key.sign(&self.signing_bytes()) {
            self.sig = B64.encode(s);
        }
    }

    pub fn verify(&self) -> bool {
        let (Some(pk), Ok(sig)) = (crate::types::public_key_of(&self.owner), B64.decode(&self.sig)) else { return false };
        is_guild(&self.id) && !self.text.is_empty() && pk.verify(&self.signing_bytes(), &sig)
    }

    /// A new server with the given channels.
    pub fn create(key: &libp2p::identity::Keypair, name: &str, icon: &str, color: [u8; 3], text: &[&str], voice: &[&str]) -> Membership {
        let mut raw = [0u8; 10];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut raw);
        let id = format!("u.{}", base32(&raw));
        let mut g = Guild {
            id,
            name: name.trim().chars().take(48).collect(),
            icon: icon.chars().take(2).collect(),
            color,
            owner: String::new(),
            text: text.iter().map(|t| clean_channel(t)).filter(|t| !t.is_empty()).collect(),
            voice: voice.iter().map(|t| clean_channel(t)).filter(|t| !t.is_empty()).collect(),
            rev: 1,
            ts_ms: crate::types::now_ms(),
            sig: String::new(),
        };
        if g.text.is_empty() {
            g.text.push("general".into());
        }
        g.sign(key);
        let mut k = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut k);
        Membership { guild: g, key: B64.encode(k), by: String::new(), joined_ms: crate::types::now_ms(), peers: Vec::new() }
    }
}

fn base32(b: &[u8]) -> String {
    const A: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = String::new();
    for &x in b {
        bits = (bits << 8) | x as u32;
        n += 8;
        while n >= 5 {
            out.push(A[((bits >> (n - 5)) & 31) as usize] as char);
            n -= 5;
        }
    }
    out
}

impl Membership {
    pub fn key_bytes(&self) -> Option<[u8; 32]> {
        B64.decode(&self.key).ok()?.try_into().ok()
    }
}

/// Encrypt bytes with a server key: (nonce, ciphertext), both base64.
pub fn seal(key: &[u8; 32], plain: &[u8]) -> (String, String) {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut n = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut n);
    let ct = cipher.encrypt(XNonce::from_slice(&n), plain).unwrap_or_default();
    (B64.encode(n), B64.encode(ct))
}

pub fn open(key: &[u8; 32], nonce: &str, ct: &str) -> Option<Vec<u8>> {
    let n = B64.decode(nonce).ok()?;
    if n.len() != 24 {
        return None;
    }
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher.decrypt(XNonce::from_slice(&n), B64.decode(ct).ok()?.as_slice()).ok()
}

// ---- invitations travel inside a (sealed, signed) direct message ----

const MARK: &str = "[[cc-server:";

/// The text of an invitation message: a human line, then the data.
pub fn invite_body(m: &Membership, human: &str) -> String {
    // the newcomer gets a few recent members to connect to (not the whole list)
    let mut m = m.clone();
    let keep = m.peers.len().saturating_sub(24);
    m.peers.drain(..keep);
    let data = B64.encode(serde_json::to_vec(&m).unwrap_or_default());
    format!("{human}\n{MARK}{data}]]")
}

/// Is there an invitation in this message? (the membership, and the text without the data)
pub fn parse_invite(body: &str) -> Option<(Membership, String)> {
    let start = body.find(MARK)?;
    let rest = &body[start + MARK.len()..];
    let end = rest.find("]]")?;
    let m: Membership = serde_json::from_slice(&B64.decode(rest[..end].trim()).ok()?).ok()?;
    if !m.guild.verify() || m.key_bytes().is_none() {
        return None;
    }
    Some((m, body[..start].trim_end().to_string()))
}

/// Just the human part of a message (hides invitation data).
pub fn visible_body(body: &str) -> &str {
    match body.find(MARK) {
        Some(i) => body[..i].trim_end(),
        None => body,
    }
}

pub fn has_invite(body: &str) -> bool {
    body.contains(MARK)
}

// ---- my servers on disk ----

fn path() -> std::path::PathBuf {
    crate::store::data_dir().join("servers.json")
}

pub fn load() -> Vec<Membership> {
    std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str::<Vec<Membership>>(&t).ok()).unwrap_or_default().into_iter().filter(|m| m.guild.verify()).collect()
}

pub fn save(list: &[Membership]) {
    if let Ok(t) = serde_json::to_string_pretty(list) {
        let p = path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, t).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_sign_invite_parse() {
        let kp = libp2p::identity::Keypair::generate_ed25519();
        let m = Guild::create(&kp, "Семья", "🏡", [0x35, 0x84, 0xe4], &["общий", "Фото и видео"], &["Голос"]);
        assert!(m.guild.verify());
        assert_eq!(m.guild.text, vec!["общий", "фото-и-видео"]);
        let body = invite_body(&m, "Приглашаю на сервер «Семья»");
        let (back, human) = parse_invite(&body).unwrap();
        assert_eq!(back.guild, m.guild);
        assert_eq!(human, "Приглашаю на сервер «Семья»");
        assert_eq!(visible_body(&body), "Приглашаю на сервер «Семья»");
        // a tampered description is refused
        let mut bad = m.clone();
        bad.guild.name = "Взлом".into();
        assert!(parse_invite(&invite_body(&bad, "x")).is_none());
    }

    #[test]
    fn server_key_encrypts() {
        let kp = libp2p::identity::Keypair::generate_ed25519();
        let m = Guild::create(&kp, "Игры", "🎮", [1, 2, 3], &["general"], &[]);
        let k = m.key_bytes().unwrap();
        let (n, c) = seal(&k, b"secret");
        assert_eq!(open(&k, &n, &c).unwrap(), b"secret");
        assert!(open(&[9u8; 32], &n, &c).is_none());
    }
}
