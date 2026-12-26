# design-fast-shared-store: a `--fast` store that detects order dependence and checks again (design, 2026-12-25)

The question: tsc-rs (pingdotgg/ts-rust) gives its `--fast` workers one shared store of types. It does not keep
results from depending on order up front. It watches for the places where order could matter, and checks those files
again, or the whole program. Can tsrs do the same, what would it cost, and what is the smallest stage that could prove
the idea wrong?

**Stage 1 was built and measured, and it meets its kill criteria (section 11).** Detection signs 23-43% of the
checked weight on the t3code projects, and the whole program is checked again on two of them. Sections 1-10 are the
design as it was approved. Sources: the tsc-rs docs and code at `~/workspace/ts-rust` (d1892731f), the tsrs notes cited
below, and a few local timing runs (section 7.1, labelled as such).

**Verdict.**

- **Copying tsc-rs's store as it is would be the "rewrite of the checker's state model".**
  [perf-shared-checker.md](perf-shared-checker.md) already declined that rewrite. tsc-rs's store works because every
  lazily filled field in its checker is a publish-once *fact*, in both modes ("The code of the checker is the same in
  both modes", ts_goport PORTING.md "The store of `--fast`"). It needed 15 coding rules and a call at each place Go
  compares two ids. In tsrs that means about 297 interior-mutable fields and 860 write sites. The read path alone,
  added to 40 lazy fields with nothing shared, cost +2.6% single-threaded instructions in every mode (R1,
  [design-shared-type-layer.md](design-shared-type-layer.md) section 5.4).
- **What does carry over is the idea, not the data structure.** The idea is to give up exactness by construction in
  `--fast`, detect where order could change the answer, and check those files again. tsrs already shares *copies* of
  finished results in `--fast` (`sharedresults.rs`, on by default). That path has no read cost and is inexact with
  nothing checking it. Today it is limited to results that can be rebuilt in exactly the right order. Detection plus
  checking again replaces that limit. So a much wider class of results can be copied, and the gap the current path
  leaves unchecked gets closed.
- **Expected gain (estimate, section 7):**
  - With full coverage, the copy store would save about 10-25% of `--fast` CPU at 8 checkers and about 20-35% at 16.
    It would also shorten the critical path, which is the heavy file's checker rebuilding what others already
    finished.
  - It saves only 5-15% of peak RSS, because each checker still holds its own copy of what it imports. Only one shared
    store, at rewrite cost, reaches tsc-rs's RSS.
- **A cheaper lever turned up while measuring.** This machine has 8 physical cores and 16 hardware threads, and
  `--fast` picks 16 checkers. `--checkers 8` was faster on all three t3code projects. It used half the CPU and 24-34%
  less RSS. On apps/server and apps/web, that alone matches or beats tsc-rs `--fast` on wall, CPU and RSS
  (section 7.1). This is separate from the store, but any store has to be measured against the better baseline.
- **Stage 1 is small and falsifiable (section 9).** It adds the detector and the recheck tiers to today's
  `sharedresults` imports, behind `TSRS_FAST_STORE`, off by default. It adds no new kind of shared result. It answers
  the question everything else depends on: does the detector mark few enough files that checking them again costs
  less than the store saves?

## 1. What was tried before, and what is different now

| note | design | why it stopped |
| --- | --- | --- |
| [mem-shared-base.md](mem-shared-base.md) | share lib and node_modules types | not exact; 36% of duplicated bytes are library-only |
| [perf-shared-checker.md](perf-shared-checker.md) | a read-mostly subsystem; counted the full shared checker | library-only work is 3.6% of S; full sharing means 297 mutable fields, 860 writes and 329 `Checker` fields |
| [spike-shared-graph.md](spike-shared-graph.md) | frozen seed plus forks | the seed is serial; +2.3..+4.8% wall from the read paths alone; landed only for `--maxMemory`, behind a feature |
| [design-shared-type-layer.md](design-shared-type-layer.md) | frozen layer that is exact and costs no wall time | "no design meets both constraints"; R1 measured +2.6% instructions from the read path with nothing shared |
| [design-shared-results.md](design-shared-results.md) | copy finished declaration results into the importer's own arena | landed, on in one-shot `--fast`; not exact by construction; t3code-server 1.13 s to 0.87 s on Graviton |

What is different now:

1. **The constraint.** Every earlier design aimed for byte-identical output: either by construction ("a creation order
   one sequential checker could have had"), or by tests that cannot prove it. `--fast` has already given up the first
   kind: [USAGE.md](../docs/USAGE.md#side-effects) "Side effects" and the fast-mode rows of COMPATIBILITY.md. The
   target here is **the same output as `--fast` without the store, on every gate, with a fallback when the detector
   fires**. That target is weaker than exact, and stronger than what `sharedresults` checks today, which is nothing at
   run time.
2. **Detection instead of prevention.** No tsrs note has looked at catching order dependence at run time and checking
   again. design-shared-results section 8 named the two blockers of a full copy store: "more of the result graph"
   (item 1) and "exact creation order", which needs record and replay with renumbering (item 2). Item 2 is most of the
   cost. Detection removes it: an importer's creation order is allowed to differ from a sequential checker's, and the
   few places where ids decide output are watched instead (section 4).

## 2. How tsc-rs does it, mapped onto tsrs

From `docs/fast-mode.md` ("How it works", rules 1-8), PORTING.md "The store of `--fast`", and `goport_cell/src/fact.rs`.

| tsc-rs | what it relies on | tsrs today | what tsrs would have to change for the literal design |
| --- | --- | --- | --- |
| One store: types, signatures and relations computed once, read by every worker without a lock | Every object is complete before its handle is published (PORTING rule 3). Lazy fields are `Fact`s: published once with release order and read with acquire order (`fact.rs`). A losing computation leaves nothing (`FileJob::undo`) | Each checker owns its arena region. Objects are `!Sync`, and every lazy field is a `Cell`/`RefCell`/`GoMap` written by its owner (docs/CHECKER.md "Uniform mutability rule") | Turn about 130 lazy fields on arena objects into atomics, and also the about 72 in link records. Make the 27 link stores and every interning map concurrent. Add an undo log for checker-side effects of lost computations |
| Type ids: Go's "which is newer" only for two types the worker made itself (rule 1); otherwise `is_newer` structural rules, or "settle" by running both ways (rule 2) | Ids reach output only where Go compares them. tsc-rs routes each such place through `job_order.rs` / `shared_rules.rs` | Ids are per checker (`type_count`, checker_12.rs:2544). They decide output in `compare_types` (utilities.rs:659, :958) and `is_deeply_nested_type` (relater_1.rs:1652). Relation and intern keys pack ids | A global id space, and the same is_newer/settle machinery at those 3 sites. Intern and relation keys stop aliasing once ids are global |
| Circles: only final facts are shared; a file with a circle is checked again from its last statement (rule 4) | A "final" test on each fact (`begin_fact`/`finish`, the `sees_unfinished` time) | `push_type_resolution` / `find_resolution_cycle_start_index` (checker_09.rs:2622-2670). The flow-memo taint is already the "final" test for one class of results (`sharedresults`) | Frames on every fact; cross-worker cycle detection |
| First-asker answers (rule 5), limits (rule 7) | `note_first`, `reach_limit`, `first_decides` at each such site | The known first-asker caches: base constraint depth cut, variance unreliable marks, type-reference flags ([open-history-dependence.md](open-history-dependence.md)); TS2589/TS2590 budgets | A call at each site |
| Checking again in Go's order: `check_alone`, `check_in_lines`; a work budget (`most_work`); the whole program in exact mode as the last resort | A program-level driver (`fast_check.rs`, `second_check.rs`) | The pool can already make a fresh checker during a run (`--maxMemory` retire). Diagnostics are collected per file | The recheck driver (section 5) |
| Exactness: 84 of 2,692 hard programs and 2 of 107,545 random programs wrong; 172 of 458 store configurations more than 10% slower; whole-program rechecks in 126 of them | Random multi-file programs with circles found faults that no project showed | tsrs has no random-program differential harness against tsgo (tools/fuzz has parser and member-layout fuzzers) | A random-program harness (section 6) |

**Why tsrs should not build the literal store.** Every row in the right-hand column is a change to the checker's state
model, and the first row also costs the default mode. tsc-rs pays that cost too, since its checker code is the same in
both modes, but it was written that way from the start. Its default mode is still 0.70x tsrs's wall time
(`~/Documents/tsrs.md`), so the tax is hidden by a faster checker elsewhere. tsrs would add it to a checker that is
tuned per instruction.

Measured in R1 (design-shared-type-layer.md section 5.4), with nothing shared and the switch off:

- tests on reads of 40 lazy fields: +2.0 points of instructions;
- link stores, interning maps and instantiation tables: +0.41..+0.65% on Linux.

Atomics on all lazy fields would cost more, not less. The only way around that is a second, monomorphized checker for
`--fast`. That doubles the checker's code, and design-shared-type-layer.md section 5.2 rejected it. Effort, by analogy
with tsc-rs's store and the counts above: several months, plus exactness work with no fixed end. **Not recommended.**

## 3. The design: a copy store with detection and checking again

The shape of `sharedresults.rs` stays: each checker owns every type it holds, and the store holds *descriptions*, not
objects. Three things change:

1. **Coverage.** More kinds of results can be described, and their creation order is no longer kept exact.
2. **Detection.** Rules D1-D5 (section 4) mark a file whose answer might depend on the order of imports.
3. **Rechecking.** Tiers T0-T2 (section 5) settle a marked file, or check it again without the store.

### 3.1 What is shared

The result of a lazy resolution that passed the existing clean test (sharedresults.rs header): no state older than
the computation was read, and the computation added no diagnostic, met no circularity and reported no TS2590. That
test asks whether the *value* depends on context. Detection cannot replace it, and tsc-rs has the same rule: "Only
final facts go to the other workers".

| kind | today | added by stage |
| --- | --- | --- |
| type of a top-level unannotated `const`/`let`/`var` | yes | - |
| inferred return type of a top-level function, function-valued variable, or method of a top-level class without type parameters | yes | - |
| declared type of a type alias | no | 2 |
| types of parameters and properties | no | 2 |
| anonymous object types: object literals, `as const`, instantiated anonymous types. On t3code-server these were the largest "not describable" group: 6,459 | no | 2 |
| intersections, alias instantiations, mapped-type instantiations (569 "not describable") | partly | 2-3 |
| signatures anchored at a declaration, with or without a mapper | no | 3 |
| results computed while an outer call is being resolved (1,871 "not clean") | no | not planned: these depend on context |

Descriptions stay structural and anchored to declarations, as in `Desc` today. A new member is described by its
declaration (AST nodes are shared), its name, its flags and the description of its type. An instantiation is
described by its target's anchor and the descriptions of the mapper's targets. The importer rebuilds each part with
its own interning constructors. The importer's creation order is **not** the publisher's order. That is the point of
this design, and section 4 covers what it costs.

### 3.2 Publishing and reading without locks

Constraints from tsrs's memory model:

- **Objects cannot be published.** Their `Cell` fields are written lazily by the owning checker after creation
  (`ObjectFlagsCell`, resolved members, the tables hung off a type), and the arena region can be freed under the
  reader: leaf freeing (`fileregions.rs`) and `--maxMemory` retire. So the store holds descriptions only, and the
  copy-into-own-arena approach is a hard requirement here, not a choice.
- **Compressed handles are valid in every thread.** A `P<T>` is a 32-bit offset into one process reservation
  (reserve.rs), so a description can hold `P<Node>` anchors directly. Bound AST nodes are immutable and shared. Lazy
  `.d.ts` members are already published through the lazy-list waits (lazylist.rs).
- **Descriptions live in their own append-only region.** No checker frees it and it lives as long as the program: a
  `Region` that the program owns, like `programregions.rs`. Each publisher bump-allocates into a thread-local chunk
  of that region, so writing needs no lock. Fields are plain words, written before publication and never again.
- **Slots.** One `AtomicU32` per key holds the handle of a finished description, a "not describable" marker, or nil.
  - The key is (declaration node, kind). The slot table is a fixed-capacity open-addressing table of
    `(AtomicU64 key, AtomicU32 value)` pairs, sized from the program's declaration count. A probe that hits a full
    table falls back to not sharing, so nothing needs to resize.
  - Publishing: CAS the key into an empty slot, then a release store of the value. If two workers race, one keeps its
    description and the other's chunk space is wasted. That is tsc-rs's "lost" computation, minus the undo, because
    the loser already holds its own result.
  - Reading: an acquire load. A thread that sees a handle sees the description it points to, because of
    release/acquire.
- **Why this is enough without `fact.rs`'s machinery.** A slot is read once per lazy-resolution miss: tens of
  thousands of times per run, not on every field read. So there is no read cost on the hot paths, and none at all when
  the switch is off. That is the property that `sharedresults` measured at +0.02% instructions.
  - Today's sharded `Mutex<FxHashMap>` (sharedresults.rs:230) is a valid stage-1 store.
  - The lock-free table is a stage-2 item, and only if a profile shows the locks.

### 3.3 Where it plugs in

- **Checker:**
  - the existing `shared_results_enter`/`exit` sites (sharedresults.rs:450-530) and new ones for each kind in 3.1;
  - a per-checker `first_import_type_count: u32` (`u32::MAX` until the first import);
  - a per-file `sign: SignKind` that the pool reads after each file.
- **Pool** (`tsrs_compiler/src/checkerpool.rs`):
  - after each file, it records the file's sign beside its diagnostics;
  - a signed file is not freed as a leaf until its recheck is done;
  - a signed piece of a split file (`splitcheck.rs`) signs the whole file;
  - when the queues empty, the free pool threads run the recheck tiers (section 5). They do not wait for the slowest
    checker. tsc-rs: "This second check starts early when threads are free."
- **Off switch:** `TSRS_FAST_STORE=0|1|sign-all|prime`, off by default in stage 1. `sign-all` and `prime` exist for
  the gates (section 6). The existing `sharedresults` gates stay: off under Go-compatible history, off with one
  checker, off outside one-shot compilations.

## 4. When an answer could depend on order: detection rules

Every checker's history in canonical `--fast` is already timing-dependent (work stealing). What canonical mode
promises is "the same output for every history that a sequential checker could have had"
([perf-order-independence.md](perf-order-independence.md), E-default). An import breaks that in one way only: the
importer skips the computation's intermediate types and creates them later or never, so its **creation order** is
not a sequential one (design-shared-results section 4). Creation order reaches output only through ids, and through
what a skipped computation would have hit (cycles, budgets, first-asker caches). The rules below cover each path.

- **D1, ids.** At the three sites where an id comparison decides output:
  - `compare_types` final fallback (utilities.rs:958);
  - its literal tie-break (utilities.rs:659);
  - the increasing-id test of `is_deeply_nested_type` (relater_1.rs:1652), which is reached only at depth >=
    `max_depth`.

  At each site, the comparison is **trusted** when the newer of the two ids is `<= first_import_type_count` (both
  types were created in this checker's sequential prefix), or when one of the fixed-order rules below settles it.
  Otherwise the file gets sign `Order`. Fixed-order rules (tsc-rs's `is_newer`), each a fact of Go's code:
  - a type created while the checker started up (intrinsics and globals, ids below the checker's start-up mark) is
    older than any other type;
  - a regular literal type is older than its fresh twin (`get_fresh_type_of_literal_type` creates the fresh type
    from the regular one);
  - a type that holds the other directly (as a type argument, a constituent or an alias argument) is newer.

  Cost when off: these are cold branches, compared against `u32::MAX`.
- **D2, cycles.** In a checker that has imported anything, a `find_resolution_cycle_start_index` hit that leads to
  `report_circularity_error` or to its `any` fallback gives the current file sign `Cycle`. An import could have moved
  the point where the cycle is entered, which is tsc-rs rule 4. Real projects rarely have cycles, because each one is
  an error.
- **D3, limits.** In a checker that has imported anything, the current file gets sign `Limit` when any of these is
  reached: the instantiation depth or count budget (TS2589), TS2590, the relation complexity limit, or the flow depth
  limit (2000). Imported results skip instantiations, so a budget can fire or stay quiet differently (tsc-rs's TS2589
  item). A file recheck is enough: a fresh checker reproduces a valid history for the file.
- **D4, first-asker caches.** In a checker that has imported anything, the current file gets sign `FirstAsker` when it
  meets any of these:
  - a base constraint cut by the depth guard (`structured_type_base_constraints`, the TanStack/router case);
  - a variance computed with unreliable or unmeasurable marks (the sequelize case);
  - a type reference whose `ObjectFlagsFromTypeNode` came from its first creation (the rxjs case).

  These are the open cases in open-history-dependence.md. Canonical mode already fixed several others.
- **D5, diagnostics from cached work.** Already handled (design-shared-results section 6.2). It stays as it is.

Not covered, admitted, like tsc-rs's rule 8:

- the output can change through a path that no rule names;
- D1's trust rule assumes types created before the first import are in sequential order, which holds;
- it also assumes the three id sites are the only ones. utilities.rs and relater_1.rs were audited for that in
  perf-shared-checker.md section 3, and the audit is repeated in stage 1.

Stage 1 also counts how often each rule fires *without* imports in a store-off run. That is a false-positive floor,
and it should be zero for D1 by construction.

## 5. Checking again: tiers

- **T0, settled in place.** A D1 comparison that a fixed-order rule settles leaves no sign. tsc-rs's `settle_doubt`
  (run the comparison both ways) is a stage-3 option for `is_deeply_nested_type`, if stage 1 shows that site firing
  often.
- **T1, file recheck.** After the pool's queues empty, signed files are grouped in program order into groups of
  about one checker's worth of weight (`checker_cost` weights). Each group is checked by a **fresh checker with the
  store off**, on a free pool thread.
  - That checker's history (a few files in program order) is one that canonical `--fast` could have had with stealing.
    So wherever store-off output does not depend on the assignment, the recheck output is store-off output.
  - The pool replaces the signed files' diagnostics with the recheck's, before directives are applied, through the
    existing per-file collection.
  - Reports that the recheck checker files into other files are dropped, as when another checker owns a file today.
  - With emit on, the recheck checker also emits the signed files. Stage 1 is `--noEmit` only: a signed file
    under emit goes to T2.
- **T2, the whole program again.** If the signed weight is more than 25% of the checked weight, or T1's budget is used
  up, the program is checked again with the store off: today's `--fast`. The budget counts types created, which is
  the same in every run, not time. tsc-rs reports this tier as its main cost (126 of its 458 store configurations;
  74.2 s against 56.4 s), so stage 1 records how often it fires.

T1 is cheap only if signed files are few and not on the critical path. A signed heavy file, such as t3code-server's
`binCli.ts`, costs a second full cold check of that file. That is the falsifiable part.

## 6. Exactness gates

The reference is store-off `--fast` with the same checker count. Go-mode and default-mode output cannot change,
because the store is off there.

| gate | how | pass |
| --- | --- | --- |
| Conformance | `tsrs-test` in fast mode with `TSRS_FAST_STORE=prime`: one checker first checks the program in reverse order and publishes, then the pool imports everything it can. Most fixtures are too small for two checkers to share anything otherwise (design-shared-results section 6.1) | the fast-preset counts in COMPATIBILITY.md: 14,122 errors, 13,369 `.types`/`.symbols` |
| Recheck path | everything above, plus the catalog, with `TSRS_FAST_STORE=sign-all` | output equal to store off; T1 runs on every file |
| Determinism | `tasks/determinism` and `testdata/checker-determinism.txt` with the store on, at 4 and 8 checkers, with seeded assignments | no new differences |
| Top-400 configs | the 1,392 configs, store on, 3 passes | store-off output, apart from the 3 configs that print timings |
| Catalog | `bench/projects.json` through verify.mjs, store on, at 1, 8 and 16 checkers | identical output |
| Random programs | new: a JS generator of multi-file programs with circles of generic types and `export *` cycles, compared with store off and with npm tsgo at the pinned version. tsc-rs found faults here that no project showed | none that store-off `--fast` does not also print |
| Shadow | the existing `TSRS_SHARED_RESULTS=shadow`, extended to every new kind | no shadow panic |

## 7. Expected gain

### 7.1 Local measurements (preliminary)

Machine: AMD Ryzen 7 255, **8 cores and 16 hardware threads**, Linux. Binary: tsrs `main` 53c59aae, release
(`~/workspace/tsrs/target/release/tsrs`). Projects: t3code, with `--noEmit --incremental false --composite false
--fast`. Timing: `/usr/bin/time`, two runs per cell, not interleaved, with load average below 3 before starting.
"CPU" is user time; it includes time on the second hardware thread of each core, which inflates it at 16 checkers.

| project | `--fast` (16 checkers) wall / CPU / RSS | `--fast --checkers 8` | tsc-rs `--fast` (from the write-up) |
| --- | --- | --- | --- |
| apps/server | 2.65 s / 37.2 s / 3.0 GB | 2.42 s / 18.5 s / 2.3 GB | 3.69 s / 20.7 s / 2.5 GB |
| apps/web | 2.19 s / 31.6 s / 2.4 GB | 1.71 s / 13.1 s / 1.65 GB | 2.06 s / 13.8 s / 1.59 GB |
| packages/client-runtime | 1.19 s / 16.3 s / 1.36 GB | 0.88 s / 6.3 s / 0.90 GB | 0.37 s / 5.0 s / 0.83 GB |

client-runtime from 1 to 16 checkers: wall 1.72 / 1.21 / 1.02 / 0.88 / 1.19 s, CPU 2.0 / 2.7 / 4.0 / 6.3 / 16.3 s.

- **Most of the CPU and RSS gap to tsc-rs on this machine comes from checkers on hardware threads, not from the
  missing store.** `default_checker_count_by_machine` counts logical CPUs. Going from 8 to 16 checkers here adds more
  duplicated work than the extra threads can absorb. perf-fast-audit-20261027.md saw the same on an M3 Max (10
  checkers beat 14). Counting physical cores is a separate, small change: about a day, with its own measurements
  across the catalog.
- **What is left for a store:** client-runtime wall (0.88 s against 0.37 s) and CPU (1.26x), and the duplication
  that each extra checker brings. At 8 checkers, S is about (6.3 - 2.0) / 7 = 0.6 s per extra checker on
  client-runtime, about 1.4 s on apps/server and 1.2 s on apps/web.
- **Today's `sharedresults` on client-runtime** (16 checkers, one run each): 8,879 imports; CPU 16.7 s to 16.3 s
  (-2%); RSS 1,390 to 1,356 MB (-2.4%). Its kinds are a small share of the work.

### 7.2 Ceilings and estimates

Estimates, not measurements:

- **CPU.**
  - On t3code-server at 16 checkers, 56% of the time in outermost declaration-type spans went to declarations that
    another checker had already finished (design-shared-results section 1). Those spans are about 77% of checker time,
    so about 43% of `--fast` CPU repeats finished work at the declaration level.
  - On the critical-path file (`binCli.ts`), 77% of its checker's window was such work.
  - An import is not free: the description has to be rebuilt with interning constructors, and anonymous types bring
    their members.
  - Adding the clean-test losses gives **-20..-35% CPU at 16 checkers and -10..-25% at 8 with full coverage (stages 2
    and 3)**.
- **Wall.** The heavy file's checker imports what the others finished. That is where today's narrow version got
  -23% on t3code-server (Graviton) for -8% CPU. The wall gain can be larger than the CPU gain wherever one file decides
  the wall time, as on client-runtime.
- **RSS.**
  - What an importer saves is the computation's intermediate types and cache entries, not the result. Results stay
    duplicated, once per checker.
  - From the census (mem-shared-base.md: about 1.0 GB of the 1.8 GB excess at 4 checkers is objects another checker
    also built) and today's ratio (-5% RSS for -8% CPU on t3code-server): **-5..-15% peak at full coverage**.
  - Only one shared store (section 2) removes the results' copies.
- **Recheck cost.** Unknown until stage 1. If D1-D4 mark 5% of the checked weight and T1 runs on idle threads, the
  cost is 5-10% of the CPU saved. If a signed file lies on the critical path, wall can get worse. tsc-rs: 172 of 458
  configurations more than 10% slower.
- **Read cost with the store off:** one byte compare at each eligible lazy-resolution entry, plus the cold D1-D4
  branches. That is today's +0.02%, plus whatever stage 1 measures for the new branches.

## 8. Effort and risks

| stage | work | estimate |
| --- | --- | --- |
| 1 | D1-D4 at their sites, per-file signs, T1/T2 in the pool, `TSRS_FAST_STORE` with `sign-all` and `prime`, counters (`TSRS_FAST_STORE_STATS=1`), measurement | 4-6 days |
| 2 | anonymous object types, alias declared types, parameter and property types in `Desc`; the lock-free slot table if profiles ask for it; random-program harness | 2-3 weeks |
| 3 | intersections, mapped and alias instantiations, signatures with mappers; settle-by-rerun for `is_deeply_nested_type`; emit under T1 | 2-4 weeks |
| gates | conformance, determinism, top-400 and catalog at each stage | 2-3 days per stage |

Risks:

- The detector misses a path (section 4, "Not covered"), and output then differs where no gate looks. That is the same
  risk class as today's unchecked `sharedresults`, but smaller.
- T1 marks heavy files, and the store costs wall time on the projects it should help.
- Describing anonymous object types costs more to rebuild than to compute, for small results. A size cutoff handles
  that.
- The language server, the API, watch mode and `--build` stay off, as `sharedresults` does today.

## 9. Stage 1: small and falsifiable

**Change.** Behind `TSRS_FAST_STORE=1`, off by default, with no new kind of shared result:

1. `first_import_type_count` and the start-up mark in `Checker`. D1 at utilities.rs:659 and :958 and at
   relater_1.rs:1652, with the three fixed-order rules. D2 at `report_circularity_error`. D3 at the TS2589, TS2590,
   relation-complexity and flow-depth sites. D4 at the three first-asker sites.
2. The pool records a sign per file, keeps signed leaves, and runs T1 (fresh store-off checkers, in groups, on free
   threads) and T2 (budget and 25% rule).
3. `TSRS_FAST_STORE_STATS=1` prints the signs by rule and file weight, T1 groups and time, T2 triggers, and D1 counts
   at each site with the store off (the false-positive floor).
4. A stats-only census, compiled out by default like `work-census`, of the time still spent in spans that another
   checker had finished, by result kind. It gives the ceiling for stage 2 on today's tree.

**Measurement** (AGENTS.md):

- Baseline `main` against the candidate. Same release profile with debug symbols kept. Interleaved, 1 warmup and 7
  runs per cell, load checked before each batch.
- Wall, user plus system CPU, and peak RSS (VmHWM, sampled from `/proc` as in `~/Documents/tsrs.md`'s `cmp.mjs`), at
  default `--fast` and at `--checkers 8`, across `bench/projects.json` where the projects are present.
- Single-threaded instructions with the store off. No `perf` here, so a small helper that reads `perf_event_open`
  instruction counts for the child process, if the kernel allows it (`perf_event_paranoid`). Otherwise user time,
  labelled as such.

**Kill or continue:**

- **Kill the direction** if, on the catalog with today's imports, the signed files are more than 10% of the checked
  weight on most projects, or T2 fires on more than 1 in 10. Detection would then cost more than any coverage could
  save.
- **Kill stage 1's form** (keep the idea, rethink D1) if D1 alone causes most of the signs. That means the "first
  import" trust rule is too coarse, and the next step would be per-type marks for types that may have been moved.
- **Continue to stage 2** if the signs are at most 5% of the weight, T1 runs on idle threads with no wall cost, the
  store-off instructions stay within noise (at most +0.1%), and every gate in section 6 passes.
- In every case, stage 1 by itself is expected to be neutral to slightly slower on wall, CPU and RSS against
  `TSRS_FAST_STORE=0`. It adds checking, not sharing. The census gives the stage-2 ceiling on today's tree.

## 10. Not determined

- How often D1 fires. It depends on how often `compare_types` falls back to ids, which was never counted.
- What the new kinds cost to rebuild compared with computing them.
- Whether counting physical cores (section 7.1) holds across the catalog and on Graviton, which has no SMT.
- The interleaved, 7-run version of the section 7.1 table.

## 11. Stage 1 result (2026-12-25): kill

Stage 1 was built as section 9 describes, with two exceptions, and measured. **It meets both kill criteria of
section 9.** The two t3code projects that the store exists for rechecked the whole program. More than 10% of the
checked weight was signed on 4 of the 6 projects that import anything. Even the narrower form of D1 does no better.

### 11.1 What was built

The prototype code was not committed: this note is the record. The list below is enough to build it again.

- `crates/tsrs_checker/src/faststore.rs`: the switch (`TSRS_FAST_STORE=1|sign-all`, off by default), per-checker
  state, D1-D4 and the counters (`TSRS_FAST_STORE_STATS=1`).
- **D1** is at four sites:
  - `compare_types`' fallback and its literal tie-break (utilities.rs);
  - both increasing-id loops: `is_deeply_nested_type`, and `is_deeply_nested_on_stack` (relater_1.rs);
  - the repeat test of the base-constraint walk (checker_13.rs, `constraint_walk_ids_suspect`).

  The audit in section 4 had missed the last two.
- **D2** is in `find_resolution_cycle_start_index`. **D3** is in `add_diagnostic` (TS2589, TS2590, TS2321, TS2859,
  TS2563). **D4** fires on the depth-guard cut of `get_resolved_base_constraint` and on re-entry into
  `get_variances_worker`. The type-reference-flags case of section 4 was not wired.
- **Pool:** `checkerpool.rs` records each file's sign, including the pieces of split files.
- **Recheck:** `program.rs` `recheck_signed_files` runs T1 (fresh checkers that share nothing, in groups in program
  order) and T2 (more than a quarter of the checked weight signed). Signed leaf files are not freed.
- **Two D1 rules:**
  - *coarse* (`TSRS_FAST_STORE_D1=coarse`), as in section 4: any type made after the checker's first import is
    suspect.
  - *narrow* (the default): only the types that an import's rebuild created are suspect. This is tsc-rs's rule 1
    ("a worker uses that order only when it made both types itself"), carried over to the copy store. It is weaker
    than section 4: a type that the checker creates later itself, but which a sequential history would have created
    inside the skipped computation, is trusted.
- **Not built:** T1 overlapping the pool's tail (rechecks start after the pool joins), the types-created budget (only
  the 25% rule), `TSRS_FAST_STORE=prime`, and the stats-only census of item 4.

### 11.2 How often the detectors fire

Release build of the branch, `--fast` at the default 16 checkers, on the same 8-core/16-thread Ryzen 7 255. One run
per cell (the counts vary a little from run to run with stealing). "Signed" is the share of the checked scheduling
weight.

| project | imports | signed, narrow D1 | signed, coarse D1 | narrow: files with a sign of order / cycle / first-asker |
| --- | ---: | ---: | ---: | --- |
| t3code-server | 19,212 | **43.0%, T2** | 85.3%, T2 | 348 / 68 / 32 |
| t3code-web | 14,575 | **23.4%** | 80.3%, T2 | 90 / 104 / 66 |
| t3code client-runtime | 9,023 | **32.7%, T2** | 77.6%, T2 | 99 / 10 / 18 |
| xstate-main | 23 | 13.7% | 54.1%, T2 | 0 / 16 / 9 |
| drizzle-orm | 22 | 8.9% | 43.8%, T2 | 0 / 0 / 29 |
| date-fns | 53 | 0.1% | 1.6% | 0 / 1 / 0 |
| webpack | 0 | 0 | 0 | - |

No file got a D3 limit sign.

**Where the narrow D1 signs come from.** client-runtime, from a logging build (D1 comparisons that no rule settled,
over all checkers):

- `compare_types`' final fallback: 5,316. Nearly all are **two type parameters** that an import's rebuild created
  (3,676 + 1,124 + 463 + 176 + ...). The rebuild resolves the declared type of an anchoring declaration that the
  importer had not resolved yet, so that declaration's type parameters are created there. Their id order then depends
  on which declaration was resolved first. That is real history dependence, in Go too. No fixed-order rule settles it
  soundly.
- `is_deeply_nested_*`: 1,507, mostly type references in a relation stack where one side was built by an import.
- The compared pairs that both came from the checker's own work were far more frequent and are trusted by the narrow
  rule: 505,077 in the deeply-nested loops and 12,446 in `compare_types`.

**Why it is fatal, not a tuning problem.**

- The signed files are the heavy files, the ones whose checkers import the most. Those are exactly the files the store
  was meant to speed up.
- D2 and D4 alone sign 9-14% of xstate-main and drizzle-orm, where checkers imported only about 20 results. Any import
  arms them, and they cannot tell whether that import touched the cycle.

### 11.3 Cost

**Interleaved timing.** 1 warmup and 5 rounds, alternating order, medians; `/usr/bin/time` (wall, user+sys, max RSS).
`--fast` at the default checker count. `base` is `main` 53c59aae (release); `off` and `on` are this branch's release
build without and with `TSRS_FAST_STORE=1`. The machine was idle apart from these runs.

| project | base wall / CPU / RSS | off | on |
| --- | --- | --- | --- |
| t3code-server | 2.72 s / 38.7 s / 2,946 MiB | 2.72 / 38.2 / 2,931 | 5.59 / 62.6 / 4,775 |
| t3code-web | 2.23 / 32.9 / 2,334 | 2.17 / 32.2 / 2,340 | 3.71 / 51.7 / 3,693 |
| client-runtime | 1.25 / 17.1 / 1,348 | 1.20 / 16.9 / 1,339 | 2.26 / 28.2 / 2,275 |
| date-fns | 0.10 / 0.78 / 171 | 0.10 / 0.78 / 169 | 0.10 / 0.78 / 169 |
| drizzle-orm | 0.23 / 2.62 / 480 | 0.23 / 2.53 / 467 | 0.30 / 3.16 / 613 |
| webpack | 0.23 / 2.96 / 453 | 0.23 / 2.91 / 455 | 0.22 / 2.88 / 450 |
| xstate-main | 0.15 / 1.05 / 235 | 0.15 / 1.05 / 236 | 0.23 / 1.26 / 275 |

- Off is within noise of base on wall, CPU and RSS.
- On costs +66..+106% wall, +57..+65% CPU and +58..+69% RSS on the t3code projects. The recheck checkers are built
  while the pool's checkers are still alive, and on two projects they check the whole program again.
- The diagnostics (a hash of stdout and the exit status) were identical in all three arms on all seven projects. Without
  the bench overlays, webpack and drizzle-orm exit with 2 in every arm.

**Single-threaded instructions with the switch off.** `perf stat -e instructions:u`, `--singleThreaded`,
`RAYON_NUM_THREADS=1`, 3 interleaved runs each, medians. Runs of one binary repeat within 0.01%. The base binary was
built in another checkout, so part of each difference can be code layout.

| project | default mode | `--fast` |
| --- | ---: | ---: |
| t3code-server | 62.855 G → 62.864 G (+0.014%) | 57.990 → 57.997 (+0.011%) |
| t3code-web | 37.590 → 37.605 (+0.040%) | 36.734 → 36.743 (+0.026%) |
| client-runtime | 16.452 → 16.458 (+0.036%) | 16.213 → 16.218 (+0.032%) |
| date-fns | 2.8557 → 2.8561 (+0.011%) | 2.7520 → 2.7522 (+0.008%) |
| drizzle-orm | 4.9204 → 4.9241 (+0.075%) | 4.8557 → 4.8594 (+0.076%) |
| webpack | 9.3077 → 9.3097 (+0.022%) | 9.0895 → 9.0905 (+0.011%) |
| xstate-main | 5.0297 → 5.0304 (+0.013%) | 4.8361 → 4.8368 (+0.014%) |

So the read path itself is cheap, as section 7.2 expected. The cost lies in how often the detector fires, not in its
checks.

### 11.4 Checks

- `cargo clippy --all-targets --config 'build.warnings="deny"'`: clean. `tools/lint/source.mjs`: ok.
- `tools/regressions.sh` with the release build: 268 of 268 pass with the switch off, with `TSRS_FAST_STORE=1
  TSRS_SHARED_RESULTS=1`, and with `TSRS_FAST_STORE=sign-all TSRS_SHARED_RESULTS=1`. The last checks every file again.
- `cargo test -p tsrs_checker -p tsrs_compiler`: pass.
- `cargo test -p tsrs_cli`: 157 pass. 1 fails, `api_contentmapper::node_api_transforms_content_mapped_files`, at its
  check that `node` is on `PATH`, which it is not in cargo's environment here. That test does not reach this code.
- `tsrs_determinism conformance`, run against a `ts-ref` at the pin (715a8bf8d):
  - **Switch off:** 38 runs, 0 failed.
  - **`TSRS_FAST_STORE=sign-all TSRS_SHARED_RESULTS=1`:** 38 runs, 1 failed. That is the fast-preset run, with 2
    tests: `compiler/circularInlineMappedGenericTupleTypeNoCrash(checkorder=typesfirst)` and
    `compiler/fallbackToBindingPatternForTypeInference(checkorder=typesfirst)`. Both are fixtures that give the checker
    a "types first" history on purpose.
  - What goes wrong: the recheck replaces the file's diagnostics with those of a fresh checker without that history.
    The harness's post-emit diagnostics still come from the pool checker, so the two counts disagree (TS-1), and a
    TS2589, or two TS2339, move from one list to the other.
  - What it means: a T1 recheck changes the diagnostics but not the later passes over the file (declaration
    diagnostics, emit, the emit resolver). Those passes run on the checker that owns the file. A landing version would
    have to move them to the recheck checker too.
- Not run: `tsrs_determinism check` (the catalog projects are not prepared under `bench/.work`), the top-400 configs,
  and the random-program harness (not built).

### 11.5 What it means

- Detection at the id sites cannot be cheap in a copy store. An import builds declaration-anchored types (declared
  type parameters, references) at a point a sequential checker would not have built them. Those types then meet the
  id tie-breaks thousands of times per run, in exactly the files that import the most.
- tsc-rs avoids this because its types are shared objects. A type parameter exists once, made by whichever worker
  resolved the declaration, and its order relative to another worker's types is never asked. tsrs's copy design has no
  such object to point at.
- Stage 2 (more kinds of shared results) would make every number above worse. **Do not continue the direction.** The
  prototype code was dropped; section 11.1 says what it was.
- What remains of section 7.1 is the cheaper lever: counting physical cores for the `--fast` checker count. That is a
  separate change, with its own measurements across the catalog.
