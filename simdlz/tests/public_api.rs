//! No leakage (DESIGN.md §2 "Everything public is in this section", G2, G8).
//!
//! 1. Compile-level: every public item of §2 and §7, coerced to its exact signature. A changed
//!    signature fails to compile.
//! 2. Source-level: the crate root must `deny(missing_docs)` and `deny(unreachable_pub)` (so every
//!    `pub` item is reachable, i.e. public API); then every `pub` declaration in `src/` must be an
//!    allow-listed name, `pub mod` only `block`, `frame` and `__internal`, no public fields, no
//!    glob re-exports, `Error`/`Isa`/`Level` `#[non_exhaustive]`.
//! 3. G2: no `std::env`, no I/O, threads or clocks, no `static mut`, no `thread_local!`, no
//!    statics with interior mutability, no printing. G8: every `unsafe` block or impl carries a
//!    `// SAFETY:` comment.
//!
//! Known gap: the allow-list is by name, so an allow-listed method name on a new public type is
//! caught only through the new type's name.

#![allow(clippy::type_complexity)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use simdlz::{
    block, Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Isa, Level,
    TrainParams,
};

// ------------------------------------------------------------------ 1. signatures

#[test]
fn every_public_item_has_its_specified_signature() {
    let _: usize = simdlz::MAX_BLOCK_SIZE;
    let _: usize = simdlz::MAX_DICT_SIZE;
    assert_eq!(simdlz::MAX_BLOCK_SIZE, 65_536);
    assert_eq!(simdlz::MAX_DICT_SIZE, 65_535);
    let _: fn(usize) -> usize = simdlz::max_compressed_len;

    let _: fn() -> Isa = Isa::detect;
    let _: fn(Isa) -> bool = Isa::is_available;
    let _: fn(Isa) -> &'static str = Isa::name;

    let _: fn(&[&[u8]], usize) -> Result<Vec<u8>, Error> = simdlz::train_dictionary;
    let _: fn(&[&[u8]], &TrainParams) -> Result<Vec<u8>, Error> = simdlz::train_dictionary_with;
    let _: fn(&[&[u8]], usize, Level) -> Result<EncoderDict, Error> =
        simdlz::train_encoder_dictionary;
    let _: fn(usize) -> Result<TrainParams, Error> = TrainParams::new;
    let _: fn(TrainParams, usize) -> Result<TrainParams, Error> = TrainParams::segment;
    let _: fn(TrainParams, usize) -> Result<TrainParams, Error> = TrainParams::kmer;
    let _: fn(TrainParams, usize) -> Result<TrainParams, Error> = TrainParams::step;

    let _: fn(&[u8]) -> Result<Dict, Error> = Dict::new;
    let _: for<'a> fn(&'a Dict) -> &'a [u8] = Dict::as_bytes;
    let _: fn(&Dict) -> usize = Dict::memory_bytes;

    let _: fn(&[u8], Level) -> Result<EncoderDict, Error> = EncoderDict::new;
    let _: for<'a> fn(&'a EncoderDict) -> &'a [u8] = EncoderDict::as_bytes;
    let _: fn(&EncoderDict) -> Level = EncoderDict::level;
    let _: fn(&EncoderDict) -> usize = EncoderDict::memory_bytes;
    let _: fn(&EncoderDict) -> Vec<u8> = EncoderDict::to_bytes;
    let _: fn(&[u8]) -> Result<EncoderDict, Error> = EncoderDict::from_bytes;

    let _: fn() -> Compressor = Compressor::new;
    let _: fn(Isa) -> Result<Compressor, Error> = Compressor::with_isa;
    let _: fn(&mut Compressor, usize) -> Result<(), Error> = Compressor::reserve;
    let _: fn(&mut Compressor, &[u8], Option<&EncoderDict>, &mut [u8]) -> Result<usize, Error> =
        Compressor::compress_block_into;
    let _: fn(&mut Compressor, &[u8], Option<&EncoderDict>, &mut Vec<u8>) -> Result<usize, Error> =
        Compressor::compress_block_append;
    let _: fn(&Compressor) -> Isa = Compressor::isa;
    let _: fn(&Compressor) -> usize = Compressor::memory_bytes;

    let _: fn() -> Decompressor = Decompressor::new;
    let _: fn(Isa) -> Result<Decompressor, Error> = Decompressor::with_isa;
    let _: fn(&mut Decompressor, usize) -> Result<(), Error> = Decompressor::reserve;
    let _: fn(&mut Decompressor, &[u8], &mut [u8]) -> Result<(), Error> =
        Decompressor::decompress_block_into;
    let _: fn(&mut Decompressor, &[u8], usize, &mut Vec<u8>) -> Result<(), Error> =
        Decompressor::decompress_block_append;
    let _: fn(Decompressor, &Dict) -> DictDecompressor = Decompressor::with_dict;
    let _: fn(&Decompressor) -> Isa = Decompressor::isa;
    let _: fn(&Decompressor) -> usize = Decompressor::memory_bytes;

    let _: fn(&Dict) -> DictDecompressor = DictDecompressor::new;
    let _: fn(&Dict, Isa) -> Result<DictDecompressor, Error> = DictDecompressor::with_isa;
    let _: fn(&mut DictDecompressor, usize) -> Result<(), Error> = DictDecompressor::reserve;
    let _: fn(&mut DictDecompressor, &Dict) = DictDecompressor::rebind;
    let _: fn(&mut DictDecompressor, &[u8], &mut [u8]) -> Result<(), Error> =
        DictDecompressor::decompress_block_into;
    let _: for<'a, 'b> fn(&'a mut DictDecompressor, &'b [u8], usize) -> Result<&'a [u8], Error> =
        DictDecompressor::decompress_block_ref;
    let _: fn(&DictDecompressor) -> Isa = DictDecompressor::isa;
    let _: fn(&DictDecompressor) -> usize = DictDecompressor::memory_bytes;

    let _: fn(&[u8]) -> Result<Vec<u8>, Error> = block::compress;
    let _: fn(&[u8], &mut [u8]) -> Result<usize, Error> = block::compress_into;
    let _: fn(&[u8], usize) -> Result<Vec<u8>, Error> = block::decompress;
    let _: fn(&[u8], &mut [u8]) -> Result<(), Error> = block::decompress_into;

    #[cfg(feature = "frame")]
    {
        use simdlz::frame::{self, FrameOptions};
        let _: fn() -> FrameOptions = FrameOptions::new;
        let _: fn() -> FrameOptions = <FrameOptions as Default>::default;
        let _: fn(FrameOptions, bool) -> FrameOptions = FrameOptions::checksum;
        let _: fn(FrameOptions, usize) -> Result<FrameOptions, Error> = FrameOptions::block_size;
        let _: fn(&[u8], Option<&EncoderDict>, &FrameOptions) -> Result<Vec<u8>, Error> =
            frame::compress;
        let _: fn(&[u8], Option<&Dict>, usize) -> Result<Vec<u8>, Error> = frame::decompress;
    }
}

