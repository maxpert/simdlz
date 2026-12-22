//! `simdlz-gate`: the speed gates of DESIGN.md §4, paired against the frozen baseline crate (`orig/`)
//! in one binary, with C references (zxc-C, LZ4 + ZDICT).
//!
//! ```text
//! simdlz-gate check   untimed: byte identity of every encode entry with the baseline encoder (P6, P7),
//!                     replay dictionary and index identical to the baseline's (P8), every decode entry
//!                     decodes every block of every cell, zxc-C decodes our blocks; then every gate
//!                     loop runs once (no timing printed)
//! simdlz-gate counters  untimed diagnosis: as `gates`, but PASSES defaults to 5 and only the
//!                     medians of instructions and cycles per block of both sides are printed
//!                     (Mac: rusage of the process; Linux: perf_event_open of the thread)
//! simdlz-gate gates   timed: PASSES passes (default 31), the first dropped; per
//!                     pass and cell, each gate entry runs its two sides (baseline, crate) over every
//!                     block, the order alternating per pass; reports the median of the per-pass
//!                     ratios crate / baseline (time; <= 1.00 passes), the interquartile range, ns per
//!                     block and instructions per block of both sides
//! ```
//!
//! Environment: `SIMDLZ_DATA` (directory with `silesia/{dickens,xml,nci,osdb,samba}` and
//! `gh.jsonl`), `CORPORA` (default `dickens,xml,nci,osdb,samba,gh`), `DICTS` (default
//! `0,16384,65535`), `PASSES` (31), `GATES` (comma list of gate id prefixes, default all), `OUT`
//! (also write the result lines to this file), `ISA` (scalar, neon, sse4.2, avx2; default the
//! detected one: both sides run on it; the one-call `block::*` gates P5 and P7-block run only on
//! the detected ISA).
//!
//! Cells: per corpus the first 8 MiB, the first 4 MiB the training prefix, the
//! rest (a multiple of 16 KiB) cut into 4 KiB blocks. Dictionaries: the crate's trainer and replay
//! index (`train_encoder_dictionary` over the prefix as one sample) against the baseline's
//! `train2_lean(adopted)` + `DictIndex::build` (the same bytes, checked).

use crate::orig;

use std::hint::black_box;
use std::os::raw::{c_char, c_int, c_void};
use std::time::Instant;

use simdlz::__internal::{self, KernelSet};
use simdlz::{block, Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Isa, Level};
use zstd::zstd_safe::zstd_sys as zs;
use zxc_sys as z;

const PREFIX: usize = 4 << 20;
const TABLE: usize = 8 << 20;
const PAGE: usize = 4096;
const ZPAD: usize = orig::ZPAD;

fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.into())
}

// ------------------------------------------------------------------ instruction counters

#[cfg(target_os = "macos")]
mod ctr {
    use std::os::raw::c_int;
    extern "C" {
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buf: *mut u64) -> c_int;
        fn getpid() -> c_int;
    }
    pub struct Ctr;
    impl Ctr {
        pub fn new() -> Ctr {
            Ctr
        }
        /// Retired (instructions, cycles) of this process (rusage_info_v4 ri_instructions,
        /// ri_cycles).
        pub fn both(&self) -> Option<(u64, u64)> {
            let mut b = [0u64; 64];
            // SAFETY: RUSAGE_INFO_V4 (4) writes a struct rusage_info_v4 (< 64 u64 fields) into b.
            let r = unsafe { proc_pid_rusage(getpid(), 4, b.as_mut_ptr()) };
            (r == 0).then_some((b[31], b[32]))
        }
    }
}

#[cfg(target_os = "linux")]
mod ctr {
    use std::os::raw::{c_int, c_long, c_void};
    extern "C" {
        fn syscall(n: c_long, ...) -> c_long;
        fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
    }
    #[cfg(target_arch = "x86_64")]
    const NR_PERF_EVENT_OPEN: c_long = 298;
    #[cfg(target_arch = "aarch64")]
    const NR_PERF_EVENT_OPEN: c_long = 241;
    pub struct Ctr {
        fd: c_int,
        fc: c_int,
    }
    fn open(config: u64) -> c_int {
        let mut a = [0u64; 8]; // perf_event_attr, PERF_ATTR_SIZE_VER0 = 64 bytes
        a[0] = 64u64 << 32; // type HARDWARE (0), size 64
        a[1] = config;
        a[5] = (1 << 5) | (1 << 6); // exclude_kernel, exclude_hv
                                    // SAFETY: a is a valid 64-byte perf_event_attr; pid 0 = this thread, cpu -1 = any.
        (unsafe {
            syscall(
                NR_PERF_EVENT_OPEN,
                a.as_ptr(),
                0 as c_int,
                -1 as c_int,
                -1 as c_int,
                0 as c_long,
            )
        }) as c_int
    }
    fn rd(fd: c_int) -> Option<u64> {
        if fd < 0 {
            return None;
        }
        let mut v = 0u64;
        // SAFETY: reads one u64 counter value from a perf fd into v.
        let r = unsafe { read(fd, &mut v as *mut u64 as *mut c_void, 8) };
        (r == 8).then_some(v)
    }
    impl Ctr {
        /// User-space retired instructions and cycles of this thread (perf_event_open), if
        /// allowed.
        pub fn new() -> Ctr {
            Ctr {
                fd: open(1), // PERF_COUNT_HW_INSTRUCTIONS
                fc: open(0), // PERF_COUNT_HW_CPU_CYCLES
            }
        }
        /// (instructions, cycles).
        pub fn both(&self) -> Option<(u64, u64)> {
            Some((rd(self.fd)?, rd(self.fc)?))
        }
    }
}

