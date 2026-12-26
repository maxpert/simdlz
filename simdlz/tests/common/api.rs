//! Helpers over the public simdlz API: every decode entry with the G3 checks (canaries,
//! untouched `append` prefix, exact `ref` length), the sentinel harness (no decode result may
//! depend on bytes outside `src`), every encode entry, seeds, mutants.
//!
//! Buffer-size API: every slice decode entry (`decompress_block_into` on every context,
//! `block::decompress_into`) runs with the three `dst` capacities of [`DstSize`] (exact,
//! one byte short of [`simdlz::decompressed_buffer_len`], and that length), between canaries.

use std::ops::Range;

use simdlz::{
    Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Isa,
    MultiDictDecompressor,
};

use super::format::{model_decode, parse, split_parts, Block, MErr, NARROW_MAX, PART};
use super::inputs::Rng;

pub const ALL_ISAS: [Isa; 4] = [Isa::Scalar, Isa::Neon, Isa::Sse42, Isa::Avx2];

/// Every ISA this CPU runs, scalar first.
pub fn isas() -> Vec<Isa> {
    ALL_ISAS.into_iter().filter(|i| i.is_available()).collect()
}

/// `SIMDLZ_SEED=<n>` replays one seed; otherwise seeds `0..SIMDLZ_SEEDS` (default `default`).
pub fn seeds(default: u64) -> Vec<u64> {
    if let Some(s) = std::env::var("SIMDLZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return vec![s];
    }
    let n = std::env::var("SIMDLZ_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default);
    (0..n).collect()
}

/// `Debug` name of an error, for class lists.
pub fn class(e: &Error) -> String {
    format!("{e:?}")
}

pub fn class_matches(e: &Error, classes: &[String]) -> bool {
    let c = class(e);
    classes.iter().any(|x| x == "*" || *x == c)
}

pub fn merr(e: MErr) -> Error {
    match e {
        MErr::EmptyInput => Error::EmptyInput,
        MErr::InputTooLarge => Error::InputTooLarge,
        MErr::BadHeader => Error::BadHeader,
        MErr::Unsupported => Error::Unsupported,
        MErr::Corrupt => Error::Corrupt,
        MErr::BadOffset => Error::BadOffset,
        MErr::LengthMismatch => Error::LengthMismatch,
        MErr::Crossing => panic!("a decoder need not find this"),
    }
}

// ------------------------------------------------------------------ decode

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    DecompressorInto(DstSize),
    DecompressorAppend,
    BlockDecompress,
    BlockDecompressInto(DstSize),
    DictInto(DstSize),
    DictRef,
    WithDictInto(DstSize),
    MultiDictInto(DstSize),
    MultiDictRef,
}

/// The `dst` capacity a slice decode entry gets for a block of `raw_len` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DstSize {
    /// `raw_len` exactly (the exact, safe path).
    Exact,
    /// One byte short of [`simdlz::decompressed_buffer_len`] (but at least `raw_len`): the last
    /// capacity below the fast path.
    Between,
    /// [`simdlz::decompressed_buffer_len`]`(raw_len)`: the fast path.
    Padded,
}

pub const DST_SIZES: [DstSize; 3] = [DstSize::Exact, DstSize::Between, DstSize::Padded];

impl DstSize {
    pub fn cap(self, raw_len: usize) -> usize {
        match self {
            DstSize::Exact => raw_len,
            DstSize::Between => simdlz::decompressed_buffer_len(raw_len)
                .saturating_sub(1)
                .max(raw_len),
            DstSize::Padded => simdlz::decompressed_buffer_len(raw_len),
        }
    }
}

pub type Results = Vec<(Entry, Result<Vec<u8>, Error>)>;

const CANARY: usize = 64;
const CANARY_BYTE: u8 = 0xA5;
const PREFIX: &[u8] = b"untouched-prefix\xFF\x00";

