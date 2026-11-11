//! Writes a hello-world image: `cargo run -p emu-fast --example hello -- out.bin`,
//! then `cargo run -p emu-fast -- out.bin`.

#[path = "../tests/common/mod.rs"]
mod common;

use arch::{AluOp, BranchCond, Inst, Size};
use common::Asm;
use emu_devices::{CONSOLE_BASE, EXIT_BASE};

const ROOT: u8 = 5;
const CONSOLE: u8 = 6;
const EXIT: u8 = 7;
const CURSOR: u8 = 8;
const BYTE: u8 = 9;

fn main() {
    let path = std::env::args().nth(1).expect("usage: hello out.bin");
    let mut asm = Asm::new();
    // The machine resets with a root capability in PCC, so `adr` can derive
    // everything else. `and` keeps the capability while zeroing its address.
    asm.adr(ROOT, "start")
        .label("start")
        .alu(AluOp::And, ROOT, ROOT, 0)
        .movi(CONSOLE, CONSOLE_BASE)
        .alu(AluOp::Add, CONSOLE, ROOT, CONSOLE)
        .movi(EXIT, EXIT_BASE)
        .alu(AluOp::Add, EXIT, ROOT, EXIT)
        .adr(CURSOR, "message")
        .label("loop")
        .load(Size::B, BYTE, CURSOR, 0)
        .branch(BranchCond::Eq, BYTE, 0, "done")
        .store(Size::B, BYTE, CONSOLE, 0)
        .add(CURSOR, CURSOR, 1)
        .j("loop")
        .label("done")
        .i(Inst::Store { size: Size::D, a: 0, b: EXIT, imm: 0 })
        .label("message")
        .bytes(b"Hello from the machine!\n\0");
    std::fs::write(&path, asm.finish()).expect("write image");
}