// ------------------------------------------------------------------ C references

struct ZxcC {
    c: *mut z::zxc_cctx,
    d: *mut z::zxc_dctx,
    _dict: Vec<u8>,
}
impl ZxcC {
    fn new(level: i32, dict: &[u8]) -> Self {
        // SAFETY: FFI into zxc-C with valid pointers; the dictionary copy outlives the contexts.
        unsafe {
            let c = z::zxc_create_cctx();
            let d = z::zxc_create_dctx();
            assert_eq!(z::zxc_cctx_set_param(c, z::ZXC_C_LEVEL, level as i64), 0);
            assert_eq!(z::zxc_cctx_set_param(c, z::ZXC_C_CHECKSUM, 0), 0);
            assert_eq!(z::zxc_dctx_set_param(d, z::ZXC_D_CHECKSUM, 0), 0);
            let own = dict.to_vec();
            if !own.is_empty() {
                assert_eq!(
                    z::zxc_cctx_set_dict(c, own.as_ptr() as _, own.len(), std::ptr::null()),
                    0
                );
                assert_eq!(
                    z::zxc_dctx_set_dict(d, own.as_ptr() as _, own.len(), std::ptr::null()),
                    0
                );
            }
            ZxcC { c, d, _dict: own }
        }
    }
    fn dec(&mut self, src: &[u8], n: usize, out: &mut [u8]) -> bool {
        // SAFETY: capacity passed is min(bound, out.len()) >= n.
        unsafe {
            let cap = z::zxc_decompress_block_bound(n).min(out.len());
            z::zxc_decompress_block(
                self.d,
                src.as_ptr() as _,
                src.len(),
                out.as_mut_ptr() as _,
                cap,
            ) == n as i64
        }
    }
}
impl Drop for ZxcC {
    fn drop(&mut self) {
        // SAFETY: created in new().
        unsafe {
            z::zxc_free_cctx(self.c);
            z::zxc_free_dctx(self.d);
        }
    }
}

extern "C" {
    fn LZ4_createStream() -> *mut c_void;
    fn LZ4_freeStream(s: *mut c_void) -> c_int;
    fn LZ4_loadDict(s: *mut c_void, d: *const c_char, n: c_int) -> c_int;
    fn LZ4_resetStream_fast(s: *mut c_void);
    fn LZ4_attach_dictionary(w: *mut c_void, d: *const c_void);
    fn LZ4_compress_fast_continue(
        s: *mut c_void,
        src: *const c_char,
        dst: *mut c_char,
        n: c_int,
        cap: c_int,
        acc: c_int,
    ) -> c_int;
}

/// LZ4 level 1 with a dictionary (the matrix's `lz4_d` encode).
struct Lz4Dict {
    w: *mut c_void,
    d: *mut c_void,
    _dict: Vec<u8>,
}
impl Lz4Dict {
    fn new(dict: &[u8]) -> Self {
        // SAFETY: streams created by liblz4; the dictionary buffer is owned and outlives them.
        unsafe {
            let dict = dict.to_vec();
            let w = LZ4_createStream();
            let d = LZ4_createStream();
            LZ4_loadDict(d, dict.as_ptr() as _, dict.len() as c_int);
            Lz4Dict { w, d, _dict: dict }
        }
    }
    fn enc(&mut self, src: &[u8], buf: &mut [u8]) -> usize {
        // SAFETY: buf >= the LZ4 bound of a 4 KiB block; streams valid.
        let r = unsafe {
            LZ4_resetStream_fast(self.w);
            LZ4_attach_dictionary(self.w, self.d);
            LZ4_compress_fast_continue(
                self.w,
                src.as_ptr() as _,
                buf.as_mut_ptr() as _,
                src.len() as c_int,
                buf.len() as c_int,
                1,
            )
        };
        assert!(r > 0);
        r as usize
    }
}
impl Drop for Lz4Dict {
    fn drop(&mut self) {
        // SAFETY: created in new().
        unsafe {
            LZ4_freeStream(self.w);
            LZ4_freeStream(self.d);
        }
    }
}

/// ZDICT content (header stripped, last <= `size` bytes) of the prefix in 4 KiB samples.
fn zdict(prefix: &[u8], size: usize) -> Vec<u8> {
    let samples: Vec<&[u8]> = prefix.chunks(PAGE).collect();
    let zd = zstd::dict::from_samples(&samples, size.max(1024)).unwrap();
    // SAFETY: zd is a valid zstd dictionary buffer.
    let h = unsafe { zs::ZDICT_getDictHeaderSize(zd.as_ptr() as _, zd.len()) };
    let c = zd[h..].to_vec();
    c[c.len().saturating_sub(size.min(65_535))..].to_vec()
}

// ------------------------------------------------------------------ cells

