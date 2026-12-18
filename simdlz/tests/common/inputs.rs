//! Deterministic synthetic inputs. Shared, through `#[path]`, with the golden generator in
//! `tools/golden-gen`, so **every function here is frozen once the goldens exist**: changing one
//! changes the golden inputs. Plain std only; no dependency on simdlz.
//!
//! Nothing here is third-party data: text and JSON are made of generated words.

/// SplitMix64: a small, seedable, portable generator.
#[derive(Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x5DEE_CE66_D1CE_4E5B)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `0..n` (n > 0).
    pub fn below(&mut self, n: u64) -> u64 {
        ((self.next_u64() as u128 * n as u128) >> 64) as u64
    }
    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below((hi - lo + 1) as u64) as usize
    }
    pub fn byte(&mut self) -> u8 {
        self.next_u64() as u8
    }
    pub fn fill(&mut self, out: &mut [u8]) {
        for b in out {
            *b = self.byte();
        }
    }
}

/// The input kinds of the round-trip and golden sets.
pub const KINDS: [&str; 7] = ["random", "zero", "ff", "runs", "text", "json", "mixed"];

/// Input of `kind`, `n` bytes, from `seed`.
pub fn gen(kind: &str, seed: u64, n: usize) -> Vec<u8> {
    match kind {
        "random" => random(seed, n),
        "zero" => vec![0u8; n],
        "ff" => vec![0xFFu8; n],
        "runs" => runs(seed, n),
        "text" => text(seed, n),
        "json" => json(seed, n),
        "mixed" => mixed(seed, n),
        _ => panic!("unknown input kind {kind}"),
    }
}

/// Incompressible bytes.
pub fn random(seed: u64, n: usize) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut v = vec![0u8; n];
    r.fill(&mut v);
    v
}

/// Runs of 4..=40 equal bytes between 1..=6 random bytes: short runs end up as RLE literals
/// (in-block matches below the encoder's minimum offset), long ones as matches.
pub fn runs(seed: u64, n: usize) -> Vec<u8> {
    let mut r = Rng::new(seed ^ 0x1111);
    let mut v = Vec::with_capacity(n + 64);
    while v.len() < n {
        for _ in 0..r.range(1, 6) {
            v.push(r.byte());
        }
        let b = r.byte();
        for _ in 0..r.range(4, 40) {
            v.push(b);
        }
    }
    v.truncate(n);
    v
}

/// A generated vocabulary: `count` pseudo-words of 2..=9 lowercase letters.
pub fn vocabulary(seed: u64, count: usize) -> Vec<Vec<u8>> {
    let mut r = Rng::new(seed ^ 0x2222);
    (0..count)
        .map(|_| {
            let len = r.range(2, 9);
            (0..len).map(|_| b'a' + r.below(26) as u8).collect()
        })
        .collect()
}

/// Word salad over a 300-word generated vocabulary with a skewed word distribution,
/// punctuation and line breaks.
pub fn text(seed: u64, n: usize) -> Vec<u8> {
    let vocab = vocabulary(7, 300);
    let mut r = Rng::new(seed ^ 0x3333);
    let mut v = Vec::with_capacity(n + 16);
    let mut col = 0;
    while v.len() < n {
        // Skew: the square of a uniform favours low indexes.
        let u = r.below(300) as usize;
        let w = &vocab[(u * u) / 300];
        v.extend_from_slice(w);
        col += w.len() + 1;
        match r.below(16) {
            0 => v.extend_from_slice(b". "),
            1 => v.extend_from_slice(b", "),
            _ => v.push(b' '),
        }
        if col > 70 {
            v.push(b'\n');
            col = 0;
        }
    }
    v.truncate(n);
    v
}

/// JSON-like records with recurring keys and generated values.
pub fn json(seed: u64, n: usize) -> Vec<u8> {
    let vocab = vocabulary(11, 64);
    let mut r = Rng::new(seed ^ 0x4444);
    let mut v = Vec::with_capacity(n + 256);
    let mut id = r.below(1_000_000);
    while v.len() < n {
        id += 1 + r.below(7);
        let name = &vocab[r.below(64) as usize];
        let tag1 = &vocab[r.below(16) as usize];
        let tag2 = &vocab[r.below(16) as usize];
        let rec = format!(
            "{{\"id\":{id},\"name\":\"{}\",\"active\":{},\"score\":{}.{:03},\"tags\":[\"{}\",\"{}\"],\"ts\":\"2026-12-{:02}T{:02}:{:02}:{:02}Z\"}}\n",
            String::from_utf8_lossy(name),
            r.below(2) == 0,
            r.below(1000),
            r.below(1000),
            String::from_utf8_lossy(tag1),
            String::from_utf8_lossy(tag2),
            1 + r.below(28),
            r.below(24),
            r.below(60),
            r.below(60),
        );
        v.extend_from_slice(rec.as_bytes());
    }
    v.truncate(n);
    v
}

/// Chunks of 16..=512 bytes of the other kinds, back to back.
pub fn mixed(seed: u64, n: usize) -> Vec<u8> {
    let mut r = Rng::new(seed ^ 0x5555);
    let mut v = Vec::with_capacity(n + 512);
    while v.len() < n {
        let len = r.range(16, 512);
        let s = r.next_u64();
        let chunk = match r.below(5) {
            0 => random(s, len),
            1 => runs(s, len),
            2 => text(s, len),
            3 => json(s, len),
            _ => vec![r.byte(); len],
        };
        v.extend_from_slice(&chunk);
    }
    v.truncate(n);
    v
}

/// The training samples of the golden set: 160 samples of 64..=8192 bytes of JSON and text
/// (about 640 KiB).
pub fn training_samples(seed: u64) -> Vec<Vec<u8>> {
    let mut r = Rng::new(seed ^ 0x6666);
    (0..160)
        .map(|i| {
            let len = r.range(64, 8192);
            let s = r.next_u64();
            if i % 3 == 0 {
                text(s, len)
            } else {
                json(s, len)
            }
        })
        .collect()
}

/// The seed of the golden training samples.
pub const TRAIN_SEED: u64 = 20_261_218;

/// The concatenation of samples (the reference trainer's contiguous prefix).
pub fn concat(samples: &[Vec<u8>]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.iter().copied()).collect()
}
