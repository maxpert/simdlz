//! Loops around `Encoder` and `Decoder` that cut input and output into pieces, and check what the
//! calls promise.

use simdlz::frame::{Decoder, Encoder, Progress, Status};
use simdlz::Error;

use super::inputs::Rng;

/// The sizes of pieces: always the same, or random ones from 0 to a size.
#[derive(Clone)]
pub enum Cuts {
    Same(usize),
    Random(Rng, usize),
}

impl Cuts {
    fn next(&mut self) -> usize {
        match self {
            Cuts::Same(n) => *n,
            Cuts::Random(r, n) => r.range(0, *n),
        }
    }
}

impl std::fmt::Debug for Cuts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Cuts::Same(n) => write!(f, "pieces of {n}"),
            Cuts::Random(r, n) => write!(f, "pieces of 0..={n} from {}", r.0),
        }
    }
}

/// Counts the calls in a row that did nothing although there was output, which may not go on.
#[derive(Default)]
struct Spin(usize);

impl Spin {
    fn check(&mut self, p: &Progress, room: usize) {
        if p.read + p.written > 0 || p.status != Status::NeedOutput {
            self.0 = 0;
        } else if room > 0 {
            self.0 += 1;
            assert!(self.0 < 3, "the loop does not get on: {p:?}");
        }
    }
}

/// Writes one frame, with a flush after each position of `flushes`.
pub fn encode_in_pieces(
    e: &mut Encoder,
    content: &[u8],
    flushes: &[usize],
    input: &mut Cuts,
    output: &mut Cuts,
) -> Vec<u8> {
    let (mut frame, mut spin) = (Vec::new(), Spin::default());
    let mut step = |f: &mut dyn FnMut(&mut [u8]) -> Result<Progress, Error>| {
        let mut out = vec![0xA5; output.next()];
        let p = f(&mut out).unwrap();
        spin.check(&p, out.len());
        frame.extend(&out[..p.written]);
        if p.status == Status::NeedOutput {
            assert_eq!(p.written, out.len(), "an encoder fills the output");
        }
        p
    };
    let mut at = 0;
    for end in flushes.iter().copied().chain([content.len()]) {
        while at < end {
            let mut part = &content[at..end.min(at.saturating_add(input.next()))];
            at += part.len();
            loop {
                let p = step(&mut |out| e.encode(part, out));
                part = &part[p.read..];
                if p.status == Status::NeedInput {
                    assert!(part.is_empty());
                    break;
                }
            }
        }
        if flushes.contains(&end) {
            while step(&mut |out| e.flush(out)).status != Status::NeedInput {}
        }
    }
    while step(&mut |out| e.finish(out)).status != Status::Done {}
    frame
}

/// Reads one frame. Returns the content before the end or the error, and how much of `src` the frame
/// had.
pub fn decode_in_pieces(
    d: &mut Decoder,
    src: &[u8],
    input: &mut Cuts,
    output: &mut Cuts,
) -> (Vec<u8>, Result<usize, Error>) {
    let (mut content, mut spin) = (Vec::new(), Spin::default());
    let (mut at, mut end) = (0, 0);
    loop {
        let mut out = vec![0xA5; output.next()];
        let p = match d.decode(&src[at..end], &mut out) {
            Ok(p) => p,
            Err(e) => return (content, Err(e)),
        };
        spin.check(&p, out.len());
        content.extend(&out[..p.written]);
        at += p.read;
        match p.status {
            Status::Done => return (content, Ok(at)),
            Status::NeedInput => {
                assert_eq!(at, end, "all input is taken");
                if end == src.len() {
                    let e = d.finish().unwrap_err();
                    return (content, Err(e));
                }
                end = src.len().min(end.saturating_add(input.next()));
            }
            _ => {}
        }
    }
}