struct Cell {
    name: String,
    ds: usize,
    prefix: Vec<u8>,
    test: Vec<u8>,
    /// Our blocks (identical to the baseline's), arena + (offset, len).
    arena: Vec<u8>,
    offs: Vec<(usize, usize)>,
    own: Vec<u8>,
    oix: orig::DictIndex,
    ozd: orig::ZDict,
    ed: Option<EncoderDict>,
    lz4: Lz4Dict,
    zxc: ZxcC,
}

impl Cell {
    fn pages(&self) -> std::slice::Chunks<'_, u8> {
        self.test.chunks(PAGE)
    }
    fn blocks(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.offs.iter().map(|&(o, l)| &self.arena[o..o + l])
    }
    fn ed(&self) -> Option<&EncoderDict> {
        self.ed.as_ref()
    }
}

fn load(dir: &str, name: &str) -> (Vec<u8>, Vec<u8>) {
    let path = if name == "gh" {
        format!("{dir}/gh.jsonl")
    } else {
        format!("{dir}/silesia/{name}")
    };
    let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let table = &data[..TABLE.min(data.len() / PAGE * PAGE)];
    let prefix = table[..PREFIX].to_vec();
    let suf = &table[PREFIX..];
    (prefix, suf[..suf.len() / 16384 * 16384].to_vec())
}

fn orig_train(prefix: &[u8], ds: usize) -> Vec<u8> {
    if ds == 0 {
        return Vec::new();
    }
    let mut c = orig::dict::adopted();
    c.size = ds;
    orig::dict::train2_lean(prefix, &c)
}

fn okern() -> &'static orig::Kernels {
    orig::Kernels::for_level(olevel()).unwrap()
}

/// The ISA under test: `ISA` (scalar, neon, sse4.2, avx2: the crate's names) or the detected one. Both sides run on
/// it: the crate through `__internal`, the baseline through `with_level`.
fn isa() -> Isa {
    match std::env::var("ISA").ok().as_deref() {
        None | Some("") => Isa::detect(),
        Some(n) => [Isa::Scalar, Isa::Neon, Isa::Sse42, Isa::Avx2]
            .into_iter()
            .find(|i| i.name() == n)
            .filter(|i| i.is_available())
            .unwrap_or_else(|| panic!("ISA={n}: unknown or not available")),
    }
}

fn olevel() -> orig::SimdLevel {
    match isa() {
        Isa::Scalar => orig::SimdLevel::Scalar,
        Isa::Neon => orig::SimdLevel::Neon,
        Isa::Sse42 => orig::SimdLevel::Sse42,
        Isa::Avx2 => orig::SimdLevel::Avx2,
        i => panic!("ISA {}: no baseline level", i.name()),
    }
}

/// Whether `ISA` is the detected one (the one-call `block::*` entries use the detected ISA only).
fn native() -> bool {
    isa() == Isa::detect()
}

fn ks() -> KernelSet {
    KernelSet::Isa(isa())
}
fn compressor() -> Compressor {
    __internal::compressor(ks()).unwrap()
}
fn decompressor() -> Decompressor {
    __internal::decompressor(ks()).unwrap()
}
fn dict_decompressor(d: &Dict) -> DictDecompressor {
    __internal::dict_decompressor(d, ks()).unwrap()
}
fn train(prefix: &[u8], ds: usize) -> EncoderDict {
    __internal::train_encoder_dictionary(&[prefix], ds, Level::Default, ks()).unwrap()
}
fn odecoder() -> orig::Decoder {
    orig::Decoder::with_level(olevel()).unwrap()
}
fn oencoder() -> orig::Encoder {
    orig::Encoder::with_level(olevel(), PAGE).unwrap()
}

