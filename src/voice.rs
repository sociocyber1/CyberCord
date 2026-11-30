//! Voice I/O and sound devices. Real microphone/speaker access is behind the
//! `voice` cargo feature (system audio: ALSA/PipeWire/PulseAudio on Linux,
//! WASAPI on Windows). Without the feature the app still compiles and the voice
//! *protocol* runs; there is simply no sound. The network path (20 ms PCM frames
//! over libp2p) is identical either way and is covered by `tests/voice_transport.rs`.
//!
//! The user can pick the input and output device (Settings → Sound); every part
//! of the app that opens audio asks [`input_device`] / [`output_device`].

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Instant;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Network voice format: mono, 48 kHz, signed 16-bit — one frame is 20 ms.
/// Devices running at other rates are resampled to/from this.
pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SAMPLES: usize = 960;
/// Frames a speaker's jitter buffer holds before it starts playing (60 ms):
/// absorbs the uneven arrival of packets over the internet.
const TARGET_FRAMES: usize = 3;
/// Above this (200 ms) the buffer drops old frames to catch up: the delay
/// never grows, however bursty the network is.
const MAX_FRAMES: usize = 10;
/// A short talk spurt that never fills the buffer still plays after this.
const START_AFTER_MS: u128 = 70;

/// True if this build has real audio (the `voice` feature).
pub const AUDIO_ENABLED: bool = cfg!(feature = "voice");

// ---------------------------------------------------------------- devices

/// (input, output) device names chosen by the user; None = system default.
static DEVICES: RwLock<(Option<String>, Option<String>)> = RwLock::new((None, None));

/// Remember the user's device choice (None or "" = system default).
pub fn set_devices(input: Option<String>, output: Option<String>) {
    let clean = |s: Option<String>| s.filter(|v| !v.is_empty());
    if let Ok(mut d) = DEVICES.write() {
        *d = (clean(input), clean(output));
    }
}

pub fn chosen_devices() -> (Option<String>, Option<String>) {
    DEVICES.read().map(|d| d.clone()).unwrap_or((None, None))
}

// ---- understandable device names ----
//
// On Linux cpal lists raw ALSA names: every card in every mode
// ("surround40:CARD=PCH,DEV=0", "iec958:…", "dmix:…", "front:…"), so a USB
// microphone hides among dozens of entries. We keep one entry per card and
// device and name it from /proc/asound/cards ("fifine Microphone").

/// ALSA card id → long name, e.g. "Microphone" → "fifine Microphone".
pub fn alsa_cards() -> std::collections::HashMap<String, String> {
    let text = std::fs::read_to_string("/proc/asound/cards").unwrap_or_default();
    parse_alsa_cards(&text)
}

pub fn parse_alsa_cards(text: &str) -> std::collections::HashMap<String, String> {
    let mut m = std::collections::HashMap::new();
    for line in text.lines() {
        // " 1 [Microphone     ]: USB-Audio - fifine Microphone"
        let (Some(a), Some(b)) = (line.find('['), line.find("]:")) else { continue };
        if a > b {
            continue;
        }
        let id = line[a + 1..b].trim().to_string();
        let rest = &line[b + 2..];
        let long = rest.split_once(" - ").map(|(_, l)| l.trim()).unwrap_or(rest.trim()).to_string();
        if !id.is_empty() {
            m.insert(id, long);
        }
    }
    m
}

/// "sysdefault:CARD=Microphone,DEV=0" → ("sysdefault", Some("Microphone"), 0).
fn split_alsa(name: &str) -> (&str, Option<&str>, u32) {
    let (kind, args) = name.split_once(':').unwrap_or((name, ""));
    let mut card = None;
    let mut dev = 0;
    for kv in args.split(',') {
        if let Some(c) = kv.strip_prefix("CARD=") {
            card = Some(c);
        } else if let Some(d) = kv.strip_prefix("DEV=") {
            dev = d.parse().unwrap_or(0);
        }
    }
    (kind, card, dev)
}

/// One sensible entry per card/device, system mixers first; raw names that
/// are not ALSA-style (Windows, macOS) pass through unchanged.
pub fn tidy_devices(names: Vec<String>, output: bool) -> Vec<String> {
    const SYSTEM: [&str; 3] = ["pipewire", "pulse", "default"];
    let rank = |kind: &str| -> Option<u8> {
        match kind {
            "sysdefault" => Some(0),
            "front" if output => Some(1),
            "plughw" => Some(2),
            "hw" => Some(3),
            "hdmi" if output => Some(0),
            _ => None,
        }
    };
    let mut system: Vec<String> = Vec::new();
    let mut best: Vec<((String, u32, bool), (u8, String))> = Vec::new();
    let mut other: Vec<String> = Vec::new();
    for n in names {
        if SYSTEM.contains(&n.as_str()) {
            if !system.contains(&n) {
                system.push(n);
            }
            continue;
        }
        let (kind, card, dev) = split_alsa(&n);
        match (card, rank(kind)) {
            (Some(c), Some(r)) => {
                let key = (c.to_string(), dev, kind == "hdmi");
                match best.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, cur)) if r < cur.0 => *cur = (r, n.clone()),
                    Some(_) => {}
                    None => best.push((key, (r, n.clone()))),
                }
            }
            // other ALSA modes of a card (surround, iec958, dmix, dsnoop…): hide
            (Some(_), None) => {}
            // virtual ALSA plugins: hide; anything else (other systems): keep
            (None, _) if n.contains(':') || ["null", "jack", "oss", "lavrate", "samplerate", "speexrate", "upmix", "vdownmix", "a52", "usbstream"].contains(&kind) => {}
            (None, _) => other.push(n),
        }
    }
    system.sort_by_key(|s| SYSTEM.iter().position(|x| x == s));
    let mut out = system;
    out.extend(best.into_iter().map(|(_, (_, n))| n));
    out.extend(other);
    out
}

