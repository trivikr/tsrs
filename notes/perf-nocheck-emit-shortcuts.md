# `--noCheck` emit: skip the checks the const-enum inliner and import elision cannot use

Measured 2026-12-26 at `a8d9f7c9` (main after #1536) on the Fedora x86-64 box (Ryzen 7 255, 16 threads).

## Finding

`--noCheck` JavaScript emit was slower than a full type check: with the published tsrs 7.1.0, vscode `src` took
11.0 s single-threaded with `--noCheck --outDir x --sourceMap`, against 8.4 s for `--noEmit`. tsgo 7.1.2 has the same shape (23.0 s and 19.1 s).
In a `perf record` of the `--noCheck` run, transforms took 57.6% and 42.3% of the whole run was the checker
working for two transformers:

- Import elision, 31.9% of the run. `EmitResolver::mark_linked_references_recursively` (Go
  `MarkLinkedReferencesRecursively`) walks the file, and for each property access `a.b`,
  `markPropertyAliasReferenced` calls `checkExpressionCached(a)` to find out whether `b` is a const enum. That
  includes flow analysis of `a`.
- The const-enum inliner, 13.4%. `Checker::get_constant_value` calls `checkExpressionCached` on every property and
  element access whose resolved symbol is not set yet. Under `--noCheck` none are set, so every access is fully
  checked.

Without `--noCheck`, checking has already set the resolved symbols, so the inliner skips its check. Import
elision still checks `a` there, and so does this change, since the flag stays off (below).

Nothing in notes/ or docs/RUST.md had tried this. notes/perf-round2-followups.md mentions `--noCheck` only for the
declaration transformer's closures. docs/EMIT.md ("Known limitations") notes that the inliner checks property
accesses, but only because it moves where a diagnostic is reported.

## Change

Both shortcuts check `Checker::emit_only_no_check`, which `Program::emit` sets for each file it transforms. The
flag is on only when all of these hold:

- The caller sets `EmitOptions::checkers_unused_after_emit`: the command line's non-incremental emit
  (`tsrs_execute::tsc::emit`) and the test harness's plain emit do; the incremental builder, `tsc -b`, the API and
  the language server don't.
- `--noCheck` is set, so no semantic diagnostics are reported. tsc collects global diagnostics before emit, so
  checks skipped during emit can't change them.
- There is no declaration output, no `incremental` or `composite`, and the emit is not `EmitOnlyDts` or builder
  signatures. Declaration output and declaration diagnostics can depend on the order in which the checker did its
  work (CONTRIBUTING.md, "TypeScript itself has known diagnostic differences when checker count or file order
  changes").
- There is no `--diagnostics`, `--extendedDiagnostics` or `--generateTrace`. Those print type and symbol counts,
  and the skipped checks would have created types.
- The program uses its own checker pool.

1. **Import elision** (`mark_property_alias_referenced`, checker_14.rs). On the marking walk's path (no
   `parent_type`), every remaining branch ends in `mark_alias_referenced(parent_symbol, ..)` or in nothing. That
   call does nothing when `parent_symbol` is not a non-local alias, or is an alias already marked referenced. #1302
   added that early return to `mark_alias_referenced`, and its own shortcut for the checker's path (with
   `parent_type`), for the same reason. In those cases, the walk now returns before checking `a`. For an alias
   that is not marked yet, nothing changes.
2. **Const-enum inliner** (`get_constant_value`, services.rs). Before the check, `access_cannot_be_const_enum_member`
   decides whether the result is `None` whatever the check would resolve. `get_constant_value` returns a value only
   for a symbol with `EnumMember` whose declaration is in a `const enum`, and that symbol comes from one of two
   places:
   - The access's resolved symbol. Checking sets it from `getPropertyOfType(type, name)` (Go `checker.go:11649`
     for a property access, `28143` for an element access), and every symbol table that holds an enum member keys
     it by the member's own name. Those tables are the enum's exports, spread copies (`getSpreadSymbol` returns the
     same symbol), and a union or intersection with a single property. Mapped types, synthetic union properties
     and aliases make new symbols without `EnumMember`, and a namespace object's alias export stays an alias
     (`symbolIsValue`). So for the access to be a const enum member, its property name must name some const enum
     member. A property access uses its name. An element access uses its argument's literal type, which for a
     string literal or a template without substitutions is the literal's text. Numeric and bigint literals count
     as a possible match when some member name starts with a digit or is `Infinity` or `NaN`. Any other argument
     always takes the check.
   - When checking resolves nothing, `resolve_entity_name` of an entity name expression. That can follow an alias
     whose name differs from the member's (`export import B = E.A`), so the shortcut runs that same call (it
     resolves symbols only and does not check). If it finds an enum member, the access takes the check.

   The set of names is built once per checker (`collect_const_enum_member_names`). It walks every program file
   whose text contains `enum`, or `\u` (an escaped keyword), and collects the bound symbol names of the members of
   every enum declaration that `is_enum_const`, the test `get_constant_value` applies. When the program has no
   const enum, every access skips the check.