fn cells(dir: &str, fail: &mut Vec<String>) -> Vec<Cell> {
    let mut v = Vec::new();
    let dss: Vec<usize> = env("DICTS", "0,16384,65535")
        .split(',')
        .map(|x| x.parse().unwrap())
        .collect();
    for name in env("CORPORA", "dickens,xml,nci,osdb,samba,gh").split(',') {
        let (prefix, test) = load(dir, name);
        for &ds in &dss {
            let own = orig_train(&prefix, ds);
            let oix = orig::DictIndex::build(okern(), &own, &prefix);
            let ed = (ds > 0).then(|| train(&prefix, ds));
            // P8: the replay path gives the baseline's dictionary bytes and index.
            if let Some(e) = &ed {
                if e.as_bytes() != &own[..] {
                    fail.push(format!(
                        "P8 {name}/d{ds}: trained dictionary bytes differ from the baseline's"
                    ));
                }
                let blob = e.to_bytes();
                let at = 12 + own.len();
                let tab: Vec<u32> = blob[at..at + 4 * (1 << 14)]
                    .chunks(4)
                    .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                if tab != oix.table() {
                    fail.push(format!(
                        "P8 {name}/d{ds}: replay index differs from the baseline's"
                    ));
                }
            }
            let ozd = orig::ZDict::new(&own);
            let lz4 = Lz4Dict::new(&if ds == 0 {
                Vec::new()
            } else {
                zdict(&prefix, ds)
            });
            let zxc = ZxcC::new(3, &own);
            let mut c = Cell {
                name: name.into(),
                ds,
                prefix: prefix.clone(),
                test: test.clone(),
                arena: Vec::new(),
                offs: Vec::new(),
                own,
                oix,
                ozd,
                ed,
                lz4,
                zxc,
            };
            // Blocks: the baseline encoder's; and P6/P7 byte identity of every encode entry.
            let mut oe = oencoder();
            let mut ob = Vec::new();
            let mut cc = compressor();
            let mut dst = vec![0u8; simdlz::max_compressed_len(PAGE)];
            let mut app = Vec::new();
            let (mut arena, mut offs) = (Vec::new(), Vec::new());
            let mut bad = 0;
            for p in c.pages() {
                oe.encode(p, &c.oix, &mut ob);
                let n = cc.compress_block_into(p, c.ed(), &mut dst).unwrap();
                app.clear();
                cc.compress_block_append(p, c.ed(), &mut app).unwrap();
                let mut small = vec![0u8; ob.len()];
                let ns = cc.compress_block_into(p, c.ed(), &mut small).unwrap();
                let mut ok = dst[..n] == ob[..] && app == ob && small[..ns] == ob[..];
                if ds == 0 {
                    ok &= block::compress(p).unwrap() == ob;
                    let m = block::compress_into(p, &mut dst).unwrap();
                    ok &= dst[..m] == ob[..];
                }
                bad += !ok as usize;
                offs.push((arena.len(), ob.len()));
                arena.extend_from_slice(&ob);
            }
            if bad > 0 {
                fail.push(format!(
                    "P6/P7 {name}/d{ds}: {bad} blocks differ from the baseline encoder's"
                ));
            }
            c.arena = arena;
            c.offs = offs;
            let comp: usize = c.offs.iter().map(|x| x.1).sum();
            println!(
                "cell {name}/d{ds}: {} blocks, ratio {:.4} (freq3 index: {:.4})",
                c.offs.len(),
                comp as f64 / c.test.len() as f64,
                freq3_ratio(&c)
            );
            check_decode(&mut c, fail);
            v.push(c);
        }
    }
    v
}

/// Ratio of the cell with the freq3 index of the same dictionary (P8's fallback).
fn freq3_ratio(c: &Cell) -> f64 {
    if c.ds == 0 {
        return 0.0;
    }
    let f = EncoderDict::new(&c.own).unwrap();
    let mut cc = compressor();
    let mut v = Vec::new();
    for p in c.pages() {
        cc.compress_block_append(p, Some(&f), &mut v).unwrap();
    }
    v.len() as f64 / c.test.len() as f64
}

/// Every decode entry decodes every block of the cell (and zxc-C does).
fn check_decode(c: &mut Cell, fail: &mut Vec<String>) {
    let d = Dict::new(&c.own).unwrap();
    let mut dd = dict_decompressor(&d);
    let mut dec = decompressor();
    let mut od = odecoder();
    let mut out = vec![0u8; PAGE + room()];
    let mut bad = [0usize; 11];
    let blocks: Vec<Vec<u8>> = c.blocks().map(|b| b.to_vec()).collect();
    let pages: Vec<Vec<u8>> = c.pages().map(|p| p.to_vec()).collect();
    for (b, p) in blocks.iter().zip(&pages) {
        let n = p.len();
        bad[0] += !(od.decode_into(b, &c.ozd, &mut out, n) == Ok(n) && out[..n] == p[..]) as usize;
        bad[1] +=
            !(dd.decompress_block_into(b, n, &mut out[..n]).is_ok() && out[..n] == p[..]) as usize;
        bad[2] += (dd.decompress_block_ref(b, n).ok() != Some(&p[..])) as usize;
        bad[3] += !(c.zxc.dec(b, n, &mut out) && out[..n] == p[..]) as usize;
        bad[8] += !(dd.decompress_block_into(b, n, &mut out[..dbl(n)]) == Ok(n)
            && out[..n] == p[..]) as usize;
        if c.ds == 0 {
            bad[9] += !(dec.decompress_block_into(b, n, &mut out[..dbl(n)]) == Ok(n)
                && out[..n] == p[..]) as usize;
            bad[10] += !(block::decompress_into(b, n, &mut out[..dbl(n)]) == Ok(n)
                && out[..n] == p[..]) as usize;
            bad[4] += !(dec.decompress_block_into(b, n, &mut out[..n]).is_ok() && out[..n] == p[..])
                as usize;
            let mut v = Vec::new();
            bad[5] += !(dec.decompress_block_append(b, n, &mut v).is_ok() && v == *p) as usize;
            bad[6] += (block::decompress(b, n).ok().as_ref() != Some(p)) as usize;
            bad[7] += !(block::decompress_into(b, n, &mut out[..n]).is_ok() && out[..n] == p[..])
                as usize;
        }
    }
    let names = [
        "baseline decode_into",
        "DictDecompressor::into",
        "DictDecompressor::ref",
        "zxc-C",
        "Decompressor::into",
        "Decompressor::append",
        "block::decompress",
        "block::decompress_into",
        "DictDecompressor::into (padded dst)",
        "Decompressor::into (padded dst)",
        "block::decompress_into (padded dst)",
    ];
    for (k, &b) in bad.iter().enumerate() {
        if b > 0 {
            fail.push(format!(
                "decode {}/d{}: {} wrong on {b} blocks",
                c.name, c.ds, names[k]
            ));
        }
    }
}

