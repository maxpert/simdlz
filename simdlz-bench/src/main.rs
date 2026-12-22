//! simdlz against LZ4 (level 1), zstd (level 1) and ZXC (level 3) on independent blocks, with a
//! dictionary of up to 64 KiB and without one, on one thread.
//!
//! ```sh
//! SIMDLZ_DATA=<dir> cargo run -p simdlz-bench --release -- [block-size] [passes]
//! ```
//!
//! DESIGN.md §4 describes the data and the method.

mod codecs;

use std::hint::black_box;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use codecs::Codec;

/// Bytes read from each file, and how many of them train the dictionaries.
const PER_FILE: usize = 8 << 20;
const TRAINING: usize = 4 << 20;

/// Data sets that share one geometric mean.
struct Group {
    mean: &'static str,
    /// Name and path under `SIMDLZ_DATA` of each data set.
    data_sets: &'static [(&'static str, &'static str)],
}

/// The first group was also used to choose the compressor's settings. The second was not, apart
/// from confirming the block size at which the dictionary search changes.
const GROUPS: [Group; 2] = [
    Group {
        mean: "MEAN-6",
        data_sets: &[
            ("dickens", "silesia/dickens"),
            ("xml", "silesia/xml"),
            ("nci", "silesia/nci"),
            ("osdb", "silesia/osdb"),
            ("samba", "silesia/samba"),
            ("gh", "gh.jsonl"),
        ],
    },
    Group {
        mean: "MEAN-7",
        data_sets: &[
            ("mozilla", "silesia/mozilla"),
            ("mr", "silesia/mr"),
            ("ooffice", "silesia/ooffice"),
            ("reymont", "silesia/reymont"),
            ("sao", "silesia/sao"),
            ("webster", "silesia/webster"),
            ("x-ray", "silesia/x-ray"),
        ],
    },
];

/// Compressed size as a fraction of the input, and nanoseconds per block in each direction.
struct Figures {
    ratio: f64,
    compress_ns: f64,
    decompress_ns: f64,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("simdlz-bench: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() > 2 {
        return Err("usage: simdlz-bench [block-size] [passes]".into());
    }
    let block = argument(&args, 0, "block size", 4096)?;
    let passes = argument(&args, 1, "passes", 31)?;
    if block > simdlz::MAX_BLOCK_SIZE {
        return Err(format!(
            "block size {block} is over {}",
            simdlz::MAX_BLOCK_SIZE
        ));
    }
    let dir = std::env::var_os("SIMDLZ_DATA")
        .ok_or("set SIMDLZ_DATA to the data directory (DESIGN.md, section 4)")?;
    // Every file is read before the first measurement, so a missing one fails at once.
    let groups = GROUPS
        .iter()
        .map(|group| {
            let data = group
                .data_sets
                .iter()
                .map(|&(name, file)| Ok((name, read(&Path::new(&dir).join(file), block)?)))
                .collect::<Result<Vec<_>, String>>()?;
            Ok((group.mean, data))
        })
        .collect::<Result<Vec<_>, String>>()?;

    println!(
        "block {block} isa {} {} passes {passes}",
        simdlz::Isa::detect().name(),
        codecs::versions()
    );
    // The means are printed after every data set has been measured.
    let means: Vec<_> = groups
        .iter()
        .map(|(mean, data)| (*mean, run_group(data, block, passes)))
        .collect();
    for (name, rows) in means {
        for (label, f) in rows {
            print_row(name, label, block, &f);
        }
    }
    Ok(())
}

/// Measures and prints each data set, and returns the geometric means over them.
fn run_group(
    data: &[(&str, Vec<u8>)],
    block: usize,
    passes: usize,
) -> Vec<(&'static str, Figures)> {
    // Per codec, the sums of the logarithms of its figures.
    let mut sums: Vec<(&str, [f64; 3])> = Vec::new();
    for (name, bytes) in data {
        let (training, test) = bytes.split_at(TRAINING);
        let rows = measure(codecs::all(training, block), test, block, passes);
        sums.resize(rows.len(), ("", [0.0; 3]));
        for ((label, f), (sum_label, sum)) in rows.into_iter().zip(&mut sums) {
            print_row(name, label, block, &f);
            *sum_label = label;
            for (s, v) in sum
                .iter_mut()
                .zip([f.ratio, f.compress_ns, f.decompress_ns])
            {
                *s += v.ln();
            }
        }
    }
    sums.into_iter()
        .map(|(label, sum)| {
            let [ratio, compress_ns, decompress_ns] = sum.map(|s| (s / data.len() as f64).exp());
            let mean = Figures {
                ratio,
                compress_ns,
                decompress_ns,
            };
            (label, mean)
        })
        .collect()
}

