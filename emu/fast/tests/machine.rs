//! Whole-machine tests: programs run through the fast engine.

mod common;

use arch::{
    AluOp, AtomicOp, AtomicSize, BitfieldOp, BranchCond, CapOp, CgetField, ImmOp, Inst, Order, PairOp,
    Size, SysReg, R,
};
use common::Asm;
use emu_core::cap::perm;
use emu_core::{cause, Machine, Stop};
use emu_devices::{Captured, Console, EXIT_BASE, RAM_BASE, TIMER_BASE, TIMER_IRQ};
use emu_fast::{run, standard_machine, RunOptions};

const RAM_BYTES: u64 = 1 << 24;
const STEP_LIMIT: u64 = 1_000_000;

/// Registers the user-mode prologue sets up.
const SCRATCH: R = 19; // Root capability without `Sys`, addressing spare RAM.
const ROOT: R = 20; // Root capability without `Sys`.
const EXIT: R = 21; // Capability addressing the exit device.
const TEMP_A: R = 22;
const TEMP_B: R = 23;
const SCRATCH_ADDR: u64 = RAM_BASE + (1 << 20);
/// The default trap handler exits with this plus the cause.
const TRAPPED: u64 = 1000;

fn boot(image: &[u8]) -> (Machine, Captured) {
    let (console, captured) = Console::captured(b"");
    let mut machine = standard_machine(RAM_BYTES, console);
    machine.bus.load_image(RAM_BASE, image).expect("image fits");
    (machine, captured)
}

fn limited() -> RunOptions {
    RunOptions { max_insns: Some(STEP_LIMIT), trace: false }
}

/// Assembles and runs a program that starts in `Sys` mode with PCC at reset.
fn run_sys(build: impl FnOnce(&mut Asm)) -> (Stop, Machine) {
    let mut asm = Asm::new();
    build(&mut asm);
    let (mut machine, _) = boot(&asm.finish());
    let stop = run(&mut machine, limited());
    (stop, machine)
}

/// Writes register `r` to the exit device through capability `via`.
fn exit_with(asm: &mut Asm, r: R, via: R) {
    asm.store(Size::D, r, via, 0);
}

fn prologue(asm: &mut Asm, handler: impl FnOnce(&mut Asm)) {
    asm.adr(ROOT, "pc0").label("pc0");
    asm.adr(TEMP_A, "handler").sysw(SysReg::TrapVec, TEMP_A);
    asm.movi(TEMP_B, TIMER_IRQ).sysw(SysReg::Imask, TEMP_B);
    asm.movi(TEMP_B, perm::ALL & !perm::SYS);
    asm.cap(CapOp::Perm, ROOT, ROOT, TEMP_B);
    asm.alu(AluOp::And, TEMP_A, ROOT, 0);
    asm.movi(EXIT, EXIT_BASE).alu(AluOp::Add, EXIT, TEMP_A, EXIT);
    asm.movi(SCRATCH, SCRATCH_ADDR).alu(AluOp::Add, SCRATCH, TEMP_A, SCRATCH);
    asm.adr(TEMP_A, "user");
    asm.cap(CapOp::Perm, TEMP_A, TEMP_A, TEMP_B);
    asm.i(Inst::JReg { b: TEMP_A });
    asm.label("handler");
    handler(asm);
    asm.label("user");
}

fn default_handler(asm: &mut Asm) {
    asm.sysr(10, SysReg::Cause);
    asm.add(10, 10, TRAPPED as i16);
    exit_with(asm, 10, EXIT);
}

fn run_user_with(handler: impl FnOnce(&mut Asm), build: impl FnOnce(&mut Asm)) -> (Stop, Machine) {
    run_sys(|asm| {
        prologue(asm, handler);
        build(asm);
    })
}

/// Runs a user-mode program. Traps exit with `TRAPPED + cause`.
fn run_user(build: impl FnOnce(&mut Asm)) -> Stop {
    run_user_with(default_handler, build).0
}

/// Runs a user-mode program that ends by exiting with `x10`.
fn user_result(build: impl FnOnce(&mut Asm)) -> u64 {
    let stop = run_user(|asm| {
        build(asm);
        exit_with(asm, 10, EXIT);
    });
    match stop {
        Stop::Exit(code) => code,
        other => panic!("expected an exit, got {other:?}"),
    }
}

fn assert_trap(stop: Stop, expected_cause: u64) {
    assert_eq!(stop, Stop::Exit(TRAPPED + expected_cause));
}

fn atomic(op: AtomicOp, size: AtomicSize, a: R, b: R, c: R) -> Inst {
    Inst::Atomic { op, size, order: Order::AcqRel, a, b, c }
}

// Milestone programs

#[test]
fn sum_loop() {
    let result = user_result(|asm| {
        asm.movi(5, 1).movi(6, 11).movi(10, 0);
        asm.label("loop");
        asm.alu(AluOp::Add, 10, 10, 5).add(5, 5, 1);
        asm.branch(BranchCond::Lt, 5, 6, "loop");
    });
    assert_eq!(result, 55);
}

