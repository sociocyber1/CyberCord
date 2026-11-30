//! Shared wire + domain types for the CyberCord desktop app.

use serde::{Deserialize, Serialize};

/// A channel inside a guild (server). The pair is the room identity; its gossip
/// topic and on-disk file are both derived from it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChannelId {
    pub guild: String,
    pub channel: String,
}

impl ChannelId {
    pub fn new(guild: impl Into<String>, channel: impl Into<String>) -> Self {
        Self { guild: guild.into(), channel: channel.into() }
    }
    /// A direct-message conversation, keyed by the *other* person's peer id.
    pub fn dm(other_peer: impl Into<String>) -> Self {
        Self { guild: "dm".into(), channel: other_peer.into() }
    }
    pub fn is_dm(&self) -> bool {
        self.guild == "dm"
    }
    /// Gossip topic string for this channel.
    pub fn topic(&self) -> String {
        format!("cc/ch/{}/{}", self.guild, self.channel)
    }
    /// Safe file stem for persistence.
    pub fn file_stem(&self) -> String {
        let san = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect::<String>();
        format!("{}__{}", san(&self.guild), san(&self.channel))
    }
}

/// One chat event; `name` is a cosmetic display name.
///
/// Since 0.12 every event carries its author's peer id (`from`) and an Ed25519
/// signature (`sig`) by that peer's key, so the author stays provable when the
/// event is replayed by someone else during history sync. That is what makes
/// editing and deleting safe without a server: an edit or delete is itself a
/// signed event (`edits` = target id) and is accepted only from the target's
/// own author. Older unsigned events are still shown but cannot be edited.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatEvent {
    /// Stable unique id (dedup across re-publish / history sync).
    pub id: String,
    pub channel: ChannelId,
    pub name: String,
    pub body: String,
    pub ts_ms: u64,
    /// Optional media: GIF, image or video circle (content-addressed blob).
    #[serde(default)]
    pub attach: Option<Attachment>,
    /// Author's peer id (base58); empty for legacy/unsigned events.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// Base64 Ed25519 signature over [`ChatEvent::signing_bytes`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sig: String,
    /// This event edits (new `body`) or deletes (`deleted`) the event with this id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits: Option<String>,
    /// Version index of the edited message: 1 = original, 2 = first edit, …
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: u32,
    /// Delete the target (with `edits`), or "this original was deleted" on disk.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deleted: bool,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}
fn is_false(v: &bool) -> bool {
    !*v
}

impl ChatEvent {
    pub fn new(channel: ChannelId, name: impl Into<String>, body: impl Into<String>) -> Self {
        let ts_ms = now_ms();
        let id = format!("{:032x}", rand::random::<u128>());
        Self { id, channel, name: name.into(), body: body.into(), ts_ms, attach: None, from: String::new(), sig: String::new(), edits: None, rev: 0, deleted: false }
    }

    /// Everything the author vouches for. The channel is left out on purpose:
    /// a DM is filed under the *other* person's id on each side.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let a = self.attach.as_ref().map(|a| format!("{}:{}:{}", a.hash, a.size, a.name)).unwrap_or_default();
        format!(
            "cybercord/msg/v1\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.id,
            self.from,
            self.ts_ms,
            self.name,
            self.edits.as_deref().unwrap_or(""),
            self.rev,
            self.deleted,
            a,
            self.body
        )
        .into_bytes()
    }

    /// Set `from` and sign with the local identity.
    pub fn sign(&mut self, key: &libp2p::identity::Keypair) {
        use base64::Engine;
        self.from = key.public().to_peer_id().to_base58();
        if let Ok(sig) = key.sign(&self.signing_bytes()) {
            self.sig = base64::engine::general_purpose::STANDARD_NO_PAD.encode(sig);
        }
    }

    /// True if `sig` is a valid signature by the key behind `from`.
    pub fn verify(&self) -> bool {
        use base64::Engine;
        let (Some(pk), Ok(sig)) = (public_key_of(&self.from), base64::engine::general_purpose::STANDARD_NO_PAD.decode(&self.sig)) else {
            return false;
        };
        pk.verify(&self.signing_bytes(), &sig)
    }

    /// Accept or reject an incoming event: signed events must verify; unsigned
    /// (legacy) events lose any claimed author and may not edit or delete.
    pub fn admit(&mut self) -> bool {
        if self.sig.is_empty() {
            self.from.clear();
            return self.edits.is_none() && !self.deleted;
        }
        self.verify()
    }
}

