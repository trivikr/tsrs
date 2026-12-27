# perf-flow-declaration-name-check: skip reference matching against unrelated declarations

Found while profiling flow walks after evaluating pingdotgg/ts-rust's checker caches. Base: main at 53c59aae.

## Profile: flow walk overhead (t3code apps/server)

Frame-pointer release build, `perf record -e instructions:u --call-graph=fp`, `--singleThreaded`. Samples under
`get_flow_type_of_reference_ex` are 10.1% of all instructions. Bucketed by the innermost flow frame and what it calls:

| bucket | share of all |
| --- | ---: |
| the walk itself (self time in flow code) | 5.1% |
| narrowing and type operations (`narrow_type*`, `get_narrowed_type`, ...) | 3.1% |
| nested checking (`get_type_of_expression` from initial or assigned types, effects signatures) | 0.9% |
| other | 0.9% |

The walk's 5.1% self time: `get_type_at_flow_node` (with the inlined step) 2.1%, `is_matching_reference` 1.2%, memo
bookkeeping about 1.4% (key 0.85%, store 0.32%, fill 0.13%, lookups and frames inlined in the loop about 0.4%),
`get_flow_type_of_reference_ex` 0.5%. Inline resolution of `get_type_at_flow_node`'s samples (addr2line on each
sampled address) is diffuse: no line costs more than 0.16% of the run.

Counts (temporary atomic counters, apps/server / apps/web / webpack):

| | apps/server | apps/web | webpack |
| --- | ---: | ---: | ---: |
| walks | 1.86 M | 1.07 M | 0.28 M |
| steps | 10.2 M | 7.1 M | 1.8 M |
| one-step walks | 984 k | 532 k | 107 k |
| frames | 3.73 M | 2.71 M | 0.71 M |
| memo fills | 2.20 M | 1.81 M | 0.50 M |
| entry lookups / hits | 3.61 M / 590 k | 2.56 M / 433 k | 690 k / 103 k |
| hashed keys (property access references) | 608 k | 258 k | 58 k |
| of which repeat the same (node, types, container) | 219 k | 82 k | 11 k |
| `is_matching_reference` calls / true | 10.5 M / 588 k | 7.6 M / 350 k | 1.8 M / 109 k |

The memo is worth its bookkeeping. `TSRS_FLOW_MEMO=0` against the default, single-threaded instructions:
apps/server +8.3% (61.52 -> 66.60 G), apps/web +6.4%, client-runtime +4.8%, webpack +4.3%, Compiler +2.3%, xstate
-0.15%.

`is_matching_reference` by (source kind -> target kind) on apps/server: Identifier -> VariableDeclaration or
BindingElement 5.78 M, PropertyAccess -> VariableDeclaration or BindingElement 1.35 M, Identifier -> Identifier 0.97 M,
PropertyAccess -> Identifier 0.54 M, Identifier -> PropertyAccess 0.52 M; everything else is below 0.4 M each. So
two thirds of the calls are a walk passing a `const`/`let` declaration (an assignment flow node).
`get_type_at_flow_assignment` asks `is_matching_reference(reference, decl)`, then `contains_matching_reference`, which
asks it again for every prefix of a dotted reference. For a reference that is a chain of plain property accesses
on an identifier or `this`, all of these answers are false unless the declaration's name equals the chain's root
identifier, and when the names differ none of them resolves a symbol.

Leads, not measured:

- Caching the reference part of hashed memo keys: at most 36% of the hashed keys repeat, so at most about 0.17%.
- One-step walks (53% of walks) still pay for the key, the frame and the entry lookup. Skipping these needs the
  step to run before the entry consult, which changes which frames consume what (notes/flow-memo.md); not tried.
- The `shared_flows` linear scan is 6.5 M iterations on apps/server, too few to matter.

## The change (flow.rs, `is_unrelated_declaration`)

