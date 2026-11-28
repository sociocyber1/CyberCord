//! Voice codec: 20 ms frames at 48 kHz → 16 kHz wideband → 4-bit IMA ADPCM.
//!
//! Raw 48 kHz PCM written as JSON numbers was about 5 KB per 20 ms frame
//! (~2 Mbit/s per speaker): too much for home uplinks and for gossip, which
//! forwards each frame to several peers — the cause of freezes and growing lag.
//! One ADPCM frame is 163 bytes (≈ 65 kbit/s, ~220 bytes as base64): 20× less.
//!
//! Every frame carries its own predictor state, so a lost frame does not
//! damage the next one. Pure Rust, no system libraries: builds the same on
//! Linux and Windows.

use base64::Engine;

/// Samples in one 20 ms frame at 16 kHz.
pub const FRAME16: usize = 320;

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const INDEX_ADJ: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// Low-pass (≈7 kHz) and keep every third sample: 48 kHz → 16 kHz.
pub fn down48to16(x: &[i16]) -> Vec<i16> {
    // 11-tap windowed sinc, cutoff 7 kHz at 48 kHz (sum = 1)
    const H: [f32; 11] = [-0.0074, -0.0156, 0.0, 0.0914, 0.2116, 0.2680, 0.2116, 0.0914, 0.0, -0.0156, -0.0074];
    let n = x.len();
    let mut out = Vec::with_capacity(n / 3 + 1);
    let mut i = 0;
    while i < n {
        let mut acc = 0.0f32;
        for (k, h) in H.iter().enumerate() {
            let j = (i as isize + k as isize - 5).clamp(0, n as isize - 1) as usize;
            acc += x[j] as f32 * h;
        }
        out.push(acc.clamp(-32768.0, 32767.0) as i16);
        i += 3;
    }
    out
}

/// IMA ADPCM: 3-byte header (first sample, step index), then 4 bits per sample.
pub fn adpcm_encode(x: &[i16]) -> Vec<u8> {
    if x.is_empty() {
        return Vec::new();
    }
    let mut pred = x[0] as i32;
    let mut idx: i32 = 0;
    // a good starting step: from the first difference
    if x.len() > 1 {
        let d = (x[1] as i32 - x[0] as i32).abs();
        while idx < 88 && STEPS[idx as usize] < d {
            idx += 1;
        }
    }
    let mut out = Vec::with_capacity(3 + x.len() / 2);
    out.extend_from_slice(&(pred as i16).to_le_bytes());
    out.push(idx as u8);
    let mut nibble_hi = false;
    for &s in &x[1..] {
        let step = STEPS[idx as usize];
        let mut diff = s as i32 - pred;
        let mut code = 0u8;
        if diff < 0 {
            code = 8;
            diff = -diff;
        }
        let mut delta = step >> 3;
        if diff >= step {
            code |= 4;
            diff -= step;
            delta += step;
        }
        if diff >= step >> 1 {
            code |= 2;
            diff -= step >> 1;
            delta += step >> 1;
        }
        if diff >= step >> 2 {
            code |= 1;
            delta += step >> 2;
        }
        pred = if code & 8 != 0 { pred - delta } else { pred + delta }.clamp(-32768, 32767);
        idx = (idx + INDEX_ADJ[(code & 7) as usize]).clamp(0, 88);
        if nibble_hi {
            *out.last_mut().unwrap() |= code << 4;
        } else {
            out.push(code);
        }
        nibble_hi = !nibble_hi;
    }
    out
}

/// Decode `n` samples (header + nibbles).
pub fn adpcm_decode(b: &[u8], n: usize) -> Option<Vec<i16>> {
    if b.len() < 3 || n == 0 {
        return None;
    }
    let mut pred = i16::from_le_bytes([b[0], b[1]]) as i32;
    let mut idx = (b[2] as i32).clamp(0, 88);
    let mut out = Vec::with_capacity(n);
    out.push(pred as i16);
    for k in 0..n - 1 {
        let byte = *b.get(3 + k / 2)?;
        let code = if k % 2 == 0 { byte & 0x0F } else { byte >> 4 };
        let step = STEPS[idx as usize];
        let mut delta = step >> 3;
        if code & 4 != 0 {
            delta += step;
        }
        if code & 2 != 0 {
            delta += step >> 1;
        }
        if code & 1 != 0 {
            delta += step >> 2;
        }
        pred = if code & 8 != 0 { pred - delta } else { pred + delta }.clamp(-32768, 32767);
        idx = (idx + INDEX_ADJ[(code & 7) as usize]).clamp(0, 88);
        out.push(pred as i16);
    }
    Some(out)
}

/// One 20 ms 48 kHz frame → base64 text for the wire.
pub fn encode_frame(pcm48: &[i16]) -> String {
    base64::engine::general_purpose::STANDARD_NO_PAD.encode(adpcm_encode(&down48to16(pcm48)))
}

/// Wire text → 16 kHz samples (320 for a full frame).
pub fn decode_frame(text: &str) -> Option<Vec<i16>> {
    let b = base64::engine::general_purpose::STANDARD_NO_PAD.decode(text.trim_end_matches('=')).ok()?;
    let n = 1 + (b.len().saturating_sub(3)) * 2;
    adpcm_decode(&b, n.min(FRAME16))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(f: f32, rate: f32, n: usize, amp: f32) -> Vec<i16> {
        (0..n).map(|i| ((i as f32 / rate * f * std::f32::consts::TAU).sin() * amp) as i16).collect()
    }

    fn snr_db(a: &[i16], b: &[i16]) -> f32 {
        let (mut s, mut e) = (0f64, 0f64);
        for (x, y) in a.iter().zip(b) {
            s += (*x as f64).powi(2);
            e += (*x as f64 - *y as f64).powi(2);
        }
        10.0 * (s / e.max(1.0)).log10() as f32
    }

    #[test]
    fn frame_is_small() {
        let f = tone(440.0, 48_000.0, 960, 8000.0);
        let t = encode_frame(&f);
        assert!(t.len() < 230, "{}", t.len());
        assert_eq!(decode_frame(&t).unwrap().len(), FRAME16);
    }

    #[test]
    fn speech_band_survives() {
        // 300 Hz and 2.5 kHz tones: decoded 16 kHz signal close to the filtered input
        for f in [300.0, 1000.0, 2500.0] {
            let x = tone(f, 48_000.0, 960, 9000.0);
            let ref16 = down48to16(&x);
            let y = decode_frame(&encode_frame(&x)).unwrap();
            let snr = snr_db(&ref16[20..], &y[20..]);
            assert!(snr > 18.0, "{f} Hz: SNR {snr:.1} dB");
        }
    }

    #[test]
    fn silence_stays_silent_and_garbage_is_rejected() {
        let y = decode_frame(&encode_frame(&[0i16; 960])).unwrap();
        assert!(y.iter().all(|v| v.abs() < 8));
        assert!(decode_frame("!!").is_none());
    }
}