/// The public key embedded in an Ed25519 peer id (identity multihash).
pub fn public_key_of(peer: &str) -> Option<libp2p::identity::PublicKey> {
    let id: libp2p::PeerId = peer.parse().ok()?;
    let bytes = id.to_bytes();
    if bytes.len() < 3 || bytes[0] != 0x00 || bytes[1] as usize != bytes.len() - 2 {
        return None;
    }
    let pk = libp2p::identity::PublicKey::try_decode_protobuf(&bytes[2..]).ok()?;
    (pk.to_peer_id() == id).then_some(pk)
}

/// Local wall-clock time of day, `HH:MM:SS`.
pub fn clock(ts_ms: u64) -> String {
    local(ts_ms).map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_else(|| {
        let secs = ts_ms / 1000;
        format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
    })
}

/// Short local date + time for "edited" marks: `21.11 14:35`, or `21.11.2025 14:35`
/// when it is not this year.
pub fn short_date(ts_ms: u64) -> String {
    use chrono::Datelike;
    let Some(t) = local(ts_ms) else { return clock(ts_ms) };
    if t.year() == chrono::Local::now().year() {
        t.format("%d.%m %H:%M").to_string()
    } else {
        t.format("%d.%m.%Y %H:%M").to_string()
    }
}

fn local(ts_ms: u64) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ts_ms as i64).single()
}

/// Subscript digits for version indices: 2 → "₂", 12 → "₁₂".
pub fn subscript(n: u32) -> String {
    n.to_string().chars().map(|c| char::from_u32(0x2080 + c.to_digit(10).unwrap_or(0)).unwrap_or(c)).collect()
}

/// What kind of media an attachment is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Image,
    Gif,
    /// A round video message (like Telegram's video circles).
    Circle,
    /// A music / audio file (mp3, flac, ogg, wav, m4a) with an in-chat player.
    Audio,
    /// Any file, downloaded on demand piece by piece (torrent-like).
    File,
}

/// Media attached to a message. The bytes travel separately as a blob identified
/// by its BLAKE3 hash, so any node that has it can serve it and it is verified.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub hash: String,
    pub kind: MediaKind,
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
    #[serde(default)]
    pub dur_ms: u32,
}

/// A node's self-reported hub-election score, gossiped on the control topic.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreRec {
    pub peer: String, // base58 peer id of the sender
    pub name: String,
    pub score: f64,
    pub ts_ms: u64,
    /// Sender believes it is reachable from the internet (public IP or UPnP),
    /// so others may use it as a relay.
    #[serde(default)]
    pub reachable: bool,
    /// Public voice room the sender is in ("guild/channel"), so everyone can
    /// show who sits in which voice channel. Never set for private calls.
    #[serde(default)]
    pub voice: Option<String>,
    /// Keeps offline mail for others right now (setting on, not in a call).
    #[serde(default)]
    pub keeper: bool,
    /// The user agreed to be found by name in people search.
    #[serde(default = "yes")]
    pub listed: bool,
    /// User status: "", online, offline (appear offline), work, sleep, busy,
    /// learning, relax, play, read.
    #[serde(default)]
    pub status: String,
}

fn yes() -> bool {
    true
}

/// One node as the network map shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeInfo {
    pub peer: String,
    pub name: Option<String>,
    /// Live connection right now.
    pub connected: bool,
    /// "lan", "direct" or "relay" when connected.
    pub link: &'static str,
    /// How we first learned about it: lan, saved, friend, node, exchange, dht, identify, search, global.
    pub source: &'static str,
    /// It relays for us / we relay for it.
    pub relays_us: bool,
    pub we_relay: bool,
    /// Seen a heartbeat from it recently (online somewhere in the network).
    pub online: bool,
    pub last_seen_ms: u64,
    pub status: String,
}

