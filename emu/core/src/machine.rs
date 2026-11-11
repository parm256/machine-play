//! CPU state and instruction execution. See `spec/isa.md`.
//!
//! Every instruction finishes all of its checks before changing any state, so
//! a trapped instruction has no effect.

use crate::bus::Bus;
use crate::cap::{otype, perm, Cap, Carry};
use arch::{
    decode, AluOp, AtomicOp, AtomicSize, BitfieldOp, BranchCond, CapOp, CgetField, ImmOp, Inst, PairOp,
    Size, SysReg, R,
};

pub mod cause {
    pub const ILLEGAL: u64 = 0;
    pub const BREAKPOINT: u64 = 1;
    pub const MISALIGNED: u64 = 2;
    pub const TAG: u64 = 3;
    pub const SEAL: u64 = 4;
    pub const BOUNDS: u64 = 5;
    pub const PERMISSION: u64 = 6;
    pub const PAGE: u64 = 7;
    pub const INTERRUPT: u64 = 8;
}

/// Why the machine stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The guest wrote to the exit device.
    Exit(u64),
    /// A trap was raised while PCC had `Sys`.
    SysFault { cause: u64, tval: u64, pc: u64 },
    /// A trap was raised while `TRAPVEC` was unusable.
    BadTrapVec { cause: u64, tval: u64, pc: u64 },
    /// `wait` with no possible source of wakeups.
    Deadlock,
    /// The instruction limit given to the run loop was reached.
    InsnLimit,
}

struct Trap {
    cause: u64,
    tval: u64,
}

fn trap<T>(cause: u64, tval: u64) -> Result<T, Trap> {
    Err(Trap { cause, tval })
}

enum Next {
    Sequential,
    Jump(Cap),
}

const SYS_REGS: usize = 12;

pub struct Machine {
    pub x: [Cap; 32],
    pub f: [u64; 32],
    pub pcc: Cap,
    pub bus: Bus,
    pub cycle: u64,
    pub instret: u64,
    /// Interrupt lines, refreshed by `poll_devices`.
    pub ipend: u64,
    /// Set by `wait`. The run loop clears it once an interrupt is pending.
    pub waiting: bool,
    sys: [Cap; SYS_REGS],
    reservation: Option<(u64, u64)>,
}

/// Checks an access, in the spec's order, against the capability's own bounds.
fn check(cap: Cap, addr: u64, size: u64, align: u64, need: u64) -> Result<(), Trap> {
    if !cap.tag {
        return trap(cause::TAG, addr);
    }
    if cap.is_sealed() {
        return trap(cause::SEAL, addr);
    }
    if !cap.has(need) {
        return trap(cause::PERMISSION, addr);
    }
    if !cap.covers(addr, size) {
        return trap(cause::BOUNDS, addr);
    }
    if !addr.is_multiple_of(align) {
        return trap(cause::MISALIGNED, addr);
    }
    Ok(())
}

/// Validates a register jump target and unseals it.
fn jump_target(target: Cap, accepts: impl Fn(u64) -> bool) -> Result<Cap, Trap> {
    if !target.tag {
        return trap(cause::TAG, target.addr);
    }
    if !accepts(target.otype()) {
        return trap(cause::SEAL, target.addr);
    }
    if !target.has(perm::X) {
        return trap(cause::PERMISSION, target.addr);
    }
    if !target.addr.is_multiple_of(4) {
        return trap(cause::MISALIGNED, target.addr);
    }
    Ok(target.unseal_checked())
}

/// The rules for reading a capability through `base`.
fn filter_loaded(base: Cap, mut value: Cap) -> Cap {
    if !value.tag {
        return value;
    }
    if !base.has(perm::LC) {
        value.tag = false;
        return value;
    }
    if !base.has(perm::LM) && !value.is_sealed() {
        value = value.without_perms(perm::W | perm::LM);
    }
    value
}

/// The rules for writing a capability through `base`.
fn check_cap_store(base: Cap, value: Cap, addr: u64) -> Result<(), Trap> {
    if !value.tag {
        return Ok(());
    }
    if !base.has(perm::SC) || (!value.has(perm::G) && !base.has(perm::SL)) {
        return trap(cause::PERMISSION, addr);
    }
    Ok(())
}

