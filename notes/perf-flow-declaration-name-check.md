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