// ------------------------------------------------------------------ gate entries

#[derive(Clone, Copy, Debug, PartialEq)]
enum G {
    /// DictDecompressor::decompress_block_into vs baseline decode_into (dictionary cells); hot, fresh.
    P1Hot,
    P1Fresh,
    /// decompress_block_ref vs baseline decode_ref.
    P2,
    /// Decompressor::decompress_block_append vs baseline decode_into at d0; hot (cleared Vec), fresh.
    P3Hot,
    P3Fresh,
    /// Decompressor::decompress_block_into with a decompressed_buffer_len dst (the padded fast
    /// path) vs baseline decode_into at d0 (its padded buffer); hot, fresh.
    P4Hot,
    P4Fresh,
    /// The same with an exact (raw_len) dst, hot: the safe exact path. Not a baseline parity gate
    /// (the baseline has no exact entry); compared with its own earlier numbers.
    P4Exact,
    /// block::decompress, block::decompress_into (decompressed_buffer_len dst) vs baseline
    /// decode_into at d0 (hot).
    P5Vec,
    P5Into,
    /// compress_block_into (compressed_buffer_len dst) and compress_block_append vs baseline encode.
    P6Into,
    P6Append,
    /// The same at d0, and block::compress, block::compress_into.
    P7Into,
    P7Append,
    P7Block,
    P7BlockInto,
    /// train_encoder_dictionary vs baseline train2_lean + DictIndex::build.
    P8,
}

impl G {
    const ALL: [G; 17] = [
        G::P1Hot,
        G::P1Fresh,
        G::P2,
        G::P3Hot,
        G::P3Fresh,
        G::P4Hot,
        G::P4Fresh,
        G::P4Exact,
        G::P5Vec,
        G::P5Into,
        G::P6Into,
        G::P6Append,
        G::P7Into,
        G::P7Append,
        G::P7Block,
        G::P7BlockInto,
        G::P8,
    ];
    fn id(self) -> &'static str {
        match self {
            G::P1Hot => "P1-into-hot",
            G::P1Fresh => "P1-into-fresh",
            G::P2 => "P2-ref",
            G::P3Hot => "P3-append-hot",
            G::P3Fresh => "P3-append-fresh",
            G::P4Hot => "P4-into-hot",
            G::P4Fresh => "P4-into-fresh",
            G::P4Exact => "P4-exact",
            G::P5Vec => "P5-block-decompress",
            G::P5Into => "P5-block-decompress_into",
            G::P6Into => "P6-compress_into",
            G::P6Append => "P6-compress_append",
            G::P7Into => "P7-compress_into",
            G::P7Append => "P7-compress_append",
            G::P7Block => "P7-block-compress",
            G::P7BlockInto => "P7-block-compress_into",
            G::P8 => "P8-train_encoder_dictionary",
        }
    }
    fn applies(self, ds: usize) -> bool {
        match self {
            G::P1Hot | G::P1Fresh | G::P2 | G::P6Into | G::P6Append | G::P8 => ds > 0,
            // The one-call entries run on the detected ISA only.
            G::P5Vec | G::P5Into | G::P7Block | G::P7BlockInto => ds == 0 && native(),
            _ => ds == 0,
        }
    }
}

/// Per-cell contexts, reused across passes (as a long-lived caller would).
struct Ctx {
    od: orig::Decoder,
    oe: orig::Encoder,
    ob: Vec<u8>,
    dd: DictDecompressor,
    dec: Decompressor,
    cc: Compressor,
    hot: Vec<u8>,
    fresh: Vec<u8>,
    vec: Vec<u8>,
    dst: Vec<u8>,
}

impl Ctx {
    fn new(c: &Cell) -> Ctx {
        let mut dd = dict_decompressor(&Dict::new(&c.own).unwrap());
        dd.reserve(PAGE).unwrap();
        let mut dec = decompressor();
        dec.reserve(PAGE).unwrap();
        let mut cc = compressor();
        cc.reserve(PAGE).unwrap();
        Ctx {
            od: odecoder(),
            oe: oencoder(),
            ob: Vec::with_capacity(PAGE + 128),
            dd,
            dec,
            cc,
            hot: vec![0x5A; PAGE + room()],
            fresh: vec![0x5A; c.test.len() + room() + 64],
            vec: Vec::with_capacity(c.test.len() + ZPAD + 64),
            dst: vec![0; simdlz::compressed_buffer_len(PAGE)],
        }
    }
}

/// Room past a block in the decode buffers: the baseline's pad, and the crate's
/// `decompressed_buffer_len` room.
fn room() -> usize {
    ZPAD.max(simdlz::decompressed_buffer_len(PAGE) - PAGE)
}

/// The crate's padded `dst` length for a block of `n` bytes.
fn dbl(n: usize) -> usize {
    simdlz::decompressed_buffer_len(n)
}