### Why the output is the same

The value each shortcut returns, or the alias each one marks, is the one the full path would produce, as argued
above. The only other difference is what the skipped check would have done along the way: cached types and flow
results, created types, diagnostics, and checking reached from it (`getTypeOfSymbol` of `a` can check an
initializer or infer a return type).

- Diagnostics: none are reported under `--noCheck`, and global diagnostics are collected before emit.
- Types and their ids: nothing that reads them is on (no declarations, statistics or trace). The JavaScript
  transforms don't print types.
- Alias marks from incidental checking. Checking `a` can mark an alias referenced in another file, and the program
  then elides that file's imports differently only if that file's own `MarkLinkedReferencesRecursively` would not
  have marked it. tsgo depends on that walk alone for the same file in the same run whenever the other file is
  emitted first, or on another checker. So output that changed here would also change with tsgo's file order and
  checker count, the same class of difference tsrs already accepts from its default checker assignment
  (docs/DEFAULTS.md, `TSRS_CHECKER_ASSIGNMENT`). None of the checks below found one.

## Results with PGO, all 22 bench projects

Measured 2026-12-27 on the same machine, on this change rebased onto `4e41eb73`. Three binaries were built the way
`release.yml` builds them (instrumented ThinLTO build, `.github/scripts/pgo-train.sh`, fat LTO with the merged
profile), without the BOLT step: base, head, and base again with its own training run ("base 2"). Base 2 against base
is the noise floor, since only the profile differs. Runs strictly alternate between the three; each figure is a median
(instructions: 2 runs, single-threaded; wall and peak RSS: 7 runs with the default checkers, 5 single-threaded).

`--noCheck --outDir x --sourceMap` + JS-only flags (below), the seven projects that change:

| project | instructions | wall, single-threaded | wall, default checkers | peak RSS, default checkers |
| --- | ---: | ---: | ---: | ---: |
| mikro-orm | 28.38 G, **-59.1%** | 3.31 s, **-64.2%** | 1.233 s, **-69.7%** | 960 MiB, **-66.1%** |
| Compiler-Unions | 2.59 G, **-27.8%** | 0.244 s, **-25.5%** | 0.128 s, **-23.6%** | 112 MiB, -4.5% |
| typeorm | 7.77 G, **-21.9%** | 1.073 s, **-23.4%** | 0.230 s, **-28.3%** | 209 MiB, -2.4% |
| webpack | 8.35 G, **-17.0%** | 0.906 s, **-20.3%** | 0.255 s, **-28.8%** | 297 MiB, -9.7% |
| vscode | 94.99 G, **-14.4%** | 10.84 s, **-22.2%** | 2.495 s, **-37.0%** | 1675 MiB, **-15.3%** |
| next-root | 9.44 G, **-14.0%** | 1.170 s, **-16.7%** | 0.250 s, **-22.4%** | 320 MiB, -8.7% |
| Compiler | 2.26 G, **-10.5%** | 0.233 s, **-14.5%** | 0.117 s, **-10.9%** | 117 MiB, -5.3% |

Values are base, then head's change. On these rows base 2 is within 0.1% of base for instructions, 1.5% for wall and
2.5% for peak RSS. The other 15 projects are within 0.1% in instructions.

Only vscode takes this path with its own config. webpack and next-root set `noEmit`; mikro-orm, typeorm, Compiler and
Compiler-Unions set `declaration` (mikro-orm also `incremental`), so they gain only when run JS-only, as here.

Paths that never turn the flag on, all 22 projects:

- Instructions: check + emit is within 0.05% of base, `--noEmit` within 0.11%.
- `--noEmit` wall, default checkers: head -2.6% to +0.7%, base 2 -2.6% to +0.7%. vscode is -1.1% (base 2 -1.9%), and
  single-threaded -1.3% (base 2 -1.0%). The +1% that the non-PGO builds below showed on vscode does not appear.