#[test]
fn list_walk_through_region_offsets() {
    // Nodes in a region: [next offset in 8-byte units, value]. Offset 0 ends
    // the list. The region capability never changes during the walk.
    let result = user_result(|asm| {
        let nodes: [(u64, u64, u64); 3] = [(1, 3, 10), (3, 5, 20), (5, 0, 12)];
        for (node, next, value) in nodes {
            asm.movi(5, next).movi(6, value).movi(7, node);
            asm.i(Inst::StoreIndexed { size: Size::D, a: 5, b: SCRATCH, c: 7, shift: 3 });
            asm.add(7, 7, 1);
            asm.i(Inst::StoreIndexed { size: Size::D, a: 6, b: SCRATCH, c: 7, shift: 3 });
        }
        asm.movi(10, 0).movi(5, 1);
        asm.label("walk");
        asm.add(7, 5, 1);
        asm.i(Inst::LoadIndexed { size: Size::D, a: 6, b: SCRATCH, c: 7, shift: 3 });
        asm.alu(AluOp::Add, 10, 10, 6);
        asm.i(Inst::LoadIndexed { size: Size::D, a: 5, b: SCRATCH, c: 5, shift: 3 });
        asm.branch(BranchCond::Ne, 5, 0, "walk");
    });
    assert_eq!(result, 42);
}

#[test]
fn hello_world_reaches_the_console() {
    let mut asm = Asm::new();
    asm.adr(5, "start").label("start");
    asm.alu(AluOp::And, 5, 5, 0);
    asm.movi(6, emu_devices::CONSOLE_BASE).alu(AluOp::Add, 6, 5, 6);
    asm.movi(7, EXIT_BASE).alu(AluOp::Add, 7, 5, 7);
    asm.adr(8, "message");
    asm.label("loop");
    asm.load(Size::B, 9, 8, 0);
    asm.branch(BranchCond::Eq, 9, 0, "done");
    asm.store(Size::B, 9, 6, 0);
    asm.add(8, 8, 1).j("loop");
    asm.label("done").store(Size::D, 0, 7, 0);
    asm.label("message").bytes(b"hello\n\0");
    let (mut machine, console) = boot(&asm.finish());
    assert_eq!(run(&mut machine, limited()), Stop::Exit(0));
    assert_eq!(console.bytes(), b"hello\n");
}

// Memory protection

#[test]
fn out_of_bounds_access_faults() {
    let stop = run_user(|asm| {
        asm.movi(5, 16);
        asm.cap(CapOp::Bound, 6, SCRATCH, 5);
        asm.load(Size::D, 7, 6, 1); // Inside.
        asm.load(Size::D, 7, 6, 2); // One past the end.
        asm.movi(10, 0);
        exit_with(asm, 10, EXIT);
    });
    assert_trap(stop, cause::BOUNDS);
}

#[test]
fn forged_pointer_faults() {
    let stop = run_user(|asm| {
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.movi(5, 0xDEAD);
        asm.store(Size::D, 5, SCRATCH, 1); // Overwrite the metadata half.
        asm.load(Size::C, 6, SCRATCH, 0);
        asm.load(Size::D, 7, 6, 0);
    });
    assert_trap(stop, cause::TAG);
}

#[test]
fn a_capability_survives_a_round_trip_through_memory() {
    let result = user_result(|asm| {
        asm.movi(5, 99).store(Size::D, 5, SCRATCH, 4);
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.load(Size::C, 6, SCRATCH, 0);
        asm.load(Size::D, 10, 6, 4);
    });
    assert_eq!(result, 99);
}

#[test]
fn integers_cannot_be_used_as_pointers() {
    let stop = run_user(|asm| {
        asm.movi(5, SCRATCH_ADDR);
        asm.load(Size::D, 6, 5, 0);
    });
    assert_trap(stop, cause::TAG);
    assert_trap(run_user(|asm| { asm.load(Size::D, 6, 0, 0); }), cause::TAG);
}

#[test]
fn misaligned_access_faults() {
    let stop = run_user(|asm| {
        asm.add(5, SCRATCH, 3);
        asm.load(Size::D, 6, 5, 0);
    });
    assert_trap(stop, cause::MISALIGNED);
}

#[test]
fn zero_word_is_illegal() {
    assert_trap(run_user(|asm| { asm.word(0); }), cause::ILLEGAL);
}

#[test]
fn dropped_permission_faults() {
    let stop = run_user(|asm| {
        asm.movi(5, perm::R);
        asm.cap(CapOp::Perm, 6, SCRATCH, 5);
        asm.load(Size::D, 7, 6, 0);
        asm.store(Size::D, 7, 6, 0);
    });
    assert_trap(stop, cause::PERMISSION);
}

#[test]
fn storing_capabilities_needs_sc_and_loading_needs_lc() {
    let stop = run_user(|asm| {
        asm.movi(5, perm::R | perm::W);
        asm.cap(CapOp::Perm, 6, SCRATCH, 5);
        asm.store(Size::C, SCRATCH, 6, 0);
    });
    assert_trap(stop, cause::PERMISSION);

    // Without `LC`, the load succeeds but the tag doesn't come through.
    let result = user_result(|asm| {
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.movi(5, perm::R);
        asm.cap(CapOp::Perm, 6, SCRATCH, 5);
        asm.load(Size::C, 7, 6, 0);
        asm.cget(10, 7, CgetField::Tag);
    });
    assert_eq!(result, 0);
}

#[test]
fn loading_without_lm_removes_write_from_the_result() {
    let result = user_result(|asm| {
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.movi(5, perm::R | perm::LC);
        asm.cap(CapOp::Perm, 6, SCRATCH, 5);
        asm.load(Size::C, 7, 6, 0);
        asm.cget(10, 7, CgetField::Perms);
    });
    let root_perms = perm::ALL & !perm::SYS;
    assert_eq!(result, root_perms & !(perm::W | perm::LM));
}

// Capability arithmetic