fn sext32(value: u32) -> u64 {
    value as i32 as i64 as u64
}

fn alu(op: AluOp, x: u64, y: u64) -> u64 {
    let (x32, y32) = (x as u32, y as u32);
    match op {
        AluOp::Add => x.wrapping_add(y),
        AluOp::Sub => x.wrapping_sub(y),
        AluOp::And => x & y,
        AluOp::Or => x | y,
        AluOp::Xor => x ^ y,
        AluOp::Sll => x << (y & 63),
        AluOp::Srl => x >> (y & 63),
        AluOp::Sra => ((x as i64) >> (y & 63)) as u64,
        AluOp::Slt => ((x as i64) < (y as i64)) as u64,
        AluOp::Sltu => (x < y) as u64,
        AluOp::Mul => x.wrapping_mul(y),
        AluOp::Mulh => (((x as i64 as i128) * (y as i64 as i128)) >> 64) as u64,
        AluOp::Mulhu => (((x as u128) * (y as u128)) >> 64) as u64,
        AluOp::Div if y == 0 => u64::MAX,
        AluOp::Div => (x as i64).wrapping_div(y as i64) as u64,
        AluOp::Divu if y == 0 => u64::MAX,
        AluOp::Divu => x / y,
        AluOp::Rem if y == 0 => x,
        AluOp::Rem => (x as i64).wrapping_rem(y as i64) as u64,
        AluOp::Remu if y == 0 => x,
        AluOp::Remu => x % y,
        AluOp::Addw => sext32(x32.wrapping_add(y32)),
        AluOp::Subw => sext32(x32.wrapping_sub(y32)),
        AluOp::Sllw => sext32(x32 << (y32 & 31)),
        AluOp::Srlw => sext32(x32 >> (y32 & 31)),
        AluOp::Sraw => sext32(((x32 as i32) >> (y32 & 31)) as u32),
        AluOp::Mulw => sext32(x32.wrapping_mul(y32)),
        AluOp::Divw if y32 == 0 => u64::MAX,
        AluOp::Divw => sext32((x32 as i32).wrapping_div(y32 as i32) as u32),
        AluOp::Divuw if y32 == 0 => u64::MAX,
        AluOp::Divuw => sext32(x32 / y32),
        AluOp::Remw if y32 == 0 => sext32(x32),
        AluOp::Remw => sext32((x32 as i32).wrapping_rem(y32 as i32) as u32),
        AluOp::Remuw if y32 == 0 => sext32(x32),
        AluOp::Remuw => sext32(x32 % y32),
    }
}

fn carry_op(op: AluOp) -> Option<Carry> {
    match op {
        AluOp::Add => Some(Carry::Add),
        AluOp::Sub => Some(Carry::Sub),
        AluOp::And => Some(Carry::And),
        AluOp::Or => Some(Carry::Or),
        AluOp::Xor => Some(Carry::Xor),
        _ => None,
    }
}

fn bitfield(op: BitfieldOp, dest: u64, src: u64, pos: u8, width: u8) -> u64 {
    let pos = pos as u32;
    let count = width as u32 + 1;
    let mask = u64::MAX >> (64 - count);
    match op {
        BitfieldOp::Sll => src << pos,
        BitfieldOp::Srl => src >> pos,
        BitfieldOp::Sra => ((src as i64) >> pos) as u64,
        BitfieldOp::Ubfx => (src >> pos) & mask,
        BitfieldOp::Sbfx => (((src << (64 - pos - count)) as i64) >> (64 - count)) as u64,
        BitfieldOp::Bfi => (dest & !(mask << pos)) | ((src & mask) << pos),
    }
}

fn branch_taken(cond: BranchCond, x: u64, y: u64) -> bool {
    match cond {
        BranchCond::Eq => x == y,
        BranchCond::Ne => x != y,
        BranchCond::Lt => (x as i64) < (y as i64),
        BranchCond::Ge => (x as i64) >= (y as i64),
        BranchCond::Ltu => x < y,
        BranchCond::Geu => x >= y,
    }
}