/// One side of one gate entry over every block of the cell; returns the number of failures.
fn side(g: G, crate_side: bool, c: &Cell, x: &mut Ctx) -> usize {
    let mut bad = 0usize;
    let ozd = &c.ozd;
    match (g, crate_side) {
        // The one-call entries build a context per call; so does their baseline
        // side: a fresh decoder, and for block::decompress a fresh output buffer.
        (G::P5Vec, false) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                let mut od = odecoder();
                let mut v = vec![0u8; p.len() + ZPAD];
                bad += (od.decode_into(b, ozd, &mut v, p.len()) != Ok(p.len())) as usize;
                black_box(v.as_ptr());
            }
        }
        (G::P5Into, false) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                let mut od = odecoder();
                bad += (od.decode_into(b, ozd, &mut x.hot, p.len()) != Ok(p.len())) as usize;
            }
        }
        (G::P7Block, false) => {
            for p in c.pages() {
                let mut oe = oencoder();
                let mut ob = Vec::new();
                oe.encode(p, &c.oix, &mut ob);
                black_box(ob.as_ptr());
            }
        }
        (G::P7BlockInto, false) => {
            for p in c.pages() {
                let mut oe = oencoder();
                oe.encode(p, &c.oix, &mut x.ob);
                black_box(x.ob.as_ptr());
            }
        }
        (G::P1Hot | G::P3Hot | G::P4Hot | G::P4Exact, false) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad += (x.od.decode_into(b, ozd, &mut x.hot, p.len()) != Ok(p.len())) as usize;
            }
        }
        (G::P1Fresh | G::P3Fresh | G::P4Fresh, false) => {
            for (i, (b, p)) in c.blocks().zip(c.pages()).enumerate() {
                let o = &mut x.fresh[i * PAGE..i * PAGE + p.len() + ZPAD];
                bad += (x.od.decode_into(b, ozd, o, p.len()) != Ok(p.len())) as usize;
            }
        }
        (G::P1Hot, true) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad +=
                    x.dd.decompress_block_into(b, p.len(), &mut x.hot[..p.len()])
                        .is_err() as usize;
            }
        }
        (G::P1Fresh, true) => {
            for (i, (b, p)) in c.blocks().zip(c.pages()).enumerate() {
                bad += x
                    .dd
                    .decompress_block_into(b, p.len(), &mut x.fresh[i * PAGE..i * PAGE + p.len()])
                    .is_err() as usize;
            }
        }
        (G::P2, false) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad +=
                    x.od.decode_ref(b, ozd, p.len())
                        .map(|s| black_box(s.as_ptr()))
                        .is_err() as usize;
            }
        }
        (G::P2, true) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad +=
                    x.dd.decompress_block_ref(b, p.len())
                        .map(|s| black_box(s.as_ptr()))
                        .is_err() as usize;
            }
        }
        (G::P3Hot, true) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                x.vec.clear();
                bad += x
                    .dec
                    .decompress_block_append(b, p.len(), &mut x.vec)
                    .is_err() as usize;
            }
        }
        (G::P3Fresh, true) => {
            x.vec.clear();
            for (b, p) in c.blocks().zip(c.pages()) {
                bad += x
                    .dec
                    .decompress_block_append(b, p.len(), &mut x.vec)
                    .is_err() as usize;
            }
        }
        (G::P4Hot, true) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad += x
                    .dec
                    .decompress_block_into(b, p.len(), &mut x.hot[..dbl(p.len())])
                    .is_err() as usize;
            }
        }
        (G::P4Fresh, true) => {
            for (i, (b, p)) in c.blocks().zip(c.pages()).enumerate() {
                bad += x
                    .dec
                    .decompress_block_into(
                        b,
                        p.len(),
                        &mut x.fresh[i * PAGE..i * PAGE + dbl(p.len())],
                    )
                    .is_err() as usize;
            }
        }
        (G::P4Exact, true) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad += x
                    .dec
                    .decompress_block_into(b, p.len(), &mut x.hot[..p.len()])
                    .is_err() as usize;
            }
        }
        (G::P5Vec, true) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad += block::decompress(b, p.len())
                    .map(|v| black_box(v.len()))
                    .is_err() as usize;
            }
        }
        (G::P5Into, true) => {
            for (b, p) in c.blocks().zip(c.pages()) {
                bad += block::decompress_into(b, p.len(), &mut x.hot[..dbl(p.len())]).is_err()
                    as usize;
            }
        }
        (G::P6Into | G::P6Append | G::P7Into | G::P7Append, false) => {
            for p in c.pages() {
                x.oe.encode(p, &c.oix, &mut x.ob);
                black_box(x.ob.as_ptr());
            }
        }
        (G::P6Into | G::P7Into, true) => {
            for p in c.pages() {
                bad += x.cc.compress_block_into(p, c.ed(), &mut x.dst).is_err() as usize;
            }
        }
        (G::P6Append | G::P7Append, true) => {
            for p in c.pages() {
                x.vec.clear();
                bad += x.cc.compress_block_append(p, c.ed(), &mut x.vec).is_err() as usize;
            }
        }
        (G::P7Block, true) => {
            for p in c.pages() {
                bad += block::compress(p).map(|v| black_box(v.len())).is_err() as usize;
            }
        }
        (G::P7BlockInto, true) => {
            for p in c.pages() {
                bad += block::compress_into(p, &mut x.dst).is_err() as usize;
            }
        }
        (G::P8, false) => {
            let own = orig_train(&c.prefix, c.ds);
            let ix = orig::DictIndex::build(okern(), &own, &c.prefix);
            black_box(ix.table().as_ptr());
        }
        (G::P8, true) => {
            let e = train(&c.prefix, c.ds);
            black_box(e.as_bytes().as_ptr());
        }
    }
    bad
}