#[test]
fn trait_bounds() {
    fn error<
        T: std::error::Error + std::fmt::Display + std::fmt::Debug + Copy + Eq + Send + Sync + 'static,
    >() {
    }
    fn value<T: std::fmt::Debug + Copy + Eq + Send + Sync + 'static>() {}
    fn send_sync<T: Send + Sync>() {}
    fn send<T: Send>() {}
    error::<Error>();
    value::<Isa>();
    value::<Level>();
    send_sync::<Dict>();
    send_sync::<EncoderDict>();
    send::<Compressor>();
    send::<Decompressor>();
    send::<DictDecompressor>();
    send::<TrainParams>();
    assert_eq!(Level::default(), Level::Default);
}

fn all_errors() -> Vec<Error> {
    #[allow(unused_mut)]
    let mut v = vec![
        Error::EmptyInput,
        Error::InputTooLarge,
        Error::DictTooLarge,
        Error::OutputTooSmall,
        Error::InvalidParams,
        Error::IsaUnavailable(Isa::Avx2),
        Error::BadHeader,
        Error::UnsupportedBlockType(2),
        Error::Corrupt,
        Error::BadOffset,
        Error::LengthMismatch,
    ];
    #[cfg(feature = "frame")]
    v.extend([
        Error::BadMagic,
        Error::UnsupportedVersion(2),
        Error::DictRequired,
        Error::DictMismatch,
        Error::ChecksumMismatch,
        Error::LimitExceeded,
    ]);
    v
}