impl Machine {
    /// A machine in its reset state: PCC is the root capability at the start
    /// of RAM, and everything else is zero.
    pub fn new(ram_base: u64, ram_bytes: u64) -> Machine {
        Machine {
            x: [Cap::NULL; 32],
            f: [0; 32],
            pcc: Cap::root(ram_base),
            bus: Bus::new(ram_base, ram_bytes),
            cycle: 0,
            instret: 0,
            ipend: 0,
            waiting: false,
            sys: [Cap::NULL; SYS_REGS],
            reservation: None,
        }
    }

    pub fn reg(&self, r: R) -> Cap {
        self.x[r as usize]
    }

    fn set(&mut self, r: R, value: Cap) {
        if r != 0 {
            self.x[r as usize] = value;
        }
    }

    fn set_int(&mut self, r: R, value: u64) {
        self.set(r, Cap::int(value));
    }

    /// True when PCC grants `Sys`. An untagged or sealed PCC grants nothing,
    /// whatever its metadata bits say.
    pub fn has_sys(&self) -> bool {
        self.pcc.tag && !self.pcc.is_sealed() && self.pcc.has(perm::SYS)
    }

    /// Interrupts that are both raised and enabled.
    pub fn pending_interrupts(&self) -> u64 {
        self.ipend & self.sys[SysReg::Imask.code() as usize].addr
    }

    /// Reads a system register as the guest would see it.
    pub fn sys_reg(&self, n: SysReg) -> Cap {
        match n {
            SysReg::Ipend => Cap::int(self.ipend),
            SysReg::Core => Cap::int(0),
            SysReg::Cycle => Cap::int(self.cycle),
            SysReg::Instret => Cap::int(self.instret),
            _ => self.sys[n.code() as usize],
        }
    }

    fn set_sys_reg(&mut self, n: SysReg, value: Cap) {
        match n {
            // Read-only: writes are discarded.
            SysReg::Ipend | SysReg::Core | SysReg::Cycle | SysReg::Instret => {}
            _ => self.sys[n.code() as usize] = value,
        }
    }

    /// Refreshes interrupt lines from devices.
    pub fn poll_devices(&mut self) {
        self.ipend = self.bus.poll_irqs(self.cycle);
        self.bus.devices_dirty = false;
    }

    /// Runs one instruction, or takes an interrupt and then runs the handler's
    /// first instruction.
    pub fn step(&mut self) -> Result<(), Stop> {
        self.bus.now = self.cycle;
        let pending = self.pending_interrupts();
        if pending != 0 && !self.has_sys() {
            self.enter_trap(cause::INTERRUPT, pending)?;
        }
        self.cycle += 1;
        match self.execute_one() {
            Ok(()) => self.instret += 1,
            Err(t) => self.enter_trap(t.cause, t.tval)?,
        }
        match self.bus.exit.take() {
            Some(code) => Err(Stop::Exit(code)),
            None => Ok(()),
        }
    }

    fn enter_trap(&mut self, cause: u64, tval: u64) -> Result<(), Stop> {
        let pc = self.pcc.addr;
        if self.has_sys() {
            return Err(Stop::SysFault { cause, tval, pc });
        }
        let vector = self.sys[SysReg::TrapVec.code() as usize];
        if !vector.tag || vector.is_sealed() || !vector.has(perm::X | perm::SYS) {
            return Err(Stop::BadTrapVec { cause, tval, pc });
        }
        self.sys[SysReg::Epcc.code() as usize] = self.pcc;
        self.sys[SysReg::Cause.code() as usize] = Cap::int(cause);
        self.sys[SysReg::Tval.code() as usize] = Cap::int(tval);
        self.pcc = vector;
        self.reservation = None;
        Ok(())
    }