#[test]
fn carry_rule_in_registers() {
    // add keeps the tag, on either side.
    let result = user_result(|asm| {
        asm.movi(5, 8);
        asm.alu(AluOp::Add, 6, 5, SCRATCH);
        asm.cget(7, 6, CgetField::Tag);
        asm.alu(AluOp::Add, 8, SCRATCH, 5);
        asm.cget(10, 8, CgetField::Tag);
        asm.alu(AluOp::Add, 10, 10, 7);
    });
    assert_eq!(result, 2);

    // Pointer distance is a plain integer.
    let result = user_result(|asm| {
        asm.add(5, SCRATCH, 40);
        asm.alu(AluOp::Sub, 10, 5, SCRATCH);
    });
    assert_eq!(result, 40);

    // and aligns in place, or and xor set and clear flag bits, all keeping the tag.
    let result = user_result(|asm| {
        asm.add(5, SCRATCH, 7);
        asm.i(Inst::AluImm { op: ImmOp::And, a: 5, b: 5, imm: -16 });
        asm.i(Inst::AluImm { op: ImmOp::Or, a: 5, b: 5, imm: 1 });
        asm.i(Inst::AluImm { op: ImmOp::Xor, a: 5, b: 5, imm: 1 });
        asm.movi(6, 77).store(Size::D, 6, SCRATCH, 0);
        asm.load(Size::D, 10, 5, 0);
    });
    assert_eq!(result, 77);

    // Anything else clears the tag, and word forms too.
    for op in [AluOp::Mul, AluOp::Sll, AluOp::Slt, AluOp::Addw] {
        let result = user_result(|asm| {
            asm.alu(op, 5, SCRATCH, 0);
            asm.cget(10, 5, CgetField::Tag);
        });
        assert_eq!(result, 0, "{op:?}");
    }

    // cget addr strips explicitly.
    let result = user_result(|asm| {
        asm.cget(5, SCRATCH, CgetField::Addr);
        asm.cget(10, 5, CgetField::Tag);
    });
    assert_eq!(result, 0);
}

#[test]
fn moves_keep_sealed_capabilities_and_address_changes_break_them() {
    fn sealed(asm: &mut Asm) {
        asm.alu(AluOp::And, 7, ROOT, 0).add(7, 7, 77);
        asm.cap(CapOp::Seal, 5, SCRATCH, 7);
    }
    let result = user_result(|asm| {
        sealed(asm);
        asm.add(6, 5, 0);
        asm.cget(8, 6, CgetField::Tag);
        asm.cget(9, 6, CgetField::Otype);
        asm.alu(AluOp::Add, 10, 8, 9);
    });
    assert_eq!(result, 78);

    let result = user_result(|asm| {
        sealed(asm);
        asm.add(6, 5, 16);
        asm.cget(10, 6, CgetField::Tag);
    });
    assert_eq!(result, 0);

    // A sealed capability can't be used directly.
    assert_trap(
        run_user(|asm| {
            sealed(asm);
            asm.load(Size::D, 6, 5, 0);
        }),
        cause::SEAL,
    );
}

#[test]
fn sel_copies_capabilities_whole() {
    let result = user_result(|asm| {
        asm.movi(5, 1);
        asm.i(Inst::Sel { a: 6, b: SCRATCH, c: 0, d: 5 });
        asm.cget(10, 6, CgetField::Tag);
        asm.i(Inst::Sel { a: 7, b: SCRATCH, c: 0, d: 0 });
        asm.cget(8, 7, CgetField::Tag);
        asm.alu(AluOp::Add, 10, 10, 8);
    });
    assert_eq!(result, 1);
}

#[test]
fn bound_is_exact_or_clears_the_tag() {
    let tag_after_bound = |len: u64| {
        user_result(|asm| {
            asm.movi(5, len);
            asm.cap(CapOp::Bound, 6, SCRATCH, 5);
            asm.cget(10, 6, CgetField::Tag);
        })
    };
    assert_eq!(tag_after_bound(8191), 1);
    assert_eq!(tag_after_bound(8192), 1);
    assert_eq!(tag_after_bound(8193), 0);

    let length = user_result(|asm| {
        asm.movi(5, 256);
        asm.cap(CapOp::Bound, 6, SCRATCH, 5);
        asm.cget(10, 6, CgetField::Length);
    });
    assert_eq!(length, 256);
}

// Protected calls and control flow

fn seal_pair(asm: &mut Asm, otype_code: i16, otype_data: i16) {
    asm.movi(5, 42).store(Size::D, 5, SCRATCH, 0);
    asm.adr(5, "server");
    asm.movi(7, perm::R | perm::W);
    asm.cap(CapOp::Perm, 6, SCRATCH, 7);
    asm.alu(AluOp::And, 7, ROOT, 0).add(7, 7, otype_code);
    asm.cap(CapOp::Seal, 5, 5, 7);
    asm.alu(AluOp::And, 7, ROOT, 0).add(7, 7, otype_data);
    asm.cap(CapOp::Seal, 6, 6, 7);
}

#[test]
fn invoke_unseals_both_and_delivers_data_in_x31() {
    let result = user_result(|asm| {
        seal_pair(asm, 77, 77);
        asm.i(Inst::Invoke { b: 5, c: 6 });
        asm.movi(10, 1); // Never reached.
        asm.label("server");
        asm.load(Size::D, 10, 31, 0);
    });
    assert_eq!(result, 42);
}

