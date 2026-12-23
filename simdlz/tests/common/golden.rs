//! Reads `tests/golden/` (FORMAT.md §3), written by `tools/golden-gen/run.sh`.

use std::path::PathBuf;

pub fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

pub fn read(rel: &str) -> Vec<u8> {
    let p = dir().join(rel);
    std::fs::read(&p).unwrap_or_else(|e| panic!("golden file {}: {e}", p.display()))
}

/// One manifest line.
#[derive(Clone, Debug)]
pub struct Line {
    pub set: String,
    pub name: String,
    pub raw_len: usize,
    pub dict: String,
    /// `gen:`, `enc:`, `frame:` or `dict:` and the hex digest.
    pub block: (String, u64),
    /// `ok:<digest>` or `err:<classes>`.
    pub result: String,
    /// `@offset+len` into blocks.bin / frames.bin, if any.
    pub place: Option<(usize, usize)>,
    pub extra: Vec<String>,
}

impl Line {
    pub fn ok_digest(&self) -> Option<u64> {
        self.result
            .strip_prefix("ok:")
            .map(|h| u64::from_str_radix(h, 16).expect("ok digest"))
    }
    pub fn err_classes(&self) -> Option<Vec<String>> {
        self.result
            .strip_prefix("err:")
            .map(|c| c.split('|').map(str::to_string).collect())
    }
    /// `key=value` from the extra columns.
    pub fn kv(&self, key: &str) -> Option<&str> {
        self.extra
            .iter()
            .find_map(|e| e.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
    }
}

pub fn manifest() -> Vec<Line> {
    manifest_at("manifest.txt")
}

/// The lines of another manifest under `tests/golden/`.
pub fn manifest_at(rel: &str) -> Vec<Line> {
    let text = String::from_utf8(read(rel)).expect("manifest is UTF-8");
    let mut out = Vec::new();
    for l in text.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        assert!(f.len() >= 5, "short manifest line: {l}");
        let (bk, bh) = f[4]
            .split_once(':')
            .unwrap_or_else(|| panic!("block column: {l}"));
        let mut place = None;
        let mut extra = Vec::new();
        let result = if f.len() > 5 {
            f[5].to_string()
        } else {
            String::new()
        };
        for x in f.iter().skip(6) {
            if let Some(p) = x.strip_prefix('@') {
                let (a, b) = p.split_once('+').expect("@off+len");
                place = Some((a.parse().unwrap(), b.parse().unwrap()));
            } else {
                extra.push(x.to_string());
            }
        }
        out.push(Line {
            set: f[0].to_string(),
            name: f[1].to_string(),
            raw_len: f[2].parse().unwrap_or_else(|_| panic!("raw_len: {l}")),
            dict: f[3].to_string(),
            block: (
                bk.to_string(),
                u64::from_str_radix(bh, 16).unwrap_or_else(|_| panic!("digest: {l}")),
            ),
            result,
            place,
            extra,
        });
    }
    out
}

pub fn set(name: &str) -> Vec<Line> {
    manifest().into_iter().filter(|l| l.set == name).collect()
}

/// The trained 64 KiB dictionary of the golden set (`train_dictionary` output).
pub fn train64k() -> Vec<u8> {
    read("dicts/train64k.bin")
}

/// Dictionary bytes for an E1 / F1 dictionary spec (`none`, `freq3-<d>`, `replay-<d>`).
pub fn spec_dict_bytes(spec: &str) -> Vec<u8> {
    let d = spec.split_once('-').map(|x| x.1).unwrap_or(spec);
    match d {
        "none" => vec![],
        "train64k" => train64k(),
        other => super::vectors::dict_bytes(other),
    }
}

/// `kind-seed-n` of an E1 name.
pub fn e1_input(name: &str) -> Vec<u8> {
    let mut it = name.rsplitn(3, '-');
    let n: usize = it.next().unwrap().parse().unwrap();
    let seed: u64 = it.next().unwrap().parse().unwrap();
    let kind = it.next().unwrap();
    super::inputs::gen(kind, seed, n)
}

pub fn xxh3(b: &[u8]) -> u64 {
    xxhash_rust::xxh3::xxh3_64(b)
}
