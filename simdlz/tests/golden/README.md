# Golden files

These files record compressed data and the expected results. The tests in [`golden.rs`](../golden.rs) and
[`frame.rs`](../frame.rs) compare the crate with them. A failure means that the compressed output, a trained dictionary
or the result of decompression has changed.

The files are generated. Do not edit them by hand.

| File | Contents |
|---|---|
| `manifest.txt` | One line per test case. The comments at the top describe the columns |
| `blocks.bin` | Compressed blocks, for inputs of up to 4,096 bytes |
| `frames.bin` | Compressed frames |
| `dicts/train64k.bin` | A trained dictionary of 65,535 bytes |

In the manifest, `@offset+length` is the position of a case in `blocks.bin` or `frames.bin`. All inputs are synthetic
and come from [`inputs.rs`](../common/inputs.rs).

## Regenerating

Do this only when the output is meant to change. From the root of the repository:

```sh
cargo fetch --manifest-path tools/golden-gen/Cargo.toml   # the first time: the script builds offline
tools/golden-gen/run.sh
cargo test -p simdlz --release --features frame --test golden --test frame
```

The generator writes nothing if two instruction sets give different blocks, or if the models do not decode a block or a
frame to its input. Check with `git diff --stat` that only the files you expect have changed, and add an entry to
[CHANGELOG.md](../../../CHANGELOG.md).

A change to the frame alone changes `frames.bin` and the F1 lines of `manifest.txt`: the digest of the frame and its
position. If another line or file changes, the blocks or the training have changed too.

## Test cases

The first column of the manifest is the kind of test case.

| Kind | What it checks | Source of the expected result |
|---|---|---|
| D1 | Valid blocks are decompressed correctly | Blocks built by hand in [`vectors.rs`](../common/vectors.rs) |
| D2 | Invalid blocks are rejected | Blocks built by hand in `vectors.rs`, with the errors to accept. `*` stands for any error |
| E1 | The compressor writes the same bytes as before | The crate |
| T1 | Training gives the same dictionary as before | The crate |
| F1 | `frame::compress` writes the same frames as before, and they are read correctly | The crate |

The blocks in `blocks.bin` belong to the E1 lines. The tests and [FORMAT.md](../../../FORMAT.md) call them D3 when they
are used to test decompression.

E1, T1 and F1 only show that the output has changed, not that it was right. Correctness is checked by a separate model
decoder in [`format.rs`](../common/format.rs), which is written from FORMAT.md and shares no code with the crate. It
decodes the blocks of D1, E1 and F1. The frames of F1 are read by a second model, in [`frame.rs`](../common/frame.rs), in
the same way.

F1 has only frames that `frame::compress` writes. The other valid frames of FORMAT.md §2, for example those of unknown
content size and those with short blocks or a trailer, are built by the tests in [`frame.rs`](../frame.rs). So are the invalid ones.
`frames.bin` holds the frames of the F1 lines in their order and nothing else.

The dictionary column of an E1 line is `none`, or a prefix and the name of a dictionary:

- `freq3-`: prepared from the bytes of the dictionary, with `EncoderDict::new`;
- `replay-`: prepared from the training samples, with `train_encoder_dictionary`.
