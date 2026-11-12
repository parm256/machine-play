# machine-play

A whole machine designed from scratch: a capability-based ISA, a system emulator, a microkernel, and eventually a language. The goal is to get away from x86, C/C++, and Unix, and the project is done when the machine is self-hosting: boot it, get a shell, edit the compiler's source, and rebuild the compiler on the machine itself.

Three ideas run through every layer:

- **One program format, any hardware shape.** The ISA is sequential, and each machine finds parallelism its own way.
- **Authority is the only protection.** Code can touch only what it holds a capability to. There are no rings or kernel mode.
- **Hardware affects speed, never meaning.** A race-free program gives the same result on every machine config.

## Status

Early. The ISA is specified but officially unstable. Working so far:

- `arch`: the instruction table that the decoder, assembler, and disassembler all share
- `emu/core`: machine state, capabilities, and the memory bus
- `emu/fast`: a fetch-decode-execute emulator that runs flat images
- `emu/devices`: console, timer, and exit devices

The assembler, disassembler, trace and difftest tools, the timing emulator, the compiler, the kernel, and the servers are stubs or empty directories.

## Quick start

Needs a recent stable Rust toolchain.

```sh
cargo test

# Build a hello-world image and run it
cargo run -p emu-fast --example hello -- hello.bin
cargo run -p emu-fast -- hello.bin
```

`emu-fast` accepts `--ram-mib N`, `--max-insns N`, and `--trace`. Its exit code is the value the program writes to the exit device. If the program stops any other way, it prints the stop reason and register state, and exits with 1.

The machine resets with a root capability in PCC and loads the image at `0x8000_0000`. Devices sit at `0x1000_0000` (console), `0x1000_1000` (timer), and `0x1000_2000` (exit).

## Layout

| Path | Holds |
|---|---|
| [spec/](spec/) | Prose contracts: [ISA](spec/isa.md), [capabilities](spec/capabilities.md), [memory model](spec/memory-model.md), [ABI](spec/abi.md), [system interface](spec/system-interface.md) |
| [arch/](arch/) | Instruction table |
| [emu/](emu/) | `core/`, `fast/`, `timing/`, `devices/`, `configs/` |
| [tools/](tools/) | `asm/`, `disasm/`, `trace/`, `difftest/` |
| [lang/](lang/) | `compiler/`, `std/`, `samples/` |
| [kernel/](kernel/), [servers/](servers/) | Code for the new ISA, so they sit outside the Rust workspace |
| [lab/](lab/) | Benchmarks and experiment results |

## Further reading

- [NOTES.md](NOTES.md): the full picture, including the layer stack, milestones, concepts, language ideas, planned experiments, risks, and prior art
- [DECISIONS.md](DECISIONS.md): what has been decided and why. Where it disagrees with the notes, it wins.
- [spec/isa.md](spec/isa.md): encoding and behavior of every instruction