#[test]
fn invoke_rejects_bad_pairs() {
    let stop = run_user(|asm| {
        seal_pair(asm, 77, 78);
        asm.i(Inst::Invoke { b: 5, c: 6 });
        asm.label("server");
    });
    assert_trap(stop, cause::SEAL);

    // Reserved otypes are out, even when they match.
    let stop = run_user(|asm| {
        seal_pair(asm, 1, 1);
        asm.i(Inst::Invoke { b: 5, c: 6 });
        asm.label("server");
    });
    assert_trap(stop, cause::SEAL);

    // Unsealed capabilities are out.
    let stop = run_user(|asm| {
        asm.i(Inst::Invoke { b: ROOT, c: SCRATCH });
    });
    assert_trap(stop, cause::SEAL);
}

#[test]
fn call_links_and_ret_returns() {
    let result = user_result(|asm| {
        asm.movi(10, 1);
        asm.call(1, "function");
        asm.add(10, 10, 100);
        asm.j("end");
        asm.label("function");
        asm.add(10, 10, 10);
        asm.i(Inst::Ret { b: 1 });
        asm.label("end");
    });
    assert_eq!(result, 111);

    // Through a register, with any link register.
    let result = user_result(|asm| {
        asm.movi(10, 1);
        asm.adr(5, "function");
        asm.i(Inst::CallReg { a: 9, b: 5 });
        asm.add(10, 10, 100);
        asm.j("end");
        asm.label("function");
        asm.add(10, 10, 10);
        asm.i(Inst::Ret { b: 9 });
        asm.label("end");
    });
    assert_eq!(result, 111);
}

#[test]
fn ret_and_jump_reject_each_others_seals() {
    // ret won't take an unsealed capability or a function-sealed one.
    let stop = run_user(|asm| {
        asm.adr(5, "next");
        asm.i(Inst::Ret { b: 5 });
        asm.label("next");
    });
    assert_trap(stop, cause::SEAL);

    let stop = run_user(|asm| {
        asm.alu(AluOp::And, 7, ROOT, 0).add(7, 7, 1);
        asm.adr(5, "next");
        asm.cap(CapOp::Seal, 5, 5, 7);
        asm.i(Inst::Ret { b: 5 });
        asm.label("next");
    });
    assert_trap(stop, cause::SEAL);

    // j won't take a return capability.
    let stop = run_user(|asm| {
        asm.call(1, "next");
        asm.label("next");
        asm.i(Inst::JReg { b: 1 });
    });
    assert_trap(stop, cause::SEAL);

    // A function-sealed capability works with j.
    let result = user_result(|asm| {
        asm.alu(AluOp::And, 7, ROOT, 0).add(7, 7, 1);
        asm.adr(5, "next");
        asm.cap(CapOp::Seal, 5, 5, 7);
        asm.i(Inst::JReg { b: 5 });
        asm.word(0);
        asm.label("next");
        asm.movi(10, 5);
    });
    assert_eq!(result, 5);
}

#[test]
fn jumping_out_of_pcc_bounds_faults_at_fetch() {
    let stop = run_user(|asm| {
        asm.adr(5, "code");
        asm.movi(6, 8);
        asm.cap(CapOp::Bound, 5, 5, 6);
        asm.i(Inst::JReg { b: 5 });
        asm.label("code");
        asm.add(0, 0, 0);
        asm.add(0, 0, 0);
        asm.add(0, 0, 0); // Falls off the end of PCC's bounds here.
    });
    assert_trap(stop, cause::BOUNDS);
}

#[test]
fn jump_needs_execute_permission() {
    assert_trap(run_user(|asm| { asm.i(Inst::JReg { b: 0 }); }), cause::TAG);
    let stop = run_user(|asm| {
        asm.movi(5, perm::R);
        asm.cap(CapOp::Perm, 6, ROOT, 5);
        asm.i(Inst::JReg { b: 6 });
    });
    assert_trap(stop, cause::PERMISSION);
}

// Traps, interrupts, and privilege

#[test]
fn user_code_cannot_use_system_instructions() {
    assert_trap(run_user(|asm| { asm.sysr(5, SysReg::Cycle); }), cause::PERMISSION);
    assert_trap(run_user(|asm| { asm.sysw(SysReg::TrapVec, 0); }), cause::PERMISSION);
    assert_trap(run_user(|asm| { asm.i(Inst::Tret); }), cause::PERMISSION);
    assert_trap(run_user(|asm| { asm.i(Inst::Wait); }), cause::PERMISSION);
    assert_trap(run_user(|asm| { asm.i(Inst::Trap); }), cause::BREAKPOINT);
}

fn timer_capability(asm: &mut Asm, r: R) {
    asm.movi(r, TIMER_BASE).alu(AluOp::And, TEMP_B, ROOT, 0).alu(AluOp::Add, r, TEMP_B, r);
}

#[test]
fn timer_interrupt_traps_and_tret_resumes() {
    let (stop, machine) = run_user_with(
        |asm| {
            // Disarm the timer, record that the handler ran, and resume.
            asm.sysr(11, SysReg::Cause);
            asm.movi(12, u64::MAX);
            asm.store(Size::D, 12, 14, 1);
            asm.movi(15, 1);
            asm.i(Inst::Tret);
        },
        |asm| {
            timer_capability(asm, 14);
            asm.movi(5, 200);
            asm.store(Size::D, 5, 14, 1);
            asm.label("spin");
            asm.branch(BranchCond::Eq, 15, 0, "spin");
            asm.add(10, 11, 0);
            exit_with(asm, 10, EXIT);
        },
    );
    assert_eq!(stop, Stop::Exit(cause::INTERRUPT));
    assert_eq!(machine.sys_reg(SysReg::Tval).addr, TIMER_IRQ);
    // The timer fired exactly when asked: the handler entered on cycle 200.
    assert!(machine.cycle > 200 && machine.cycle < 400, "cycle {}", machine.cycle);
}

