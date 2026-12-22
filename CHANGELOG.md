# Changelog

A release that changes the encoder's output says so here ([DESIGN.md](DESIGN.md)); the block format itself is
fixed by [FORMAT.md](FORMAT.md).

## Unreleased (0.1.0)

First release.

- Block compression and decompression, with an optional shared dictionary and a dictionary trainer.
- Kernels for NEON, SSE4.2 and AVX2, chosen at run time, and a scalar path. Every level writes the same bytes.
- An optional frame format (feature `frame`).

Known limits:

- `std` is required.
- AVX2 has run only under emulation; its speed is not measured.
- Big-endian targets are neither built nor tested.