/// `dst` of `raw_len` bytes between two canaries; panics if a canary changed.
pub fn into_checked(
    raw_len: usize,
    ctx: &str,
    f: impl FnOnce(&mut [u8]) -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    let (r, dst) = into_kept(raw_len, ctx, f);
    r.map(|()| dst)
}

/// A slice decode entry `f` (returning the decoded length) into a `dst` of `cap` bytes between
/// two canaries. Panics if a canary changed (a write outside `dst`) or if `Ok(k)` has
/// `k != raw_len`. Returns the result and all of `dst` after the call (`dst[..raw_len]` is the
/// block on `Ok`; the rest is unspecified but must not depend on bytes outside `src`).
pub fn dec_into_cap(
    raw_len: usize,
    cap: usize,
    ctx: &str,
    f: impl FnOnce(&mut [u8]) -> Result<usize, Error>,
) -> (Result<(), Error>, Vec<u8>) {
    let (r, dst) = into_kept(cap, ctx, |d| {
        let k = f(d)?;
        assert_eq!(
            k, raw_len,
            "{ctx}: decode into a dst of {cap} bytes returned Ok({k}), not raw_len {raw_len}"
        );
        Ok(())
    });
    (r, dst)
}

/// [`dec_into_cap`] with the capacity of `size`; on `Ok` the result is `dst[..raw_len]`.
pub fn dec_into_sized(
    raw_len: usize,
    size: DstSize,
    ctx: &str,
    f: impl FnOnce(&mut [u8]) -> Result<usize, Error>,
) -> (Result<(), Error>, Vec<u8>) {
    let cap = size.cap(raw_len);
    assert!(
        cap >= raw_len,
        "{ctx}: {size:?} capacity {cap} below raw_len {raw_len} (decompressed_buffer_len(n) >= n)"
    );
    dec_into_cap(raw_len, cap, &format!("{ctx} dst {size:?} ({cap} B)"), f)
}

/// [`dec_into_sized`], returning `dst[..raw_len]` on `Ok`.
pub fn dec_into_checked(
    raw_len: usize,
    size: DstSize,
    ctx: &str,
    f: impl FnOnce(&mut [u8]) -> Result<usize, Error>,
) -> Result<Vec<u8>, Error> {
    let (r, d) = dec_into_sized(raw_len, size, ctx, f);
    r.map(|()| d[..raw_len].to_vec())
}

/// [`into_checked`], also returning the contents of `dst` after the call, on `Ok` and on `Err`
/// (the sentinel harness compares them).
pub fn into_kept(
    raw_len: usize,
    ctx: &str,
    f: impl FnOnce(&mut [u8]) -> Result<(), Error>,
) -> (Result<(), Error>, Vec<u8>) {
    assert!(
        raw_len <= 3 << 20,
        "test helper: dst of {raw_len} bytes too large for a canary buffer"
    );
    let mut buf = vec![CANARY_BYTE; raw_len + 2 * CANARY];
    buf[CANARY..CANARY + raw_len].fill(0x5A);
    let r = f(&mut buf[CANARY..CANARY + raw_len]);
    let lo = buf[..CANARY].iter().position(|&b| b != CANARY_BYTE);
    let hi = buf[CANARY + raw_len..]
        .iter()
        .position(|&b| b != CANARY_BYTE);
    assert!(
        lo.is_none() && hi.is_none(),
        "{ctx}: write outside dst (G3): below at {lo:?}, above at {hi:?}; result {r:?}"
    );
    (r, buf[CANARY..CANARY + raw_len].to_vec())
}

