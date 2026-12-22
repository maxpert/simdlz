# Security

Please report security problems privately, not in a public issue:
[report a vulnerability](https://github.com/maxpert/simdlz/security/advisories/new).

Include the input or code that shows the problem, the commit, and the CPU and operating system.

Examples of security problems in this crate are a crafted block, frame or dictionary that makes safe API calls panic,
loop forever, or read or write memory out of bounds.

A damaged block that decodes to wrong data without an error is not one: blocks have no checksum. Use frames, or your own
checksum, to detect corruption.

There is no release yet. Fixes go to the `main` branch.
