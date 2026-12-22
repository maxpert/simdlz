# Golden test vectors

These files pin the formats in [FORMAT.md](../../../FORMAT.md) and the encoder's output. The tests in
[`golden.rs`](../golden.rs) check every vector on every instruction set the CPU supports. The files are generated; do
not edit them by hand.

| File | Contents |
|---|---|
| `manifest.txt` | One line per vector. The header describes the columns |
| `blocks.bin` | Encoded blocks for inputs of up to 4,096 bytes, addressed by the `@offset+len` column |
| `frames.bin` | Encoded frames, addressed the same way |
| `dicts/train64k.bin` | A trained dictionary of 65,535 bytes |

All inputs are synthetic and come from [`inputs.rs`](../common/inputs.rs); there is no third-party data.

## Vector sets

The first column of the manifest names the set.

| Set | What it checks | Where the expected result comes from |
|---|---|---|
| D1 | Valid blocks decode correctly | Blocks built by hand in [`vectors.rs`](../common/vectors.rs), with the result that the model decoder in [`format.rs`](../common/format.rs) gives |
| D2 | Invalid blocks are rejected | Blocks built by hand, at least one for each rejection rule. The error comes from the specification; `*` or a list means that it does not name a single error |
| D3 | Encoded blocks decode correctly | The blocks in `blocks.bin`, written by the crate and decoded by the model as well. They share the E1 lines of the manifest |
| E1 | The encoder writes the expected bytes | The crate, when the files were generated: 7 kinds of input, 10 sizes and 5 dictionary settings |
| T1 | Training produces the expected dictionary | The crate, when the files were generated |
| F1 | Frames are written and read correctly | The crate, when the files were generated. The model decodes their blocks as well |

The model decoder is written from FORMAT.md and shares no code with the crate. E1 and T1 pin what the crate writes: they
show that the output has changed, not that it is right.

The dictionary column of E1 is `none`, or the way the encoder's index is built followed by the dictionary's name:

- `freq3-<name>`: from the dictionary bytes alone, as `EncoderDict::new` does.
- `replay-<name>`: from the training samples, as `train_encoder_dictionary` does.

## Regenerating

From the root of the repository:

```sh
cargo fetch --manifest-path tools/golden-gen/Cargo.toml   # once: the script builds offline
tools/golden-gen/run.sh
```

The generator writes nothing unless every instruction set of the CPU gives the same blocks and the model decodes them to
the input.

The result must be identical to the files here unless the encoder's output is meant to change. A release that changes
it says so in [CHANGELOG.md](../../../CHANGELOG.md).
