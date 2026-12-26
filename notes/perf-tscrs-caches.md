# perf-tscrs-caches: which tsc-rs checker caches are worth porting

tsc-rs (pingdotgg/ts-rust, `crates/ts_goport/src/checker/`) keeps several checker caches that typescript-go and tsrs
do not. This note counts, for each one, how much single-threaded checker work it could save here before any port,
and records what was tried. Base: main `53c59aae`.

## Setup

- Linux x86-64 (AMD Ryzen 7 255), 16 threads. The counts were taken before `perf`, `hyperfine` and `/usr/bin/time`
  were installed, so a 40-line C wrapper around `perf_event_open` (`instructions:u`, inherited by threads) and `wait4`
  (peak RSS) measured whole runs; the profile and the final timings use perf and Hyperfine 2.0.0. Release
  profile as in `Cargo.toml` (fat LTO, one codegen unit, no PGO or BOLT), baseline and candidate built the same way.
- Counting build: temporary hooks (not kept) read a per-thread `instructions:u` counter around the regions each cache
  would skip, outermost call only. The per-read cost (about 60 instructions) and the hook bookkeeping (about 250
  instructions per flow walk plus 30 per step) were subtracted where it mattered.
- Projects: t3code `apps/server`, `apps/web`, `packages/client-runtime` (commit `31aba624e1`), and from
  `bench/projects.json` Compiler, Compiler-Unions, xstate-main, drizzle-orm and webpack. date-fns (`pkgs/core`) was
  prepared but its project only references others and checks almost nothing, so it is left out.

Single-threaded `--noEmit` totals on the base: apps/server 62.86 G instructions, apps/web 37.59 G, client-runtime
16.45 G, Compiler 1.51 G, Compiler-Unions 2.69 G, xstate 5.03 G, drizzle 4.92 G, webpack 9.31 G.

## Counts

### 1. Flow walk skip (`flow_skip.rs`, Bun's `is_never_narrowed`)

A walk is "inert" when it returns the declared type and creates no type, symbol or signature, instantiates nothing
and adds no diagnostic. A walk is "clean" when it is inert and no `isMatchingReference` on it answered true, which is
close to the walks whose path mentions the reference nowhere, the ones the index can prove inert. Instructions of the
maximal such walks (a walk inside a counted one is not counted again):

| project | inert | clean | clean walks of 32+ steps |
| --- | ---: | ---: | ---: |
| apps/server | 4.71 G (7.5%) | 2.60 G (4.1%) | ~0.49 G (0.8%) |
| apps/web | 3.50 G (9.3%) | 1.94 G (5.2%) | ~0.66 G (1.8%) |
| client-runtime | 0.97 G (5.9%) | 0.55 G (3.3%) | |
| Compiler | 0.18 G (11.7%) | 0.10 G (6.5%) | ~0.004 G (0.3%) |
| Compiler-Unions | 0.23 G (8.4%) | 0.09 G (3.2%) | |
| xstate | 0.08 G (1.6%) | 0.05 G (0.9%) | |
| drizzle | 0.07 G (1.4%) | 0.05 G (0.9%) | |
| webpack | 0.90 G (9.6%) | 0.52 G (5.5%) | ~0.12 G (1.3%) |