    fn execute_one(&mut self) -> Result<(), Trap> {
        let pc = self.pcc.addr;
        check(self.pcc, pc, 4, 4, perm::X)?;
        if !self.bus.is_ram(pc, 4) {
            return trap(cause::PAGE, pc);
        }
        let word = self.bus.read(pc, 4).expect("checked to be RAM") as u32;
        let Some(inst) = decode(word) else {
            return trap(cause::ILLEGAL, word as u64);
        };
        match self.execute(inst, word)? {
            Next::Sequential => {
                let next = pc.wrapping_add(4);
                // A step inside the bounds is always representable, so the
                // full check is only needed at the edge.
                self.pcc = if self.pcc.covers(next, 4) {
                    Cap { addr: next, ..self.pcc }
                } else {
                    self.pcc.with_addr(next)
                };
            }
            Next::Jump(target) => self.pcc = target,
        }
        Ok(())
    }

    fn require_sys(&self, word: u32) -> Result<(), Trap> {
        if self.has_sys() {
            Ok(())
        } else {
            trap(cause::PERMISSION, word as u64)
        }
    }

    fn pc_relative(&self, imm: i32) -> Cap {
        let offset = (imm as i64 * 4) as u64;
        self.pcc.with_addr(self.pcc.addr.wrapping_add(offset))
    }

    fn link(&self) -> Cap {
        self.pcc.with_addr(self.pcc.addr.wrapping_add(4)).seal_reserved(otype::RETURN)
    }