/// `append` onto a non-empty `Vec`; panics if the prefix changed, if `len` grew by anything but
/// `raw_len` on success, or if anything was appended on error.
pub fn append_checked(
    raw_len: usize,
    ctx: &str,
    f: impl FnOnce(&mut Vec<u8>) -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    let mut out = PREFIX.to_vec();
    let r = f(&mut out);
    assert_eq!(
        &out[..PREFIX.len().min(out.len())],
        &PREFIX[..PREFIX.len().min(out.len())],
        "{ctx}: append changed bytes below out.len() (G3)"
    );
    match r {
        Ok(()) => {
            assert_eq!(
                out.len(),
                PREFIX.len() + raw_len,
                "{ctx}: append grew out.len() by {} instead of raw_len {raw_len} (G3)",
                out.len() as i64 - PREFIX.len() as i64
            );
            Ok(out[PREFIX.len()..].to_vec())
        }
        Err(e) => {
            assert_eq!(
                out.len(),
                PREFIX.len(),
                "{ctx}: append changed out.len() on error {e:?} (G3)"
            );
            Err(e)
        }
    }
}

/// Long-lived decode contexts on one ISA (context history must not change results, G4).
pub struct Decoders {
    pub isa: Isa,
    dec: Decompressor,
    dd: DictDecompressor,
    md: MultiDictDecompressor,
    dict: Dict,
    /// The `dst` of every `&mut [u8]` entry of the last [`Decoders::run`], on `Ok` and on `Err`.
    pub dsts: Vec<(Entry, Vec<u8>)>,
}

impl Decoders {
    pub fn new(isa: Isa) -> Decoders {
        let empty = Dict::new(&[]).expect("empty dictionary");
        Decoders {
            isa,
            dec: Decompressor::with_isa(isa).expect("available ISA"),
            dd: DictDecompressor::with_isa(&empty, isa).expect("available ISA"),
            md: MultiDictDecompressor::with_isa(isa).expect("available ISA"),
            dict: empty,
            dsts: Vec::new(),
        }
    }

    fn bind(&mut self, dict: &[u8]) {
        if self.dict.as_bytes() != dict {
            self.dict = Dict::new(dict).expect("valid dictionary");
            self.dd.rebind(&self.dict);
        }
    }