/// A person found by people search.
#[derive(Debug, Clone, PartialEq)]
pub struct UserCard {
    pub peer: String,
    pub name: String,
    pub online: bool,
    pub last_seen_ms: u64,
    /// "network" (heard on the network), "dht" (found through the DHT name index).
    pub via: &'static str,
    pub status: String,
}

// ---- short handles: @name-xxxxxx ----
//
// The six characters after the dash come from the user's key (their peer ID),
// so a handle cannot be taken over: a node answers to "@alisa-7kq2m9" only if
// its own ID hashes to "7kq2m9". The name part is just for people; it may
// change, the tail stays. Handles are found through the CyberCord DHT
// (Kademlia over users' own nodes) — no server keeps a list.

const TAG_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz"; // Crockford: no i l o u

/// The six-character tag of a peer ID (30 bits).
pub fn handle_tag(peer_id: &str) -> String {
    let h = blake3::hash(format!("cybercord/handle/v1/{peer_id}").as_bytes());
    let b = h.as_bytes();
    let mut v: u64 = 0;
    for &x in &b[..5] {
        v = (v << 8) | x as u64;
    }
    (0..6).map(|i| TAG_ALPHABET[((v >> (35 - i * 5)) & 31) as usize] as char).collect()
}

/// Latin, lower-case, a–z 0–9 and "_", at most 16 characters.
pub fn handle_slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().to_lowercase().chars() {
        let t: &str = match ch {
            'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' | 'ё' | 'э' => "e", 'ж' => "zh", 'з' => "z",
            'и' | 'й' | 'і' | 'ї' => "i", 'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r",
            'с' => "s", 'т' => "t", 'у' => "u", 'ф' => "f", 'х' => "h", 'ц' => "ts", 'ч' => "ch", 'ш' => "sh", 'щ' => "sch",
            'ъ' | 'ь' => "", 'ы' => "y", 'ю' => "yu", 'я' => "ya", 'є' => "ye", 'ґ' => "g",
            // Latin letters with marks: Müller → muller, José → jose, Łukasz → lukasz
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a", 'ç' | 'ć' | 'č' => "c", 'ď' | 'đ' => "d",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e", 'ğ' => "g", 'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => "i",
            'ł' | 'ľ' | 'ĺ' => "l", 'ñ' | 'ń' | 'ň' => "n", 'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
            'ŕ' | 'ř' => "r", 'ś' | 'š' | 'ş' | 'ș' => "s", 'ß' => "ss", 'ť' | 'ţ' | 'ț' => "t",
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u", 'ý' | 'ÿ' => "y", 'ź' | 'ż' | 'ž' => "z", 'æ' => "ae", 'œ' => "oe", 'þ' => "th",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => "_",
        };
        out.push_str(t);
    }
    let mut s = String::new();
    for c in out.chars() {
        if c == '_' && (s.is_empty() || s.ends_with('_')) {
            continue;
        }
        s.push(c);
    }
    let s: String = s.trim_end_matches('_').chars().take(16).collect();
    let s = s.trim_end_matches('_').to_string();
    if s.is_empty() { "user".into() } else { s }
}

/// "alisa-7kq2m9" (show it with "@").
pub fn handle(name: &str, peer_id: &str) -> String {
    format!("{}-{}", handle_slug(name), handle_tag(peer_id))
}

/// "@alisa-7kq2m9" / "alisa-7kq2m9" / "7kq2m9"? → the tag "7kq2m9".
pub fn parse_handle(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches('@').to_lowercase();
    let tag = s.rsplit('-').next()?;
    if s.contains('-') && tag.len() == 6 && tag.bytes().all(|b| TAG_ALPHABET.contains(&b)) {
        Some(tag.to_string())
    } else {
        None
    }
}

/// DHT key under which a user announces their handle tag.
pub fn handle_key(tag: &str) -> Vec<u8> {
    blake3::hash(format!("cybercord/handle-key/v1/{tag}").as_bytes()).as_bytes().to_vec()
}

