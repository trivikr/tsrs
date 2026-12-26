# perf-fast-physical-cores: `--fast` counts a core with two hardware threads once (2026-12-26)

`--fast` sizes its default checker pool from the cores (`default_checkers_for_parallelism`, checkerpool.rs): every
core up to 16, then half the cores, from 4 to 32. "Cores" was `available_parallelism`, which counts hardware threads.
Every measurement behind the rule was taken on machines with one thread per core:
- Apple Silicon Macs;
- Graviton (notes/perf-build-fast-defaults.md);
- the Depot EPYC 9R45 runners (notes/perf-memory-traffic-32.md; AWS's 8th-generation AMD instances have no SMT);
- the 16-vCPU README bench behind notes/perf-default-checkers-16.md, on the same runner family.

notes/perf-frontend-64.md says "2 threads per core" for the 64-vCPU runner; notes/perf-memory-traffic-32.md, on the
same runner, says one.

What is new is a machine with SMT. While designing a shared store, notes/design-fast-shared-store.md section 7.1 found
that on an 8-core, 16-thread Ryzen `--checkers 8` beat the default of 16 on all three t3code projects. The default now
counts physical cores (`tsrs_core::cores::available_cores`):
- **Linux:** the distinct `core_cpus_list` sets among the CPUs in the thread's affinity mask, never above
  `available_parallelism`, which also applies a CPU quota.
- **macOS:** `available_parallelism × hw.physicalcpu / hw.logicalcpu`. This is 1 on Apple Silicon, so nothing
  changes there.
- **Elsewhere (Windows):** unchanged.

Machines without SMT get the same count as before. `-b --fast` (`fast_build_builders`, `fast_build_checkers`) still
counts hardware threads; it was not measured here.

## Machine and method

- **Machine:** AMD Ryzen 7 255 (Zen 5, 8 cores, 16 threads), Fedora, kernel 7.3, THP `madvise`.
- **Builds:** release builds of `main` 53c59aae and of this branch, which picks 16 and 8 checkers on this machine.
- **Commands:** `-p <config> --noEmit --incremental false --composite false --pretty false --fast`.
- **Timing:** a node script running `/usr/bin/time`, 1 warmup and 7 rounds that alternate the order of the arms;
  medians are shown. The load average was below 1.5 at the start.
- **CPU** is user + system time.
- **Diagnostics:** their hash was the same in every run of both arms on every project.
- **Projects:** every `bench/projects.json` project prepared locally, plus two more t3code packages (apps/web,
  packages/client-runtime).

## Result

| project | main wall | branch wall | wall | main CPU | branch CPU | CPU | main RSS | branch RSS | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| t3code-server | 2.85 s | 2.45 s | -14% | 39.4 s | 19.4 s | -51% | 2921 MiB | 2272 MiB | -22% |
| t3code-web | 2.23 s | 1.74 s | -22% | 32.9 s | 13.9 s | -58% | 2329 MiB | 1610 MiB | -31% |
| t3code-client-runtime | 1.23 s | 0.88 s | -28% | 16.9 s | 6.6 s | -61% | 1340 MiB | 866 MiB | -35% |
| drizzle-orm | 0.22 s | 0.19 s | -14% | 2.5 s | 1.4 s | -45% | 460 MiB | 361 MiB | -22% |
| cal-diy | 0.95 s | 0.86 s | -9% | 12.6 s | 6.7 s | -47% | 1592 MiB | 1251 MiB | -21% |
| formbricks-web | 1.10 s | 1.02 s | -7% | 13.8 s | 8.1 s | -42% | 1717 MiB | 1485 MiB | -14% |
| webpack | 0.23 s | 0.22 s | -4% | 2.9 s | 1.7 s | -41% | 451 MiB | 387 MiB | -14% |
| supabase-studio | 1.04 s | 1.02 s | -2% | 13.7 s | 8.1 s | -41% | 1480 MiB | 1235 MiB | -17% |
| date-fns | 0.10 s | 0.10 s | 0% | 0.8 s | 0.6 s | -22% | 169 MiB | 163 MiB | -4% |
| mui-docs | 1.11 s | 1.17 s | +5% | 11.5 s | 6.9 s | -40% | 1404 MiB | 1219 MiB | -13% |
| mikro-orm | 1.05 s | 1.10 s | +5% | 14.0 s | 7.7 s | -45% | 1527 MiB | 1281 MiB | -16% |
| vscode | 1.45 s | 1.65 s | +14% | 20.9 s | 13.8 s | -34% | 1877 MiB | 1757 MiB | -6% |
| next-packages-next | 0.33 s | 0.44 s | +33% | 4.1 s | 2.5 s | -40% | 591 MiB | 518 MiB | -12% |

xstate-main, Compiler and Compiler-Unions are not shown: they are too small to get more than 8 checkers either way,
and they were the same within noise.

- **CPU and peak RSS:** lower on every project whose count changed, by 22-61% and 4-35%.
- **Wall time:** 6 projects faster (7-28%), 3 within 4%, and 4 slower: mui-docs and mikro-orm by 5%, vscode by 14%,
  next-packages-next by 33%.
- **The trade:** on SMT machines, vscode and next-packages-next give up wall time for the CPU and memory every
  project saves.

### No count in between is better for everyone

`--fast --checkers N` on `main`, median of 5 interleaved rounds after 1 warmup:

| project | 16 | 12 | 10 | 8 |
| --- | ---: | ---: | ---: | ---: |
| vscode | 1.45 s | 1.55 | 1.60 | 1.63 |
| next-packages-next | 0.32 | 0.33 | 0.35 | 0.44 |
| mikro-orm | 1.05 | 1.12 | 1.09 | 1.10 |
| mui-docs | 1.10 | 1.14 | 1.14 | 1.12 |
| t3code-server | 2.75 | 2.85 | - | 2.43 |
| t3code-web | 2.22 | 2.02 | - | 1.74 |
| t3code-client-runtime | 1.24 | 1.03 | - | 0.88 |

vscode gets faster with every checker added. The t3code projects get slower; they duplicate the most per checker, and
t3code-server is slowest at 12. next-packages-next jumps between 10 and 8 checkers.

### Instructions

Single-threaded instructions are the same on both builds: `perf stat -e instructions:u`, `--fast --singleThreaded`,
median of 3. The single-threaded path never reads the core count.

| project | main | branch |
| --- | ---: | ---: |
| t3code-client-runtime | 16,213.6 M | 16,213.5 M |
| drizzle-orm | 4,856.5 M | 4,856.7 M |

### The count under affinity

Inferred from the `--extendedDiagnostics` `Types` counter on t3code-server, which grows with the checker count:
- no restriction: 8 checkers;
- `taskset -c 0-7`, one thread on each of 8 cores: 8;
- `taskset -c 0-5`: 6;
- `taskset -c 0-3,8-11`, both threads of 4 cores: 4;
- `taskset -c 0,8`, one core: the floor of 4.

`cores_test.rs` (tsrs_core) checks the one-core and two-core cases under `taskset` when the machine has SMT.

## Not measured

- An Intel Mac with Hyper-Threading, where the macOS branch halves the count, or a hybrid Intel CPU. On a hybrid CPU
  the P-cores have two threads and the E-cores one; each distinct core counts once.
- An SMT machine with more than 16 cores, where the half-the-cores rule now uses physical cores.
- `-b --fast` on SMT.