#[test]
fn timer_interrupts_are_deterministic() {
    let cycles = || {
        let (_, machine) = run_user_with(default_handler, |asm| {
            timer_capability(asm, 14);
            asm.movi(5, 5000);
            asm.store(Size::D, 5, 14, 1);
            asm.label("spin");
            asm.j("spin");
        });
        machine.cycle
    };
    let first = cycles();
    assert_eq!(first, cycles());
    // Close to the deadline, not a whole poll interval late.
    assert!((5000..5010).contains(&first), "cycle {first}");
}

fn sys_timer(asm: &mut Asm, compare: u64) {
    asm.adr(5, "here").label("here");
    asm.alu(AluOp::And, 5, 5, 0);
    asm.movi(6, TIMER_BASE).alu(AluOp::Add, 6, 5, 6);
    asm.movi(7, EXIT_BASE).alu(AluOp::Add, 7, 5, 7);
    asm.movi(8, compare).store(Size::D, 8, 6, 1);
    asm.movi(8, TIMER_IRQ).sysw(SysReg::Imask, 8);
}

#[test]
fn interrupts_are_never_taken_while_pcc_has_sys() {
    // TRAPVEC is null, so taking the interrupt would halt the machine.
    let (stop, _) = run_sys(|asm| {
        sys_timer(asm, 30);
        asm.movi(9, 0);
        asm.movi(11, 100);
        asm.label("spin");
        asm.add(9, 9, 1);
        asm.branch(BranchCond::Lt, 9, 11, "spin");
        asm.sysr(10, SysReg::Ipend);
        asm.store(Size::D, 10, 7, 0);
    });
    assert_eq!(stop, Stop::Exit(TIMER_IRQ));
}

#[test]
fn wait_skips_to_the_next_event() {
    let (stop, _) = run_sys(|asm| {
        sys_timer(asm, 1_000_000_000);
        asm.i(Inst::Wait);
        asm.sysr(10, SysReg::Cycle);
        asm.movi(11, 1_000_000_000);
        asm.alu(AluOp::Sltu, 10, 10, 11);
        asm.store(Size::D, 10, 7, 0);
    });
    // The cycle reached the deadline without running that many instructions.
    assert_eq!(stop, Stop::Exit(0));
}

#[test]
fn wait_with_no_wakeups_is_a_deadlock() {
    let (stop, _) = run_sys(|asm| {
        asm.i(Inst::Wait);
    });
    assert_eq!(stop, Stop::Deadlock);
}

#[test]
fn a_fault_in_sys_code_halts() {
    let (stop, _) = run_sys(|asm| {
        asm.load(Size::D, 5, 0, 0);
    });
    assert!(matches!(stop, Stop::SysFault { cause: cause::TAG, .. }), "{stop:?}");
}

#[test]
fn an_unusable_trap_vector_halts() {
    let (stop, _) = run_sys(|asm| {
        asm.adr(5, "user");
        asm.movi(6, perm::ALL & !perm::SYS);
        asm.cap(CapOp::Perm, 5, 5, 6);
        asm.i(Inst::JReg { b: 5 });
        asm.label("user");
        asm.word(0);
    });
    assert!(matches!(stop, Stop::BadTrapVec { cause: cause::ILLEGAL, .. }), "{stop:?}");
}

#[test]
fn trapped_instruction_can_be_resumed() {
    // The breakpoint handler skips the trapping instruction.
    let result = run_user_with(
        |asm| {
            asm.add(10, 10, 1);
            asm.sysr(11, SysReg::Epcc);
            asm.add(11, 11, 4);
            asm.sysw(SysReg::Epcc, 11);
            asm.i(Inst::Tret);
        },
        |asm| {
            asm.movi(10, 40);
            asm.i(Inst::Trap);
            asm.add(10, 10, 1);
            exit_with(asm, 10, EXIT);
        },
    );
    assert_eq!(result.0, Stop::Exit(42));
}

// Atomics

#[test]
fn compare_and_swap() {
    for (size, expected_match) in [(AtomicSize::W, 7u64), (AtomicSize::D, 7)] {
        let result = user_result(|asm| {
            asm.movi(5, 7).store(Size::D, 5, SCRATCH, 0);
            asm.movi(6, 9);
            asm.movi(10, expected_match);
            asm.i(atomic(AtomicOp::Cas, size, 10, SCRATCH, 6));
            asm.load(Size::D, 7, SCRATCH, 0);
            asm.movi(8, 100);
            asm.alu(AluOp::Mul, 7, 7, 8);
            asm.alu(AluOp::Add, 10, 10, 7);
        });
        assert_eq!(result, 907, "{size:?}: old value 7, memory now 9");
    }

    // A failed compare leaves memory alone.
    let result = user_result(|asm| {
        asm.movi(5, 7).store(Size::D, 5, SCRATCH, 0);
        asm.movi(6, 9).movi(10, 8);
        asm.i(atomic(AtomicOp::Cas, AtomicSize::D, 10, SCRATCH, 6));
        asm.load(Size::D, 10, SCRATCH, 0);
    });
    assert_eq!(result, 7);
}