Emitted files are identical between base and head on all 22 projects, for `--noCheck` and check + emit.

## Results without PGO

Release builds with `debug=true, strip=false`, base `a8d9f7c9` against this change. Instructions are `perf stat -e
instructions:u` with `--singleThreaded`; peak RSS is `/usr/bin/time` with the default checkers. Each figure is the
median of 3 interleaved runs. "JS-only flags" are `--noEmit false --declaration false --emitDeclarationOnly false
--incremental false`, so that every project takes the JavaScript-only path.

`--noCheck --outDir x --sourceMap` + JS-only flags:

| project | instructions base → head | peak RSS base → head (MiB) | why |
| --- | --- | --- | --- |
| vscode | 110.64 G → 93.78 G (**-15.2%**) | 1688 → 1433 (**-15.1%**) | |
| webpack | 9.81 G → 8.05 G (**-18.0%**) | 296 → 268 (-9.5%) | JS files: no elision, so all of it is the inliner |
| typeorm | 8.98 G → 6.87 G (**-23.5%**) | 213 → 208 | |
| Compiler | 2.59 G → 2.29 G (**-11.4%**) | 114 → 109 | |
| Compiler-Unions | 2.95 G → 2.12 G (**-28.1%**) | 111 → 102 | |
| xstate-main | 2.40 G → 2.40 G (0.0%) | 148 → 149 | `isolatedModules`: no inliner; elision marking is cheap here |
| mui-docs | 7.07 G → 7.07 G (0.0%) | 385 → 388 | `isolatedModules` |
| date-fns | 2.52 G → 2.52 G (0.0%) | 157 → 157 | `verbatimModuleSyntax`: neither transform runs |

xstate-main with `--isolatedModules false` added, so that the inliner runs, went from 4.91 G to 2.51 G (-49%).

Full check + emit (`--outDir x --sourceMap` + JS-only flags) and `--noEmit` don't turn the flag on. `--noEmit` is
unchanged on all eight projects (every delta under 0.005%). Check + emit is +0.01% on six of the eight (vscode
139.90 G → 139.91 G), consistent with the extra flag test per property access. Peak RSS deltas for both are within
run-to-run noise (±6 MiB).

Wall time, hyperfine 2.0 (`-N`, 1 warmup, 5 runs per command). hyperfine has no interleaving, so there were two
passes: base first, then head first. Each cell gives both passes' means (base → head):

| run | single-threaded | default checkers |
| --- | --- | --- |
| vscode `--noCheck` emit | 14.00 → 10.89 s (-22.2%); 13.81 → 10.70 s (-22.5%) | 3.07 → 2.08 s (-32.2%); 2.90 → 2.26 s (-22.2%) |
| webpack `--noCheck` emit | 1.140 → 0.924 s (-19.0%); 1.148 → 0.915 s (-20.3%) | 0.321 → 0.221 s (-31.2%); 0.321 → 0.220 s (-31.4%) |
| typeorm `--noCheck` emit | 1.550 → 1.278 s (-17.5%); 1.596 → 1.282 s (-19.6%) | 0.328 → 0.292 s (-11.0%); 0.318 → 0.297 s (-6.5%) |
| Compiler-Unions `--noCheck` emit | 0.284 → 0.204 s (-28.0%); 0.281 → 0.206 s (-26.8%) | 0.143 → 0.106 s (-25.8%); 0.143 → 0.106 s (-26.1%) |
| vscode check + emit | 17.71 → 17.79 s (+0.4%) | 4.23 → 4.28 s (+1.4%) |
| vscode `--noEmit` | 9.93 → 10.09 s (+1.7%) | 2.85 → 2.92 s (+2.3%) |

The `--noEmit` and check + emit rows are from the head-first pass only. To separate order effects, `--noEmit` was
rerun with 10 strictly alternating rounds per binary. vscode was +1.4% single-threaded (9.78 → 9.92 s) and +1.0%
with the default checkers (2.84 → 2.87 s). Instructions were identical (71.31 G) and cycles were +1.1%, with L1
instruction-cache misses +3.4%. The same alternating runs of `--noEmit --singleThreaded` on Compiler-Unions,
typeorm, webpack and mui-docs gave 0.0%, +0.4%, +0.3% and -0.3%. The type check runs none of the new code except
one extra test in `mark_property_alias_referenced`. That, plus identical instructions and deltas of both signs,
points to code placement after fat LTO, not added work; the PGO builds above, with a same-source control, don't show it. An earlier build that boxed the name set was +0.9% cycles
on vscode, so field layout isn't the cause either. On
these builds that is about +1% wall on vscode's `--noEmit`, and within ±0.4% on the other four projects.