    /// Runs every decode entry that applies (the no-dictionary entries only when `dict` is
    /// empty) and checks the G3 invariants. `fresh_with_dict` adds a freshly built
    /// `Decompressor::with_dict` context (a dictionary copy per call).
    pub fn run(
        &mut self,
        block: &[u8],
        dict: &[u8],
        raw_len: usize,
        fresh_with_dict: bool,
        ctx: &str,
    ) -> Results {
        let isa = self.isa;
        let mut v: Results = Vec::new();
        let mut dsts: Vec<(Entry, Vec<u8>)> = Vec::new();
        // The whole dst is kept for the sentinel comparison (padding included: its bytes are
        // unspecified, but they may not come from outside src); the result is
        // dst[..raw_len].
        let mut kept = |e: Entry, (r, d): (Result<(), Error>, Vec<u8>)| {
            let out = r.map(|()| d[..raw_len.min(d.len())].to_vec());
            dsts.push((e, d));
            (e, out)
        };
        if dict.is_empty() {
            let dec = &mut self.dec;
            for size in DST_SIZES {
                v.push(kept(
                    Entry::DecompressorInto(size),
                    dec_into_sized(
                        raw_len,
                        size,
                        &format!("{ctx} {isa:?} Decompressor::into"),
                        |d| dec.decompress_block_into(block, raw_len, d),
                    ),
                ));
            }
            v.push((
                Entry::DecompressorAppend,
                append_checked(
                    raw_len,
                    &format!("{ctx} {isa:?} Decompressor::append"),
                    |o| dec.decompress_block_append(block, raw_len, o),
                ),
            ));
            if isa == Isa::Scalar {
                // The one-call entries use Isa::detect(); run them once per ISA loop.
                let r = simdlz::block::decompress(block, raw_len);
                if let Ok(b) = &r {
                    assert_eq!(b.len(), raw_len, "{ctx} block::decompress length (G3)");
                }
                v.push((Entry::BlockDecompress, r));
                for size in DST_SIZES {
                    v.push(kept(
                        Entry::BlockDecompressInto(size),
                        dec_into_sized(
                            raw_len,
                            size,
                            &format!("{ctx} block::decompress_into"),
                            |d| simdlz::block::decompress_into(block, raw_len, d),
                        ),
                    ));
                }
            }
        }
        if dict.is_empty() && raw_len > PART {
            // Longer blocks have no dictionary, and the decoders with one refuse them.
            self.dsts = dsts;
            return v;
        }
        self.bind(dict);
        let dd = &mut self.dd;
        for size in DST_SIZES {
            v.push(kept(
                Entry::DictInto(size),
                dec_into_sized(
                    raw_len,
                    size,
                    &format!("{ctx} {isa:?} DictDecompressor::into"),
                    |d| dd.decompress_block_into(block, raw_len, d),
                ),
            ));
        }
        let r = dd.decompress_block_ref(block, raw_len).map(|s| {
            assert_eq!(
                s.len(),
                raw_len,
                "{ctx} {isa:?} DictDecompressor::ref lends {} bytes, not raw_len (G3)",
                s.len()
            );
            s.to_vec()
        });
        v.push((Entry::DictRef, r));
        let (md, d) = (&mut self.md, &self.dict);
        for size in DST_SIZES {
            v.push(kept(
                Entry::MultiDictInto(size),
                dec_into_sized(
                    raw_len,
                    size,
                    &format!("{ctx} {isa:?} MultiDictDecompressor::into"),
                    |o| md.decompress_block_into(block, raw_len, d, o),
                ),
            ));
        }
        let r = md.decompress_block_ref(block, raw_len, d).map(|s| {
            assert_eq!(s.len(), raw_len, "{ctx} {isa:?} MultiDictDecompressor::ref");
            s.to_vec()
        });
        v.push((Entry::MultiDictRef, r));
        if fresh_with_dict {
            let d = Dict::new(dict).expect("valid dictionary");
            let mut wd = Decompressor::with_isa(isa)
                .expect("available ISA")
                .with_dict(&d);
            for size in DST_SIZES {
                v.push(kept(
                    Entry::WithDictInto(size),
                    dec_into_sized(
                        raw_len,
                        size,
                        &format!("{ctx} {isa:?} with_dict::into"),
                        |o| wd.decompress_block_into(block, raw_len, o),
                    ),
                ));
            }
        }
        self.dsts = dsts;
        v
    }
}

// ------------------------------------------------------------------ sentinel harness

/// Bytes placed after a block by the sentinel harness: more than the longest over-read a
/// broken bound could produce (the literals of all ops are also bounded by `raw_len` <= 64 KiB),
/// so an over-read lands in them instead of faulting.
pub const SENTINEL_LEN: usize = 72 * 1024;
/// The two sentinel fills. A decoder that reads outside `src` sees different bytes in
/// the two placements; one that does not cannot tell them apart.
pub const SENTINELS: [u8; 2] = [0xEE, 0x11];

/// `block` in a buffer with `fill` on both sides: `SENTINEL_LEN` bytes behind it, and in front of
/// it more than its tokens could take as offsets, which are read towards the start of the block.
/// Decode `&buf[range]`.
pub fn placed(block: &[u8], fill: u8) -> (Vec<u8>, Range<usize>) {
    let at = 2 * block.len() + 4096;
    let mut v = vec![fill; at + block.len() + SENTINEL_LEN];
    v[at..at + block.len()].copy_from_slice(block);
    (v, at..at + block.len())
}

/// Two [`Decoders`] on one ISA with the same history: one always sees the block between
/// `SENTINELS[0]`, the other between `SENTINELS[1]`.
pub struct SentinelDecoders {
    pub isa: Isa,
    a: Decoders,
    b: Decoders,
}

impl SentinelDecoders {
    pub fn new(isa: Isa) -> SentinelDecoders {
        SentinelDecoders {
            isa,
            a: Decoders::new(isa),
            b: Decoders::new(isa),
        }
    }