Most clean walks are short. On apps/server 822k of 1.35M clean walks take one step, at about 600 instructions each
once the hooks are subtracted: the fixed cost of a walk (flow state, memo key, frames) or a flow-memo hit at its
first node. tsc-rs tests only walks of at least `MIN_STEPS` = 32 steps, plus shorter ones whose root may move to the
containing function, because the test itself costs about as much as a short walk. Its gain here is therefore bounded
by the last column plus those container-crossing short walks, less the cost of building the index: around 1% on the
t3code projects and webpack, nothing elsewhere. The skip built in round 4 measured -0.40% / -0.61% on a large private
monorepo (notes/perf-icount-round4.md, "Left out of this branch", #282); its branch is not on this remote.

The larger share is the fixed cost of short walks (about 1.75 G, 2.8%, on apps/server for clean walks of 1-31
steps). That is tsrs's own walk overhead, not something a tsc-rs cache removes.

### 2. Second inference walk (`infer_visits.rs`)

`inferTypeArguments` walks the contextual type into the return type twice. The second walk from the same source type
(`returnSourceType` equal to `inferenceSourceType`) costs 185 M on apps/server (0.3%), 118 M on apps/web (0.3%),
39 M on drizzle (0.8%) and 83 M on Compiler-Unions (3.1%).

Tried: storing the first walk in the existing inference memo (`infermemo.rs`) even before its target is marked, so the
second can hit. No change: +0.01% to +0.05% instructions, because those first walks create types (186 of them on
Compiler-Unions had effects) and the memo may not store them. Replaying them would need tsc-rs's per-call record of
which calls in a walk left the checker unchanged, a rewrite of the walk's bookkeeping. Rejected.

### 3. JSX `LibraryManagedAttributes` for intrinsic elements (`managed_memo.rs`)

apps/web: 51k evaluations, 1.08 G (2.9%); evaluations with a key seen before 0.75 G (2.0%), of which intrinsic
elements 0.64 G (1.7%). xstate 14 M (0.3%). Zero on the projects without JSX. Fast mode (`TSRS_FAST=1`) still pays
1.05 G on apps/web.

Each evaluation creates a fresh signature type for the element and about 26 types under it. A hit skips creating them,
so type ids and the `--extendedDiagnostics` counters change (tsc-rs adds the counts back instead). Under the precedent
of the union front cache this belongs in the fast preset only. Not ported yet.

### 4. Tag-discriminated conditional types (`tag_memo.rs`)

apps/server spends 3.8 G (6%) in three `R extends Rpc<Tag, infer ...> ? ... : never` roots from effect's `Rpc.d.ts`
that answer `never`, 32k evaluations each (per-root inclusive counts). Nothing comparable elsewhere.

The fast preset already removes this cost: `try_distribute_conditional_by_ref_arg` (checker_11.rs) skips the members
whose literal tag rules them out, and with `TSRS_FAST=1` the three roots no longer show up (apps/server 58.0 G
against 62.9 G). In default mode the memo would skip instantiations and type creation, which Go-compatible history
does not allow. Not ported.

### 5. Smaller memos

- `isConstTypeVariable` memo (`checker_p15.rs`): built and measured, see below; not landed.
- Matching-reference memo (`flow_p2.rs`): `isMatchingReference` makes about 1.9 G on apps/server once the hooks are
  subtracted, nearly all of it inside the flow walks counted in 1. tsrs already has a fast path for the identifier
  case (`is_matching_reference` / `is_matching_reference_slow`). Not measured separately.
- `getAliasForSymbolInContainer` searches and the import loop in symbol accessibility: under `--noEmit` they hardly
  run (drizzle 1,419 calls / 18 M instructions, the t3code projects none).
- The alias target kept on the symbol: not counted.

## Built, not landed: `isConstTypeVariable` memo

Keys the answer by (type, depth) for unions and intersections of at least 4 members and for conditional types. It
stores an answer only when the walk created and instantiated nothing, added no diagnostic, did not start inside an
instantiation, read no transient state (flow memo taint frame) and did no flow work, the same rules as the inference
memo, so it is on in every mode. `TSRS_CONST_VAR_MEMO=0` / `shadow`.

Not landed: -0.28% on apps/server and -0.22% on xstate, flat elsewhere, for a new module and a mode switch. The
description above is enough to rebuild it if a workload makes `isConstTypeVariable` hot.

Shadow mode (with `TSRS_INFER_MEMO=shadow`): no panic on Compiler, Compiler-Unions, drizzle, xstate, client-runtime and
webpack.

Three interleaved runs, medians; instructions single-threaded, wall and peak RSS with the default checker count:

| project | instructions | Δ | wall (default) | Δ | peak RSS MiB | Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| apps/server | 62.856 -> 62.682 G | -0.28% | 4.525 -> 4.422 s | -2.3% | 2012 -> 2013 | 0.0% |
| apps/web | 37.593 -> 37.587 G | -0.01% | 2.158 -> 2.151 s | -0.3% | 1253 -> 1250 | -0.2% |
| client-runtime | 16.453 -> 16.444 G | -0.05% | 1.039 -> 1.039 s | 0.0% | 630 -> 633 | +0.6% |
| Compiler | 1.511 -> 1.511 G | +0.02% | 0.077 -> 0.078 s | +1.3% | 77 -> 77 | +0.3% |
| Compiler-Unions | 2.687 -> 2.687 G | +0.01% | 0.111 -> 0.112 s | +0.9% | 81 -> 82 | +1.4% |
| xstate | 5.031 -> 5.020 G | -0.22% | 0.247 -> 0.246 s | -0.4% | 221 -> 220 | -0.5% |
| drizzle | 4.921 -> 4.922 G | +0.01% | 0.297 -> 0.294 s | -1.0% | 356 -> 359 | +0.8% |
| webpack | 9.310 -> 9.314 G | +0.04% | 0.369 -> 0.368 s | -0.3% | 353 -> 353 | 0.0% |

Instructions are repeatable to about 0.01%. Wall and RSS moves under about 1.5% are run-to-run noise on this machine.

## Profile (perf, apps/server and apps/web)

`perf record -e instructions:u -c 1000000 --call-graph=fp --user-callchains` on a release build with
`-C force-frame-pointers=yes` and line tables. `cycles:u` does not open on this AMD host at
`perf_event_paranoid` 2, and without `--user-callchains` perf also asks for kernel callchains and fails; DWARF
unwinding stops after a few frames because the checker's stacks are deeper than the 64 KB copy limit.

Inclusive share of instructions:

| | apps/server | apps/web |
| --- | ---: | ---: |
| `getFlowTypeOfReference` | 10.1% | 10.0% |
| `forEachYieldExpression` traversal | 19.4% (1.0% self) | 1.4% |
| parse | 7.3% | 8.7% |
| bind | 4.4% | 5.4% |

Self time under the flow walks on apps/server: `getTypeAtFlowNode` 2.1%, `isMatchingReference` 1.2%, flow memo
bookkeeping (key hashing, store, fill, root symbol) about 1.0%, narrowing proper well under 1%.

84% of the yield traversal's self time came from `isContextSensitive`: overload resolution asks it of the same
`Effect.gen` callback for every candidate and pass, and for a generator it walks the whole body for yield
expressions (and return statements) each time, as Go does.

## Landed: `isContextSensitiveFunctionLikeDeclaration` memo (checker_15.rs)

The answer depends on the syntax tree alone, so it is kept per node id (`ast::get_node_id`, never reused, so freed
leaf files cannot alias an entry). Exact in every mode. Diagnostics byte-identical to the base on all eight projects
with one and with the default checkers; `--extendedDiagnostics` Identifiers/Symbols/Types/Instantiations identical
on apps/server.

Against the base alone (three interleaved runs, medians; instructions single-threaded, peak RSS default checkers):

| project | instructions | Δ | peak RSS MiB |
| --- | ---: | ---: | ---: |
| apps/server | 62.856 -> 61.696 G | -1.85% | 2017 -> 2019 |
| apps/web | 37.591 -> 37.549 G | -0.11% | 1258 -> 1251 |
| client-runtime | 16.453 -> 16.406 G | -0.29% | 627 -> 627 |
| Compiler | 1.511 -> 1.511 G | +0.01% | 78 -> 78 |
| Compiler-Unions | 2.687 -> 2.687 G | 0.00% | 81 -> 81 |
| xstate | 5.031 -> 5.027 G | -0.07% | 220 -> 219 |
| drizzle | 4.921 -> 4.921 G | -0.01% | 356 -> 357 |
| webpack | 9.310 -> 9.309 G | -0.02% | 354 -> 352 |

Wall time on apps/server is flat within noise. Hyperfine 2.0.0, 15 runs after 2 warmups: single-threaded 8.079 ±
0.018 s -> 8.067 ± 0.036 s. With the default checkers, hyperfine's sequential runs drifted with the machine's load
(4.463 ± 0.021 -> 4.519 ± 0.046 s, the candidate measured last as the load rose), so they were redone as 12
interleaved pairs: median 4.481 s -> 4.449 s, ranges 4.433-4.578 and 4.398-4.548 s. The skipped work is cheap,
cache-resident instructions, so wall time moves far less than the instruction count.
