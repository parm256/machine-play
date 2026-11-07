# Notes

Background for the project. Choices and their status live in [DECISIONS.md](DECISIONS.md), and where the two disagree, that file wins.

## The idea

Design a whole machine from scratch, as elegantly as possible, and capable of general-purpose computing: an ISA, a system emulator, a microkernel, and eventually a language.

**Motivation:** escape x86, C/C++, and Unix.

**Central ideas:**
- One program format, any hardware shape.
- Authority is the only protection. Code can only touch what it holds a capability to.
- Hardware affects speed, never meaning.

**Definition of done:** self-hosting. Boot the machine, get a shell, edit the compiler's source, and rebuild the compiler on the machine itself.

## The stack

```
Applications, shell, compiler (self-hosted)
─────────────── system interface ───────────────
User-space servers: init, memory, scheduler policy,
                    drivers, storage, console, loader
─────────────── capabilities + protected calls ──
Microkernel: threads, domains, interrupts, cap handoff
─────────────── ISA contract ────────────────────
Machine: emulator (fast mode or timing mode + config)
─────────────────────────────────────────────────
Host: Rust on a Mac

Off to the side: language + compiler → ISA → boot image
```

Each layer depends only on the contract below it, not its implementation.

**Easy to change:** timing engines, machine configs, devices, user-space servers, kernel policy, and the language front end.

**Hard to change:** capability rules, the memory model, the trap and protected-call mechanism, and language semantics. The ISA stays officially unstable until a kernel has run on it for a while.

## Repo layout

| Path | Holds |
|---|---|
| `spec/` | Prose contracts: ISA, capabilities, memory model, ABI, system interface |
| `arch/` | Instruction table, the single source for the decoder, assembler, and disassembler |
| `emu/` | `core/`, `fast/`, `timing/`, `devices/`, `configs/` |
| `tools/` | `asm/`, `disasm/`, `trace/`, `difftest/` |
| `lab/` | Benchmarks and experiment results |
| `kernel/`, `servers/` | Built for the new ISA, so outside the Rust workspace |
| `lang/` | `compiler/`, `std/`, `samples/` |

## Milestones

| # | Build | Done when |
|---|---|---|
| 0 | Instruction table, minimal fast and timing engines | A loop and a list walk give identical results on sequential and spatial configs |
| 1 | Assembler, core emulator, console | Hello world runs |
| 2 | Capabilities and traps | An out-of-bounds access faults, and a forged pointer fails |
| 3 | Kernel | Two isolated domains exchange messages through protected calls |
| 4 | Language and compiler | The kernel is rewritten in the language and still passes its tests |
| 5 | Servers | Boot to a shell, and read and write files on a disk |
| 6 | Self-hosting | The compiler rebuilds itself on the machine |

The lab keeps running throughout. The RV64I baseline arrives around milestone 1.

## The emulator

There are really two programs:

| | Fast mode | Timing mode |
|---|---|---|
| **Structure** | A fetch-decode-execute loop | A cycle-by-cycle or event-driven simulation |
| **Answers** | What does this program compute? | How long would it take on this hardware? |
| **Used for** | Running the OS and compiler | Architecture experiments |

Pipelines, out-of-order execution, and caches exist only in timing mode.

**Machine configs** describe microcores (the smallest unit that executes) and microparallels (groups of microcores cooperating on a region or loop), plus topology, latencies, and an area budget that stops you from configuring infinite cores. Configs must charge realistic costs, including for reconfiguration, or the results will flatter the design.

**Key test:** a race-free program must produce identical results on every config, and with hints on, off, or randomized. Random programs on random machines can check this automatically.

**Limit:** an emulator can only estimate performance, under the assumptions of its cost model.

## The ISA in brief

Sequential load/store RISC, with fixed 32-bit instructions, 32 registers that each hold an integer or a capability, and 32 separate floating-point registers. The full definition is in [spec/isa.md](spec/isa.md).

| From | Take | Leave |
|---|---|---|
| RISC-V | No condition flags, compare-and-branch, small base, extension model | Scrambled immediates, reliance on macro-op fusion, CSR sprawl |
| A64 | Fixed encoding, zero register, conditional select, load/store pair, scaled addressing, bitfield ops | Flags, huge instruction count, exception-level complexity |

## Concepts

**Capability:** a pointer that carries the permission to use it: address, bounds, permissions, seal type, and a hidden tag. It can't be forged, can only shrink, and is checked on every access. In effect, it's a handle that can't be faked, needs no separate check, and is the only way to reach what it refers to.

