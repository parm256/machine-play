# ISA

This is the contract for instruction encoding and behavior. The reasons behind it are in [DECISIONS.md](../DECISIONS.md), and it stays officially unstable until a kernel has run on it for a while.

## Principles

- **Sequential:** each instruction sees the results of the one before it, and traps are precise at instruction boundaries.
- **Nothing is implementation-defined:** every encoding either has one defined result or traps. Fields marked as zero must be zero, or the instruction traps.
- **Only using authority can trap:** computing an invalid capability produces a value with no tag. The fault comes when that value is used.

Two sources of nondeterminism are intended: `scond` can fail, and `CYCLE` depends on the machine. `tools/difftest` has to allow for both.

## State

| State | Width | Notes |
|---|---|---|
| `x0`–`x31` | 64 bits + 64 bits of metadata + tag | Each holds an integer or a capability |
| `f0`–`f31` | 64 bits | Untagged, so they can never hold a capability |
| PCC | Capability | The program counter's capability, and its address is the PC |
| System registers | Capability-sized | See [System registers](#system-registers) |

`x0`, also named `zr`, reads as zero with no tag, and writes to it are discarded. `x31` receives the unsealed data capability from `invoke`. It must be fixed, because a caller-chosen destination would let the caller forge what the server reads. All other registers have no hardware role, and the [ABI](abi.md) assigns them.

Memory is little-endian. Instructions are 4 bytes and must be 4-byte aligned.

## Formats

The major opcode, in bits 5–0, selects the format. Register fields never move. Immediates are contiguous and end at bit 31, so the sign bit is always bit 31.

```
      31          21 20  16 15  11 10   6 5    0
R3    |   fn (11)   |  c   |  b   |  a   |  op |
R4    | fn(6) |  d  |  c   |  b   |  a   |  op |
R3I   |   imm11     |  c   |  b   |  a   |  op |
R2I   |       imm16        |  b   |  a   |  op |
R1I   |          imm21            |  a   |  op |
I     |               imm26              |  op |
```

Three instruction groups subdivide a format:

```
                  31        19 18  16 15  11 10   6 5    0
Load, store      |   imm13    | size |  b   |  a   |  op |

                  31  28 27    22 21    16 15  11 10   6 5    0
Bitfield         |  fn  | width  |  pos   |  b   |  a   |  op |

                  31         16 15  14 13  11 10   6 5    0
mov              |    imm16    |  hw  |  fn  |  a   |  op |

                  31         16 15     8 7   6 5    0
clear            |    mask     |   0    |bank|  op  |
```

Immediates are sign-extended unless stated otherwise. The assembler has one mnemonic per operation, and the operands pick the encoding: `add a, b, c` is R3, and `add a, b, 5` is R2I.

## Major opcodes

There are 34 active, 9 reserved, and 21 unassigned. An unassigned or reserved opcode traps.

| Op | Name | Format | Contents |
|---|---|---|---|
| `0x00` | illegal | | Always traps, so zeroed memory faults |
| `0x01` | `alu` | R3 | [Integer operations](#integer-operations) |
| `0x02` | `sel` | R4 | Conditional select |
| `0x03` | `bitfield` | Bitfield | Immediate shifts, extract, insert |
| `0x04` | `mov` | mov | `movz`, `movk` |
| `0x05` | `adr` | R1I | Capability from PCC + offset |
| `0x06` | `clear` | clear | Zero registers by mask |
| `0x07` | `cap` | R3 | [Capability instructions](#capability-instructions) |
| `0x08` | `add` | R2I | Immediate form |
| `0x09` | `addw` | R2I | Immediate form |
| `0x0A` | `and` | R2I | Immediate form |
| `0x0B` | `or` | R2I | Immediate form |
| `0x0C` | `xor` | R2I | Immediate form |
| `0x0D` | `slt` | R2I | Immediate form |
| `0x0E` | `sltu` | R2I | Immediate form |
| `0x10` | `load` | Load | All load sizes |
| `0x11` | `store` | Store | All store sizes |
| `0x12` | `indexed` | R3 | Loads and stores as `[b, c << s]` |
| `0x13` | `ldp` | R3I | Load 2 doublewords, offset ×8 |
| `0x14` | `stp` | R3I | Store 2 doublewords, offset ×8 |
| `0x15` | `lcp` | R3I | Load 2 capabilities, offset ×16 |
| `0x16` | `scp` | R3I | Store 2 capabilities, offset ×16 |
| `0x17` | `atomic` | R3 | [Atomics and fences](#atomics-and-fences) |
| `0x18` | `beq` | R2I | Branch if equal |
| `0x19` | `bne` | R2I | Branch if not equal |
| `0x1A` | `blt` | R2I | Branch if less, signed |
| `0x1B` | `bge` | R2I | Branch if greater or equal, signed |
| `0x1C` | `bltu` | R2I | Branch if less, unsigned |
| `0x1D` | `bgeu` | R2I | Branch if greater or equal, unsigned |
| `0x1E` | `j` | I | Direct jump |
| `0x1F` | `call` | R1I | Direct call |
| `0x20` | `indirect` | R3 | `j`, `call`, `ret`, `invoke` through a register |
| `0x21` | `system` | R3 | [System instructions](#system-instructions) |
| `0x30` | FP | R3 | Reserved: arithmetic, moves, conversions |
| `0x31` | FP | R4 | Reserved: fused multiply-add |
| `0x32`–`0x35` | Vector | | Reserved: optional extension, not designed |
| `0x36` | Block header | | Reserved: must act as a no-op on a machine that ignores it |
| `0x37`–`0x38` | `loadc`, `storec` | | Reserved: compact capability experiment |
| `0x3F` | illegal | | Always traps, so all-ones memory faults |

Unassigned: `0x0F`, `0x22`–`0x2F`, and `0x39`–`0x3E`.

## Integer operations

### `alu` (R3)

`op a, b, c`. Bit 5 of `fn` selects the `.w` form, which operates on the low 32 bits and sign-extends the result.

| `fn` | Op | Result | | `fn` | Op | Result |
|---|---|---|---|---|---|---|
| `0x00` | `add` | `b + c` | | `0x09` | `sltu` | `b < c`, unsigned |
| `0x01` | `sub` | `b - c` | | `0x0A` | `mul` | Low 64 bits of `b × c` |
| `0x02` | `and` | `b & c` | | `0x0B` | `mulh` | High 64 bits, signed |
| `0x03` | `or` | `b \| c` | | `0x0C` | `mulhu` | High 64 bits, unsigned |
| `0x04` | `xor` | `b ^ c` | | `0x0D` | `div` | Signed quotient |
| `0x05` | `sll` | Shift left | | `0x0E` | `divu` | Unsigned quotient |
| `0x06` | `srl` | Shift right, logical | | `0x0F` | `rem` | Signed remainder |
| `0x07` | `sra` | Shift right, arithmetic | | `0x10` | `remu` | Unsigned remainder |
| `0x08` | `slt` | `b < c`, signed | | | | |

The `.w` forms are `addw`, `subw`, `sllw`, `srlw`, `sraw`, `mulw`, `divw`, `divuw`, `remw`, and `remuw`. Other `fn` values trap.

- **Wrapping:** arithmetic wraps, and nothing traps on overflow.
- **Shifts:** the amount is taken modulo 64, or modulo 32 for `.w`.
- **Division by zero:** the quotient is all ones, and the remainder is the dividend.
- **Signed overflow:** `MIN / -1` gives a quotient of `MIN` and a remainder of 0.

### Capability carry rule

Integer operations read the address field of a tagged operand. Most then produce an integer with no tag and zero metadata. `add`, `sub`, `and`, `or`, and `xor`, and their immediate forms, carry the capability instead:

| Operands | Result |
|---|---|
| `add`, `and`, `or`, `xor` with one tagged operand | Capability, whichever side it's on |
| `sub cap, int` | Capability |
| `sub int, cap` | Integer |
| Two tagged operands | Integer, so `sub p, q` gives a pointer distance |

A carried capability keeps its metadata, and its address becomes the computed result. It loses its tag if the new address can't be represented, or if it's sealed and the address changed, so `mov` keeps sealed capabilities intact. Whenever the result has no tag, its metadata is zero.

The `.w` forms always clear the tag. `add a, b, 0` is `mov`. Use `cget a, b, addr` to read an address as an integer.

### `sel` (R4)

`sel a, b, c, d` sets `a` to all 129 bits of `b` if `d` is nonzero, and otherwise to all 129 bits of `c`. `fn` must be zero.

### `bitfield`

| `fn` | Op | Result |
|---|---|---|
| 0 | `sll a, b, pos` | Shift left |
| 1 | `srl a, b, pos` | Shift right, logical |
| 2 | `sra a, b, pos` | Shift right, arithmetic |
| 3 | `ubfx a, b, pos, width` | Extract `width` bits at `pos`, zero-extended |
| 4 | `sbfx a, b, pos, width` | Extract `width` bits at `pos`, sign-extended |
| 5 | `bfi a, b, pos, width` | Insert the low `width` bits of `b` into `a` at `pos` |

`width` holds the bit count minus 1, and `width` must be zero for shifts. The result clears the tag. If `pos` plus the bit count exceeds 64, the instruction traps.

### `mov`

| `fn` | Op | Result |
|---|---|---|
| 0 | `movz a, imm16, hw` | `imm16 << (16 × hw)`, other bits zero |
| 1 | `movk a, imm16, hw` | Replaces those 16 bits of `a`, keeping the rest |

`imm16` is not sign-extended here. The result clears the tag.

### `clear`

`clear {registers}` zeroes every register whose mask bit is set and clears its tag. A machine can use this to skip earlier writes to those registers, as long as a trap still sees precise state.

| `bank` | Mask covers |
|---|---|
| 0 | `x0`–`x15` |
| 1 | `x16`–`x31` |
| 2 | `f0`–`f15` |
| 3 | `f16`–`f31` |

## Memory access

Every access goes through a capability in register `b`. An access traps unless the capability is tagged and unsealed, has the needed permission, and covers the whole access within its bounds. The address must also be a multiple of the access size. `x0` as a base always traps.

Checks run in a fixed order, and the first failure sets `CAUSE`: tag, seal, permission, bounds, alignment, then whether the address is mapped. Capability-sized accesses, pairs, and atomics work only on RAM, and on a device they raise a page fault.

### Loads and stores

`load` and `store` share one layout. The offset is `imm13` scaled by the access size, and a constant offset that isn't a multiple of that size can't be encoded.

| `size` | Load | Store | Bytes | Offset range |
|---|---|---|---|---|
| 0 | `lb` | `sb` | 1 | ±4 KiB |
| 1 | `lh` | `sh` | 2 | ±8 KiB |
| 2 | `lw` | `sw` | 4 | ±16 KiB |
| 3 | `ld` | `sd` | 8 | ±32 KiB |
| 4 | `lc` | `sc` | 16 | ±64 KiB |
| 5 | `lws` | traps | 4 | ±16 KiB |
| 6 | `flw` | `fsw` | 4 | ±16 KiB |
| 7 | `fld` | `fsd` | 8 | ±32 KiB |

Loads zero-extend, except that `lws` sign-extends. In a store, `a` is the data register. `flw` and `fsw` use `f` registers for `a`, and so do `fld` and `fsd`. `flw` zero-fills the upper 32 bits.

Capability rules:

- **`lc`:** with no `LC` permission on the base, the loaded tag clears. With no `LM`, a loaded unsealed capability loses `W` and `LM`. The tag also clears if the dead bit for the loaded capability's base is set and the filter is on for that page.
- **`sc`:** storing a tagged capability needs `SC` on the base. Storing a capability that lacks `G` needs `SL` on the base. Otherwise it traps.
- **Other stores:** writing any byte of a 16-byte granule clears that granule's tag.
- **Indivisibility:** a capability and its tag always load and store as one unit.

### Indexed

`ld a, [b, c << s]` computes `b + (c << s)`, and `c` is read as a full 64-bit integer. The bounds check uses `b`'s capability directly, with no intermediate capability.

| `fn` bits | Field | Meaning |
|---|---|---|
| 23–21 | `size` | Same codes as above |
| 24 | | 0 load, 1 store |
| 27–25 | `s` | Shift, 0–7 |
| 31–28 | | Zero |

### Pairs

`ldp a, c, [b, imm]` accesses two consecutive elements, with `a` at the lower address. The two accesses are separate, each indivisible, and the pair as a whole isn't atomic.

All checks happen before anything changes, so a trap leaves no partial result. In the loads, `a` and `c` naming the same register traps, unless that register is `x0`.

### Atomics and fences

`op a, c, [b]`, with no offset. `a` receives the old value, and memory receives `op(old, c)`.

| `fn` bits | Field | Meaning |
|---|---|---|
| 24–21 | `op` | See below |
| 26–25 | `size` | 0 word, 1 doubleword, 2 capability |
| 28–27 | `order` | 0 none, 1 `.acq`, 2 `.rel`, 3 `.acq.rel` |
| 31–29 | | Zero |

| `op` | Name | Behavior | Capability size |
|---|---|---|---|
| 0 | `swap` | Replaces the value | Yes |
| 1 | `cas` | `a` holds the expected value and receives the old one, and `c` is the new value | Yes, comparing all 129 bits |
| 2 | `ll` | Load-linked | Yes |
| 3 | `scond` | Store-conditional, `a` becomes 0 on success or 1 on failure | Yes |
| 4–7 | `add`, `and`, `or`, `xor` | Read-modify-write | Yes, following the carry rule |
| 8–11 | `min`, `max`, `minu`, `maxu` | Read-modify-write | No, traps |
| 15 | `fence` | Orders memory by `order`, and every register field must be zero | Not applicable |

Word results zero-extend, matching `lw`. A word `cas` compares only the low 32 bits of `a`, so a sign-extended expected value still matches. The ordering rules are in the [memory model](memory-model.md).

## Control flow

| Instruction | Target | Link |
|---|---|---|
| `beq` and other branches | PC + `imm16` × 4, ±128 KiB | None |
| `j label` | PC + `imm26` × 4, ±128 MiB | None |
| `call a, label` | PC + `imm21` × 4, ±4 MiB | `a` |
| `j b` | Capability in `b` | None |
| `call a, b` | Capability in `b` | `a` |
| `ret b` | Return-sealed capability in `b` | None |
| `invoke b, c` | See below | None |

PC is the address of the current instruction. The assembler accepts `call label` as shorthand for `call lr, label`. Branches take `a` and `b` as their operands and compare address fields as 64-bit integers.

**Links:** the link value is PCC at the next instruction, sealed with the reserved return `otype`.

**Indirect jumps:** these use the `indirect` opcode, where `fn` is 0 for `j b`, 1 for `call a, b`, 2 for `ret`, and 3 for `invoke`.
- `j b` and `call a, b` accept an unsealed capability or one sealed with the reserved function `otype`, and they unseal it.
- `ret` accepts only the reserved return `otype`, which stops either kind being used as the other.
- The target must be tagged, have `X`, and be 4-byte aligned. Otherwise the jump itself traps.

**`invoke`:** `b` and `c` must be tagged and sealed with the same non-reserved `otype`, `b` must have `X`, and `c` must not. It then sets PCC to `b` unsealed and `x31` to `c` unsealed. It writes no link. Register clearing, stack swaps, and returns are software.

**`adr`:** `adr a, imm21` sets `a` to PCC with its address at PC + `imm21` × 4, reaching ±4 MiB. It follows the carry rule.

A direct branch or jump outside PCC's bounds completes, and the fetch at the target traps.

## Capability instructions

The `cap` opcode uses `fn` values 0–4. None of these trap. Invalid inputs produce an integer: `b`'s address, zero metadata, and no tag.

| `fn` | Instruction | Result |
|---|---|---|
| 0 | `bound a, b, c` | `b` with bounds `[address, address + c)`, and the tag clears if `b` is sealed, the bounds aren't exactly representable, or they aren't inside `b`'s bounds |
| 1 | `perm a, b, c` | `b` with permissions ANDed with the low 12 bits of `c`, and the tag clears if `b` is sealed |
| 2 | `cget a, b, field` | The field selected by `c`, as an integer with no tag |
| 3 | `seal a, b, c` | `b` sealed with `otype` equal to `c`'s address |
| 4 | `unseal a, b, c` | `b` unsealed, if its `otype` equals `c`'s address |

**`seal` and `unseal`:** `c` must be tagged and unsealed, have `Seal` or `Unseal` respectively, and have its address inside its bounds. `b` must be tagged, and unsealed for `seal`. `unseal` keeps `b`'s `G` only if `c` has `G`.

**`cget` fields:**

| `c` field | Reads |
|---|---|
| 0 `addr` | Address |
| 1 `base` | Lower bound |
| 2 `length` | Length |
| 3 `perms` | Permissions |
| 4 `otype` | Seal type, 0 if unsealed |
| 5 `tag` | Tag, as 0 or 1 |

A length of 2^64 reads as all ones.

Other values trap, since that's a bad encoding rather than a bad capability.

The capability layout and permissions are in [capabilities](capabilities.md). `bound` needs a fully specified bounds format, so allocators can round sizes in software.

## System

### System instructions

`system` uses `fn` values 0–6. All need `Sys` on PCC, except `trap` and `icsync`.

| `fn` | Instruction | Effect |
|---|---|---|
| 0 | `sysr a, n` | Reads system register `n`, held in the `c` field |
| 1 | `sysw n, b` | Writes system register `n` |
| 2 | `tret` | Sets PCC to `EPCC` |
| 3 | `wait` | Pauses until an interrupt is pending |
| 4 | `trap` | Raises a breakpoint trap |
| 5 | `icsync b, c` | Syncs the instruction cache across all cores for `c` bytes from `b`'s address |
| 6 | `tlbi b, c` | Invalidates translations on all cores for address `b` and address-space ID `c` |

`icsync` traps unless `b` is a tagged, unsealed capability that covers the range and has `X` or `W`.

### System registers

| `n` | Name | Holds |
|---|---|---|
| 0 | `TRAPVEC` | Capability the trap handler runs from |
| 1 | `EPCC` | PCC at the trapped instruction |
| 2 | `CAUSE` | Trap cause |
| 3 | `TVAL` | Faulting address, or the instruction word |
| 4 | `SCRATCH` | Free for the kernel |
| 5 | `TROOT` | Translation root and address-space ID |
| 6 | `IPEND` | Pending interrupts |
| 7 | `IMASK` | Enabled interrupts |
| 8 | `CORE` | Core number |
| 9 | `CYCLE` | Cycle count |
| 10 | `INSTRET` | Instructions retired |
| 11 | `DEADBASE` | Capability for the revocation bitmap |

Other values of `n` trap. `IPEND`, `CORE`, `CYCLE`, and `INSTRET` are read-only, and writes to them are discarded.

### Traps and interrupts

**Entry:** `EPCC` receives PCC, PCC receives `TRAPVEC`, and `CAUSE` and `TVAL` are set. The trapped instruction has no effect. `tret` resumes it, or software advances `EPCC` to skip it.

| `CAUSE` | Meaning |
|---|---|
| 0 | Illegal instruction |
| 1 | Breakpoint |
| 2 | Misaligned access |
| 3 | Tag fault |
| 4 | Seal fault |
| 5 | Bounds fault |
| 6 | Permission fault |
| 7 | Page fault |
| 8 | Interrupt |

**Interrupts:** they're taken at an instruction boundary only while PCC lacks `Sys`. The rule has no opt-in, so kernel entry through `invoke` and exit through `tret` are never interrupted. Long kernel operations read `IPEND` at safe points. The rule applies per core, so the kernel still needs locks.

**Faults in `Sys` code:** a trap raised while PCC has `Sys` would overwrite `EPCC`, so it halts the machine instead. It counts as a kernel bug. `TRAPVEC` must be tagged and have both `X` and `Sys`, or a trap also halts the machine.

### Reset

PCC is the [root capability](capabilities.md#root) at the start of RAM. All `x` and `f` registers and all system registers are zero.

## Preferred sequences

This section is non-normative. Compilers should emit these exact forms, with the temporary being the destination where possible, and a machine may fuse them or not. Results are the same either way.

| Sequence | Purpose |
|---|---|
| `movz a, ...` + `movk a, ...` | Large constant |
| `adr a, sym` + `ld a, [a, 0]` | PC-relative load |
| `add a, b, imm` + `ld a, [a, 0]` | Load at a large offset |
| `add a, n, f` + `ld a, [r, a << s]` | Base + index + immediate, for `ref T` fields |
| `lc t, [table, n]` + `call lr, t` | Call beyond ±4 MiB, through the program's capability table |
| `movz t, len` + `bound a, b, t` | Set bounds from a constant |
| `lb a, [b, 0]` + `sbfx a, a, 0, 8` | Signed byte load |

## Not yet defined

- **Floating point:** instructions and status, in the reserved opcodes.
- **Bulk tag scan:** the privileged instruction decision 4 needs for the sweeper.
- **Revocation bitmap:** the layout `DEADBASE` points to.
- **Page table format:** including the device, no-capabilities, and filter-off attributes.
- **RV64I sandbox:** how it's entered, and which default capability it uses.