Projects whose config declares `declaration: true` (Compiler, Compiler-Unions, typeorm, and date-fns's
`emitDeclarationOnly`) don't take the shortcut with their own config.

### Where the rest goes (vscode, head)

In a frame-pointer profile, `get_constant_value` is still 14.2% of the run, about half of that in
`check_expression_cached`. About 10% of vscode's property accesses use a name that some const enum member also
has: `value`, `file`, `kind`, `label`, `None`, `All`, `error`, `title` (vscode declares about 4,000 distinct member
names). Those accesses still need the type of their left side. A type can reach an enum's members in ways syntax
doesn't show, for example `type X = typeof E; interface C extends X {}` makes `this.A` resolve to `E.A`. So the
name test is the limit for an exact shortcut without types.

## Validation

- Emitted trees, byte for byte, base against head against tsgo-ref (built from the pinned `ts-ref`). All three
  tsrs and tsgo runs used `TSRS_CHECKER_ASSIGNMENT=go`, with and without `--noCheck`, with and without
  `--declaration`, plus `--sourceMap`, comparing every written file, the exit status and the console output.
  vscode (28,198 files with declarations), xstate-main (with `--allowImportingTsExtensions false`), mui-docs
  (`--rootDir` at the repository) and typeorm were identical in all four combinations. webpack was identical
  without `--declaration`. With `--declaration`, tsgo-ref took more than ten minutes on webpack, so it wasn't
  compared; there head and base write the same 2,758 files with and without `--noCheck`, and the flag is off with
  declarations anyway. On the rebased commit, mikro-orm and next-root with `--noCheck` also match tsgo-ref. Head
  against base with the default assignment is identical on all eight projects and all three modes above.
- Conformance, `tsrs-test run --suite all --baselines js,jsmap,sourcemap`, base against head: every result list
  is identical (pass 14121, js-pass 14045, js.map-pass 153, sourcemap-pass 160, 1 known, 12 timeouts in both;
  the timeouts are the debug build). The JS baseline harness compiles every test a second time with `--noCheck`
  and records any difference from the checked emit, and that second compile is where the flag is on.
  After the harness opt-in was added, single-threaded again: no pass lost. Four tests that timed out on base
  under load passed on head (`inferFromTypeArgumentsNoInfiniteRecursion`, `instantiationCountSharedCheckOrder`
  ×2, `instantiationLimitsCheckOrder`), so 8 timeouts against 12. With
  `TS_TEST_PROGRAM_SINGLE_THREADED=false`, every list is identical (pass 14114, js-pass 14038). With
  `--baselines all` (errors, types, symbols, JS and declarations, maps), all 48 result lists are identical (pass
  14126, types and symbols 13373 each, js-pass 14050, 7 timeouts each). The types and symbols baselines are walked
  on the same program after its emit.
- Go Fourslash gate (`.github/scripts/go-fourslash-gate.sh`): 4,243 pass and 408 skip on both, with identical
  per-test outcomes (4,746 entries). The language server never turns the flag on.
- `tools/regressions.sh target/debug/tsrs`: all 137 cases pass in default and `--fast` mode (274 checks).
- On the rebased commit: `--baselines all` has 0 failures and 0 timeouts, with the same result for every test as
  base (js-pass 14057); the Fourslash gate passes 4,243 on both; regressions pass 274 of 274; `cargo test --locked`
  passes 1,967 with 0 failures.
- An edge-case project with a spread of a const enum, a variable holding one, `export import` and
  `export default` aliases to a member, a var merged with a namespace, numeric and `Infinity` member names, element
  access with string, template and numeric literals, a function-local const enum and an escaped identifier.
  Head, base and tsgo emitted the same output with no flags, `--sourceMap`, `--declaration`,
  `--preserveConstEnums`, `--module esnext` and `--removeComments`.
- Dropping the declaration condition (experiment only, not kept) left `.d.ts` output unchanged on Compiler, typeorm
  and vscode under `--noCheck --declaration`. A test file built to make literal-union order depend on creation
  order printed the same union too, because tsgo sorts union members deterministically. The condition stays anyway,
  for the documented order dependence of declaration diagnostics and output.