**Tag:** the hidden bit proving a capability is genuine. Tags exist only in memory and registers, so capabilities can't be written to disk or sent as bytes.

**Sealing:** locks a capability so it can be passed around but not used or changed, until someone with matching authority unseals it. This gives unforgeable handles without a lookup table.

**`invoke`:** a CPU instruction, not a syscall. It takes two capabilities sealed with the same type, unseals both, and jumps to the server's entry point, with no kernel involved. Software handles register clearing, stack swaps, and returns.

**How programs get capabilities:** the launcher fills in the imports listed in a program's image, and `main` receives them. Later they arrive through call arguments, return values, or shared memory. Every capability traces back to what the kernel gave `init` at boot.

**Memory model:** the rule for what order other cores see your memory accesses in. This is unrelated to load-use hazards, which only affect timing on one core.

**Read-modify-write:** an atomic update, usually done by holding exclusive ownership of a cache line for a moment. It works like a tiny hardware lock that can't be interrupted, can't crash while held, and can't deadlock.

**Page table:** only decides where data lives, never who may access it. Capabilities handle protection.

## Language ideas

Nothing here is decided. It comes up at milestone 4.

- **Style:** Zig-like simplicity with `comptime` and explicit allocation, plus Rust-style enums, pattern matching, and move semantics. No full borrow checker, partly because the compiler must eventually be rewritten in this language.
- **References:** `ref T` in a struct is a 4-byte offset into the struct's own region, and `cap T` is a 16-byte capability. Layout stays predictable from the source.
- **Regions:** they nest as a hierarchy of narrowing capabilities. A reference needs only one base however deep the nesting goes, and most code never names a region.
- **Effects and capabilities are one concept:** an effect is a capability needed at call time, and a capture is one a value already holds. What a function can reach is both together, and it's pure only if both are empty.
- **Lifetimes:** a value can't outlive what it captured. A handler introduces a scoped capability, so returning a closure past its handler is the same error as returning a reference past its arena. Ownership is still needed for exclusivity.
- **`atomic` blocks:** the compiler lowers them to the cheapest mechanism that works, and effects ban irreversible work inside them. This is deferred.
- **Uniformity:** typed traits play the role of Plan 9's files, with a generated interface description for runtime discovery and versioning.
- **Test early:** write sample programs in `lang/samples/` before committing, such as a kernel IPC path, an arena-based list, and a driver.

## Lab experiments

- Your ISA vs RV64I on the same core shapes, to find the cost of capabilities
- Dynamic region formation on dataflow and spatial engines, with and without compiler hints
- An explicit-dataflow extension (stop bits and wires) vs invisible blocks
- 16-byte vs 8-byte compact vs 4-byte offset pointers, on a list walk and a pointer-heavy benchmark
- `pfor` on sequential, wide, and fabric configs, including how it handles traps
- Revocation filter cost on pointer-heavy programs, and sweep cost on a high-churn heap
- Weak-ordering stress mode, to expose bugs the fast loop hides

## Known risks

- **Scope:** years of evenings even with help. Milestones 0–3 are satisfying on their own.
- **No existing software:** without POSIX, nothing ports over. RV64I in a sandbox is the partial escape hatch.
- **Too much in hardware:** the iAPX 432 is the cautionary tale, so keep the capability rules small.
- **Protected calls:** re-entrancy and per-thread stacks in the callee are unsolved.
- **Spectre:** capabilities don't stop it, and hardware must not speculate past failed checks.
- **Live migration:** the global page table makes moving running programs between machines harder.
- **Auto-parallelization:** it has a poor record outside regular array code, so keep parallelism explicit and checked.

## Prior art

| Topic | Look at |
|---|---|
| Capability hardware | CHERI, Morello, CHERI-RISC-V, CHERIoT, CHERI Concentrate |
| Capability history | Burroughs B5000, IBM System/38, iAPX 432 |
| Revocation | CHERIvoke, Cornucopia, CHERIoT's load filter |
| Microkernels | seL4, KeyKOS, EROS |
| Single address space | Opal, Mungi |
| Dataflow | Manchester, MIT Tagged-Token, Monsoon, WaveScalar, TRIPS, Microsoft E2 |
| Regions behind a sequential ISA | Transmeta, Nvidia Denver |
| Separating translation from protection | The Mill |
| Effects and capture | Koka, Effekt, Scala 3 capture checking, Haskell STM |
| Regions and memory | MLKit, Cyclone, Hylo, Legion |
| Namespaces and uniform interfaces | Plan 9 and 9P |