    /// [`Decoders::run`] on `block` placed between the bytes of each sentinel. Panics if any entry's result
    /// (`Ok` bytes or error), or any `&mut [u8]` entry's `dst` after the call (on `Ok` and on
    /// `Err`), differs between the two placements: the decoder read outside `src` and
    /// the sentinel reached the caller. Returns the results.
    pub fn run(
        &mut self,
        block: &[u8],
        dict: &[u8],
        raw_len: usize,
        fresh_with_dict: bool,
        ctx: &str,
    ) -> Results {
        let (pa, at) = placed(block, SENTINELS[0]);
        let (pb, _) = placed(block, SENTINELS[1]);
        let ra = self
            .a
            .run(&pa[at.clone()], dict, raw_len, fresh_with_dict, ctx);
        let rb = self.b.run(&pb[at], dict, raw_len, fresh_with_dict, ctx);
        assert_eq!(ra.len(), rb.len(), "{ctx}: entry lists differ");
        for ((e, x), (_, y)) in ra.iter().zip(&rb) {
            if x != y {
                panic!(
                    "{ctx} {e:?} ({:?}): the result depends on the bytes around src (read \
                     outside src): {} with sentinel {:#04x}, {} with sentinel {:#04x}",
                    self.isa,
                    describe(x),
                    SENTINELS[0],
                    describe(y),
                    SENTINELS[1]
                );
            }
        }
        assert_no_sentinel_in_dsts(&self.a.dsts, &self.b.dsts, self.isa, ctx);
        ra
    }
}

fn describe(r: &Result<Vec<u8>, Error>) -> String {
    match r {
        Ok(b) => format!("Ok({} bytes)", b.len()),
        Err(e) => format!("Err({e:?})"),
    }
}

/// The `dst` of every `&mut [u8]` entry is the same in both placements (`Ok` or `Err`).
pub fn assert_no_sentinel_in_dsts(
    a: &[(Entry, Vec<u8>)],
    b: &[(Entry, Vec<u8>)],
    isa: Isa,
    ctx: &str,
) {
    assert_eq!(a.len(), b.len(), "{ctx}: dst lists differ");
    for ((e, x), (_, y)) in a.iter().zip(b) {
        if let Some(i) = x.iter().zip(y).position(|(p, q)| p != q) {
            let count = x
                .iter()
                .zip(y)
                .filter(|(p, q)| **p == SENTINELS[0] && **q == SENTINELS[1])
                .count();
            panic!(
                "{ctx} {e:?} ({isa:?}): sentinel bytes in dst: dst differs between the two \
                 placements from offset {i} ({:#04x} vs {:#04x}); {count} bytes are exactly \
                 the sentinels (decoder read outside src)",
                x[i], y[i]
            );
        }
    }
}

/// Every result `Ok(expected)`.
pub fn assert_all_ok(r: &Results, expected: &[u8], ctx: &str) {
    for (e, x) in r {
        match x {
            Ok(b) => assert!(
                b == expected,
                "{ctx} {e:?}: decoded bytes differ from the expected ones (len {} vs {})",
                b.len(),
                expected.len()
            ),
            Err(err) => panic!("{ctx} {e:?}: expected Ok, got {err:?}"),
        }
    }
}

/// Every result agrees with the model: `Ok` with its bytes exactly when the model accepts. If only a
/// match runs over the end of the dictionary, any bytes will do.
pub fn assert_matches_model(r: &Results, model: &Result<Vec<u8>, MErr>, ctx: &str) {
    for (e, x) in r {
        match (x, model) {
            (Ok(a), Ok(b)) => assert!(
                a == b,
                "{ctx} {e:?}: Ok but bytes differ from the FORMAT model"
            ),
            (Ok(_), Err(MErr::Crossing)) => {}
            (Err(_), Err(MErr::Crossing)) => panic!("{ctx} {e:?}: not like the other decoders"),
            (Err(_), Err(_)) => {}
            (Ok(_), Err(m)) => panic!("{ctx} {e:?}: accepted a block FORMAT.md rejects ({m:?})"),
            (Err(err), Ok(_)) => {
                panic!("{ctx} {e:?}: rejected a valid FORMAT.md block with {err:?}")
            }
        }
    }
}

