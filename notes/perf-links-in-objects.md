# perf-links-in-objects: value-symbol links in front of the symbols the checker creates

Status (2026-12-25): proposed in a pull request on a fork. `Checker::new_symbol` and `new_shared_data_symbol`
allocate the symbol's `ValueSymbolLinks` in front of it (`Symbol::new_with_links`, `new_shared_data_with_links`),
and `ValueSymbolLinkStore` (crates/tsrs_checker/src/links.rs) reads it from there. Binder symbols keep using the id
store. Output is identical; instructions -0.8% to -1.1%, wall -1.4% to -3.1% and default-checker peak RSS -0.6% to
-1.0% on the three local t3code projects.

## Why

pingdotgg/ts-rust (tsc-rs) is about 0.70x tsrs's wall and CPU on t3code apps/server, at one checker as well as by
default, so the gap is per-checker cost. One difference: tsc-rs keeps `ValueSymbolLinks` in the symbol object
(owned by the first checker that asks; others use a chain) and node symbol/type/signature links in tables indexed
by node id. tsrs finds a symbol's value links through `SplitIdStore<Symbol, IdLinkStore<_>>`: load the id word,
pick the block or ordinary store, index the group vector, read the group's 16-bit offset, then index the value
chunks. That is about 25 instructions and four dependent loads per hit.

Prior work did not try this. notes/mem-dense-link-tables.md and notes/mem-64.md change the stores' layout for
memory only. Their "inline 16-byte values for `value_symbol_links`" means values inline in the id table, not in the
symbol, and it was rejected for memory. notes/perf-round2-followups.md "Measured and rejected" has no in-object
link entry.

## Census (t3code apps/server, one checker)

Lookups counted with temporary `sitecount::hit` calls in every link-store `get` / `try_get` /
`try_get_if_id_assigned` / `has`, using the `tsrs_checker/site-counts` feature (not committed):

| store | lookups |
| --- | --- |
| value_symbol_links | 37.1M (9.0M `get`, 27.5M `try_get_if_id_assigned`, 0.6M `try_get`) |
| merged_symbols | 9.5M |
| symbol_node_links | 9.2M |
| type_node_links | 4.5M |
| alias_symbol_links | 2.3M |
| signature_links | 1.8M |
| all others | < 1.1M each |

The value links, split by symbol kind:

| | records made | lookups |
| --- | --- | --- |
| instantiated symbols (`new_shared_data_symbol`) | 1,646,301 | 14.3M |
| other checker-created transient symbols (`new_symbol`) | 1,242,263 | 12.1M |
| binder symbols | 425,726 | 10.8M |

The checker created 2,888,923 symbols, and 2,888,564 of them (99.99%) got value links. So a record allocated with
every checker-created symbol covers 87% of the records and 72% of the lookups. It also costs no extra memory: the
record moves out of the store's chunk, and the 2-byte group slot goes away with it.

## Design

- **Layout.** `WithLinks<T, S>` is `repr(C)`: the record `T`, then the usual symbol allocation `S`
  (`SymbolWithData`, or a bare `Symbol` for instantiated symbols). The `P<Symbol>` handed out points at the symbol,
  so every existing accessor works unchanged. The record sits `links_offset::<T>()` bytes in front of the symbol
  (16 with compressed pointers, 24 with plain pointers, 16 on 32-bit), and const assertions check that both layouts
  agree and stay 8-aligned.
- **Two layout bits** in `check_flags_and_kind` (bits 29-30, beside `SHARED_DATA`; `check_flags()` masks them
  off): `LINKS_PREFIX` says the record is there; `LINKS_MADE` says a `get` has made it.
- **No owner.** docs/PORTING.md "Threading" makes transient, merged and late-bound symbols checker-owned: only the
  checker that created a symbol touches it. tsc-rs needs an owner word because it puts the record in binder symbols
  too. Binder symbols keep the id store here.
- **Go's answers are kept.**
  - `get` and `try_get` still give the symbol an id if it has none (`SplitIdStore::assign_id`). Go's
    `symbolLinkStore.Get` / `TryGet` call `GetSymbolId`, and ids are observable: unique-symbol names embed them.
  - `try_get` / `has` answer "no links" until `LINKS_MADE` is set, as Go's `TryGet` returns nil for a symbol it was
    never asked for. `get_mapped_type_symbol_of_property` and the node builder's `has` checks depend on this.
  - A made record implies an id, so `try_get_if_id_assigned` needs no id load on the fast path.
- **Fast path.** `get` loads one word of the symbol header, compares two bits and returns `symbol - 16`. The first
  `get` of a symbol goes through `make` (`#[inline(never)]`), which assigns the id and sets `LINKS_MADE`.
- **Shared graph.** With `tsrs_core/shared-graph` compiled in, forks read the seed's transient symbols, so
  `VALUE_LINKS_PREFIX` is false and every symbol uses the store, as before.
- **Stable addresses.** The record lives as long as its symbol (arena, never moved). Callers that keep
  `P<ValueSymbolLinks>` across other link creations (`run_without_resolved_signature_caching`) are unaffected.

## Measurements

Linux, AMD Ryzen 7 255 (8 cores / 16 threads), 27 GiB RAM. Both binaries were built from the same tree with the
release profile (fat LTO, one codegen unit, no PGO, no BOLT). No hyperfine or perf on this machine. A small
`perf_event_open` wrapper counted user-space instructions over all threads (inherited), and `wait4` gave wall time
and peak RSS. Each project got one warm-up run per binary and mode, then 5 interleaved pairs per mode, with the
order alternating every repetition. Values are medians; full output with `--noEmit --incremental false --pretty
false`. "default" is 4 checkers.