    fn execute(&mut self, inst: Inst, word: u32) -> Result<Next, Trap> {
        match inst {
            Inst::Alu { op, a, b, c } => {
                let (x, y) = (self.reg(b), self.reg(c));
                let result = match carry_op(op) {
                    Some(carry) => Cap::carry(carry, x, y),
                    None => Cap::int(alu(op, x.addr, y.addr)),
                };
                self.set(a, result);
            }
            Inst::AluImm { op, a, b, imm } => {
                let x = self.reg(b);
                let y = Cap::int(imm as i64 as u64);
                let result = match op {
                    ImmOp::Add => Cap::carry(Carry::Add, x, y),
                    ImmOp::And => Cap::carry(Carry::And, x, y),
                    ImmOp::Or => Cap::carry(Carry::Or, x, y),
                    ImmOp::Xor => Cap::carry(Carry::Xor, x, y),
                    ImmOp::Addw => Cap::int(alu(AluOp::Addw, x.addr, y.addr)),
                    ImmOp::Slt => Cap::int(alu(AluOp::Slt, x.addr, y.addr)),
                    ImmOp::Sltu => Cap::int(alu(AluOp::Sltu, x.addr, y.addr)),
                };
                self.set(a, result);
            }
            Inst::Sel { a, b, c, d } => {
                let chosen = if self.reg(d).addr != 0 { b } else { c };
                self.set(a, self.reg(chosen));
            }
            Inst::Bitfield { op, a, b, pos, width } => {
                let result = bitfield(op, self.reg(a).addr, self.reg(b).addr, pos, width);
                self.set_int(a, result);
            }
            Inst::Movz { a, imm, hw } => self.set_int(a, (imm as u64) << (16 * hw as u32)),
            Inst::Movk { a, imm, hw } => {
                let shift = 16 * hw as u32;
                let kept = self.reg(a).addr & !(0xFFFF << shift);
                self.set_int(a, kept | (imm as u64) << shift);
            }
            Inst::Adr { a, imm } => self.set(a, self.pc_relative(imm)),
            Inst::Clear { bank, mask } => self.clear(bank, mask),
            Inst::Cap { op, a, b, c } => {
                let (x, y) = (self.reg(b), self.reg(c));
                let result = match op {
                    CapOp::Bound => x.bound(y.addr),
                    CapOp::Perm => x.and_perms(y.addr),
                    CapOp::Seal => x.seal(y),
                    CapOp::Unseal => x.unseal(y),
                };
                self.set(a, result);
            }
            Inst::Cget { a, b, field } => {
                let x = self.reg(b);
                let (base, top) = x.bounds();
                let value = match field {
                    CgetField::Addr => x.addr,
                    CgetField::Base => base as u64,
                    CgetField::Length => (top - base.min(top)).min(u64::MAX as u128) as u64,
                    CgetField::Perms => x.perms(),
                    CgetField::Otype => x.otype(),
                    CgetField::Tag => x.tag as u64,
                };
                self.set_int(a, value);
            }
            Inst::Load { size, a, b, imm } => {
                let base = self.reg(b);
                let offset = (imm as i64).wrapping_mul(size.bytes() as i64) as u64;
                self.load(size, a, base, base.addr.wrapping_add(offset))?;
            }
            Inst::Store { size, a, b, imm } => {
                let base = self.reg(b);
                let offset = (imm as i64).wrapping_mul(size.bytes() as i64) as u64;
                self.store(size, a, base, base.addr.wrapping_add(offset))?;
            }
            Inst::LoadIndexed { size, a, b, c, shift } => {
                let base = self.reg(b);
                self.load(size, a, base, base.addr.wrapping_add(self.reg(c).addr << shift))?;
            }
            Inst::StoreIndexed { size, a, b, c, shift } => {
                let base = self.reg(b);
                self.store(size, a, base, base.addr.wrapping_add(self.reg(c).addr << shift))?;
            }
            Inst::Pair { op, a, b, c, imm } => self.pair(op, a, b, c, imm)?,
            Inst::Atomic { op, size, a, b, c, .. } => self.atomic(op, size, a, b, c)?,
            // A single sequential core already observes every order.
            Inst::Fence { .. } => {}
            Inst::Branch { cond, a, b, imm } => {
                if branch_taken(cond, self.reg(a).addr, self.reg(b).addr) {
                    return Ok(Next::Jump(self.pc_relative(imm as i32)));
                }
            }
            Inst::J { imm } => return Ok(Next::Jump(self.pc_relative(imm))),
            Inst::Call { a, imm } => {
                let target = self.pc_relative(imm);
                let link = self.link();
                self.set(a, link);
                return Ok(Next::Jump(target));
            }
            Inst::JReg { b } => {
                let target = jump_target(self.reg(b), |t| t == otype::UNSEALED || t == otype::FUNCTION)?;
                return Ok(Next::Jump(target));
            }
            Inst::CallReg { a, b } => {
                let target = jump_target(self.reg(b), |t| t == otype::UNSEALED || t == otype::FUNCTION)?;
                let link = self.link();
                self.set(a, link);
                return Ok(Next::Jump(target));
            }
            Inst::Ret { b } => {
                let target = jump_target(self.reg(b), |t| t == otype::RETURN)?;
                return Ok(Next::Jump(target));
            }
            Inst::Invoke { b, c } => return self.invoke(b, c),
            Inst::Sysr { a, n } => {
                self.require_sys(word)?;
                self.set(a, self.sys_reg(n));
            }
            Inst::Sysw { n, b } => {
                self.require_sys(word)?;
                self.set_sys_reg(n, self.reg(b));
            }
            Inst::Tret => {
                self.require_sys(word)?;
                self.reservation = None;
                return Ok(Next::Jump(self.sys[SysReg::Epcc.code() as usize]));
            }
            Inst::Wait => {
                self.require_sys(word)?;
                self.waiting = true;
            }
            Inst::Trap => return trap(cause::BREAKPOINT, 0),
            Inst::Icsync { b, c } => {
                let (base, len) = (self.reg(b), self.reg(c).addr);
                if !base.tag {
                    return trap(cause::TAG, base.addr);
                }
                if base.is_sealed() {
                    return trap(cause::SEAL, base.addr);
                }
                if !base.has(perm::X) && !base.has(perm::W) {
                    return trap(cause::PERMISSION, base.addr);
                }
                if !base.covers(base.addr, len) {
                    return trap(cause::BOUNDS, base.addr);
                }
                // Instructions are always fetched from current memory here.
            }
            Inst::Tlbi { .. } => {
                self.require_sys(word)?;
                // There is no translation yet, so nothing to invalidate.
            }
        }
        Ok(Next::Sequential)
    }

    fn clear(&mut self, bank: u8, mask: u16) {
        let first = if bank & 1 == 0 { 0 } else { 16 };
        for bit in (0..16).filter(|bit| mask & (1 << bit) != 0) {
            let register = first + bit;
            if bank < 2 {
                self.set(register as R, Cap::NULL);
            } else {
                self.f[register] = 0;
            }
        }
    }

