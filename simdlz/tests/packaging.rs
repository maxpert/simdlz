//! Packaging for crates.io, by a scan of `simdlz/Cargo.toml` (running
//! `cargo package --list` from a test would spawn cargo inside the test run; the scan checks the
//! same inputs):
//! - `readme`, `repository` and `documentation` are set (in `[package]` or inherited from
//!   `[workspace.package]`), and the readme file exists;
//! - `include` ships the sources, the README and both licence files, and not the golden vectors
//!   (`tests/golden/**`);
//! - `LICENSE` and `LICENSE-THIRD-PARTY` exist inside `simdlz/`;
//! - docs.rs builds the `frame` feature.

use std::path::{Path, PathBuf};

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The lines of TOML table `name` (up to the next `[` header), comments dropped.
fn table(toml: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in toml.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            inside = t == format!("[{name}]");
            continue;
        }
        if inside && !t.starts_with('#') && !t.is_empty() {
            out.push(t.to_string());
        }
    }
    out
}

/// `key = "value"` in a table; `key.workspace = true` is looked up in the workspace's
/// `[workspace.package]`.
fn package_key(key: &str) -> Option<String> {
    let toml = read(&crate_dir().join("Cargo.toml"));
    for l in table(&toml, "package") {
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        if k == key {
            return Some(v.trim_matches('"').to_string());
        }
        if k == format!("{key}.workspace") && v == "true" {
            let ws = read(&crate_dir().join("../Cargo.toml"));
            for l in table(&ws, "workspace.package") {
                if let Some((k, v)) = l.split_once('=') {
                    if k.trim() == key {
                        return Some(v.trim().trim_matches('"').to_string());
                    }
                }
            }
            return None;
        }
    }
    None
}

#[test]
fn readme_repository_and_documentation_are_set() {
    let mut missing = Vec::new();
    for key in ["readme", "repository", "documentation"] {
        match package_key(key) {
            Some(v) if !v.is_empty() && v != "false" => {}
            other => missing.push(format!("{key} ({other:?})")),
        }
    }
    assert!(
        missing.is_empty(),
        "simdlz/Cargo.toml [package] lacks: {}",
        missing.join(", ")
    );
    let readme = package_key("readme").unwrap();
    assert!(
        crate_dir().join(&readme).is_file(),
        "readme = {readme:?}: no such file relative to simdlz/"
    );
}

/// Minimal Cargo-style glob: `*` within one path segment, `**` across segments, a leading `/`
/// anchors at the package root (paths here are already relative to it). A pattern without a
/// slash or wildcard also matches a directory prefix (Cargo includes a named directory whole).
fn glob(pat: &str, path: &str) -> bool {
    let pat = pat.trim_start_matches('/');
    fn m(p: &[u8], s: &[u8]) -> bool {
        if p.is_empty() {
            return s.is_empty();
        }
        if p.starts_with(b"**") {
            let rest = p[2..].strip_prefix(b"/").unwrap_or(&p[2..]);
            return (0..=s.len()).any(|i| m(rest, &s[i..]));
        }
        if p[0] == b'*' {
            return (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != b'/')
                .any(|i| m(&p[1..], &s[i..]));
        }
        !s.is_empty() && p[0] == s[0] && m(&p[1..], &s[1..])
    }
    m(pat.as_bytes(), path.as_bytes())
        || (!pat.contains('*') && path.starts_with(&format!("{}/", pat.trim_end_matches('/'))))
}

fn include_patterns() -> Vec<String> {
    let toml = read(&crate_dir().join("Cargo.toml"));
    let body = table(&toml, "package").join("\n");
    let Some(at) = body.find("include") else {
        return vec![];
    };
    let rest = &body[at..];
    let Some(open) = rest.find('[') else {
        return vec![];
    };
    let close = rest[open..]
        .find(']')
        .map(|c| open + c)
        .unwrap_or(rest.len());
    rest[open + 1..close]
        .split(',')
        .map(|x| x.trim().trim_matches('"').to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

#[test]
fn include_ships_sources_readme_and_licences_not_the_goldens() {
    let pats = include_patterns();
    assert!(
        !pats.is_empty(),
        "simdlz/Cargo.toml [package] has no `include` list"
    );
    let ships = |path: &str| pats.iter().any(|p| glob(p, path));
    let readme = package_key("readme").unwrap_or_else(|| "README.md".into());
    let mut wrong = Vec::new();
    for must in [
        "src/lib.rs",
        "src/dec/mod.rs",
        "src/simd/neon.rs",
        "LICENSE",
        "LICENSE-THIRD-PARTY",
        readme.as_str(),
    ] {
        if !ships(must) {
            wrong.push(format!("{must} is not included"));
        }
    }
    for not in [
        "tests/golden/manifest.txt",
        "tests/golden/blocks.bin",
        "tests/golden/dicts/train64k.bin",
    ] {
        if ships(not) {
            wrong.push(format!("{not} is included"));
        }
    }
    assert!(
        wrong.is_empty(),
        "include = {pats:?}:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn licence_files_are_inside_the_crate() {
    for (f, word) in [("LICENSE", "MIT"), ("LICENSE-THIRD-PARTY", "BSD")] {
        let p = crate_dir().join(f);
        assert!(
            p.is_file(),
            "simdlz/{f} does not exist (it must ship with the crate)"
        );
        assert!(
            read(&p).contains(word),
            "simdlz/{f} does not mention {word}"
        );
    }
}

/// The notices for the code that simdlz derives from ZXC and zstd are in the crate, and the copy in
/// the root of the repository is the same.
#[test]
fn third_party_notices_are_complete() {
    let shipped = read(&crate_dir().join("LICENSE-THIRD-PARTY"));
    for line in [
        "Copyright (c) 2025 Bertrand Lebonnois and contributors.",
        "Copyright (c) Meta Platforms, Inc. and affiliates. All rights reserved.",
    ] {
        assert!(shipped.contains(line), "no notice with `{line}`");
    }
    assert_eq!(shipped, read(&crate_dir().join("../LICENSE-THIRD-PARTY")));
}

#[test]
fn docs_rs_builds_the_frame_feature() {
    let toml = read(&crate_dir().join("Cargo.toml"));
    let t: String = table(&toml, "package.metadata.docs.rs")
        .concat()
        .split_whitespace()
        .collect();
    assert!(
        t.contains("features=[\"frame\"]"),
        "simdlz/Cargo.toml: [package.metadata.docs.rs] must set features = [\"frame\"] (got `{t}`)"
    );
}

#[test]
fn glob_self_check() {
    assert!(glob("src/**", "src/dec/mod.rs"));
    assert!(glob("/src/**/*.rs", "src/lib.rs"));
    assert!(glob("src", "src/lib.rs"));
    assert!(glob("LICENSE", "LICENSE"));
    assert!(!glob("LICENSE", "LICENSE-THIRD-PARTY"));
    assert!(glob("LICENSE*", "LICENSE-THIRD-PARTY"));
    assert!(!glob("src/**", "tests/golden/manifest.txt"));
    assert!(glob("**/*", "tests/golden/manifest.txt"));
    assert!(!glob("*.md", "tests/golden/README.md"));
}