/// Reference timings (not gates), ns per block: zxc-C decoding our blocks, LZ4 + ZDICT encoding.
fn reference(g: G, c: &mut Cell, x: &mut Ctx) -> Option<f64> {
    let t = Instant::now();
    match g {
        G::P1Hot | G::P4Hot => {
            for (&(o, l), p) in c.offs.iter().zip(c.test.chunks(PAGE)) {
                black_box(c.zxc.dec(&c.arena[o..o + l], p.len(), &mut x.hot));
            }
        }
        G::P6Into | G::P7Into => {
            let mut buf = vec![0u8; 2 * PAGE];
            for p in c.test.chunks(PAGE) {
                black_box(c.lz4.enc(p, &mut buf));
            }
        }
        _ => return None,
    }
    Some(t.elapsed().as_nanos() as f64 / c.offs.len().max(1) as f64)
}

// ------------------------------------------------------------------ main

fn quantile(v: &mut [f64], q: f64) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let i = ((v.len() - 1) as f64 * q).round() as usize;
    v[i]
}

#[derive(Default)]
struct Acc {
    ratio: Vec<f64>,
    ns: [Vec<f64>; 2],
    ins: [Vec<f64>; 2],
    cyc: [Vec<f64>; 2],
    refr: Vec<f64>,
}