/// A name people understand: "fifine Microphone", "HDA Intel PCH — HDMI 1",
/// "PipeWire". Unknown names are returned as they are.
pub fn friendly_name(id: &str, cards: &std::collections::HashMap<String, String>) -> String {
    match id {
        "pipewire" => return "PipeWire".into(),
        "pulse" => return "PulseAudio".into(),
        "default" => return "ALSA".into(),
        _ => {}
    }
    let (kind, card, dev) = split_alsa(id);
    match card {
        Some(c) => {
            let base = cards.get(c).cloned().unwrap_or_else(|| c.to_string());
            if kind == "hdmi" {
                format!("{base} — HDMI {}", dev + 1)
            } else if dev > 0 {
                format!("{base} ({})", dev + 1)
            } else {
                base
            }
        }
        None => id.to_string(),
    }
}

/// Microphones the system offers, tidied (empty without the `voice` feature).
pub fn list_inputs() -> Vec<String> {
    #[cfg(feature = "voice")]
    {
        use cpal::traits::{DeviceTrait, HostTrait};
        let v: Vec<String> = cpal::default_host().input_devices().map(|it| it.filter_map(|d| d.name().ok()).collect()).unwrap_or_default();
        tidy_devices(v, false)
    }
    #[cfg(not(feature = "voice"))]
    Vec::new()
}

/// Names of the speakers/headphones the system offers.
pub fn list_outputs() -> Vec<String> {
    #[cfg(feature = "voice")]
    {
        use cpal::traits::{DeviceTrait, HostTrait};
        let v: Vec<String> = cpal::default_host().output_devices().map(|it| it.filter_map(|d| d.name().ok()).collect()).unwrap_or_default();
        tidy_devices(v, true)
    }
    #[cfg(not(feature = "voice"))]
    Vec::new()
}

/// The chosen microphone, or the system default (also if the chosen one is gone).
#[cfg(feature = "voice")]
pub fn input_device() -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    if let Some(name) = chosen_devices().0 {
        if let Some(d) = host.input_devices().ok().and_then(|mut it| it.find(|d| d.name().map(|n| n == name).unwrap_or(false))) {
            return Some(d);
        }
    }
    host.default_input_device()
}

/// The chosen speakers/headphones, or the system default.
#[cfg(feature = "voice")]
pub fn output_device() -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    if let Some(name) = chosen_devices().1 {
        if let Some(d) = host.output_devices().ok().and_then(|mut it| it.find(|d| d.name().map(|n| n == name).unwrap_or(false))) {
            return Some(d);
        }
    }
    host.default_output_device()
}

/// Streaming linear resampler for mono i16 (keeps its phase between calls).
pub struct Resampler {
    step: f64,
    pos: f64,
    last: i16,
}

impl Resampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Self {
        Self { step: from_rate as f64 / to_rate.max(1) as f64, pos: 0.0, last: 0 }
    }
    /// Feed input samples, append resampled output to `out`.
    pub fn push(&mut self, input: &[i16], out: &mut Vec<i16>) {
        if (self.step - 1.0).abs() < 1e-9 {
            out.extend_from_slice(input);
            return;
        }
        // Position runs over [last, input...]: index 0 is the previous call's last sample.
        let n = input.len() as f64;
        while self.pos < n {
            let i = self.pos.floor() as usize;
            let frac = (self.pos - i as f64) as f32;
            let a = if i == 0 { self.last } else { input[i - 1] } as f32;
            let b = input[i.min(input.len() - 1)] as f32;
            out.push((a + (b - a) * frac) as i16);
            self.pos += self.step;
        }
        self.pos -= n;
        if let Some(l) = input.last() {
            self.last = *l;
        }
    }
}

// ---------------------------------------------------------------- volume + sensitivity

static IN_GAIN: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static OUT_GAIN: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
/// Manual gate threshold (linear peak); NaN = automatic.
static GATE: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
/// Threshold the gate is using right now (for the UI marker in auto mode).
static GATE_NOW: AtomicU32 = AtomicU32::new(0.01f32.to_bits());

/// Input/output volume in percent (0–200) and input sensitivity:
/// `sens_db` = None for automatic, or a threshold in dBFS (-100..0).
pub fn set_levels(in_pct: f32, out_pct: f32, sens_db: Option<f32>) {
    IN_GAIN.store((in_pct.clamp(0.0, 200.0) / 100.0).to_bits(), Ordering::Relaxed);
    OUT_GAIN.store((out_pct.clamp(0.0, 200.0) / 100.0).to_bits(), Ordering::Relaxed);
    GATE.store(sens_db.map(db_to_lin).unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
}
pub fn in_gain() -> f32 {
    f32::from_bits(IN_GAIN.load(Ordering::Relaxed))
}
pub fn out_gain() -> f32 {
    f32::from_bits(OUT_GAIN.load(Ordering::Relaxed))
}
/// The threshold currently in use (linear), for drawing the sensitivity marker.
pub fn gate_threshold() -> f32 {
    f32::from_bits(GATE_NOW.load(Ordering::Relaxed))
}
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}
pub fn lin_to_db(v: f32) -> f32 {
    20.0 * v.max(1e-5).log10()
}