    fn invoke(&mut self, b: R, c: R) -> Result<Next, Trap> {
        let (code, data) = (self.reg(b), self.reg(c));
        if !code.tag || !data.tag {
            return trap(cause::TAG, code.addr);
        }
        if code.otype() < otype::FIRST_INVOKE || code.otype() != data.otype() {
            return trap(cause::SEAL, code.addr);
        }
        if !code.has(perm::X) || data.has(perm::X) {
            return trap(cause::PERMISSION, code.addr);
        }
        if !code.addr.is_multiple_of(4) {
            return trap(cause::MISALIGNED, code.addr);
        }
        self.set(31, data.unseal_checked());
        Ok(Next::Jump(code.unseal_checked()))
    }

    fn note_store(&mut self, addr: u64) {
        if let Some((reserved, _)) = self.reservation {
            if reserved / 16 == addr / 16 {
                self.reservation = None;
            }
        }
    }

    fn load(&mut self, size: Size, a: R, base: Cap, addr: u64) -> Result<(), Trap> {
        check(base, addr, size.bytes(), size.bytes(), perm::R)?;
        if size == Size::C {
            let Some(value) = self.bus.read_cap(addr) else {
                return trap(cause::PAGE, addr);
            };
            self.set(a, filter_loaded(base, value));
            return Ok(());
        }
        let Some(raw) = self.bus.read(addr, size.bytes()) else {
            return trap(cause::PAGE, addr);
        };
        match size {
            Size::Fw | Size::Fd => self.f[a as usize] = raw,
            Size::Ws => self.set_int(a, sext32(raw as u32)),
            _ => self.set_int(a, raw),
        }
        Ok(())
    }

    fn store(&mut self, size: Size, a: R, base: Cap, addr: u64) -> Result<(), Trap> {
        check(base, addr, size.bytes(), size.bytes(), perm::W)?;
        let written = if size == Size::C {
            let value = self.reg(a);
            check_cap_store(base, value, addr)?;
            self.bus.write_cap(addr, value)
        } else {
            let raw = match size {
                Size::Fw | Size::Fd => self.f[a as usize],
                _ => self.reg(a).addr,
            };
            self.bus.write(addr, size.bytes(), raw)
        };
        if written.is_none() {
            return trap(cause::PAGE, addr);
        }
        self.note_store(addr);
        Ok(())
    }

    fn pair(&mut self, op: PairOp, a: R, b: R, c: R, imm: i16) -> Result<(), Trap> {
        let base = self.reg(b);
        let element = op.element_bytes();
        let addr = base.addr.wrapping_add((imm as i64).wrapping_mul(element as i64) as u64);
        let need = if op.is_load() { perm::R } else { perm::W };
        check(base, addr, element * 2, element, need)?;
        let second = addr.wrapping_add(element);
        if !self.bus.is_ram(addr, element) {
            return trap(cause::PAGE, addr);
        }
        if !self.bus.is_ram(second, element) {
            return trap(cause::PAGE, second);
        }
        let ram = "checked to be RAM";
        match op {
            PairOp::Ldp => {
                let low = self.bus.read(addr, 8).expect(ram);
                let high = self.bus.read(second, 8).expect(ram);
                self.set_int(a, low);
                self.set_int(c, high);
            }
            PairOp::Lcp => {
                let low = self.bus.read_cap(addr).expect(ram);
                let high = self.bus.read_cap(second).expect(ram);
                self.set(a, filter_loaded(base, low));
                self.set(c, filter_loaded(base, high));
            }
            PairOp::Stp => {
                let (low, high) = (self.reg(a).addr, self.reg(c).addr);
                self.bus.write(addr, 8, low).expect(ram);
                self.bus.write(second, 8, high).expect(ram);
                self.note_store(addr);
                self.note_store(second);
            }
            PairOp::Scp => {
                let (low, high) = (self.reg(a), self.reg(c));
                check_cap_store(base, low, addr)?;
                check_cap_store(base, high, second)?;
                self.bus.write_cap(addr, low).expect(ram);
                self.bus.write_cap(second, high).expect(ram);
                self.note_store(addr);
                self.note_store(second);
            }
        }
        Ok(())
    }