#[test]
fn errors_display_distinct_messages() {
    let msgs: Vec<String> = all_errors().iter().map(|e| e.to_string()).collect();
    for (e, m) in all_errors().iter().zip(&msgs) {
        assert!(!m.is_empty(), "{e:?}: empty Display");
    }
    let set: BTreeSet<&String> = msgs.iter().collect();
    assert_eq!(
        set.len(),
        msgs.len(),
        "two errors share a Display message: {msgs:?}"
    );
    let src: &dyn std::error::Error = &Error::Corrupt;
    assert!(src.source().is_none());
}

// ------------------------------------------------------------------ 2. source scan

fn src_files() -> Vec<(PathBuf, String)> {
    fn walk(d: &Path, out: &mut Vec<(PathBuf, String)>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let s = std::fs::read_to_string(&p).unwrap();
                out.push((p, s));
            }
        }
    }
    let mut v = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut v);
    assert!(!v.is_empty());
    v.sort();
    v
}

/// Source with comments removed and string/char literal contents blanked (lifetimes kept).
fn strip(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut o = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let n = b.get(i + 1).copied();
        if c == '/' && n == Some('/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && n == Some('*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            o.push(' ');
        } else if c == 'r'
            && (n == Some('"')
                || (n == Some('#') && b.get(i + 2).is_some_and(|&x| x == '"' || x == '#')))
            && (i == 0 || !(b[i - 1].is_alphanumeric() || b[i - 1] == '_'))
        {
            // Raw string r"..." / r#"..."#.
            let mut j = i + 1;
            let mut hashes = 0;
            while b[j] == '#' {
                hashes += 1;
                j += 1;
            }
            j += 1;
            loop {
                if j >= b.len() {
                    break;
                }
                if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                j += 1;
            }
            o.push_str("\"\"");
            i = j;
        } else if c == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            o.push_str("\"\"");
        } else if c == '\'' && (n == Some('\\') || b.get(i + 2) == Some(&'\'')) {
            // Char literal (a lifetime has no closing quote two characters on).
            i += 1;
            while i < b.len() && b[i] != '\'' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            o.push_str("' '");
        } else {
            o.push(c);
            i += 1;
        }
    }
    o
}

fn tokens(s: &str) -> Vec<String> {
    let mut t = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() || c == '_' {
            cur.push(c);
        } else {
            if !cur.is_empty() {
                t.push(std::mem::take(&mut cur));
            }
            if !c.is_whitespace() {
                t.push(c.to_string());
            }
        }
    }
    if !cur.is_empty() {
        t.push(cur);
    }
    t
}

const ALLOWED: &[&str] = &[
    // crate root (§2, §7)
    "MAX_BLOCK_SIZE",
    "MAX_DICT_SIZE",
    "max_compressed_len",
    "Error",
    "Isa",
    "Level",
    "train_dictionary",
    "train_dictionary_with",
    "train_encoder_dictionary",
    "TrainParams",
    "Dict",
    "EncoderDict",
    "Compressor",
    "Decompressor",
    "DictDecompressor",
    "block",
    "frame",
    // methods
    "detect",
    "is_available",
    "name",
    "new",
    "segment",
    "kmer",
    "step",
    "as_bytes",
    "memory_bytes",
    "level",
    "to_bytes",
    "from_bytes",
    "with_isa",
    "reserve",
    "compress_block_into",
    "compress_block_append",
    "isa",
    "decompress_block_into",
    "decompress_block_append",
    "with_dict",
    "rebind",
    "decompress_block_ref",
    // block, frame
    "compress",
    "compress_into",
    "decompress",
    "decompress_into",
    "FrameOptions",
    "checksum",
    "block_size",
    // feature internal-test (#[doc(hidden)], DESIGN.md §8)
    "__internal",
    "KernelSet",
    "kernel_sets",
    "compressor",
    "decompressor",
    "dict_decompressor",
    "encoder_dict",
    "selftest",
];

#[derive(Debug, Default)]
struct Scan {
    items: Vec<(String, String, String)>, // file, kind, name
    fields: Vec<(String, String)>,
    globs: Vec<String>,
}