// ------------------------------------------------------------------ encode

/// What FORMAT.md §1.8 asks of an encoder, for the block of `src`: the model decodes it to `src`,
/// a coded block saves more than 1/64 of `src`, has at least one op, and is narrow exactly if it
/// has no dictionary and at most 4,096 bytes of input, with spare bits of 0.
pub fn check_encoded(block: &[u8], src: &[u8], dict: &[u8], ctx: &str) {
    match model_decode(block, dict, src.len()) {
        Ok(b) => assert!(
            b == src,
            "{ctx}: the model decodes the block to other bytes"
        ),
        Err(e) => panic!("{ctx}: the encoder wrote a block FORMAT.md rejects ({e:?})"),
    }
    let parts = match src.len() > PART {
        true => split_parts(block, src.len()).unwrap(),
        false => vec![(block, src.len())],
    };
    for (i, (part, len)) in parts.into_iter().enumerate() {
        let Ok(Block::Coded(p)) = parse(part, len) else {
            continue;
        };
        let n = part.len();
        assert!(
            len - n > len / 64,
            "{ctx}: a coded block of {n} bytes for {len} input bytes"
        );
        assert!(p.n_ops > 0, "{ctx}: no ops");
        assert_eq!(
            p.narrow,
            dict.is_empty() && len <= NARROW_MAX && i == 0,
            "{ctx}: narrow, with {len} input bytes and a dictionary of {}",
            dict.len()
        );
        assert_eq!(p.spare, 0, "{ctx}: spare bits");
    }
}