/// Noise gate like Discord's "input sensitivity": sound quieter than the
/// threshold is not sent. Automatic mode follows the background noise level.
pub struct Gate {
    floor: f32,
    hold: u32,
}

impl Default for Gate {
    fn default() -> Self {
        Self { floor: 0.003, hold: 0 }
    }
}

impl Gate {
    /// Feed the peak of a buffer of `n` samples at `rate`; true = transmit.
    pub fn process(&mut self, peak: f32, n: usize, rate: u32) -> bool {
        // background estimate: drops fast, rises slowly
        if peak < self.floor {
            self.floor = self.floor * 0.7 + peak * 0.3;
        } else {
            self.floor = (self.floor * (1.0 + 0.1 * n as f32 / rate.max(1) as f32)).min(peak);
        }
        self.floor = self.floor.max(0.0005);
        let manual = f32::from_bits(GATE.load(Ordering::Relaxed));
        let th = if manual.is_nan() { (self.floor * 3.5).clamp(0.004, 0.06) } else { manual };
        GATE_NOW.store(th.to_bits(), Ordering::Relaxed);
        if peak >= th {
            self.hold = rate * 3 / 10; // keep open 300 ms after speech
            true
        } else if self.hold > 0 {
            self.hold = self.hold.saturating_sub(n as u32);
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------- capture: denoise + speech gate

static DENOISE: AtomicBool = AtomicBool::new(true);

/// Per-person playback volume (peer id → 0.0…2.0); missing = 1.0.
static GAINS: std::sync::Mutex<Option<std::collections::HashMap<String, f32>>> = std::sync::Mutex::new(None);

/// Set how loud one person sounds to me (1.0 = as is, 0 = muted, up to 2.0).
pub fn set_gain(who: &str, gain: f32) {
    let mut g = GAINS.lock().unwrap();
    let map = g.get_or_insert_with(Default::default);
    if (gain - 1.0).abs() < 0.01 {
        map.remove(who);
    } else {
        map.insert(who.to_string(), gain.clamp(0.0, 2.0));
    }
}

fn gain_of(who: &str) -> f32 {
    GAINS.lock().unwrap().as_ref().and_then(|m| m.get(who).copied()).unwrap_or(1.0)
}

/// Noise suppression on the microphone (RNNoise): keyboard, fan, street.
pub fn set_denoise(on: bool) {
    DENOISE.store(on, Ordering::Relaxed);
}

/// Microphone → 20 ms 48 kHz frames to send. Resampling, input volume, noise
/// suppression, then the speech gate.
///
/// The gate used to decide per sound-card buffer on the loudest sample, with a
/// noise estimate that crept up while you spoke: quiet speakers were cut off
/// mid-sentence and the first syllable of every phrase was lost. Now the
/// decision is per frame on loudness *and* the denoiser's voice probability,
/// the noise level follows the quietest moments, the gate stays open through
/// short pauses (0.5 s), and the 60 ms before speech starts are sent too.
pub struct Capture {
    rs: Resampler,
    acc: Vec<i16>,
    den: Option<Box<nnnoiseless::DenoiseState<'static>>>,
    den_warm: u32,
    floor: f32,
    hold: u32,
    open: bool,
    pre: VecDeque<Vec<i16>>,
}

const PRE_ROLL: usize = 3;
const HOLD_FRAMES: u32 = 25;

impl Capture {
    pub fn new(in_rate: u32) -> Self {
        Self { rs: Resampler::new(in_rate, SAMPLE_RATE), acc: Vec::with_capacity(FRAME_SAMPLES * 3), den: None, den_warm: 0, floor: 0.003, hold: 0, open: false, pre: VecDeque::new() }
    }

    /// Feed microphone samples (device rate, mono); `send` gets frames to transmit.
    pub fn push(&mut self, mono: &[i16], send: &mut dyn FnMut(Vec<i16>)) {
        let g = in_gain();
        let scaled: Vec<i16> = mono.iter().map(|v| (*v as f32 * g).clamp(-32767.0, 32767.0) as i16).collect();
        self.rs.push(&scaled, &mut self.acc);
        while self.acc.len() >= FRAME_SAMPLES {
            let rest = self.acc.split_off(FRAME_SAMPLES);
            let frame = std::mem::replace(&mut self.acc, rest);
            self.frame(frame, send);
        }
    }

    fn frame(&mut self, mut f: Vec<i16>, send: &mut dyn FnMut(Vec<i16>)) {
        // noise suppression (two 10 ms halves); also tells how voice-like it is
        let mut vad = 1.0f32;
        if DENOISE.load(Ordering::Relaxed) {
            let den = self.den.get_or_insert_with(nnnoiseless::DenoiseState::new);
            let mut out = [0f32; 480];
            let mut v = 0f32;
            for half in f.chunks_mut(480) {
                let inp: Vec<f32> = half.iter().map(|s| *s as f32).collect();
                v = v.max(den.process_frame(&mut out, &inp));
                for (s, o) in half.iter_mut().zip(out.iter()) {
                    *s = o.clamp(-32767.0, 32767.0) as i16;
                }
            }
            // the first frames of a fresh denoiser are not reliable
            if self.den_warm < 3 {
                self.den_warm += 1;
                f.iter_mut().for_each(|s| *s = 0);
            }
            vad = v;
        } else {
            self.den = None;
            self.den_warm = 0;
        }
        let rms = (f.iter().map(|s| (*s as f32 / 32767.0).powi(2)).sum::<f32>() / f.len() as f32).sqrt();
        // background level: follows quiet moments down fast, rises very slowly
        if rms < self.floor {
            self.floor = self.floor * 0.8 + rms * 0.2;
        } else {
            self.floor *= 1.0008;
        }
        self.floor = self.floor.clamp(0.0003, 0.02);
        let manual = f32::from_bits(GATE.load(Ordering::Relaxed));
        let th = if manual.is_nan() { (self.floor * 2.5).clamp(0.0025, 0.03) } else { manual * 0.6 };
        GATE_NOW.store((th / 0.6).to_bits(), Ordering::Relaxed);
        let speech = if manual.is_nan() { rms >= th && (vad >= 0.35 || rms >= th * 3.0) } else { rms >= th };
        if speech {
            self.hold = HOLD_FRAMES;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let want = speech || self.hold > 0;
        if want && !self.open {
            // speech starts: send what came just before it, fading in
            self.open = true;
            let mut first = true;
            while let Some(mut p) = self.pre.pop_front() {
                if first {
                    fade(&mut p, true);
                    first = false;
                }
                send(p);
            }
            if first {
                fade(&mut f, true);
            }
            send(f);
        } else if want {
            send(f);
        } else if self.open {
            // speech ended: one last frame, fading out
            self.open = false;
            fade(&mut f, false);
            send(f);
        } else {
            self.pre.push_back(f);
            while self.pre.len() > PRE_ROLL {
                self.pre.pop_front();
            }
        }
    }
}

fn fade(f: &mut [i16], fade_in: bool) {
    let n = f.len().max(1) as i32;
    for (i, s) in f.iter_mut().enumerate() {
        let k = if fade_in { i as i32 } else { n - i as i32 };
        *s = (*s as i32 * k / n) as i16;
    }
}

// ---------------------------------------------------------------- jitter buffer + mixer

/// One received 20 ms frame: 16 kHz from the ADPCM codec, or 48 kHz raw PCM
/// from older versions.
pub enum Frame {
    Wide(Vec<i16>),
    Full(Vec<i16>),
}

struct Speaker {
    /// Frames to collect before playing; grows when the network is bumpy,
    /// shrinks back slowly when it is calm (2…8 frames = 40…160 ms).
    target: usize,
    calm_since: Instant,
    frames: BTreeMap<u32, Frame>,
    next: u32,
    playing: bool,
    /// Decoded 48 kHz samples ready to mix.
    cur: VecDeque<i16>,
    up: Resampler,
    last_wide: Vec<i16>,
    lost_run: u32,
    last_val: i16,
    fade_in: u32,
    waiting_since: Option<Instant>,
    seen: Instant,
}

impl Speaker {
    fn new() -> Self {
        Self { target: TARGET_FRAMES, calm_since: Instant::now(), frames: BTreeMap::new(), next: 0, playing: false, cur: VecDeque::new(), up: Resampler::new(16_000, SAMPLE_RATE), last_wide: Vec::new(), lost_run: 0, last_val: 0, fade_in: 0, waiting_since: None, seen: Instant::now() }
    }

    fn decode(&mut self, f: Frame) {
        let mut tmp = Vec::with_capacity(FRAME_SAMPLES + 4);
        match f {
            Frame::Wide(w) => {
                self.up.push(&w, &mut tmp);
                self.last_wide = w;
            }
            Frame::Full(p) => {
                self.last_wide.clear();
                tmp = p;
            }
        }
        self.cur.extend(tmp);
    }

    /// Make `n` samples ready (or stop, when the speaker is silent).
    fn fill(&mut self, n: usize, stats: &mut MixStats) {
        while self.cur.len() < n {
            if !self.playing {
                let waited = self.waiting_since.map(|t| t.elapsed().as_millis() >= START_AFTER_MS).unwrap_or(false);
                if self.target > 2 && self.calm_since.elapsed().as_secs() >= 15 {
                    self.target -= 1;
                    self.calm_since = Instant::now();
                }
                if self.frames.len() >= self.target || (!self.frames.is_empty() && waited) {
                    self.playing = true;
                    self.next = *self.frames.keys().next().unwrap();
                    self.fade_in = 240; // 5 ms
                    self.waiting_since = None;
                } else {
                    return;
                }
            }
            if self.frames.len() > MAX_FRAMES.max(self.target + 4) {
                while self.frames.len() > self.target {
                    self.frames.pop_first();
                    stats.dropped += 1;
                }
                self.next = *self.frames.keys().next().unwrap();
            }
            match self.frames.remove(&self.next) {
                Some(f) => {
                    let start = self.cur.len();
                    self.decode(f);
                    if self.fade_in > 0 {
                        let len = self.cur.len();
                        for (k, s) in self.cur.range_mut(start..len).enumerate() {
                            if (k as u32) >= self.fade_in {
                                break;
                            }
                            *s = (*s as i32 * k as i32 / self.fade_in as i32) as i16;
                        }
                        self.fade_in = 0;
                    }
                    self.next = self.next.wrapping_add(1);
                    self.lost_run = 0;
                }
                None if self.frames.is_empty() => {
                    // Ran dry. If this speaker sent something a moment ago, it was the
                    // network, not a pause: keep a bigger cushion from now on.
                    if self.seen.elapsed().as_millis() < 60 && self.target < 8 {
                        self.target += 1;
                        stats.underruns += 1;
                    }
                    self.calm_since = Instant::now();
                    // nothing more: end smoothly (5 ms ramp) and buffer again
                    let from = self.cur.back().copied().unwrap_or(self.last_val) as i32;
                    for k in 0..240 {
                        self.cur.push_back((from * (240 - k) / 240) as i16);
                    }
                    self.playing = false;
                    self.up = Resampler::new(16_000, SAMPLE_RATE);
                    return;
                }
                None => {
                    // a lost (or very late) frame: replay the last one, quieter each time
                    stats.lost += 1;
                    self.lost_run += 1;
                    let k = 0.6f32.powi(self.lost_run as i32);
                    if !self.last_wide.is_empty() && self.lost_run <= 3 {
                        let w: Vec<i16> = self.last_wide.iter().map(|s| (*s as f32 * k) as i16).collect();
                        let keep = std::mem::take(&mut self.last_wide);
                        self.decode(Frame::Wide(w));
                        self.last_wide = keep;
                    } else {
                        let from = self.cur.back().copied().unwrap_or(0) as i32;
                        for i in 0..FRAME_SAMPLES as i32 {
                            self.cur.push_back((from * (FRAME_SAMPLES as i32 - i).max(0) / FRAME_SAMPLES as i32) as i16);
                        }
                    }
                    self.next = self.next.wrapping_add(1);
                }
            }
        }
    }
}

/// Counters for the developer statistics.
#[derive(Default, Clone, Copy, Debug)]
pub struct MixStats {
    pub underruns: u64,
    pub late: u64,
    pub lost: u64,
    pub dropped: u64,
}

/// Every speaker has its own jitter buffer; the output mixes them. (Earlier
/// versions appended everyone's frames to one queue: two people talking at
/// once came out chopped in turns, and the delay could grow to 2 seconds.)
#[derive(Default)]
pub struct Mixer {
    speakers: HashMap<String, Speaker>,
    pub stats: MixStats,
}

impl Mixer {
    /// A frame from `who` (the sender's id) with its sequence number.
    pub fn push(&mut self, who: &str, seq: u32, f: Frame) {
        let sp = self.speakers.entry(who.to_string()).or_insert_with(Speaker::new);
        sp.seen = Instant::now();
        if sp.playing {
            let behind = sp.next.wrapping_sub(seq);
            if behind > 0 && behind < 1000 {
                self.stats.late += 1; // already played past it
                return;
            }
            if seq.wrapping_sub(sp.next) > 1000 {
                // the sender restarted: start over
                *sp = Speaker::new();
            }
        }
        if !sp.playing && sp.waiting_since.is_none() {
            sp.waiting_since = Some(Instant::now());
        }
        sp.frames.insert(seq, f);
        while sp.frames.len() > 50 {
            sp.frames.pop_first();
        }
    }

    /// Mix the next `out.len()` samples (48 kHz).
    pub fn pull(&mut self, out: &mut [i16]) {
        let n = out.len();
        let mut acc = vec![0i32; n];
        let mut stats = self.stats;
        for (who, sp) in self.speakers.iter_mut() {
            sp.fill(n, &mut stats);
            let g = gain_of(who);
            for a in acc.iter_mut() {
                match sp.cur.pop_front() {
                    Some(s) => {
                        *a += if g == 1.0 { s as i32 } else { (s as f32 * g) as i32 };
                        sp.last_val = s;
                    }
                    None => break,
                }
            }
        }
        self.stats = stats;
        for (o, a) in out.iter_mut().zip(acc) {
            // soft knee instead of hard clipping when several people are loud
            let m = a.abs();
            let v = if m > 24_000 { a.signum() * (24_000 + (m - 24_000) / 3) } else { a };
            *o = v.clamp(-32767, 32767) as i16;
        }
        self.speakers.retain(|_, s| s.seen.elapsed().as_secs() < 10 || !s.cur.is_empty() || !s.frames.is_empty());
    }

    /// Audio waiting to be played, in ms (the largest of all speakers).
    pub fn buffered_ms(&self) -> u32 {
        self.speakers.values().map(|s| (s.frames.len() * 20 + s.cur.len() / 48) as u32).max().unwrap_or(0)
    }
}

// ---------------------------------------------------------------- live voice

/// Audio endpoint handle. The engine pushes received frames into `mixer`; with
/// the `voice` feature a microphone stream pushes captured frames to the engine.
pub struct VoiceIo {
    pub mixer: Arc<Mutex<Mixer>>,
    #[cfg(feature = "voice")]
    _streams: Vec<cpal::Stream>,
}

impl VoiceIo {
    /// A received frame from `who` (sender id).
    pub fn push_frame(&self, who: &str, seq: u32, f: Frame) {
        if let Ok(mut m) = self.mixer.lock() {
            m.push(who, seq, f);
        }
    }
    pub fn buffered_ms(&self) -> u32 {
        self.mixer.lock().map(|m| m.buffered_ms()).unwrap_or(0)
    }
    pub fn stats(&self) -> MixStats {
        self.mixer.lock().map(|m| m.stats).unwrap_or_default()
    }
}

/// Voice without audio devices (developer test bots): only the playback
/// buffer, nothing is opened, the microphone stays free for the real user.
pub fn start_silent() -> VoiceIo {
    VoiceIo {
        mixer: Arc::new(Mutex::new(Mixer::default())),
        #[cfg(feature = "voice")]
        _streams: Vec::new(),
    }
}

/// Start audio on the chosen devices. `mic_active` gates capture (mic toggle);
/// `capture_tx` receives 20 ms 48 kHz frames to transmit over the network.
pub fn start(mic_active: Arc<AtomicBool>, capture_tx: tokio::sync::mpsc::UnboundedSender<Vec<i16>>) -> VoiceIo {
    let mixer = Arc::new(Mutex::new(Mixer::default()));

    #[cfg(not(feature = "voice"))]
    {
        // Silent build: no audio devices are opened.
        let _ = (&mic_active, &capture_tx);
        VoiceIo { mixer }
    }

    #[cfg(feature = "voice")]
    {
        use cpal::traits::{DeviceTrait, StreamTrait};
        let mut streams: Vec<cpal::Stream> = Vec::new();
        let on_err = |e| eprintln!("voice stream error: {e}");

        // --- microphone (input) → 48 kHz frames ---
        if let Some(dev) = input_device() {
            if let Ok(cfg) = dev.default_input_config() {
                let ch = cfg.channels() as usize;
                let active = mic_active.clone();
                let tx = capture_tx.clone();
                let in_rate = cfg.sample_rate().0;
                let mut cap = Capture::new(in_rate);
                let mut mono: Vec<i16> = Vec::new();
                let mut deliver = move |mono: &mut Vec<i16>| {
                    cap.push(mono, &mut |f| {
                        let _ = tx.send(f);
                    });
                };
                let stream = match cfg.sample_format() {
                    cpal::SampleFormat::F32 => dev.build_input_stream(
                        &cfg.into(),
                        move |data: &[f32], _: &_| {
                            if !active.load(Ordering::Relaxed) {
                                return;
                            }
                            mono.clear();
                            mono.extend(data.chunks(ch).map(|f| (f[0].clamp(-1.0, 1.0) * 32767.0) as i16));
                            deliver(&mut mono);
                        },
                        on_err,
                        None,
                    ),
                    cpal::SampleFormat::I16 => dev.build_input_stream(
                        &cfg.into(),
                        move |data: &[i16], _: &_| {
                            if !active.load(Ordering::Relaxed) {
                                return;
                            }
                            mono.clear();
                            mono.extend(data.chunks(ch).map(|f| f[0]));
                            deliver(&mut mono);
                        },
                        on_err,
                        None,
                    ),
                    _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
                };
                if let Ok(s) = stream {
                    let _ = s.play();
                    streams.push(s);
                }
            }
        }

        // --- speakers (output): mixed 48 kHz → device rate (linear interpolation) ---
        if let Some(dev) = output_device() {
            if let Ok(cfg) = dev.default_output_config() {
                let ch = cfg.channels() as usize;
                let step = SAMPLE_RATE as f64 / cfg.sample_rate().0 as f64;
                let mx = mixer.clone();
                let mut q: VecDeque<i16> = VecDeque::with_capacity(4096);
                let mut chunk = vec![0i16; 480];
                let mut pos = 0.0f64;
                let mut render = move |frames: usize, put: &mut dyn FnMut(usize, f32)| {
                    // how many 48 kHz samples this callback needs, pulled under one short lock
                    let need = (frames as f64 * step + pos).ceil() as usize + 2;
                    if q.len() < need {
                        if let Ok(mut m) = mx.lock() {
                            while q.len() < need {
                                m.pull(&mut chunk);
                                q.extend(chunk.iter().copied());
                            }
                        } else {
                            q.extend(std::iter::repeat(0).take(need - q.len()));
                        }
                    }
                    let g = out_gain();
                    for i in 0..frames {
                        let a = q.front().copied().unwrap_or(0) as f32;
                        let b = q.get(1).copied().unwrap_or(0) as f32;
                        let s = ((a + (b - a) * pos as f32) / 32767.0 * g).clamp(-1.0, 1.0);
                        put(i, s);
                        pos += step;
                        while pos >= 1.0 {
                            q.pop_front();
                            pos -= 1.0;
                        }
                    }
                };
                let stream = match cfg.sample_format() {
                    cpal::SampleFormat::F32 => dev.build_output_stream(
                        &cfg.into(),
                        move |out: &mut [f32], _: &_| {
                            let frames = out.len() / ch.max(1);
                            render(frames, &mut |i, s| {
                                for c in &mut out[i * ch..(i + 1) * ch] {
                                    *c = s;
                                }
                            });
                        },
                        on_err,
                        None,
                    ),
                    cpal::SampleFormat::I16 => dev.build_output_stream(
                        &cfg.into(),
                        move |out: &mut [i16], _: &_| {
                            let frames = out.len() / ch.max(1);
                            render(frames, &mut |i, s| {
                                for c in &mut out[i * ch..(i + 1) * ch] {
                                    *c = (s * 32767.0) as i16;
                                }
                            });
                        },
                        on_err,
                        None,
                    ),
                    _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
                };
                if let Ok(s) = stream {
                    let _ = s.play();
                    streams.push(s);
                }
            }
        }

        VoiceIo { mixer, _streams: streams }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_keeps_duration_and_tone() {
        // 1 s of 440 Hz at 44.1 kHz, fed in odd-sized chunks → ~48000 samples
        let src: Vec<i16> = (0..44_100).map(|i| ((i as f32 / 44_100.0 * 440.0 * std::f32::consts::TAU).sin() * 10_000.0) as i16).collect();
        let mut rs = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        for c in src.chunks(441) {
            rs.push(c, &mut out);
        }
        assert!((out.len() as i64 - 48_000).abs() < 3, "{}", out.len());
        // zero crossings ≈ 2 × 440
        let zc = out.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
        assert!((zc as i64 - 880).abs() < 6, "{zc}");
    }

    fn wide(v: i16) -> Frame {
        Frame::Wide(vec![v; 320])
    }

    #[test]
    fn two_speakers_are_mixed_not_queued() {
        let mut m = Mixer::default();
        for s in 0..5u32 {
            m.push("a", s, wide(1000));
            m.push("b", 100 + s, wide(2000));
        }
        let mut out = vec![0i16; 960 * 4];
        m.pull(&mut out);
        // after the fade-in both play at the same time: 1000 + 2000
        assert!(out[960 * 2..960 * 3].iter().all(|v| (*v - 3000).abs() < 10), "{:?}", &out[1920..1930]);
    }

    #[test]
    fn out_of_order_frames_are_reordered_and_losses_concealed() {
        let mut m = Mixer::default();
        for s in [0u32, 2, 1, 3, 5, 6, 7] {
            m.push("a", s, wide(s as i16 * 100 + 100));
        }
        let mut out = vec![0i16; 960 * 7];
        m.pull(&mut out);
        let mid = |k: usize| out[k * 960 + 480];
        assert_eq!((mid(1), mid(2), mid(3)), (200, 300, 400));
        // frame 4 lost: the previous one, quieter, instead of a hole
        assert!(mid(4) > 150 && mid(4) < 400, "{}", mid(4));
        assert_eq!(m.stats.lost, 1);
    }

    #[test]
    fn delay_stays_bounded_after_a_burst() {
        let mut m = Mixer::default();
        for s in 0..40u32 {
            m.push("a", s, wide(500));
        }
        let mut out = vec![0i16; 960];
        m.pull(&mut out);
        assert!(m.buffered_ms() <= (TARGET_FRAMES as u32 + 1) * 20, "{}", m.buffered_ms());
    }

    #[test]
    fn end_of_speech_fades_instead_of_clicking() {
        let mut m = Mixer::default();
        for s in 0..3u32 {
            m.push("a", s, wide(8000));
        }
        let mut out = vec![0i16; 960 * 5];
        m.pull(&mut out);
        let steps: i32 = out.windows(2).map(|w| (w[1] as i32 - w[0] as i32).abs()).max().unwrap();
        assert!(steps < 400, "largest jump {steps}");
    }

    /// 20 s of a tone over a bad network: 0–120 ms jitter, 3 % loss, bursts.
    /// The listener must hear it continuously with a bounded delay.
    #[test]
    fn per_person_volume() {
        let mut m = Mixer::default();
        set_gain("quiet", 0.5);
        for seq in 0..6u32 {
            m.push("quiet", seq, Frame::Full(vec![10_000; FRAME_SAMPLES]));
        }
        let mut out = vec![0i16; FRAME_SAMPLES * 6];
        m.pull(&mut out);
        let peak = out.iter().map(|v| v.abs()).max().unwrap();
        assert!(peak > 4000 && peak <= 5200, "{peak}");
        set_gain("quiet", 1.0);
    }

    #[test]
    fn bad_network_stays_smooth() {
        let mut rng: u64 = 12345;
        let mut rnd = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % 10_000) as f64 / 10_000.0
        };
        let tone: Vec<i16> = (0..48_000 * 20).map(|i| ((i as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16).collect();
        // (arrival ms, seq, frame text)
        let mut arrivals: Vec<(f64, u32, String)> = Vec::new();
        for (seq, chunk) in tone.chunks(960).enumerate() {
            let sent = seq as f64 * 20.0;
            if rnd() < 0.03 {
                continue; // lost
            }
            let mut delay = 30.0 + rnd() * 120.0;
            if seq % 250 < 5 {
                delay += 300.0; // a burst: the network stalls, then delivers everything
            }
            arrivals.push((sent + delay, seq as u32, crate::codec::encode_frame(chunk)));
        }
        arrivals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let mut m = Mixer::default();
        let mut next = 0;
        let mut out = vec![0i16; 480];
        let mut heard = Vec::new();
        let mut max_delay = 0u32;
        let mut t = 0.0;
        while t < 20_500.0 {
            while next < arrivals.len() && arrivals[next].0 <= t {
                let (_, seq, ref txt) = arrivals[next];
                m.push("a", seq, Frame::Wide(crate::codec::decode_frame(txt).unwrap()));
                next += 1;
            }
            m.pull(&mut out);
            heard.extend_from_slice(&out);
            if t > 1000.0 {
                max_delay = max_delay.max(m.buffered_ms());
            }
            t += 10.0;
        }
        // silent stretches (> 10 ms of near-zero) while the tone is on
        let body = &heard[48_000..48_000 * 19];
        let mut gaps = 0;
        let mut run = 0;
        for v in body {
            if v.abs() < 200 {
                run += 1;
                if run == 480 {
                    gaps += 1;
                }
            } else {
                run = 0;
            }
        }
        eprintln!("bad network: max delay {max_delay} ms, {gaps} gaps, {:?}", m.stats);
        assert!(max_delay <= 260, "delay grew to {max_delay} ms");
        // only the stalls (one per 5 s) may interrupt the sound
        assert!(gaps <= 6, "{gaps} audible gaps; stats {:?}", m.stats);
    }

    /// A "word" after silence must arrive whole (with the moment before it),
    /// and a short pause inside a phrase must not cut it.
    #[test]
    fn gate_keeps_word_starts_and_short_pauses() {
        set_denoise(false);
        let mut cap = Capture::new(48_000);
        let noise = |n: usize, amp: f32| -> Vec<i16> { (0..n).map(|i| (((i * 7919) % 200) as f32 / 200.0 - 0.5) as f32 * amp).map(|v| v as i16).collect() };
        let tone = |n: usize| -> Vec<i16> { (0..n).map(|i| ((i as f32 / 48_000.0 * 220.0 * std::f32::consts::TAU).sin() * 6000.0) as i16).collect() };
        let mut sent = 0usize;
        // 1 s of quiet background: nothing goes out
        cap.push(&noise(48_000, 60.0), &mut |_| sent += 1);
        assert_eq!(sent, 0);
        // a word, a 300 ms pause, another word
        let mut frames = Vec::new();
        cap.push(&tone(48_000 / 2), &mut |f| frames.push(f));
        cap.push(&noise(48_000 * 3 / 10, 60.0), &mut |f| frames.push(f));
        cap.push(&tone(48_000 / 2), &mut |f| frames.push(f));
        // 25 + 15 + 25 frames of the phrase, plus the 3 pre-roll frames
        assert!(frames.len() >= 65 + 3, "{}", frames.len());
        // the pause in the middle went out too (no gap)
        set_denoise(true);
    }

    #[test]
    fn jitter_cushion_grows_when_the_network_stutters() {
        let mut m = Mixer::default();
        let mut out = vec![0i16; 960];
        let mut seq = 0u32;
        for round in 0..6 {
            for _ in 0..3 {
                m.push("a", seq, Frame::Wide(vec![1000; 320]));
                seq += 1;
            }
            // play more than arrived: runs dry while the speaker is still talking
            for _ in 0..4 {
                m.pull(&mut out);
            }
            let _ = round;
        }
        assert!(m.stats.underruns >= 1);
        assert!(m.speakers["a"].target > TARGET_FRAMES);
    }

    #[test]
    fn same_rate_is_passthrough() {
        let mut rs = Resampler::new(48_000, 48_000);
        let mut out = Vec::new();
        rs.push(&[1, 2, 3], &mut out);
        assert_eq!(out, vec![1, 2, 3]);
    }
}

#[cfg(test)]
mod device_name_tests {
    use super::*;

    #[test]
    fn understandable_names() {
        let cards = parse_alsa_cards(" 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0xf7f10000 irq 32\n 1 [Microphone     ]: USB-Audio - fifine Microphone\n                      fifine fifine Microphone at usb-0000:00:14.0-2, full speed\n");
        assert_eq!(cards.get("Microphone").map(String::as_str), Some("fifine Microphone"));
        let raw: Vec<String> = ["default", "pipewire", "surround40:CARD=PCH,DEV=0", "iec958:CARD=PCH,DEV=0", "sysdefault:CARD=PCH", "front:CARD=PCH,DEV=0", "hw:CARD=PCH,DEV=0", "plughw:CARD=PCH,DEV=0", "dsnoop:CARD=Microphone,DEV=0", "hw:CARD=Microphone,DEV=0", "plughw:CARD=Microphone,DEV=0", "sysdefault:CARD=Microphone", "null", "lavrate", "hdmi:CARD=PCH,DEV=0"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let ins = tidy_devices(raw.clone(), false);
        assert_eq!(ins, vec!["pipewire", "default", "sysdefault:CARD=PCH", "sysdefault:CARD=Microphone"]);
        let names: Vec<String> = ins.iter().map(|i| friendly_name(i, &cards)).collect();
        assert_eq!(names, vec!["PipeWire", "ALSA", "HDA Intel PCH", "fifine Microphone"]);
        let outs = tidy_devices(raw, true);
        assert!(outs.contains(&"hdmi:CARD=PCH,DEV=0".to_string()));
        assert_eq!(friendly_name("hdmi:CARD=PCH,DEV=0", &cards), "HDA Intel PCH — HDMI 1");
        // Windows-style names pass through
        assert_eq!(tidy_devices(vec!["Microphone (fifine Microphone)".into()], false), vec!["Microphone (fifine Microphone)"]);
    }
}