#[test]
fn word_cas_matches_a_sign_extended_expected_value() {
    let result = user_result(|asm| {
        asm.movi(5, 0xFFFF_FFFF).store(Size::W, 5, SCRATCH, 0);
        asm.movi(6, 3);
        asm.i(Inst::AluImm { op: ImmOp::Addw, a: 10, b: 0, imm: -1 });
        asm.i(atomic(AtomicOp::Cas, AtomicSize::W, 10, SCRATCH, 6));
        // The old value comes back zero-extended.
        asm.movi(7, 0xFFFF_FFFF);
        asm.branch(BranchCond::Ne, 10, 7, "bad");
        asm.load(Size::W, 10, SCRATCH, 0);
        asm.j("end");
        asm.label("bad");
        asm.movi(10, 99);
        asm.label("end");
    });
    assert_eq!(result, 3);
}

#[test]
fn capability_cas_compares_all_129_bits() {
    // Same address, different tag: the compare must fail.
    let result = user_result(|asm| {
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.cget(10, SCRATCH, CgetField::Addr);
        asm.i(atomic(AtomicOp::Cas, AtomicSize::C, 10, SCRATCH, 0));
        asm.load(Size::C, 5, SCRATCH, 0);
        asm.cget(10, 5, CgetField::Tag);
    });
    assert_eq!(result, 1);

    // The whole capability matches, so the swap happens.
    let result = user_result(|asm| {
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.add(10, SCRATCH, 0);
        asm.i(atomic(AtomicOp::Cas, AtomicSize::C, 10, SCRATCH, 0));
        asm.load(Size::C, 5, SCRATCH, 0);
        asm.cget(10, 5, CgetField::Tag);
    });
    assert_eq!(result, 0);
}

#[test]
fn load_linked_store_conditional() {
    let result = user_result(|asm| {
        asm.movi(5, 11).store(Size::D, 5, SCRATCH, 0);
        asm.i(atomic(AtomicOp::Ll, AtomicSize::D, 6, SCRATCH, 0));
        asm.movi(7, 12);
        asm.i(atomic(AtomicOp::Scond, AtomicSize::D, 10, SCRATCH, 7));
        asm.load(Size::D, 8, SCRATCH, 0);
        asm.movi(9, 100);
        asm.alu(AluOp::Mul, 10, 10, 9);
        asm.alu(AluOp::Add, 10, 10, 8);
    });
    assert_eq!(result, 12, "success gives 0, and memory holds 12");

    // An intervening store breaks the reservation.
    let result = user_result(|asm| {
        asm.i(atomic(AtomicOp::Ll, AtomicSize::D, 6, SCRATCH, 0));
        asm.movi(7, 12);
        asm.store(Size::D, 7, SCRATCH, 0);
        asm.i(atomic(AtomicOp::Scond, AtomicSize::D, 10, SCRATCH, 7));
    });
    assert_eq!(result, 1);

    // With no ll at all, scond fails.
    let result = user_result(|asm| {
        asm.i(atomic(AtomicOp::Scond, AtomicSize::D, 10, SCRATCH, 0));
    });
    assert_eq!(result, 1);
}

#[test]
fn atomic_add_carries_a_capability_in_memory() {
    let result = user_result(|asm| {
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.movi(5, 16);
        asm.i(atomic(AtomicOp::Add, AtomicSize::C, 6, SCRATCH, 5));
        asm.load(Size::C, 7, SCRATCH, 0);
        asm.cget(8, 7, CgetField::Tag);
        asm.alu(AluOp::Sub, 9, 7, SCRATCH); // Distance moved.
        asm.movi(11, 1000);
        asm.alu(AluOp::Mul, 8, 8, 11);
        asm.alu(AluOp::Add, 10, 8, 9);
    });
    assert_eq!(result, 1016);
}

#[test]
fn atomic_words_zero_extend_and_read_modify_write() {
    let result = user_result(|asm| {
        asm.movi(5, 0xFFFF_FFFE).store(Size::W, 5, SCRATCH, 0);
        asm.movi(6, 1);
        asm.i(atomic(AtomicOp::Add, AtomicSize::W, 7, SCRATCH, 6));
        asm.branch(BranchCond::Ne, 7, 5, "bad");
        asm.load(Size::W, 10, SCRATCH, 0);
        asm.movi(8, 0xFFFF_FFFF);
        asm.alu(AluOp::Sub, 10, 10, 8);
        asm.j("end");
        asm.label("bad");
        asm.movi(10, 99);
        asm.label("end");
    });
    assert_eq!(result, 0);

    // Signed min treats a word as signed, minu as unsigned.
    let result = user_result(|asm| {
        asm.movi(5, 0xFFFF_FFFF).store(Size::W, 5, SCRATCH, 0);
        asm.movi(6, 5);
        asm.i(atomic(AtomicOp::Min, AtomicSize::W, 7, SCRATCH, 6));
        asm.load(Size::W, 8, SCRATCH, 0);
        asm.i(atomic(AtomicOp::Minu, AtomicSize::W, 7, SCRATCH, 6));
        asm.load(Size::W, 10, SCRATCH, 0);
        asm.alu(AluOp::Sub, 11, 8, 5); // Min kept -1.
        asm.alu(AluOp::Add, 10, 10, 11);
    });
    assert_eq!(result, 5);
}

#[test]
fn min_at_capability_size_is_illegal() {
    let word = 0x17 | 8 << 21 | 2 << 25;
    assert_trap(run_user(|asm| { asm.word(word); }), cause::ILLEGAL);
}

// Pairs

