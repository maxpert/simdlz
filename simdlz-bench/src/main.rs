//! simdlz against LZ4 (level 1), zstd (level 1) and ZXC (level 3) on independent blocks, with a
//! dictionary of up to 64 KiB and without one, on one thread. Blocks of more than 64 KiB take none.
//!
//! ```sh
//! SIMDLZ_DATA=<dir> cargo run -p simdlz-bench --release -- [block-size] [passes] [mode] [codecs]
//! ```
//!
//! BENCHMARKS.md, "Running the benchmark", describes the data and the method.

mod codecs;

use std::hint::black_box;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

/// Bytes read from each file, and how many of them train the dictionaries.
const PER_FILE: usize = 8 << 20;
const TRAINING: usize = 4 << 20;

/// Data sets that share one geometric mean.
struct Group {
    mean: &'static str,
    /// Name and path under `SIMDLZ_DATA` of each data set.
    data_sets: &'static [(&'static str, &'static str)],
}

/// The compressor's first settings were chosen on the first group. The second was added later.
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

/// How the blocks are decompressed. Compression is the same in all modes.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// In the order of the file, with spare room behind the output.
    InOrder,
    /// In a random order, which is another one in every pass and the same one for every codec.
    Random,
    /// In the order of the file, without a dictionary, into a slice of exactly a block's length.
    Exact,
}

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
    let mode = match args.get(2).map(String::as_str) {
        None | Some("in-order") => Mode::InOrder,
        Some("random") => Mode::Random,
        Some("exact") => Mode::Exact,
        Some(other) => return Err(format!("mode {other:?} is not in-order, random or exact")),
    };
    if args.len() > 4 {
        return Err("usage: simdlz-bench [block-size] [passes] [mode] [codecs]".into());
    }
    // Without a list, all of them. A name stands for the codec with a dictionary and without one.
    let only: Vec<&str> = args
        .get(3)
        .map_or(Vec::new(), |list| list.split(',').collect());
    const NAMES: [&str; 4] = ["simdlz", "lz4", "zstd", "zxc"];
    if let Some(other) = only.iter().find(|name| !NAMES.contains(name)) {
        return Err(format!("codec {other:?} is not simdlz, lz4, zstd or zxc"));
    }
    let wanted = |name: &str| only.is_empty() || only.contains(&name.trim_end_matches("+dict"));
    let block = argument(&args, 0, "block size", 4096)?;
    let passes = argument(&args, 1, "passes", 31)?;
    if block > simdlz::MAX_BLOCK_SIZE {
        return Err(format!(
            "block size {block} is over {}",
            simdlz::MAX_BLOCK_SIZE
        ));
    }
    let dir = std::env::var_os("SIMDLZ_DATA")
        .ok_or("set SIMDLZ_DATA to the data directory (see BENCHMARKS.md)")?;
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
        "block {block} isa {} {} mode {} passes {passes}",
        simdlz::Isa::detect().name(),
        codecs::versions(),
        match mode {
            Mode::InOrder => "in-order",
            Mode::Random => "random",
            Mode::Exact => "exact",
        }
    );
    let mut runs: Vec<Vec<Run>> = groups
        .iter()
        .map(|(_, data)| {
            data.iter()
                .map(|(_, bytes)| Run::new(bytes, block, mode, &wanted))
                .collect()
        })
        .collect();
    // Each pass goes through every data set, so that a codec sees all the others before it sees the
    // same data again, and starts with a different codec, so that drift in the machine's speed
    // affects them alike. The first pass is discarded.
    for pass in 0..=passes {
        for run in runs.iter_mut().flatten() {
            run.pass(pass, block);
        }
    }
    // The means are printed after every data set.
    let means: Vec<_> = groups
        .iter()
        .zip(runs)
        .map(|((mean, data), runs)| (*mean, report_group(data, runs, block)))
        .collect();
    for (name, rows) in means {
        for (label, f) in rows {
            print_row(name, label, block, &f);
        }
    }
    Ok(())
}