pub(crate) fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    let (timed, counters) = match cmd.as_str() {
        "check" => (false, false),
        "counters" => (false, true),
        "gates" => (true, false),
        _ => {
            eprintln!("usage: simdlz-gate check|counters|gates (env SIMDLZ_DATA, CORPORA, DICTS, PASSES, GATES, OUT)");
            std::process::exit(2);
        }
    };
    let dir = env("SIMDLZ_DATA", "data");
    println!(
        "simdlz-gate {cmd}: crate isa {}, baseline level {}",
        isa().name(),
        olevel()
    );
    let mut fail = Vec::new();
    let t0 = Instant::now();
    let mut cs = cells(&dir, &mut fail);
    println!("setup and checks {:.1} s", t0.elapsed().as_secs_f64());
    let sel = env("GATES", "");
    let gates: Vec<G> = G::ALL
        .into_iter()
        .filter(|g| sel.is_empty() || sel.split(',').any(|s| g.id().starts_with(s)))
        .collect();
    let mut ctxs: Vec<Ctx> = cs.iter().map(Ctx::new).collect();
    let passes: usize = if timed {
        env("PASSES", "31").parse().unwrap()
    } else if counters {
        env("PASSES", "5").parse().unwrap()
    } else {
        1
    };
    let ctr = ctr::Ctr::new();
    let mut acc: Vec<Vec<Acc>> = cs
        .iter()
        .map(|_| gates.iter().map(|_| Acc::default()).collect())
        .collect();
    let t1 = Instant::now();
    for pass in 0..passes {
        for (ci, c) in cs.iter_mut().enumerate() {
            let x = &mut ctxs[ci];
            for (gi, &g) in gates.iter().enumerate() {
                if !g.applies(c.ds) {
                    continue;
                }
                let per = if g == G::P8 {
                    1.0
                } else {
                    c.offs.len().max(1) as f64
                };
                let mut ns = [0f64; 2];
                let mut ins = [f64::NAN; 2];
                let mut cyc = [f64::NAN; 2];
                let order = if (pass + gi + ci) % 2 == 0 {
                    [false, true]
                } else {
                    [true, false]
                };
                for s in order {
                    let i0 = ctr.both();
                    let t = Instant::now();
                    let bad = side(g, s, c, x);
                    let e = t.elapsed().as_nanos() as f64;
                    let i1 = ctr.both();
                    if bad > 0 {
                        fail.push(format!(
                            "{} {}/d{} {} side: {bad} failures",
                            g.id(),
                            c.name,
                            c.ds,
                            if s { "crate" } else { "baseline" }
                        ));
                    }
                    ns[s as usize] = e / per;
                    if let (Some(a), Some(b)) = (i0, i1) {
                        ins[s as usize] = b.0.saturating_sub(a.0) as f64 / per;
                        cyc[s as usize] = b.1.saturating_sub(a.1) as f64 / per;
                    }
                }
                let r = reference(g, c, x);
                if pass > 0 || passes == 1 {
                    let a = &mut acc[ci][gi];
                    a.ratio.push(ns[1] / ns[0]);
                    for k in 0..2 {
                        a.ns[k].push(ns[k]);
                        a.ins[k].push(ins[k]);
                        a.cyc[k].push(cyc[k]);
                    }
                    if let Some(r) = r {
                        a.refr.push(ns[1] / r);
                    }
                }
            }
        }
    }
    println!(
        "gate loops {:.1} s ({passes} passes)",
        t1.elapsed().as_secs_f64()
    );
    // The report is built in both modes (check exercises it); only gates prints it.
    let mut lines = Vec::new();
    {
        lines.push(format!(
            "# simdlz-gate gates: {passes} passes (first dropped), crate {} vs baseline {}; ratio = crate time / baseline time (<= 1.00 passes); ref = crate time / C reference (zxc-C decode for P1/P4 hot, LZ4+ZDICT encode for P6/P7 into)",
            isa().name(),
            olevel()
        ));
        lines.push("gate cell median q1 q3 ns_crate ns_base instr_crate instr_base ref".into());
        for (gi, &g) in gates.iter().enumerate() {
            let mut worst = 0f64;
            for (ci, c) in cs.iter().enumerate() {
                let a = &mut acc[ci][gi];
                if a.ratio.is_empty() {
                    continue;
                }
                let med = quantile(&mut a.ratio, 0.5);
                let (q1, q3) = (quantile(&mut a.ratio, 0.25), quantile(&mut a.ratio, 0.75));
                let nsc = quantile(&mut a.ns[1], 0.5);
                let nsp = quantile(&mut a.ns[0], 0.5);
                let ic = quantile(&mut a.ins[1], 0.5);
                let ip = quantile(&mut a.ins[0], 0.5);
                let rf = if a.refr.is_empty() {
                    String::from("-")
                } else {
                    format!("{:.3}", quantile(&mut a.refr, 0.5))
                };
                worst = worst.max(med);
                let flag = if g == G::P4Exact {
                    " (no baseline bar: compare with the crate's earlier numbers)"
                } else if med <= 1.0 {
                    ""
                } else if q1 <= 1.0 {
                    " STRADDLES (icount decides)"
                } else {
                    " FAIL"
                };
                lines.push(format!("{} {}/d{} {med:.3} {q1:.3} {q3:.3} {nsc:.0} {nsp:.0} {ic:.0} {ip:.0} {rf}{flag}", g.id(), c.name, c.ds));
            }
            lines.push(format!("{} worst-cell-median {worst:.3}", g.id()));
        }
    }
    if counters && std::env::var_os("BLOCK_STATS").is_some() {
        // Block mix per cell: raw, sequence, RLE-literal and 1-byte-offset blocks, mean n_seq.
        for c in &cs {
            let (mut raw, mut seq, mut rle, mut o8, mut ns) =
                (0usize, 0usize, 0usize, 0usize, 0usize);
            for b in c.blocks() {
                if b[0] == 0 {
                    raw += 1;
                    continue;
                }
                seq += 1;
                let p = &b[8..];
                ns += u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as usize;
                rle += (p[8] == 1) as usize;
                o8 += (p[11] == 1) as usize;
            }
            println!(
                "# stats {}/d{} raw {raw} seq {seq} rle {rle} off8 {o8} mean_nseq {:.1}",
                c.name,
                c.ds,
                ns as f64 / seq.max(1) as f64
            );
        }
    }
    if counters {
        println!(
            "# simdlz-gate counters: {passes} passes (first dropped), crate {} vs baseline {}; medians per block (P8: per call); ratio = crate / baseline",
            isa().name(),
            olevel()
        );
        println!(
            "gate cell instr_crate instr_base instr_ratio cyc_crate cyc_base cyc_ratio cyc_q1 cyc_q3"
        );
        for (gi, &g) in gates.iter().enumerate() {
            let (mut wi, mut wc) = (0f64, 0f64);
            let (mut gi_ln, mut gc_ln, mut k) = (0f64, 0f64, 0usize);
            for (ci, c) in cs.iter().enumerate() {
                let a = &mut acc[ci][gi];
                if a.ratio.is_empty() {
                    continue;
                }
                let ic = quantile(&mut a.ins[1], 0.5);
                let ip = quantile(&mut a.ins[0], 0.5);
                // Interquartile range of the per-pass cycle ratios (before the sorts below).
                let mut pr: Vec<f64> = a.cyc[1].iter().zip(&a.cyc[0]).map(|(c, p)| c / p).collect();
                let (rq1, rq3) = (quantile(&mut pr, 0.25), quantile(&mut pr, 0.75));
                let cc = quantile(&mut a.cyc[1], 0.5);
                let cp = quantile(&mut a.cyc[0], 0.5);
                wi = wi.max(ic / ip);
                wc = wc.max(cc / cp);
                gi_ln += (ic / ip).ln();
                gc_ln += (cc / cp).ln();
                k += 1;
                println!(
                    "{} {}/d{} {ic:.0} {ip:.0} {:.3} {cc:.0} {cp:.0} {:.3} {rq1:.3} {rq3:.3}",
                    g.id(),
                    c.name,
                    c.ds,
                    ic / ip,
                    cc / cp
                );
            }
            let kf = k.max(1) as f64;
            println!(
                "{} worst instr_ratio {wi:.3} cyc_ratio {wc:.3} geomean instr_ratio {:.3} cyc_ratio {:.3}",
                g.id(),
                (gi_ln / kf).exp(),
                (gc_ln / kf).exp()
            );
        }
    }
    if timed {
        for l in &lines {
            println!("{l}");
        }
    } else {
        println!(
            "report built: {} lines (printed by gates only)",
            lines.len()
        );
    }
    if let (true, Ok(p)) = (timed, std::env::var("OUT")) {
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
    }
    if fail.is_empty() {
        println!("CHECKS OK: encoder bytes identical to the baseline (P6, P7), replay dictionary and index identical (P8), every decode entry correct, zxc-C decodes every block");
    } else {
        for f in &fail {
            println!("CHECK FAILED: {f}");
        }
        std::process::exit(1);
    }
}