#[test]
fn pairs_round_trip() {
    let result = user_result(|asm| {
        asm.movi(5, 3).movi(6, 39);
        asm.i(Inst::Pair { op: PairOp::Stp, a: 5, b: SCRATCH, c: 6, imm: 2 });
        asm.i(Inst::Pair { op: PairOp::Ldp, a: 7, b: SCRATCH, c: 8, imm: 2 });
        asm.alu(AluOp::Add, 10, 7, 8);
    });
    assert_eq!(result, 42);

    let result = user_result(|asm| {
        asm.movi(5, 42).store(Size::D, 5, SCRATCH, 64);
        asm.i(Inst::Pair { op: PairOp::Scp, a: SCRATCH, b: SCRATCH, c: ROOT, imm: 0 });
        asm.i(Inst::Pair { op: PairOp::Lcp, a: 7, b: SCRATCH, c: 8, imm: 0 });
        asm.cget(9, 8, CgetField::Tag);
        asm.load(Size::D, 10, 7, 64);
        asm.alu(AluOp::Add, 10, 10, 9);
    });
    assert_eq!(result, 43);
}

#[test]
fn a_pair_with_its_second_element_out_of_bounds_changes_nothing() {
    fn bounded(asm: &mut Asm) {
        asm.movi(5, 16);
        asm.cap(CapOp::Bound, 6, SCRATCH, 5);
    }
    let report_memory = |asm: &mut Asm| {
        asm.load(Size::D, 10, SCRATCH, 1);
        exit_with(asm, 10, EXIT);
    };
    let (stop, _) = run_user_with(report_memory, |asm| {
        bounded(asm);
        asm.movi(7, 55).movi(8, 66).store(Size::D, 7, SCRATCH, 1);
        asm.movi(7, 77);
        asm.i(Inst::Pair { op: PairOp::Stp, a: 7, b: 6, c: 8, imm: 1 });
    });
    assert_eq!(stop, Stop::Exit(55), "stp wrote its first element");

    let report_register = |asm: &mut Asm| {
        exit_with(asm, 7, EXIT);
    };
    let (stop, _) = run_user_with(report_register, |asm| {
        bounded(asm);
        asm.movi(7, 55);
        asm.i(Inst::Pair { op: PairOp::Ldp, a: 7, b: 6, c: 8, imm: 1 });
    });
    assert_eq!(stop, Stop::Exit(55), "ldp wrote its first register");

    let stop = run_user(|asm| {
        asm.movi(5, 32);
        asm.cap(CapOp::Bound, 6, SCRATCH, 5);
        asm.i(Inst::Pair { op: PairOp::Lcp, a: 7, b: 6, c: 8, imm: 1 });
    });
    assert_trap(stop, cause::BOUNDS);
}

#[test]
fn a_store_to_a_granule_clears_its_tag() {
    let result = user_result(|asm| {
        asm.store(Size::C, SCRATCH, SCRATCH, 0);
        asm.movi(5, 0xAB);
        asm.store(Size::B, 5, SCRATCH, 15);
        asm.load(Size::C, 6, SCRATCH, 0);
        asm.cget(10, 6, CgetField::Tag);
    });
    assert_eq!(result, 0);

    // The raw bytes still come through lc and sc, as memcpy needs.
    let result = user_result(|asm| {
        asm.movi(5, 0x1234).store(Size::D, 5, SCRATCH, 1);
        asm.load(Size::C, 6, SCRATCH, 0);
        asm.store(Size::C, 6, SCRATCH, 1);
        asm.load(Size::D, 10, SCRATCH, 3);
    });
    assert_eq!(result, 0x1234);
}

#[test]
fn capability_size_access_to_a_device_is_a_page_fault() {
    let stop = run_user(|asm| {
        asm.load(Size::C, 5, EXIT, 0);
    });
    assert_trap(stop, cause::PAGE);

    let stop = run_user(|asm| {
        asm.add(5, ROOT, 0);
        asm.alu(AluOp::And, 5, 5, 0);
        asm.load(Size::D, 6, 5, 0); // Address 0 isn't mapped.
    });
    assert_trap(stop, cause::PAGE);
}

// Integer semantics

fn alu_result(op: AluOp, x: u64, y: u64) -> u64 {
    user_result(|asm| {
        asm.movi(5, x).movi(6, y);
        asm.alu(op, 10, 5, 6);
    })
}

#[test]
fn division_is_defined_everywhere() {
    assert_eq!(alu_result(AluOp::Div, 7, 0), u64::MAX);
    assert_eq!(alu_result(AluOp::Divu, 7, 0), u64::MAX);
    assert_eq!(alu_result(AluOp::Rem, 7, 0), 7);
    assert_eq!(alu_result(AluOp::Remu, 7, 0), 7);
    let min = i64::MIN as u64;
    let minus_one = u64::MAX;
    assert_eq!(alu_result(AluOp::Div, min, minus_one), min);
    assert_eq!(alu_result(AluOp::Rem, min, minus_one), 0);
    let min32 = 0x8000_0000;
    let sign_extended_min32 = i32::MIN as i64 as u64;
    assert_eq!(alu_result(AluOp::Divw, min32, minus_one), sign_extended_min32);
    assert_eq!(alu_result(AluOp::Remw, min32, minus_one), 0);
    assert_eq!(alu_result(AluOp::Divw, 7, 0), u64::MAX);
    assert_eq!(alu_result(AluOp::Remuw, 7, 0), 7);
}