`get_type_at_flow_assignment` skips `is_matching_reference` and `contains_matching_reference` when both must be
false: the reference is an identifier, `this` or a chain of property accesses on one, the assignment node is a
variable declaration or binding element with an identifier name, and that name is not the chain's root identifier
(or the root is `this`). For such a reference both functions compare only the root against the declaration, by name,
before resolving anything (flow.go's `isMatchingReference` checks the name first for the same reason). The skip
resolves and creates nothing, and the `for...in` check after them still runs. Element accesses and parenthesized
roots go through `is_matching_reference_slow`, which can resolve, so they keep the full path.

## Results

Output: `--extendedDiagnostics` (diagnostics, symbol, type and instantiation counts) identical to main on the 8
catalog projects in default mode and in the fast preset single-threaded; fast-preset diagnostics identical with the
default checkers (the fast preset's counts vary from run to run with several checkers, for main too).
`tsrs-test run --suite all --baselines all`: 0 fail, 0 crash, only the known differences; the 12 stress tests that
time out in the dev build pass with `--timeout 600`. `tools/regressions.sh` passes.

Against main, three interleaved runs, medians; instructions single-threaded, peak RSS with the default checkers:

| project | instructions | Δ | peak RSS MiB |
| --- | ---: | ---: | ---: |
| t3code apps/server | 62.856 -> 62.471 G | -0.61% | 2016 -> 2015 |
| t3code apps/web | 37.592 -> 37.336 G | -0.68% | 1252 -> 1246 |
| t3code client-runtime | 16.453 -> 16.407 G | -0.28% | 629 -> 634 |
| Compiler | 1.511 -> 1.511 G | -0.02% | 78 -> 77 |
| Compiler-Unions | 2.687 -> 2.686 G | -0.01% | 80 -> 79 |
| xstate | 5.031 -> 5.031 G | 0.00% | 220 -> 218 |
| drizzle | 4.921 -> 4.920 G | -0.01% | 355 -> 357 |
| webpack | 9.310 -> 9.260 G | -0.54% | 352 -> 351 |

Wall time is within code-layout noise and is not claimed. Hyperfine 2.0.0 (15 runs, 2 warmups, single-threaded)
measured the change at +1.3% on apps/server and +0.9% on apps/web against main, but at -0.7% and -1.2% when applied on
top of another checker change. Ten interleaved single-threaded runs on apps/web show why: main 4.814 s, main with this
change 4.843 s, the other change alone 4.884 s (0.11% fewer instructions than main), both changes 4.800 s (median of
each). Rebuilds move wall time by about ±1.5% independently of instructions retired. Peak RSS moves within run-to-run
noise.

## PGO across the catalog

The bar for landing a change this small is a repeatable drop on most `bench/projects.json` projects, or a wall-time
gain on one project, measured on PGO builds (release.yml's steps, without BOLT). Two release builds of the same commit
already differ by up to about ±0.4% instructions per project, which is the size of this change.

Setup: base is main at 53c59aae, candidate is 53c59aae plus this change. Each was built instrumented, trained on its
own code with `.github/scripts/pgo-train.sh` (both fourslash gates 4243 pass / 408 skip, 8 profiles each), merged
with `llvm-profdata` and rebuilt with `-Cprofile-use` (rustc 1.100.1, x86_64-unknown-linux-gnu, `noembed`). All 22
projects, 1 warmup round then 7 interleaved rounds (A, B per project and configuration), medians. Configurations:
default mode single-threaded (instructions and wall), default mode with 4 checkers (wall, peak RSS), `TSRS_FAST=1`
with 4 checkers (wall). Output was identical on all 22 projects: diagnostics and `--extendedDiagnostics` counts
single-threaded, diagnostics with 4 checkers in default and fast mode. The last column is the same change without
PGO (plain release builds, one single-threaded run each).

| project | PGO instr (ST) | PGO wall ST | PGO wall 4 checkers | PGO wall fast 4 | PGO peak RSS | no-PGO instr |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| vscode | +0.10% | +0.26% | +0.97% | +0.28% | -0.10% | -0.18% |
| xstate-main | +0.24% | -0.18% | -0.49% | -0.58% | -0.07% | 0.00% |
| webpack | -0.05% | -0.46% | +0.33% | +0.77% | 0.00% | -0.54% |
| mui-docs | +0.02% | -0.24% | +0.34% | +0.64% | -0.08% | -0.01% |
| Compiler | +0.19% | +0.74% | +1.54% | +1.54% | +2.46% | -0.02% |
| Compiler-Unions | +0.06% | 0.00% | 0.00% | 0.00% | +0.63% | -0.01% |
| cal-diy | +0.09% | -0.04% | -0.30% | -1.95% | +0.39% | -0.13% |
| formbricks-web | +0.12% | -0.20% | -0.22% | +0.33% | +0.04% | -0.08% |
| supabase-studio | +0.06% | -0.32% | +1.55% | -0.16% | -0.03% | -0.19% |
| t3code-server | +0.02% | -0.09% | -0.59% | 0.00% | -0.23% | -0.71% |
| mikro-orm | +0.49% | +0.69% | +0.13% | +1.78% | +0.26% | 0.00% |
| next-packages-next | +0.08% | 0.00% | +1.31% | +1.41% | +0.29% | -0.16% |
| next-root | +0.15% | +0.33% | +0.26% | -0.28% | -0.15% | -0.01% |
| storybook | +0.08% | -0.13% | +0.66% | +0.78% | -0.08% | -0.05% |
| nuxt | +0.06% | +0.12% | +1.42% | +0.40% | -0.54% | -0.06% |
| playwright | +0.11% | -0.16% | 0.00% | 0.00% | +0.40% | -0.06% |
| drizzle-orm | +0.36% | +0.20% | +0.39% | -0.99% | +0.60% | -0.01% |
| typeorm | +0.17% | +0.17% | +0.52% | -0.56% | -0.33% | +0.02% |
| date-fns | -0.03% | -0.70% | -0.88% | +0.96% | +0.61% | -0.03% |
| opencode-core | +0.72% | -0.15% | +1.11% | +1.47% | -0.10% | -0.18% |
| lobehub | +0.22% | -0.12% | -0.08% | +0.39% | -0.12% | -0.10% |
| sentry | +0.02% | +0.83% | +0.49% | +0.59% | +0.11% | -0.18% |

Absolute PGO values, base: t3code-server 29.496 G instructions, 3.461 s single-threaded, 1.868 s with 4 checkers,
1151 MiB; webpack 7.769 G, 0.868 s, 0.304 s, 355 MiB; lobehub 126.574 G, 14.869 s, 6.550 s, 3561 MiB.

Without PGO the change retires fewer instructions on 19 of 22 projects, but only t3code-server (-0.71%) and webpack
(-0.54%) move by more than 0.2%. With PGO the saving is gone: instructions rise on 20 of 22 projects (by 0.02% to
0.72%), wall time moves within about ±2% with no consistent direction in any configuration, and peak RSS is
unchanged. PGO's per-build inlining and layout decisions outweigh the work the check saves. Not proposed upstream;
revisit only if the flow walk changes so that these calls cost more (for example if `is_matching_reference` stops
being inlined into the walk).
