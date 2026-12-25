# perf-x86-low-handle-base: a disp32 reservation base on Linux x86-64 (dropped, not built)

Idea: on Linux x86-64, move the compressed-handle reservation (`BASE_ADDR` in `crates/tsrs_core/src/reserve.rs`,
now `0x4001_0000_0000`) below 2 GiB (e.g. 1.5 GiB) so a field read through a handle is one
`mov eax, [h*8 + BASE + off]` with no base register, and link the binary static and non-PIE as another Rust
TypeScript checker does. Dropped before building, for three reasons:

1. **Already measured.** Zero-based handles (#62, branch `perf/linux-zero-thp`; notes/linux-x86-round.md part 2,
   "Measured and rejected" in notes/perf-round2-followups.md) give the same or better code (`[h*8 + off]`). With huge
   pages on both sides they removed 2.2% of the instructions; cycles moved -0.4% / -3.2% and wall -0.4% / -2.2% with
   one / four checkers. Handles cost about 1% of wall on x86 in total (notes/mem-pointer-compression.md section 6), so
   the dereference cannot explain a gap of ~30% against another compiler.
2. **The link change is not needed and makes it worse.** `BASE_ADDR` is an integer constant, so LLVM folds it into
   the displacement in PIE and non-PIE code alike. A glibc PIE binary and its brk heap sit near 85 TiB, so 1.5-34 GiB
   is free; a non-PIE binary loads at 0x400000 with brk right after it, which is the collision a low base has to
   avoid.
3. **Failure modes stay.** The range 1.5-33.5 GiB (the reservation need not shrink: only `BASE + offset` must fit a
   signed 32-bit displacement, `handle << 3` is the index) overlaps ASan's low memory limit (~2 GiB), rr's page at
   1.75 GiB, valgrind's code at 1.375 GiB and `MAP_32BIT` users.

What would be new: the policy without a percentage threshold, and Zen 5 hardware (the earlier runs were Intel Xeon).
Revisit only with retired-instruction and cycle counts (`perf stat`) on such a host and a plan for the failure modes
above.