| project | mode | instructions | wall | peak RSS |
| --- | --- | --- | --- | --- |
| t3code apps/server | single | 62.97 G -> 62.36 G (-0.97%) | 7.361 -> 7.236 s (-1.70%) | 1,340.7 -> 1,331.4 MiB (-0.69%) |
| | default | 108.16 G -> 106.89 G (-1.17%) | 4.459 -> 4.364 s (-2.13%) | 2,061.6 -> 2,049.5 MiB (-0.59%) |
| t3code apps/web | single | 37.69 G -> 37.40 G (-0.77%) | 4.214 -> 4.111 s (-2.44%) | 871.9 -> 872.5 MiB (+0.07%) |
| | default | 65.56 G -> 64.94 G (-0.94%) | 2.163 -> 2.105 s (-2.68%) | 1,284.3 -> 1,276.9 MiB (-0.58%) |
| t3code packages/client-runtime | single | 16.50 G -> 16.35 G (-0.92%) | 1.682 -> 1.658 s (-1.43%) | 411.7 -> 412.7 MiB (+0.24%) |
| | default | 32.26 G -> 31.91 G (-1.09%) | 1.047 -> 1.015 s (-3.06%) | 648.4 -> 642.2 MiB (-0.95%) |

(RSS in KiB / 1,024.) In every row the instruction ranges of the two binaries do not overlap; the instruction
spread within a binary is under 0.05%. The wall ranges do not overlap except in apps/web default and
client-runtime single. The single-checker RSS changes on apps/web and client-runtime are inside the run-to-run
spread (about ±1%).

Only these three catalog-shaped projects are checked out on this machine. The rest of `bench/projects.json` was
not measured.

## Correctness

- Full output identical between the two binaries at 1 and 4 checkers on the three t3code projects. Declaration
  emit (`--declaration --emitDeclarationOnly`, 4,655 `.d.ts` files) and its diagnostics are identical too.
- `tsrs-test run --suite all --baselines all` (dev profile): 0 fail, 0 crash. The 12 stress tests that hit the
  dev-build timeout under full load pass when rerun with `--timeout 900`.
- `tsrs_determinism conformance`: 38 runs, 0 failed.
- `tools/regressions.sh`: all pass. `cargo test -p tsrs_ast -p tsrs_checker -p tsrs_compiler`: ok.
- Clippy (`--all-targets`, warnings denied) and `tools/lint/source.mjs`: clean (new unsafe sites recorded).

## Tradeoffs and what is left

- Every checker-created symbol carries 16 bytes (compressed pointers) whether or not it gets links: 359 of 2.89M
  did not on apps/server. The store no longer holds those records, so the net is a small saving.
- A checker-created symbol must never reach another checker. That is the documented contract; no runtime check
  enforces it (an owner word would cost 8 bytes per symbol).
- The node stores (`symbol_node_links` 9.2M lookups, `type_node_links` 4.5M) are next. A node slot costs 8 bytes
  per node (notes/mem-dense-link-tables.md: 137 MB on vscode), and the owner-slot result below suggests that
  growing a widely used object costs more than the faster lookups save. Not tried.
- `mapped_symbol_links` (677K records, 1.0M lookups, nearly all on transient symbols) could share the prefix, but
  that would make every checker-created symbol bigger for about 1M lookups. Not tried.

## Follow-ups (measured, rejected)

**Owner-tagged slot on binder symbols (the tsc-rs design).** `Symbol::new` put an 8-byte `OwnerSlot` (owner tag,
record key) in front of every binder symbol, behind a third layout bit. A checker claimed an unclaimed slot with a
compare-and-swap on its first `get`. Tags came from a global counter and were never reused, so a dropped checker's
slot stays dead rather than being misread. Checkers that lost the race kept using the id store. Output was
identical. At one checker on apps/server, 9.4M of the 10.2M binder lookups hit the slot (7.4M
`try_get_if_id_assigned`, 1.9M `get`).

Against the change above (5 interleaved pairs, medians):

| project | mode | instructions | wall | peak RSS |
| --- | --- | --- | --- | --- |
| apps/server | single | +0.41% | -0.15% | +0.51% |
| | default | +0.81% | +2.23% | -0.02% |
| apps/web | single | +0.25% | +0.85% | +0.67% |
| | default | +0.66% | +1.75% | +0.47% |
| client-runtime | single | +0.32% | +0.42% | +2.42% |
| | default | +0.70% | +1.06% | +1.12% |

Parse and bind alone (`--noCheck`) were +0.1% instructions and +10-13 MB, so the loss is in the check phase.
Moving the slot path of `get` out of line did not change it (62.59 G against 62.61 G). Then the slot was allocated
but never used (no layout bit, so every lookup took the store path, exactly as before): 62.84 G against 62.35 G
(+0.79%), while using the slot gave 62.62 G. So the slot lookups save about 0.35%, but making every binder symbol
8 bytes larger costs about 0.8%. Most likely that is from symbol handles spreading out (Fx-hashed symbol-keyed
tables, cache density); with no profiler on this machine, that was not confirmed. The patch is not kept.

**`merged_symbols`.** 9.5M lookups at one checker (14.8M at four), but only about 930 records per checker: 96%
of the lookups are on binder symbols, and nearly all miss. A miss already ends after the block and group loads; a
cheaper negative test (a bitset) would save at most about 6 instructions per lookup, about 0.1%. Not built.