#[cfg(test)]
mod handle_tests {
    use super::*;

    #[test]
    fn handles() {
        let id = "12D3KooWStFpBXZXPx8m1hnNdikEdc6zRUA8vFrzULvJHKjyy8bs";
        let t = handle_tag(id);
        assert_eq!(t.len(), 6);
        assert_eq!(t, handle_tag(id));
        assert_ne!(t, handle_tag("12D3KooWFXre6ui8EpUWFTm19vdM15bxg2iShAz5XjSU5qTypg8H"));
        assert_eq!(handle_slug("Алиса"), "alisa");
        assert_eq!(handle_slug("Иван Петров"), "ivan_petrov");
        assert_eq!(handle_slug("SocioCyber (Sinus)"), "sociocyber_sinus");
        assert_eq!(handle_slug("!!!"), "user");
        assert_eq!(handle_slug("Hana Müller"), "hana_muller");
        assert_eq!(handle_slug("José Łukasz"), "jose_lukasz");
        let h = handle("Алиса", id);
        assert_eq!(parse_handle(&format!("@{h}")), Some(t.clone()));
        assert_eq!(parse_handle(&h.to_uppercase()), Some(t));
        assert_eq!(parse_handle("alisa"), None);
        assert_eq!(parse_handle("12D3KooWStFp"), None);
    }
}

/// DHT key for a name prefix (people search): providers of this key are users
/// whose display name starts with the prefix.
pub fn name_key(prefix: &str) -> Vec<u8> {
    let norm: String = prefix.trim().to_lowercase().chars().take(24).collect();
    blake3::hash(format!("cybercord/name/v1/{norm}").as_bytes()).as_bytes().to_vec()
}