/// Runs every encode entry on `c` (and the one-call entries when `dict` is `None`), checks that
/// they agree byte for byte, that the block is at most `raw_len` bytes and what
/// [`check_encoded`] asks, and that a `dst` of exactly the block length works while one byte less
/// is `OutputTooSmall`. Returns the block.
pub fn encode_all(
    c: &mut Compressor,
    src: &[u8],
    dict: Option<&EncoderDict>,
    ctx: &str,
) -> Vec<u8> {
    let isa = c.isa();
    let cap = simdlz::max_compressed_len(src.len());
    let mut n = 0;
    let into = into_checked(cap, &format!("{ctx} {isa:?} compress_block_into"), |d| {
        n = c.compress_block_into(src, dict, d)?;
        Ok(())
    })
    .unwrap_or_else(|e| panic!("{ctx} {isa:?} compress_block_into: {e:?}"));
    assert!(
        n >= 1 && n <= cap,
        "{ctx}: block of {n} bytes for {} input bytes",
        src.len()
    );
    let block = into[..n].to_vec();
    check_encoded(
        &block,
        src,
        dict.map_or(&[], |d| d.as_bytes()),
        &format!("{ctx} {isa:?}"),
    );
    // A dst of compressed_buffer_len (the direct path): same length, same bytes, canaries intact.
    let direct = simdlz::compressed_buffer_len(src.len());
    let padded = into_checked(
        direct,
        &format!("{ctx} {isa:?} compress_block_into dst compressed_buffer_len ({direct} B)"),
        |d| {
            let k = c.compress_block_into(src, dict, d)?;
            assert_eq!(
                k, n,
                "{ctx} {isa:?}: compressed_buffer_len dst returned another length"
            );
            Ok(())
        },
    )
    .unwrap_or_else(|e| {
        panic!("{ctx} {isa:?} compress_block_into, compressed_buffer_len dst: {e:?}")
    });
    assert!(
        padded[..n] == block[..],
        "{ctx} {isa:?}: compressed_buffer_len-dst bytes differ from max_compressed_len-dst bytes"
    );
    let mut n2 = 0;
    let app = append_checked(n, &format!("{ctx} {isa:?} compress_block_append"), |o| {
        n2 = c.compress_block_append(src, dict, o)?;
        Ok(())
    })
    .unwrap_or_else(|e| panic!("{ctx} {isa:?} compress_block_append: {e:?}"));
    assert_eq!(n2, n, "{ctx} {isa:?}: append returned another length");
    assert!(
        app == block,
        "{ctx} {isa:?}: append bytes differ from into bytes"
    );
    // Exact-size destination (encode into scratch, copy if it fits), and one byte short.
    let exact = into_checked(
        n,
        &format!("{ctx} {isa:?} compress_block_into exact dst"),
        |d| {
            let k = c.compress_block_into(src, dict, d)?;
            assert_eq!(k, n);
            Ok(())
        },
    )
    .unwrap_or_else(|e| {
        panic!("{ctx} {isa:?} compress_block_into with dst of exactly the block length: {e:?}")
    });
    assert!(exact == block, "{ctx} {isa:?}: exact-dst bytes differ");
    let short = into_checked(
        n - 1,
        &format!("{ctx} {isa:?} compress_block_into short dst"),
        |d| c.compress_block_into(src, dict, d).map(|_| ()),
    );
    assert_eq!(
        short.err(),
        Some(Error::OutputTooSmall),
        "{ctx} {isa:?}: dst one byte short of the block"
    );
    if dict.is_none() {
        let b =
            simdlz::block::compress(src).unwrap_or_else(|e| panic!("{ctx} block::compress: {e:?}"));
        assert!(
            b == block,
            "{ctx}: block::compress bytes differ from Compressor ({isa:?})"
        );
        let mut m = 0;
        let bi = into_checked(cap, &format!("{ctx} block::compress_into"), |d| {
            m = simdlz::block::compress_into(src, d)?;
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{ctx} block::compress_into: {e:?}"));
        assert!(
            bi[..m] == block[..],
            "{ctx}: block::compress_into bytes differ"
        );
    }
    block
}

// ------------------------------------------------------------------ mutants

/// A mutant of `b`: bit flips, byte sets, truncation, extension, insertion, deletion.
pub fn mutate(r: &mut Rng, b: &[u8]) -> Vec<u8> {
    let mut m = b.to_vec();
    let len = m.len().max(1);
    match r.below(8) {
        0 => {
            for _ in 0..r.range(1, 4) {
                if !m.is_empty() {
                    let i = r.below(m.len() as u64) as usize;
                    m[i] ^= 1 << r.below(8);
                }
            }
        }
        1 => {
            if !m.is_empty() {
                let i = r.below(m.len() as u64) as usize;
                m[i] = r.byte();
            }
        }
        2 => m.truncate(r.below(len as u64) as usize),
        3 => {
            for _ in 0..r.range(1, 40) {
                m.push(if r.below(2) == 0 { 0 } else { r.byte() });
            }
        }
        4 => {
            // The op count, one of the last tokens or what is right before the tokens.
            if m.len() > 2 {
                let ops = u16::from_le_bytes([m[0], m[1]]) as usize & 0x7FFF;
                let i = match r.below(3) {
                    0 => r.range(0, 1),
                    1 => m.len() - r.range(1, m.len().min(8)),
                    _ => m.len().saturating_sub(ops + r.range(1, 8)),
                };
                m[i] = match r.below(3) {
                    0 => r.byte(),
                    1 => m[i].wrapping_add(1),
                    _ => m[i].wrapping_sub(1),
                };
            }
        }
        5 => {
            let i = r.below(len as u64) as usize;
            m.insert(i.min(m.len()), r.byte());
        }
        6 => {
            if m.len() > 2 {
                let i = r.range(2, m.len() - 1);
                let k = r.range(1, 16).min(m.len() - i);
                m.drain(i..i + k);
            }
        }
        _ => {
            if !m.is_empty() {
                let i = r.below(m.len() as u64) as usize;
                let k = r.range(1, 32).min(m.len() - i);
                let v = r.byte();
                m[i..i + k].fill(v);
            }
        }
    }
    m
}