/// Prints the figures of each data set, and returns the geometric means over them.
fn report_group(
    data: &[(&str, Vec<u8>)],
    runs: Vec<Run>,
    block: usize,
) -> Vec<(&'static str, Figures)> {
    // Per codec, the sums of the logarithms of its figures.
    let mut sums: Vec<(&str, [f64; 3])> = Vec::new();
    for ((name, _), run) in data.iter().zip(runs) {
        let rows = run.figures();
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

/// One data set with the codecs prepared for it.
struct Run<'a> {
    test: &'a [u8],
    codecs: Vec<codecs::Named>,
    /// Per codec, the compressed blocks.
    blocks: Vec<Vec<Vec<u8>>>,
    /// The blocks in the order in which they are decompressed.
    order: Vec<usize>,
    mode: Mode,
    /// Per codec, nanoseconds per block in each pass, for compression and decompression.
    times: Vec<[Vec<f64>; 2]>,
    buf: Vec<u8>,
    out: Vec<u8>,
}

impl<'a> Run<'a> {
    /// Trains the dictionaries and checks every block of every codec.
    fn new(bytes: &'a [u8], block: usize, mode: Mode, wanted: &dyn Fn(&str) -> bool) -> Self {
        let (training, test) = bytes.split_at(TRAINING);
        let (mut codecs, room) = match mode {
            Mode::Exact => (codecs::exact(block, wanted), block),
            _ => (
                codecs::all(training, block, wanted),
                codecs::output_len(block),
            ),
        };
        let mut buf = vec![0u8; 2 * block + 1024];
        let mut out = vec![0u8; room];
        let blocks = codecs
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
        let times = vec![[Vec::new(), Vec::new()]; codecs.len()];
        Run {
            test,
            codecs,
            blocks,
            order: (0..test.len() / block).collect(),
            mode,
            times,
            buf,
            out,
        }
    }

    /// Times every codec once, starting with a different one in each pass. Pass 0 is not recorded.
    fn pass(&mut self, pass: usize, block: usize) {
        let count = (self.test.len() / block) as f64;
        if self.mode == Mode::Random {
            shuffle(&mut self.order, pass as u64);
        }
        for i in 0..self.codecs.len() {
            let k = (pass + i) % self.codecs.len();
            let codec = &mut self.codecs[k].1;
            let start = Instant::now();
            for src in self.test.chunks(block) {
                black_box(codec.compress(black_box(src), &mut self.buf));
            }
            let compress = start.elapsed().as_nanos() as f64 / count;
            let start = Instant::now();
            for &b in &self.order {
                let b = &self.blocks[k][b];
                black_box(codec.decompress(black_box(b), block, &mut self.out));
            }
            let decompress = start.elapsed().as_nanos() as f64 / count;
            if pass > 0 {
                self.times[k][0].push(compress);
                self.times[k][1].push(decompress);
            }
        }
    }

    /// The size and the median times of each codec.
    fn figures(self) -> Vec<(&'static str, Figures)> {
        let raw = self.test.len() as f64;
        self.codecs
            .iter()
            .zip(self.blocks)
            .zip(self.times)
            .map(|(((label, _), blocks), [mut compress, mut decompress])| {
                let compressed: usize = blocks.iter().map(Vec::len).sum();
                let figures = Figures {
                    ratio: compressed as f64 / raw,
                    compress_ns: median(&mut compress),
                    decompress_ns: median(&mut decompress),
                };
                (*label, figures)
            })
            .collect()
    }
}

/// Fisher-Yates with SplitMix64, so that every run of the benchmark uses the same orders.
fn shuffle(order: &mut [usize], seed: u64) {
    let mut state = seed;
    for i in (1..order.len()).rev() {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        order.swap(i, (z % (i as u64 + 1)) as usize);
    }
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