/// All prefixes (3..=24 chars) of a display name, for the DHT name index.
pub fn name_prefixes(name: &str) -> Vec<String> {
    let norm: Vec<char> = name.trim().to_lowercase().chars().take(24).collect();
    let mut out = Vec::new();
    for n in 3..=norm.len() {
        out.push(norm[..n].iter().collect());
    }
    // every word too, so "Ivan Petrov" is found by "petr"
    for w in name.trim().to_lowercase().split_whitespace().skip(1) {
        let wc: Vec<char> = w.chars().take(24).collect();
        for n in 3..=wc.len() {
            let s: String = wc[..n].iter().collect();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

/// One entry of the peer address book, as shared by peer exchange (PEX).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerRec {
    pub peer: String,
    pub addrs: Vec<String>,
    #[serde(default)]
    pub last_seen_ms: u64,
}

/// One ~20 ms frame of mono voice audio (48 kHz, signed 16-bit PCM), as it
/// travels over a voice topic.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceFrame {
    pub room: ChannelId,
    pub name: String,
    pub seq: u32,
    /// Raw 48 kHz PCM (versions before 0.26; still understood).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pcm: Vec<i16>,
    /// The frame as 16 kHz IMA ADPCM, base64 ([`crate::codec`]): ~20× smaller.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub a16: String,
    /// Sent by a developer test bot (echo bots never repeat bots).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
}

impl VoiceFrame {
    /// A frame to send: 20 ms of 48 kHz audio, compressed.
    pub fn compressed(room: ChannelId, name: String, seq: u32, pcm48: &[i16], bot: bool) -> Self {
        Self { room, name, seq, pcm: Vec::new(), a16: crate::codec::encode_frame(pcm48), bot }
    }
    /// The audio for the jitter buffer.
    pub fn frame(&self) -> Option<crate::voice::Frame> {
        if !self.a16.is_empty() {
            crate::codec::decode_frame(&self.a16).map(crate::voice::Frame::Wide)
        } else if !self.pcm.is_empty() {
            Some(crate::voice::Frame::Full(self.pcm.clone()))
        } else {
            None
        }
    }
    /// 48 kHz samples (for the echo test bot).
    pub fn pcm48(&self) -> Vec<i16> {
        match self.frame() {
            Some(crate::voice::Frame::Wide(w)) => {
                let mut out = Vec::with_capacity(crate::voice::FRAME_SAMPLES);
                crate::voice::Resampler::new(16_000, crate::voice::SAMPLE_RATE).push(&w, &mut out);
                out
            }
            Some(crate::voice::Frame::Full(p)) => p,
            None => Vec::new(),
        }
    }
}

/// Everything that travels over gossip, on a channel, voice or control topic.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Wire {
    /// A chat message (channel topic).
    Chat(ChatEvent),
    /// A stored message re-sent in answer to SyncReq. The nonce makes the bytes
    /// unique, so gossipsub's content-hash de-duplication doesn't drop a replay of
    /// a message it has already seen.
    History { ev: ChatEvent, nonce: u64 },
    /// "Send me messages in this channel after `since_ms`" (channel topic).
    SyncReq {
        channel: ChannelId,
        since_ms: u64,
        /// Random; keeps two identical requests from being de-duplicated.
        #[serde(default)]
        nonce: u64,
    },
    /// A hub-election score (control topic).
    Score(ScoreRec),
    /// A frame of voice audio (voice topic).
    Voice(VoiceFrame),
    /// Peer exchange: nodes this sender knows and how to reach them (control topic).
    Peers(Vec<PeerRec>),
    /// A signed user profile (control topic).
    Profile(crate::profile::Profile),
    /// One chunk of a media blob (channel / DM topic). `data` is base64.
    /// `round` differs between re-sends so gossip does not drop them as duplicates.
    BlobChunk { hash: String, idx: u32, total: u32, round: u64, data: String },
    /// "Who has this blob? Please send it again" (channel / DM topic).
    /// "Who has this file?" — holders connect to the asker for a torrent-like download.
    FileWant {
        hash: String,
        #[serde(default)]
        nonce: u64,
    },
    BlobReq {
        hash: String,
        #[serde(default)]
        nonce: u64,
    },
    /// My public encryption keys, signed (control and DM topics).
    Keys(crate::e2e::KeyBundle),
    /// An end-to-end sealed direct message (DM topic).
    Sealed(crate::e2e::Sealed),
    /// "Please keep this sealed letter for its recipient" (the keeper's mail topic).
    MailPut { item: crate::e2e::Sealed },
    /// Letters a keeper kept for you (your mail topic).
    MailDrop { items: Vec<crate::e2e::Sealed> },
    /// "Received, you may delete them" (the keeper's mail topic).
    MailAck { ids: Vec<String> },
    /// "Received these direct messages" (DM topic, or the post topic when the
    /// sender is not in our DM room). `from` is the one who received them.
    DmAck { from: String, to: String, ids: Vec<String> },
    /// Something said in one of the user-made servers, encrypted with that
    /// server's key: `g` server id, `n` nonce, `c` the inner `Wire` (JSON).
    Enc { g: String, n: String, c: String },
    /// A server's signed description (inside `Enc`, on `cc/g/<id>`): newer `rev` wins.
    GuildMeta(crate::guild::Guild),
    /// "I'm showing my screen in this voice room" (voice topic, every 2 s).
    /// (`ts` keeps repeats from looking like duplicates to gossip.)
    ScreenOn { peer: String, name: String, w: u16, h: u16, ts: u64 },
    /// I stopped showing my screen (voice topic).
    ScreenOff { peer: String, ts: u64 },
    /// A piece of screen video (H.264, base64) on the sharer's screen topic.
    ScreenFrame { seq: u32, key: bool, w: u16, h: u16, data: String },
    /// A viewer asks the sharer for a full picture (screen topic).
    ScreenKeyReq { to: String, ts: u64 },
    /// "I can't get `sharer`'s picture": room members connected to both of us
    /// carry it for a while (voice topic).
    ScreenRelay { sharer: String, viewer: String, ts: u64 },
    /// "I'm typing" in this room (its own topic; at most every few seconds).
    Typing { name: String, ts: u64 },
    /// "I'm here" inside a server (inside `Enc`); `rev` = the description I have.
    GuildHello { hello: crate::guild::Hello, rev: u32 },
    /// "Please send me your encryption keys" (post topic): needed to seal the
    /// first message to someone found by handle.
    KeysReq {
        to: String,
        /// Makes each request unique: gossip drops byte-identical messages
        /// for a minute, so two people asking for the same keys lost one.
        #[serde(default)]
        ts: u64,
    },
    /// "I just joined: please send your profiles" (control topic). Each node
    /// answers at most once a minute, however many people join.
    ProfileReq,
    /// A signed report with proof of work (control topic); every node weighs it itself.
    Report(crate::safety::Report),
    /// A call between two friends (DM topic): ring, answer, hang up.
    /// `id` names the call; `round` keeps repeated rings from being dropped
    /// as duplicates by gossip.
    Call {
        id: u64,
        kind: CallKind,
        name: String,
        #[serde(default)]
        round: u32,
    },
}

