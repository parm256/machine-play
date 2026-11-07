# Decisions

## Confirmed

### 1. Blocks are invisible to the architecture (2026-11-06)

- **Semantics:** the ISA is sequential. Each instruction sees the results of the one before it.
- **Traps:** precise at instruction boundaries.
- **Registers:** 32 ordinary registers, with no architectural wires.
- **Blocks:** each machine forms its own internally, with whatever size and shape suit its hardware.
- **Hints:** the compiler can mark good regions in an optional sidecar table in the binary. Hints can change speed but never results, and a machine can ignore them.
- **Memory conflicts:** engines running regions in parallel check for conflicts at runtime and roll back if needed. Compiler claims about overlap are not trusted.
- **Reserved space:** some opcode space stays free for a possible explicit-dataflow extension (stop bits and wires), if the lab shows it is worth it.

**Why:**
- Hardware affects speed, never meaning, by construction.
- Traditional pipelines and out-of-order cores pay no penalty.
- Compilers don't have to form correct blocks.
- Exposing microarchitecture in an ISA tends to age badly (delay slots, Itanium, TRIPS).

**Cost:** dataflow and spatial engines must reconstruct dependencies at runtime and check memory conflicts. The lab will measure this.

**Rejected:** visible atomic blocks, with stop bits, wires, reads that see block-start state, a 16-instruction limit, and irreversible operations ending a block. These survive only as the optional extension.

### 2. Capability format (2026-11-06)

- **Layout:** 128 bits plus a hidden tag: permissions (12), `otype` (16), compressed bounds (34), reserved (2), address (64).
- **Permissions:** `R`, `W`, `X`, `LC`, `SC`, `LM`, `G`, `SL`, `Seal`, `Unseal`, `Sys`, and one reserved bit. Permissions and bounds can only shrink.
- **Privilege:** no kernel mode. Privilege is the `Sys` permission on the program counter's capability.
- **Registers:** all 32 hold an integer or a capability. Integer operations clear the tag.
- **Memory access:** always through a capability, including instruction fetch. The RV64I sandbox is the one exception, using a default capability.
- **Sealing:** a sealed capability can be passed but not used or changed. Reserved `otype` values cover sealed function pointers and return addresses.
- **Protected calls:** `invoke code, data` checks two capabilities sealed with the same `otype`, unseals both, and jumps, without entering the kernel. Register clearing, stack swaps, and return capabilities are software, so expect tens of cycles.
- **Translation:** one global page table by default, used only for translation. Isolated domains with their own address spaces are the exception, so the ISA has a translation root register and address-space IDs from the start.
- **Planned experiment:** 8-byte compact capabilities that are short only in memory (`loadc`, `storec`), expanding relative to a region capability. Opcodes stay reserved, and tag granularity is configurable in the emulator until the lab compares 16-byte, 8-byte, and 4-byte forms.

**Why:** one mechanism replaces rings, per-process protection, and most syscalls, and calls between components avoid the classic microkernel penalty.

**Known problems:**
- Re-entrant calls and per-thread stacks in the callee are unsolved. Revisit during the kernel milestone.
- Hardware must not speculatively access memory past a failed check.
- Context switches save twice as much register state.

### 3. Memory model (2026-11-06)

- **Architecture:** load/store. Only loads and stores touch memory.
- **Ordering:** weak, with explicit acquire, release, and fence operations.
- **Guarantee:** programs without data races behave as if sequentially consistent.
- **Formal rules:** borrow closely from RISC-V's RVWMO rather than inventing new ones.
- **Security requirement:** a capability and its tag always load and store as one indivisible unit. Tearing could forge a capability.
- **Atomics:** both compare-and-swap with read-modify-write and load-linked/store-conditional. CAS and RMW are the idiom. All have `.acq` and `.rel` variants, and swap, CAS, and LL/SC work on full capabilities.
- **Atomic `cadd`:** atomically moves the address of a capability in memory, keeping its tag, with the same rules as `cadd`. Details are still to be specified.
- **Generated code:** an explicit instruction syncs the instruction cache for an address range, reaching all cores.
- **Device memory:** marked by a page attribute, and strictly ordered, uncached, and never speculated. Being a device is a fact about the memory, so this can't get out of sync.