fn argument(args: &[String], at: usize, what: &str, default: usize) -> Result<usize, String> {
    match args.get(at) {
        None => Ok(default),
        Some(a) => match a.parse() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(format!("{what} must be a positive number, not {a:?}")),
        },
    }
}

/// The training bytes followed by the test bytes, which are a whole number of blocks.
fn read(path: &Path, block: usize) -> Result<Vec<u8>, String> {
    let mut bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    bytes.truncate(PER_FILE);
    // A multiple of 16 KiB, so that block sizes up to that all see the same bytes.
    let unit = block.max(16_384);
    let test = bytes.len().saturating_sub(TRAINING) / unit * unit / block * block;
    if test == 0 {
        return Err(format!(
            "{}: too short, {} bytes; it needs more than {TRAINING}",
            path.display(),
            bytes.len()
        ));
    }
    bytes.truncate(TRAINING + test);
    Ok(bytes)
}

/// Checks every block of every codec, then times them. Each pass runs every codec once, starting
/// with a different one, so that drift in the machine's speed affects them alike. The first pass
/// is discarded and each figure is the median of the rest.
fn measure(
    mut codecs: Vec<(&'static str, Box<dyn Codec>)>,
    test: &[u8],
    block: usize,
    passes: usize,
) -> Vec<(&'static str, Figures)> {
    let mut buf = vec![0u8; 2 * block + 1024];
    let mut out = vec![0u8; codecs::output_len(block)];
    let blocks: Vec<Vec<Vec<u8>>> = codecs
        .iter_mut()
        .map(|(label, codec)| {
            test.chunks(block)
                .map(|src| {
                    let n = codec.compress(src, &mut buf);
                    let compressed = buf[..n].to_vec();
                    let decoded = codec.decompress(&compressed, block, &mut out);
                    assert!(decoded == src, "{label}: a block does not round-trip");
                    compressed
                })
                .collect()
        })
        .collect();

    let count = (test.len() / block) as f64;
    let mut times = vec![[Vec::new(), Vec::new()]; codecs.len()];
    for pass in 0..=passes {
        for i in 0..codecs.len() {
            let k = (pass + i) % codecs.len();
            let codec = &mut codecs[k].1;
            let start = Instant::now();
            for src in test.chunks(block) {
                black_box(codec.compress(black_box(src), &mut buf));
            }
            let compress = start.elapsed().as_nanos() as f64 / count;
            let start = Instant::now();
            for b in &blocks[k] {
                black_box(codec.decompress(black_box(b), block, &mut out));
            }
            let decompress = start.elapsed().as_nanos() as f64 / count;
            if pass > 0 {
                times[k][0].push(compress);
                times[k][1].push(decompress);
            }
        }
    }

    codecs
        .iter()
        .zip(blocks)
        .zip(times)
        .map(|(((label, _), blocks), [mut compress, mut decompress])| {
            let compressed: usize = blocks.iter().map(Vec::len).sum();
            let figures = Figures {
                ratio: compressed as f64 / test.len() as f64,
                compress_ns: median(&mut compress),
                decompress_ns: median(&mut decompress),
            };
            (*label, figures)
        })
        .collect()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn print_row(data_set: &str, codec: &str, block: usize, f: &Figures) {
    // Bytes per nanosecond, times 1000, is MB/s.
    let speed = |ns: f64| block as f64 * 1e3 / ns;
    println!(
        "{data_set:8} {codec:12} size {:.4} comp {:7.0} MB/s decomp {:7.0} MB/s",
        f.ratio,
        speed(f.compress_ns),
        speed(f.decompress_ns)
    );
}