    fn atomic_read(&mut self, size: AtomicSize, addr: u64) -> Cap {
        let ram = "checked to be RAM";
        match size {
            AtomicSize::C => self.bus.read_cap(addr).expect(ram),
            AtomicSize::W | AtomicSize::D => Cap::int(self.bus.read(addr, size.bytes()).expect(ram)),
        }
    }

    fn atomic_write(&mut self, size: AtomicSize, addr: u64, value: Cap) {
        let ram = "checked to be RAM";
        match size {
            AtomicSize::C => self.bus.write_cap(addr, value).expect(ram),
            AtomicSize::W | AtomicSize::D => self.bus.write(addr, size.bytes(), value.addr).expect(ram),
        }
        self.note_store(addr);
    }

    fn atomic(&mut self, op: AtomicOp, size: AtomicSize, a: R, b: R, c: R) -> Result<(), Trap> {
        let base = self.reg(b);
        let addr = base.addr;
        let bytes = size.bytes();
        let need = match op {
            AtomicOp::Ll => perm::R,
            AtomicOp::Scond => perm::W,
            _ => perm::R | perm::W,
        };
        check(base, addr, bytes, bytes, need)?;
        if !self.bus.is_ram(addr, bytes) {
            return trap(cause::PAGE, addr);
        }
        let operand = self.reg(c);

        if op == AtomicOp::Scond {
            if size == AtomicSize::C {
                check_cap_store(base, operand, addr)?;
            }
            let success = self.reservation == Some((addr, bytes));
            if success {
                self.atomic_write(size, addr, operand);
            }
            self.reservation = None;
            self.set_int(a, !success as u64);
            return Ok(());
        }

        let raw = self.atomic_read(size, addr);
        let old = if size == AtomicSize::C { filter_loaded(base, raw) } else { raw };
        let new = match op {
            AtomicOp::Ll => None,
            AtomicOp::Swap => Some(operand),
            AtomicOp::Cas => {
                let expected = self.reg(a);
                let matches = match size {
                    AtomicSize::W => expected.addr as u32 == raw.addr as u32,
                    AtomicSize::D => expected.addr == raw.addr,
                    AtomicSize::C => expected == raw,
                };
                matches.then_some(operand)
            }
            AtomicOp::Add | AtomicOp::And | AtomicOp::Or | AtomicOp::Xor => {
                let carry = match op {
                    AtomicOp::Add => Carry::Add,
                    AtomicOp::And => Carry::And,
                    AtomicOp::Or => Carry::Or,
                    _ => Carry::Xor,
                };
                Some(if size == AtomicSize::C {
                    Cap::carry(carry, old, operand)
                } else {
                    Cap::carry(carry, Cap::int(old.addr), Cap::int(operand.addr))
                })
            }
            AtomicOp::Min | AtomicOp::Max | AtomicOp::Minu | AtomicOp::Maxu => {
                Some(Cap::int(min_max(op, size, old.addr, operand.addr)))
            }
            AtomicOp::Scond => unreachable!("handled above"),
        };
        if let Some(new) = new {
            if size == AtomicSize::C {
                check_cap_store(base, new, addr)?;
            }
            self.atomic_write(size, addr, new);
        }
        if op == AtomicOp::Ll {
            self.reservation = Some((addr, bytes));
        }
        self.set(a, old);
        Ok(())
    }
}

fn min_max(op: AtomicOp, size: AtomicSize, x: u64, y: u64) -> u64 {
    let (x, y) = if size == AtomicSize::W { (x as u32 as u64, y as u32 as u64) } else { (x, y) };
    let signed = |v: u64| if size == AtomicSize::W { v as u32 as i32 as i64 } else { v as i64 };
    let pick_x = match op {
        AtomicOp::Min => signed(x) <= signed(y),
        AtomicOp::Max => signed(x) >= signed(y),
        AtomicOp::Minu => x <= y,
        _ => x >= y,
    };
    if pick_x {
        x
    } else {
        y
    }
}