/// Call signals. The sound itself goes over the DM voice room
/// (`cc/voice/cc/dm/<a>/<b>`), as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CallKind {
    /// "I am calling you" (repeated every few seconds until answered).
    Ring,
    Accept,
    Decline,
    /// The caller gave up before an answer.
    Cancel,
    /// Hung up during the call.
    End,
    /// Already in another call.
    Busy,
}

impl ChannelId {
    /// Gossip topic for this channel's voice room.
    pub fn voice_topic(&self) -> String {
        format!("cc/voice/{}/{}", self.guild, self.channel)
    }
}

impl Wire {
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("Wire serialises")
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// HH:MM:SS (UTC) from unix millis — small helper shared by UI and logs.
/// Symmetric gossip topic for a DM between two peers (same string on both sides).
pub fn dm_topic(a: &str, b: &str) -> String {
    if a <= b { format!("cc/dm/{a}/{b}") } else { format!("cc/dm/{b}/{a}") }
}

/// A saved friend: their peer id, the name you gave them, and the addresses to
/// dial them at (from their connect code).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Friend {
    pub peer_id: String,
    pub name: String,
    pub addrs: Vec<String>,
    /// Wrote to me first (by my handle) and I have not accepted them yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub request: bool,
    /// Blocked: their messages are dropped and they are hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blocked: bool,
}

/// Parse a connect code: one or more multiaddrs (space/comma/newline separated),
/// each ending in /p2p/<peer-id>. Returns the peer id and the dialable addresses.
pub fn parse_connect_code(code: &str) -> Option<(String, Vec<String>)> {
    let mut peer: Option<String> = None;
    let mut addrs = Vec::new();
    for tok in code.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()) {
        if !tok.starts_with('/') {
            // A bare user ID is enough: the DHT finds their address through other users.
            if peer.is_none() && tok.parse::<libp2p::PeerId>().is_ok() {
                peer = Some(tok.to_string());
            }
            continue;
        }
        if let Some(idx) = tok.find("/p2p/") {
            let id = tok[idx + 5..].trim_end_matches('/').to_string();
            if id.is_empty() {
                continue;
            }
            match &peer {
                None => peer = Some(id),
                Some(p) if *p != id => continue, // ignore addresses of a different peer
                _ => {}
            }
            addrs.push(tok.to_string());
        }
    }
    peer.map(|p| (p, addrs))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dm_topic_is_symmetric() {
        assert_eq!(dm_topic("aaa", "bbb"), dm_topic("bbb", "aaa"));
    }
    #[test]
    fn parses_connect_code() {
        let code = "/ip4/1.2.3.4/udp/4710/quic-v1/p2p/12D3KooWX  /ip4/10.0.0.2/tcp/9/p2p/12D3KooWX";
        let (p, a) = parse_connect_code(code).unwrap();
        assert_eq!(p, "12D3KooWX");
        assert_eq!(a.len(), 2);
        assert!(parse_connect_code("hello world").is_none());
        let id = libp2p::PeerId::random().to_base58();
        let (p, a) = parse_connect_code(&id).unwrap();
        assert_eq!(p, id);
        assert!(a.is_empty());
    }
}