**Why:** ordering becomes something code asks for, matching how authority and effects work. Hardware stays free to reorder, while correct programs get simple behavior.

**Cost:** the fast emulator loop hides weak-ordering bugs, so the emulator needs a stress mode that reorders accesses within the rules.

### 4. Revocation (2026-11-06, provisional)

- **Principle:** no individual capability is revoked. Authority ends when what it refers to dies.
- **Services:** the server deletes its record behind a sealed handle, and every handle stops working.
- **Memory:** one "dead" bit per 16 bytes. Freeing sets the bits, and hardware clears a capability's tag if it is loaded from memory while the bit for its base is dead. The filter can be turned off per page.
- **Unmapping:** only for returning physical memory, not for revocation. Unmapping must also flush the range from virtual caches on all cores, so it should be batched.
- **Sweeper:** an optional user-space server, needed only to reuse addresses. It uses a privileged way to scan tags in bulk, plus a page bit recording whether capabilities have ever been stored there.
- **Region policies:**
  - **Reuse directly:** reset the arena with no bits set. Language protection only, and only for regions not shared with untrusted code.
  - **Never reuse:** set bits, and unmap pages once entirely dead. Full protection with no sweeper, but it wastes partly dead pages and uses up addresses.
  - **Sweep and reuse:** set bits, quarantine, and reuse after a sweep. Full protection, at the cost of background work and quarantined memory.

**Why:** one rule gives use-after-free protection, cheap shared objects, safe heaps, and cheaper freeing, with the sweeper added only when needed.

**Known limits:**
- A capability already in a register keeps working until it is scanned, though it can only reach quarantined memory.
- Plain 4-byte offsets skip the filter and rely on the language.
- Cutting off a hostile holder immediately requires scanning its threads' registers.

**Lab should measure:** filter cost on pointer-heavy programs, and sweep cost on a high-churn heap.

## Proposed, not yet confirmed

- **Repo:** one monorepo with a Rust workspace.
- **Compact pointers:** scaled offset addressing and a "holds no capabilities" page attribute in hardware. Most in-memory links use 32-bit region offsets.
- **System interface:** typed traits for uniformity, plus a compiler-generated interface description for runtime discovery and versioning.
- **Program format:** a custom image format listing regions, imported capabilities, a capability table, the entry point, and optional hints and debug info. No ELF-style sections.
- **Language:** Zig-like simplicity with Rust-style enums and move semantics, plus regions and effects, and no full borrow checker.
  - `ref T` in a struct is a 4-byte offset into the struct's own region.
  - `cap T` in a struct is a 16-byte capability.
  - Regions nest, and most code never has to name them.
- **RV64I decoder:** added as a control group for performance comparisons.

## Deferred

- **Effect system (was decision 6):** language work, with no ISA requirement beyond cheap calls. Decide at milestone 4, after writing sample programs. Ideas to start from:
  - Unify capabilities and effects: an effect is a capability needed at call time, and a capture is one a value already holds.
  - Handlers introduce scoped capabilities. Regions work the same way, and a value can't outlive what it captured.
  - Handlers resume immediately, abort, or resume once, with no multi-shot resume.
  - Capture tracking replaces much of what lifetimes do, but not ownership. Move semantics are still needed for exclusivity.
- **Declaring parallel loops (was decision 5):** `pfor` as a promise from the program, a hint the machine checks, or threads only. Vector instructions are an optional extension either way. Keep opcode space reserved, and settle this in the lab, including how `pfor` handles traps.
- **Dependency analysis:** how the compiler proves loops are independent, plus runtime overlap checks and a task runtime built on effects. This is language work with no effect on the ISA.
- **Atomic sections:** a language-level `atomic` lowering to basic atomics, hardware sections, or both. Revisit later.
