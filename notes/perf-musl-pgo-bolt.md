# perf-musl-pgo-bolt: PGO and BOLT for the Linux musl release binaries

Question (2026-12-26): the musl release binaries (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`), which
the npm launcher installs on Alpine and other musl systems, were plain `cargo zigbuild --release` builds. The 7.1.0
musl binary retired 18-23% more instructions than the GNU one on the same projects and was 15-26% slower. Can musl
get the GNU builds' PGO and BOLT, and what does it gain?

Answer: yes. The musl targets now run in the release workflow's `build` job alongside GNU, with their own
instrumented build, training run (`pgo-train.sh`), `-Cprofile-use` build and `bolt.sh`. On x86-64 the result
retires 11-16% fewer instructions than the plain musl build, is 13-20% faster (default mode) and 10-17% faster
(`--fast`), and prints byte-identical output. Peak RSS stays within 1% on four projects. It rises by 1% on typeorm and
by 2-4% (5 MiB) on date-fns, the smallest project. The remaining 2-6% instruction gap to the GNU binary is the
same as the gap between the plain GNU and plain musl builds, so it comes from musl's libc, not from missing
optimization.

## Earlier work

oxc-project/tsrs#983 (maschwenk, draft, 2026-11-12) got there first for PGO, and this work was done without knowing about
it. It trains musl on its own builds, keeps zig as the linker through a wrapper script, leaves out the Go fourslash
suite, and measured aarch64 only (Graviton4): -7 to -16% instructions, and vscode 12-14% faster than the unprofiled musl
build. It also found that the glibc profile does not apply (27,438 of about 31,200 functions without data), that zig
rejects `--emit-relocs`, and that BOLT works on the static binary when the host `cc` links it (-0.5 to -3.0% wall in a
short run), and left BOLT for a separate change. This note adds BOLT, a build without zig, the Go fourslash training, a new
`pgo-guard` reference, x86-64 measurements and a run of the release workflow.

## How the build differs from GNU

- **The GNU profile does not fit musl.** A musl build that uses the GNU job's merged profile warns about 29,502
  functions with no profile data (`-Cllvm-args=-pgo-warn-missing-function`). The GNU build with the same profile
  warns about none. PGO matches functions by mangled name, and the crate hashes in those names come from Cargo's
  metadata hash, which includes the target triple. notes/perf-pgo.md found the same between the two macOS targets.
  So musl trains on its own: the instrumented build and `pgo-train.sh` run again for each musl target. Musl with its
  own profile also warns about no functions.
- **No zig.** `zig cc` (0.13.0 as the workflow used, and 0.14.1, 0.15.2 and 0.16.0) rejects
  `-Wl,--emit-relocs`: "unsupported linker arg". BOLT needs those relocations. The build now uses plain
  `cargo build --target <arch>-unknown-linux-musl`. Ubuntu's `musl-tools` provides `musl-gcc`, which compiles
  mimalloc, and rustc links through gcc and GNU ld with its bundled musl CRT objects and `libc.a`. Both musl jobs
  build natively on the GNU jobs' runners (`ubuntu-22.04`, `ubuntu-22.04-arm`), so nothing is cross-compiled. The
  plain build with gcc is the same as the plain build with zig: +0.1-0.3% instructions (table below).
  x86-64 musl links as static-pie (rustc's default for that target); aarch64 musl as a static, non-PIE executable.
- **BOLT on a static binary.** BOLT's instrumentation runtime writes its profile from an exit hook that a static
  binary doesn't have, and `llvm-bolt -instrument` refuses one without `-instrumentation-sleep-time`. With
  that option the runtime forks a watcher that shares the counters. With `-instrumentation-no-counters-clear` and a
  sleep time longer than any run, the watcher writes the whole profile once, within a second of its process
  exiting. `bolt.sh` picks these options when the binary has no program interpreter, and waits for the watchers
  before it merges the profiles. GNU is unchanged.
- **BOLT optimizes tsrs alone on musl.** The watcher inherits its process's file descriptors. A `tsrs-test`
  worker's watcher keeps the worker's output pipe open, and the parent waits for end-of-file before it reaps the
  worker, so the watcher never sees its parent exit. The instrumented conformance run hung at 3,200 of 15,854
  variants with every process idle. The musl job therefore runs `bolt.sh` with `BOLT_TSRS_ONLY=1`. That doesn't
  change tsrs's BOLT profile, which comes from the bench projects in both modes. tsrs's BOLT step still has to
  print byte-identical output to its input on xstate-main and webpack at one and four checkers. The conformance and
  fourslash gates run on GNU only. Before this change musl ran no gates at all.
- **Smoke tests.** The `--version` and exit-code smoke tests run on musl, and so does the ARMv8.0 QEMU run for
  aarch64 musl. The installed-package smoke test doesn't: on the glibc runners the launcher picks the `-gnu` package.
- **Size.** The stripped x86-64 musl binary grows from 23.3 MB to 37.4 MB. The shipped 7.1.0 GNU binary, which
  also has PGO and BOLT, is 35.1 MB. Most of the growth is BOLT's relocated copy of the
  profiled functions (`.text` and `.text.cold`, 7.8 MB) and their second set of unwind tables; the original text stays
  as `.bolt.org.text` (19.8 MB, against 18.6 MB of text in the plain build).

The `pgo-guard` reference was the plain musl binary. It is now a plain release-profile GNU build of the same commit
(`build-reference`, which runs alongside `build`). The guard checks both GNU and both musl binaries against it
(notes/perf-arm64-pgo-bolt.md, "Release guard"). Here, with the x86-64 binaries: musl PGO + BOLT 0.844x, GNU
PGO + BOLT 0.853x, plain musl (zig) 0.914x, all under the 1.25 limit. Since #1131 each check takes about 30 ms, so
these ratios have only millisecond resolution.

## Measurements

Host: Fedora 45, AMD Ryzen 7 255 (8 cores, 16 threads), 27 GiB, idle apart from the runs. rustc 1.101.0 (LLVM 23.1.8),
BOLT from the LLVM 23.1.8 release. All binaries were built from `a8d9f7c9` with `--features tsrs_cli/noembed`.
The musl builds ran in a rootless `ubuntu:22.04` container with `musl-tools` 1.2.2 (the CI runner's image). The
training ran on the host with the workflow's scripts and the bench projects from `bench/projects.json`.

| arm | build |
| --- | --- |
| musl plain (zig) | the old `build-musl` job: `cargo zigbuild --release`, zig 0.13.0, cargo-zigbuild 0.25.1 |
| musl plain (gcc) | `cargo build --release` with `musl-gcc`, no profile |
| musl pgo | the new job's `-Cprofile-use` + `--emit-relocs` build (`tsrs.prebolt`) |
| musl pgo+bolt | musl pgo after `bolt.sh` with `BOLT_TSRS_ONLY=1`: what the job ships |
| gnu pgo+bolt | the GNU job's steps, `bolt.sh` with `BOLT_TSRS_ONLY=1` |
| gnu plain | `cargo build --release`, no profile (the new guard reference) |

Every run: `tsrs -p <project> --noEmit --incremental false --pretty false`, `TSRS_LIB_PATH` set to the same library
directory. All six binaries printed byte-identical output and exit codes on all six projects, in default mode and with
`--checkers 1 --singleThreaded --fast` (vscode 361 lines, webpack 1,024, typeorm 31; the other three are clean).
xstate-main and webpack are in the training set.

### Instructions, single-threaded

`perf stat -e instructions:u`, `--checkers 1 --singleThreaded --fast`. Arms alternate, with the order reversed in the
second round. The table gives the lower of two rounds; the rounds differ by at most 0.02%.

| project | musl plain (zig) | musl plain (gcc) | musl pgo | musl pgo+bolt | change | gnu pgo+bolt | gnu plain |
| --- | --- | --- | --- | --- | --- | --- | --- |
| vscode | 71.35 G | 71.46 G | 60.02 G | 59.98 G | **-15.9%** | 58.35 G | 69.74 G |
| webpack | 9.14 G | 9.16 G | 7.67 G | 7.67 G | **-16.1%** | 7.52 G | 9.00 G |
| typeorm | 5.59 G | 5.60 G | 4.75 G | 4.75 G | **-15.0%** | 4.50 G | 5.35 G |
| xstate-main | 4.90 G | 4.91 G | 4.21 G | 4.21 G | **-14.1%** | 4.08 G | 4.78 G |
| mui-docs | 27.36 G | 27.43 G | 24.41 G | 24.39 G | **-10.9%** | 22.99 G | 26.01 G |
| date-fns | 2.84 G | 2.85 G | 2.46 G | 2.46 G | **-13.6%** | 2.32 G | 2.72 G |

musl pgo+bolt is 2.0-6.1% above gnu pgo+bolt, and gnu plain is 1.7-5.2% below musl plain (gcc), with the same
projects at the high end. As on GNU, BOLT
leaves instructions alone (at most -0.1%). Its gain is layout, which shows in wall time.

### Wall time and peak RSS, default checkers

Hyperfine 2.0.0, `-N`, 2 warmups and 6 runs per arm per round, 2 rounds with the arm order reversed; medians of
the 12 runs. "change" is musl pgo+bolt against musl plain (zig).

Default mode:

| project | musl plain | musl pgo | musl pgo+bolt | change | gnu pgo+bolt | RSS plain | RSS pgo+bolt | RSS change |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| vscode | 2.90 s | 2.45 s | 2.36 s | **-18.7%** | 2.31 s | 1687 MiB | 1691 MiB | +0.2% |
| webpack | 370 ms | 313 ms | 300 ms | **-19.0%** | 295 ms | 345 MiB | 345 MiB | +0.2% |
| typeorm | 243 ms | 207 ms | 196 ms | **-19.5%** | 187 ms | 209 MiB | 211 MiB | +0.9% |
| xstate-main | 248 ms | 215 ms | 200 ms | **-19.6%** | 195 ms | 214 MiB | 212 MiB | -0.9% |
| mui-docs | 1.30 s | 1.16 s | 1.13 s | **-12.6%** | 1.09 s | 956 MiB | 959 MiB | +0.4% |
| date-fns | 136 ms | 119 ms | 115 ms | **-15.3%** | 109 ms | 162 MiB | 167 MiB | +3.6% |

`--fast`:

| project | musl plain | musl pgo | musl pgo+bolt | change | gnu pgo+bolt | RSS plain | RSS pgo+bolt | RSS change |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| vscode | 1.46 s | 1.26 s | 1.22 s | **-16.7%** | 1.19 s | 1847 MiB | 1849 MiB | +0.1% |
| webpack | 232 ms | 197 ms | 192 ms | **-17.4%** | 187 ms | 442 MiB | 441 MiB | -0.2% |
| typeorm | 160 ms | 144 ms | 140 ms | **-12.6%** | 127 ms | 234 MiB | 236 MiB | +1.1% |
| xstate-main | 156 ms | 140 ms | 130 ms | **-16.9%** | 128 ms | 226 MiB | 226 MiB | -0.1% |
| mui-docs | 1.06 s | 964 ms | 940 ms | **-11.4%** | 904 ms | 1302 MiB | 1306 MiB | +0.3% |
| date-fns | 107 ms | 99 ms | 96 ms | **-10.2%** | 90 ms | 163 MiB | 167 MiB | +2.2% |

User time falls by 14-23%. BOLT accounts for 2-7% of the wall time on top of PGO. The 4-5 MiB that date-fns gains
is roughly constant across projects. gnu pgo+bolt shows the same 167 MiB there, so it comes from the larger PGO + BOLT
binary, not from musl.

## CI verification

A `Release` dry run on a fork, from a branch that only relaxed the `version` job's repository check, passed every
job on 2026-12-27. Both musl jobs ran the full pipeline. aarch64 musl, which was never built locally, trained
(Go fourslash 4243 pass), passed BOLT with byte-identical output, and ran on the emulated ARMv8.0 CPU. Each musl job
took 17-21 min, in parallel with GNU's 25-28 min. `pgo-guard` against the plain GNU reference: x86_64-gnu 0.780,
x86_64-musl 0.803, aarch64-gnu 0.857, aarch64-musl 0.848 (limit 1.25). Performance on aarch64 musl with
BOLT was not measured here; #983 has PGO-only numbers.

## Reproducing

The `ubuntu:22.04` image with `musl-tools cmake make gcc g++ git binutils`, the toolchain and the checkout mounted.
In it, the workflow's instrumented build and final build with `--target x86_64-unknown-linux-musl`. On the host,
`pgo-train.sh`, `llvm-profdata merge` and `BOLT_TSRS_ONLY=1 bolt.sh`, with `llvm-bolt` and `merge-fdata` from the LLVM
release that matches rustc's LLVM. For the profile check, the final build with `-Cllvm-args=-pgo-warn-missing-function`,
counting "no profile data" warnings.