fn scan() -> Scan {
    let mut sc = Scan::default();
    for (p, src) in src_files() {
        let file = p
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .unwrap()
            .display()
            .to_string();
        let t = tokens(&strip(&src));
        let mut i = 0;
        while i < t.len() {
            if t[i] != "pub" || (i > 0 && t[i - 1] == "$") {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            if t.get(j).map(String::as_str) == Some("(")
                || t.get(j).map(String::as_str) == Some("$")
            {
                i += 1;
                continue; // pub(crate), pub(super), pub(in ..), macro `pub $vis`
            }
            while j < t.len()
                && ["unsafe", "async", "extern", "default", "\"", "C"].contains(&t[j].as_str())
            {
                j += 1;
            }
            let Some(kind) = t.get(j).cloned() else { break };
            let mut kind = kind;
            if kind == "const" && t.get(j + 1).is_some_and(|x| x == "fn" || x == "unsafe") {
                kind = "fn".into();
                while t.get(j + 1).is_some_and(|x| x != "fn") {
                    j += 1;
                }
                j += 1;
            }
            match kind.as_str() {
                "use" => {
                    let mut last: Option<String> = None;
                    let mut k = j + 1;
                    while k < t.len() && t[k] != ";" {
                        let x = t[k].as_str();
                        match x {
                            "," | "}" => {
                                if let Some(n) = last.take() {
                                    sc.items.push((file.clone(), "use".into(), n));
                                }
                            }
                            "*" => sc.globs.push(format!("{file}: pub use ...::*")),
                            "as" => {
                                last = t.get(k + 1).cloned();
                                k += 1;
                            }
                            _ if x.chars().all(|c| c.is_alphanumeric() || c == '_')
                                && x != "self"
                                && x != "crate"
                                && x != "super" =>
                            {
                                last = Some(x.to_string())
                            }
                            _ => {}
                        }
                        k += 1;
                    }
                    if let Some(n) = last {
                        sc.items.push((file.clone(), "use".into(), n));
                    }
                    i = k;
                }
                "fn" | "struct" | "enum" | "const" | "static" | "mod" | "trait" | "type"
                | "union" | "macro" => {
                    let name = t.get(j + 1).cloned().unwrap_or_default();
                    sc.items.push((file.clone(), kind.clone(), name));
                    i = j + 1;
                }
                other => {
                    if t.get(j + 1).is_some_and(|x| x == ":") {
                        sc.fields.push((file.clone(), other.to_string()));
                    } else {
                        sc.items.push((
                            file.clone(),
                            format!("unknown `pub {other}`"),
                            other.to_string(),
                        ));
                    }
                    i = j + 1;
                }
            }
        }
    }
    sc
}

#[test]
fn crate_root_denies_missing_docs_and_unreachable_pub() {
    let lib =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs")).unwrap();
    let s: String = strip(&lib).split_whitespace().collect();
    for lint in ["missing_docs", "unreachable_pub"] {
        assert!(
            s.contains(&format!("#![deny({lint}")) || s.contains(&format!("#![forbid({lint}")) || (s.contains("#![deny(") && s.contains(lint)),
            "src/lib.rs must #![deny({lint})]: with it every `pub` item is public API and documented"
        );
    }
}

#[test]
fn only_the_specified_items_are_public() {
    let sc = scan();
    let allowed: BTreeSet<&str> = ALLOWED.iter().copied().collect();
    let unexpected: Vec<String> = sc
        .items
        .iter()
        .filter(|(_, _, n)| !allowed.contains(n.as_str()))
        .map(|(f, k, n)| format!("{f}: pub {k} {n}"))
        .collect();
    assert!(
        unexpected.is_empty(),
        "public items outside DESIGN.md §2/§7 (make them pub(crate) or private):\n{}",
        unexpected.join("\n")
    );
    let mods: Vec<String> = sc
        .items
        .iter()
        .filter(|(_, k, n)| k == "mod" && !["block", "frame", "__internal"].contains(&n.as_str()))
        .map(|(f, _, n)| format!("{f}: pub mod {n}"))
        .collect();
    assert!(
        mods.is_empty(),
        "no pub module besides block and frame (DESIGN.md §2): {mods:?}"
    );
    assert!(
        sc.fields.is_empty(),
        "public fields (DESIGN.md §2: no public fields): {:?}",
        sc.fields
    );
    assert!(sc.globs.is_empty(), "glob re-exports: {:?}", sc.globs);
    // The scan sees the API it is supposed to see.
    for must in [
        "Compressor",
        "decompress_block_ref",
        "train_encoder_dictionary",
        "block",
    ] {
        assert!(
            sc.items.iter().any(|(_, _, n)| n == must),
            "the scan did not find `pub` {must}: scanner broken?"
        );
    }
}

#[test]
fn error_isa_level_are_non_exhaustive() {
    for (p, src) in src_files() {
        let s = strip(&src);
        for name in ["Error", "Isa", "Level"] {
            let pat = format!("pub enum {name} ");
            let pat2 = format!("pub enum {name}{{");
            let at = s.find(&pat).or_else(|| s.find(&pat2));
            if let Some(at) = at {
                let before = &s[..at];
                let start = before.rfind(['}', ';']).map(|x| x + 1).unwrap_or(0);
                assert!(
                    before[start..].contains("non_exhaustive"),
                    "{}: enum {name} is not #[non_exhaustive]",
                    p.display()
                );
            }
        }
    }
}

#[test]
fn no_environment_global_state_or_io() {
    const BANNED: &[(&str, &str)] = &[
        ("std::env", "environment (G2)"),
        ("env::var", "environment (G2)"),
        ("env::args", "environment (G2)"),
        ("static mut", "mutable static (G2)"),
        ("thread_local!", "thread-local state (G2)"),
        ("macro_export", "exported macro (API leak)"),
        ("std::fs", "I/O"),
        ("std::net", "I/O"),
        ("std::process", "process control"),
        ("std::thread", "threads"),
        ("thread::spawn", "threads"),
        ("std::time", "clock"),
        ("Instant::now", "clock"),
        ("SystemTime", "clock"),
        ("println!", "printing"),
        ("eprintln!", "printing"),
        ("print!(", "printing"),
        ("eprint!(", "printing"),
        ("dbg!(", "printing"),
    ];
    const INTERIOR: &[&str] = &[
        "Atomic",
        "Mutex",
        "RwLock",
        "Cell",
        "OnceLock",
        "OnceCell",
        "LazyLock",
        "LazyCell",
        "Lazy<",
        "UnsafeCell",
        "Condvar",
    ];
    let mut bad = Vec::new();
    for (p, src) in src_files() {
        let s = strip(&src);
        for (pat, why) in BANNED {
            if s.contains(pat) {
                bad.push(format!("{}: `{pat}` ({why})", p.display()));
            }
        }
        // Statics: no interior mutability (no process-wide counters, caches or ids).
        let mut from = 0;
        while let Some(k) = s[from..].find("static") {
            let at = from + k;
            from = at + 6;
            let prev = s[..at].chars().next_back();
            let next = s[at + 6..].chars().next();
            if prev.is_some_and(|c| c == '\'' || c.is_alphanumeric() || c == '_')
                || next.is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue; // 'static, or part of an identifier
            }
            let decl_end = s[at..].find(['=', ';']).map(|e| at + e).unwrap_or(s.len());
            let decl = &s[at..decl_end];
            if let Some(ty) = INTERIOR.iter().find(|t| decl.contains(*t)) {
                bad.push(format!(
                    "{}: static with interior mutability ({ty}): `{}`",
                    p.display(),
                    decl.trim()
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "G2: no environment, no global state, no I/O:\n{}",
        bad.join("\n")
    );
}

#[test]
fn every_unsafe_block_has_a_safety_comment() {
    let mut bad = Vec::new();
    for (p, src) in src_files() {
        let lines: Vec<&str> = src.lines().collect();
        let stripped: Vec<String> = strip(&src).lines().map(str::to_string).collect();
        for (i, l) in stripped.iter().enumerate() {
            let t = l.trim_start();
            let is_block = l.contains("unsafe {") || l.trim_end().ends_with("unsafe");
            let is_impl = t.starts_with("unsafe impl");
            if !(is_block || is_impl) || l.contains("unsafe fn") {
                continue;
            }
            let lo = i.saturating_sub(6);
            if !lines[lo..=i.min(lines.len() - 1)]
                .iter()
                .any(|x| x.contains("SAFETY:"))
            {
                bad.push(format!(
                    "{}:{}: {}",
                    p.display(),
                    i + 1,
                    lines.get(i).unwrap_or(&"").trim()
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "G8: unsafe without a `// SAFETY:` comment:\n{}",
        bad.join("\n")
    );
}