#[test]
fn shifts_and_word_forms() {
    assert_eq!(alu_result(AluOp::Sll, 1, 65), 2, "the amount wraps at 64");
    assert_eq!(alu_result(AluOp::Sllw, 1, 33), 2, "the amount wraps at 32");
    assert_eq!(alu_result(AluOp::Sra, u64::MAX, 4), u64::MAX);
    assert_eq!(alu_result(AluOp::Srl, u64::MAX, 60), 15);
    assert_eq!(alu_result(AluOp::Addw, 0x7FFF_FFFF, 1), i32::MIN as i64 as u64);
    assert_eq!(alu_result(AluOp::Mulh, u64::MAX, u64::MAX), 0);
    assert_eq!(alu_result(AluOp::Mulhu, u64::MAX, u64::MAX), u64::MAX - 1);
    assert_eq!(alu_result(AluOp::Slt, u64::MAX, 0), 1);
    assert_eq!(alu_result(AluOp::Sltu, u64::MAX, 0), 0);
}

#[test]
fn loads_zero_extend_except_lws() {
    let load = |size: Size| {
        user_result(|asm| {
            asm.movi(5, u64::MAX).store(Size::D, 5, SCRATCH, 0);
            asm.load(size, 10, SCRATCH, 0);
        })
    };
    assert_eq!(load(Size::B), 0xFF);
    assert_eq!(load(Size::H), 0xFFFF);
    assert_eq!(load(Size::W), 0xFFFF_FFFF);
    assert_eq!(load(Size::Ws), u64::MAX);
    assert_eq!(load(Size::D), u64::MAX);
}

#[test]
fn floating_point_registers_load_and_store_raw_bits() {
    let result = user_result(|asm| {
        asm.movi(5, 0x4045_0000_0000_0000).store(Size::D, 5, SCRATCH, 0);
        asm.load(Size::Fd, 3, SCRATCH, 0);
        asm.store(Size::Fd, 3, SCRATCH, 1);
        asm.load(Size::D, 10, SCRATCH, 1);
        asm.load(Size::Fw, 4, SCRATCH, 0);
    });
    assert_eq!(result, 0x4045_0000_0000_0000);
}

#[test]
fn bitfield_operations() {
    let op = |op: BitfieldOp, dest: u64, src: u64, pos: u8, width: u8| {
        user_result(|asm| {
            asm.movi(10, dest).movi(5, src);
            asm.i(Inst::Bitfield { op, a: 10, b: 5, pos, width });
        })
    };
    assert_eq!(op(BitfieldOp::Sll, 0, 3, 4, 0), 0x30);
    assert_eq!(op(BitfieldOp::Srl, 0, 0x30, 4, 0), 3);
    assert_eq!(op(BitfieldOp::Sra, 0, u64::MAX, 4, 0), u64::MAX);
    assert_eq!(op(BitfieldOp::Ubfx, 0, 0xABCD, 4, 7), 0xBC);
    assert_eq!(op(BitfieldOp::Sbfx, 0, 0xABCD, 4, 7), 0xFFFF_FFFF_FFFF_FFBC);
    assert_eq!(op(BitfieldOp::Sbfx, 0, 0x7F, 0, 7), 0x7F);
    assert_eq!(op(BitfieldOp::Bfi, 0xFFFF, 0xA, 4, 3), 0xFFAF);
    assert_eq!(op(BitfieldOp::Ubfx, 0, u64::MAX, 0, 63), u64::MAX);
}

#[test]
fn movk_keeps_other_bits() {
    let result = user_result(|asm| {
        asm.movi(10, 0x1111_2222_3333_4444);
        asm.i(Inst::Movk { a: 10, imm: 0xAAAA, hw: 2 });
    });
    assert_eq!(result, 0x1111_AAAA_3333_4444);
}

#[test]
fn clear_zeroes_each_bank() {
    let (_, machine) = run_sys(|asm| {
        asm.adr(5, "start").label("start");
        asm.add(6, 5, 0);
        asm.add(17, 5, 0);
        asm.add(18, 5, 0);
        asm.movi(9, RAM_BASE + (1 << 20));
        asm.alu(AluOp::And, 7, 5, 0);
        asm.alu(AluOp::Add, 7, 7, 9);
        asm.movi(9, 0xFF).store(Size::D, 9, 7, 0);
        asm.load(Size::Fd, 1, 7, 0);
        asm.load(Size::Fd, 2, 7, 0);
        asm.load(Size::Fd, 17, 7, 0);
        asm.load(Size::Fd, 18, 7, 0);
        asm.i(Inst::Clear { bank: 0, mask: 1 << 5 });
        asm.i(Inst::Clear { bank: 1, mask: 1 << 1 });
        asm.i(Inst::Clear { bank: 2, mask: 1 << 1 });
        asm.i(Inst::Clear { bank: 3, mask: 1 << 1 });
        asm.word(0);
    });
    assert_eq!(machine.x[5], emu_core::Cap::NULL);
    assert!(machine.x[6].tag, "x6 wasn't in the mask");
    assert_eq!(machine.x[17], emu_core::Cap::NULL);
    assert!(machine.x[18].tag, "x18 wasn't in the mask");
    assert_eq!((machine.f[1], machine.f[2]), (0, 0xFF));
    assert_eq!((machine.f[17], machine.f[18]), (0, 0xFF));
}

#[test]
fn x0_ignores_writes() {
    let result = user_result(|asm| {
        asm.movi(5, 7);
        asm.alu(AluOp::Add, 0, 5, 5);
        asm.add(10, 0, 0);
    });
    assert_eq!(result, 0);
}

#[test]
fn run_stops_at_the_instruction_limit() {
    let mut asm = Asm::new();
    asm.label("spin").j("spin");
    let (mut machine, _) = boot(&asm.finish());
    let stop = run(&mut machine, RunOptions { max_insns: Some(1000), trace: false });
    assert_eq!(stop, Stop::InsnLimit);
    assert_eq!(machine.instret, 1000);
}
