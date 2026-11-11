//! Instruction table, decoder, and encoder. See `spec/isa.md`.
//!
//! This is the single source for instruction encodings. `decode` rejects
//! every encoding the spec says must trap, so a word that decodes always
//! re-encodes to the same bits.

/// Register number, 0 to 31.
pub type R = u8;

macro_rules! code_enum {
    ($(#[$doc:meta])* $name:ident { $($var:ident = $code:literal => $mn:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($var),* }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$var),*];

            pub const fn code(self) -> u32 {
                match self { $(Self::$var => $code),* }
            }

            pub const fn from_code(code: u32) -> Option<Self> {
                match code { $($code => Some(Self::$var),)* _ => None }
            }

            pub const fn mnemonic(self) -> &'static str {
                match self { $(Self::$var => $mn),* }
            }
        }
    };
}

/// Major opcodes, bits 5 to 0.
pub mod op {
    pub const ALU: u32 = 0x01;
    pub const SEL: u32 = 0x02;
    pub const BITFIELD: u32 = 0x03;
    pub const MOV: u32 = 0x04;
    pub const ADR: u32 = 0x05;
    pub const CLEAR: u32 = 0x06;
    pub const CAP: u32 = 0x07;
    pub const LOAD: u32 = 0x10;
    pub const STORE: u32 = 0x11;
    pub const INDEXED: u32 = 0x12;
    pub const ATOMIC: u32 = 0x17;
    pub const J: u32 = 0x1E;
    pub const CALL: u32 = 0x1F;
    pub const INDIRECT: u32 = 0x20;
    pub const SYSTEM: u32 = 0x21;
}

code_enum! {
    /// `alu` operations, by `fn`.
    AluOp {
        Add = 0x00 => "add", Sub = 0x01 => "sub", And = 0x02 => "and", Or = 0x03 => "or",
        Xor = 0x04 => "xor", Sll = 0x05 => "sll", Srl = 0x06 => "srl", Sra = 0x07 => "sra",
        Slt = 0x08 => "slt", Sltu = 0x09 => "sltu", Mul = 0x0A => "mul", Mulh = 0x0B => "mulh",
        Mulhu = 0x0C => "mulhu", Div = 0x0D => "div", Divu = 0x0E => "divu", Rem = 0x0F => "rem",
        Remu = 0x10 => "remu",
        Addw = 0x20 => "addw", Subw = 0x21 => "subw", Sllw = 0x25 => "sllw", Srlw = 0x26 => "srlw",
        Sraw = 0x27 => "sraw", Mulw = 0x2A => "mulw", Divw = 0x2D => "divw", Divuw = 0x2E => "divuw",
        Remw = 0x2F => "remw", Remuw = 0x30 => "remuw",
    }
}

code_enum! {
    /// Immediate ALU forms, by major opcode.
    ImmOp {
        Add = 0x08 => "add", Addw = 0x09 => "addw", And = 0x0A => "and", Or = 0x0B => "or",
        Xor = 0x0C => "xor", Slt = 0x0D => "slt", Sltu = 0x0E => "sltu",
    }
}

code_enum! {
    /// Compare-and-branch conditions, by major opcode.
    BranchCond {
        Eq = 0x18 => "beq", Ne = 0x19 => "bne", Lt = 0x1A => "blt", Ge = 0x1B => "bge",
        Ltu = 0x1C => "bltu", Geu = 0x1D => "bgeu",
    }
}

code_enum! {
    /// Access sizes shared by `load`, `store`, and `indexed`.
    Size {
        B = 0 => "b", H = 1 => "h", W = 2 => "w", D = 3 => "d", C = 4 => "c",
        Ws = 5 => "ws", Fw = 6 => "fw", Fd = 7 => "fd",
    }
}

impl Size {
    /// Access size in bytes, which is also the immediate offset's scale.
    pub const fn bytes(self) -> u64 {
        match self {
            Size::B => 1,
            Size::H => 2,
            Size::W | Size::Ws | Size::Fw => 4,
            Size::D | Size::Fd => 8,
            Size::C => 16,
        }
    }
}

code_enum! {
    /// Bitfield operations, by `fn`.
    BitfieldOp {
        Sll = 0 => "sll", Srl = 1 => "srl", Sra = 2 => "sra",
        Ubfx = 3 => "ubfx", Sbfx = 4 => "sbfx", Bfi = 5 => "bfi",
    }
}

impl BitfieldOp {
    pub const fn is_shift(self) -> bool {
        matches!(self, Self::Sll | Self::Srl | Self::Sra)
    }
}

code_enum! {
    /// Pair loads and stores, by major opcode.
    PairOp { Ldp = 0x13 => "ldp", Stp = 0x14 => "stp", Lcp = 0x15 => "lcp", Scp = 0x16 => "scp" }
}

impl PairOp {
    pub const fn is_load(self) -> bool {
        matches!(self, Self::Ldp | Self::Lcp)
    }

    pub const fn element_bytes(self) -> u64 {
        match self {
            Self::Ldp | Self::Stp => 8,
            Self::Lcp | Self::Scp => 16,
        }
    }
}

code_enum! {
    /// Capability operations, by `fn`. `cget` has its own variant in `Inst`.
    CapOp { Bound = 0 => "bound", Perm = 1 => "perm", Seal = 3 => "seal", Unseal = 4 => "unseal" }
}

code_enum! {
    /// Fields `cget` can read, held in the `c` register field.
    CgetField {
        Addr = 0 => "addr", Base = 1 => "base", Length = 2 => "length",
        Perms = 3 => "perms", Otype = 4 => "otype", Tag = 5 => "tag",
    }
}

code_enum! {
    /// Atomic operations. Fence has its own variant in `Inst`.
    AtomicOp {
        Swap = 0 => "swap", Cas = 1 => "cas", Ll = 2 => "ll", Scond = 3 => "scond",
        Add = 4 => "add", And = 5 => "and", Or = 6 => "or", Xor = 7 => "xor",
        Min = 8 => "min", Max = 9 => "max", Minu = 10 => "minu", Maxu = 11 => "maxu",
    }
}

const ATOMIC_FENCE: u32 = 15;

code_enum! {
    /// Atomic access widths.
    AtomicSize { W = 0 => "w", D = 1 => "d", C = 2 => "c" }
}

impl AtomicSize {
    pub const fn bytes(self) -> u64 {
        match self {
            Self::W => 4,
            Self::D => 8,
            Self::C => 16,
        }
    }
}

code_enum! {
    /// Memory ordering on atomics and fences.
    Order { None = 0 => "", Acq = 1 => ".acq", Rel = 2 => ".rel", AcqRel = 3 => ".acq.rel" }
}

code_enum! {
    /// System registers, by `n`.
    SysReg {
        TrapVec = 0 => "TRAPVEC", Epcc = 1 => "EPCC", Cause = 2 => "CAUSE", Tval = 3 => "TVAL",
        Scratch = 4 => "SCRATCH", Troot = 5 => "TROOT", Ipend = 6 => "IPEND", Imask = 7 => "IMASK",
        Core = 8 => "CORE", Cycle = 9 => "CYCLE", Instret = 10 => "INSTRET", DeadBase = 11 => "DEADBASE",
    }
}

/// A decoded instruction. Immediates hold the raw, unscaled field value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inst {
    Alu { op: AluOp, a: R, b: R, c: R },
    Sel { a: R, b: R, c: R, d: R },
    Bitfield { op: BitfieldOp, a: R, b: R, pos: u8, width: u8 },
    Movz { a: R, imm: u16, hw: u8 },
    Movk { a: R, imm: u16, hw: u8 },
    Adr { a: R, imm: i32 },
    Clear { bank: u8, mask: u16 },
    Cap { op: CapOp, a: R, b: R, c: R },
    Cget { a: R, b: R, field: CgetField },
    AluImm { op: ImmOp, a: R, b: R, imm: i16 },
    Load { size: Size, a: R, b: R, imm: i16 },
    Store { size: Size, a: R, b: R, imm: i16 },
    LoadIndexed { size: Size, a: R, b: R, c: R, shift: u8 },
    StoreIndexed { size: Size, a: R, b: R, c: R, shift: u8 },
    Pair { op: PairOp, a: R, b: R, c: R, imm: i16 },
    Atomic { op: AtomicOp, size: AtomicSize, order: Order, a: R, b: R, c: R },
    Fence { order: Order },
    Branch { cond: BranchCond, a: R, b: R, imm: i16 },
    J { imm: i32 },
    Call { a: R, imm: i32 },
    JReg { b: R },
    CallReg { a: R, b: R },
    Ret { b: R },
    Invoke { b: R, c: R },
    Sysr { a: R, n: SysReg },
    Sysw { n: SysReg, b: R },
    Tret,
    Wait,
    Trap,
    Icsync { b: R, c: R },
    Tlbi { b: R, c: R },
}

const fn bits(word: u32, hi: u32, lo: u32) -> u32 {
    (word >> lo) & ((1u32 << (hi - lo + 1)) - 1)
}

const fn sext(value: u32, width: u32) -> i32 {
    ((value << (32 - width)) as i32) >> (32 - width)
}

/// Decodes a word, returning `None` for every encoding that must trap.
pub fn decode(w: u32) -> Option<Inst> {
    let opcode = bits(w, 5, 0);
    let a = bits(w, 10, 6) as R;
    let b = bits(w, 15, 11) as R;
    let c = bits(w, 20, 16) as R;
    let fn11 = bits(w, 31, 21);
    let imm16 = bits(w, 31, 16) as u16 as i16;
    let imm13 = sext(bits(w, 31, 19), 13) as i16;
    let imm11 = sext(bits(w, 31, 21), 11) as i16;
    let imm21 = sext(bits(w, 31, 11), 21);
    let imm26 = sext(bits(w, 31, 6), 26);

    if let Some(op) = ImmOp::from_code(opcode) {
        return Some(Inst::AluImm { op, a, b, imm: imm16 });
    }
    if let Some(cond) = BranchCond::from_code(opcode) {
        return Some(Inst::Branch { cond, a, b, imm: imm16 });
    }
    if let Some(op) = PairOp::from_code(opcode) {
        if op.is_load() && a == c && a != 0 {
            return None;
        }
        return Some(Inst::Pair { op, a, b, c, imm: imm11 });
    }

    match opcode {
        op::ALU => Some(Inst::Alu { op: AluOp::from_code(fn11)?, a, b, c }),
        op::SEL => (bits(w, 31, 26) == 0).then_some(Inst::Sel { a, b, c, d: bits(w, 25, 21) as R }),
        op::BITFIELD => {
            let op = BitfieldOp::from_code(bits(w, 31, 28))?;
            let width = bits(w, 27, 22);
            let pos = bits(w, 21, 16);
            let valid = if op.is_shift() { width == 0 } else { pos + width < 64 };
            valid.then_some(Inst::Bitfield { op, a, b, pos: pos as u8, width: width as u8 })
        }
        op::MOV => {
            let (imm, hw) = (bits(w, 31, 16) as u16, bits(w, 15, 14) as u8);
            match bits(w, 13, 11) {
                0 => Some(Inst::Movz { a, imm, hw }),
                1 => Some(Inst::Movk { a, imm, hw }),
                _ => None,
            }
        }
        op::ADR => Some(Inst::Adr { a, imm: imm21 }),
        op::CLEAR => (bits(w, 15, 8) == 0)
            .then_some(Inst::Clear { bank: bits(w, 7, 6) as u8, mask: bits(w, 31, 16) as u16 }),
        op::CAP => {
            if fn11 == 2 {
                Some(Inst::Cget { a, b, field: CgetField::from_code(c as u32)? })
            } else {
                Some(Inst::Cap { op: CapOp::from_code(fn11)?, a, b, c })
            }
        }
        op::LOAD => Some(Inst::Load { size: Size::from_code(bits(w, 18, 16))?, a, b, imm: imm13 }),
        op::STORE => {
            let size = Size::from_code(bits(w, 18, 16))?;
            (size != Size::Ws).then_some(Inst::Store { size, a, b, imm: imm13 })
        }
        op::INDEXED => {
            if bits(w, 31, 28) != 0 {
                return None;
            }
            let size = Size::from_code(bits(w, 23, 21))?;
            let shift = bits(w, 27, 25) as u8;
            if bits(w, 24, 24) == 0 {
                Some(Inst::LoadIndexed { size, a, b, c, shift })
            } else {
                (size != Size::Ws).then_some(Inst::StoreIndexed { size, a, b, c, shift })
            }
        }
        op::ATOMIC => decode_atomic(w, a, b, c),
        op::J => Some(Inst::J { imm: imm26 }),
        op::CALL => Some(Inst::Call { a, imm: imm21 }),
        op::INDIRECT => match (fn11, a, c) {
            (0, 0, 0) => Some(Inst::JReg { b }),
            (1, _, 0) => Some(Inst::CallReg { a, b }),
            (2, 0, 0) => Some(Inst::Ret { b }),
            (3, 0, _) => Some(Inst::Invoke { b, c }),
            _ => None,
        },
        op::SYSTEM => match (fn11, a, b, c) {
            (0, _, 0, _) => Some(Inst::Sysr { a, n: SysReg::from_code(c as u32)? }),
            (1, 0, _, _) => Some(Inst::Sysw { n: SysReg::from_code(c as u32)?, b }),
            (2, 0, 0, 0) => Some(Inst::Tret),
            (3, 0, 0, 0) => Some(Inst::Wait),
            (4, 0, 0, 0) => Some(Inst::Trap),
            (5, 0, _, _) => Some(Inst::Icsync { b, c }),
            (6, 0, _, _) => Some(Inst::Tlbi { b, c }),
            _ => None,
        },
        _ => None,
    }
}

fn decode_atomic(w: u32, a: R, b: R, c: R) -> Option<Inst> {
    if bits(w, 31, 29) != 0 {
        return None;
    }
    let order = Order::from_code(bits(w, 28, 27))?;
    let size_code = bits(w, 26, 25);
    let op_code = bits(w, 24, 21);
    if op_code == ATOMIC_FENCE {
        return (size_code == 0 && a == 0 && b == 0 && c == 0).then_some(Inst::Fence { order });
    }
    let op = AtomicOp::from_code(op_code)?;
    let size = AtomicSize::from_code(size_code)?;
    let is_minmax = matches!(op, AtomicOp::Min | AtomicOp::Max | AtomicOp::Minu | AtomicOp::Maxu);
    if (op == AtomicOp::Ll && c != 0) || (is_minmax && size == AtomicSize::C) {
        return None;
    }
    Some(Inst::Atomic { op, size, order, a, b, c })
}

const fn r3(opcode: u32, f: u32, a: R, b: R, c: R) -> u32 {
    opcode | (a as u32) << 6 | (b as u32) << 11 | (c as u32) << 16 | f << 21
}

const fn r2i(opcode: u32, a: R, b: R, imm: i16) -> u32 {
    opcode | (a as u32) << 6 | (b as u32) << 11 | ((imm as u16) as u32) << 16
}

const fn r1i(opcode: u32, a: R, imm: i32) -> u32 {
    opcode | (a as u32) << 6 | ((imm as u32) & 0x1F_FFFF) << 11
}

const fn mem(opcode: u32, size: Size, a: R, b: R, imm: i16) -> u32 {
    opcode
        | (a as u32) << 6
        | (b as u32) << 11
        | size.code() << 16
        | ((imm as u32) & 0x1FFF) << 19
}

const fn indexed(store: u32, size: Size, a: R, b: R, c: R, shift: u8) -> u32 {
    let f = size.code() | store << 3 | (shift as u32) << 4;
    r3(op::INDEXED, f, a, b, c)
}

/// Encodes an instruction. Out-of-range fields are a caller bug, and `decode`
/// never produces them.
pub const fn encode(inst: Inst) -> u32 {
    match inst {
        Inst::Alu { op, a, b, c } => r3(op::ALU, op.code(), a, b, c),
        Inst::Sel { a, b, c, d } => r3(op::SEL, d as u32, a, b, c),
        Inst::Bitfield { op, a, b, pos, width } => {
            op::BITFIELD
                | (a as u32) << 6
                | (b as u32) << 11
                | (pos as u32) << 16
                | (width as u32) << 22
                | op.code() << 28
        }
        Inst::Movz { a, imm, hw } => op::MOV | (a as u32) << 6 | (hw as u32) << 14 | (imm as u32) << 16,
        Inst::Movk { a, imm, hw } => {
            op::MOV | (a as u32) << 6 | 1 << 11 | (hw as u32) << 14 | (imm as u32) << 16
        }
        Inst::Adr { a, imm } => r1i(op::ADR, a, imm),
        Inst::Clear { bank, mask } => op::CLEAR | (bank as u32) << 6 | (mask as u32) << 16,
        Inst::Cap { op, a, b, c } => r3(op::CAP, op.code(), a, b, c),
        Inst::Cget { a, b, field } => r3(op::CAP, 2, a, b, field.code() as R),
        Inst::AluImm { op, a, b, imm } => r2i(op.code(), a, b, imm),
        Inst::Load { size, a, b, imm } => mem(op::LOAD, size, a, b, imm),
        Inst::Store { size, a, b, imm } => mem(op::STORE, size, a, b, imm),
        Inst::LoadIndexed { size, a, b, c, shift } => indexed(0, size, a, b, c, shift),
        Inst::StoreIndexed { size, a, b, c, shift } => indexed(1, size, a, b, c, shift),
        Inst::Pair { op, a, b, c, imm } => r3(op.code(), (imm as u32) & 0x7FF, a, b, c),
        Inst::Atomic { op, size, order, a, b, c } => {
            r3(op::ATOMIC, op.code() | size.code() << 4 | order.code() << 6, a, b, c)
        }
        Inst::Fence { order } => r3(op::ATOMIC, ATOMIC_FENCE | order.code() << 6, 0, 0, 0),
        Inst::Branch { cond, a, b, imm } => r2i(cond.code(), a, b, imm),
        Inst::J { imm } => op::J | ((imm as u32) & 0x3FF_FFFF) << 6,
        Inst::Call { a, imm } => r1i(op::CALL, a, imm),
        Inst::JReg { b } => r3(op::INDIRECT, 0, 0, b, 0),
        Inst::CallReg { a, b } => r3(op::INDIRECT, 1, a, b, 0),
        Inst::Ret { b } => r3(op::INDIRECT, 2, 0, b, 0),
        Inst::Invoke { b, c } => r3(op::INDIRECT, 3, 0, b, c),
        Inst::Sysr { a, n } => r3(op::SYSTEM, 0, a, 0, n.code() as R),
        Inst::Sysw { n, b } => r3(op::SYSTEM, 1, 0, b, n.code() as R),
        Inst::Tret => r3(op::SYSTEM, 2, 0, 0, 0),
        Inst::Wait => r3(op::SYSTEM, 3, 0, 0, 0),
        Inst::Trap => r3(op::SYSTEM, 4, 0, 0, 0),
        Inst::Icsync { b, c } => r3(op::SYSTEM, 5, 0, b, c),
        Inst::Tlbi { b, c } => r3(op::SYSTEM, 6, 0, b, c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACTIVE_OPCODES: [u32; 32] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x10,
        0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F,
        0x20, 0x21,
    ];

    fn xorshift(state: &mut u64) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 16) as u32
    }

    /// Words biased toward valid encodings: many fields of a random word are
    /// must-be-zero, so a uniform word would rarely decode for some opcodes.
    fn biased_word(state: &mut u64) -> u32 {
        let word = xorshift(state);
        let opcode = ACTIVE_OPCODES[(xorshift(state) as usize) % ACTIVE_OPCODES.len()];
        let word = (word & !0x3F) | opcode;
        match xorshift(state) % 4 {
            0 => word,
            1 => word & 0x001F_FFFF,
            2 => word & 0x07FF_FFFF,
            _ => word & (0x001F_FFFF | 0xF << 21),
        }
    }

    #[test]
    fn every_decoded_word_reencodes_to_itself() {
        let mut state = 0x9E37_79B9_7F4A_7C15;
        let mut decoded = 0u64;
        let mut seen = [false; 64];
        for i in 0..20_000_000u64 {
            let word = if i % 2 == 0 { xorshift(&mut state) } else { biased_word(&mut state) };
            if let Some(inst) = decode(word) {
                assert_eq!(encode(inst), word, "{word:#010x} decoded to {inst:?}");
                seen[(word & 0x3F) as usize] = true;
                decoded += 1;
            }
        }
        assert!(decoded > 1_000_000, "only {decoded} words decoded");
        for opcode in ACTIVE_OPCODES {
            assert!(seen[opcode as usize], "opcode {opcode:#x} never decoded");
        }
    }

    #[test]
    fn inactive_opcodes_never_decode() {
        let mut state = 0x1234_5678_9ABC_DEF1;
        for opcode in (0u32..64).filter(|o| !ACTIVE_OPCODES.contains(o)) {
            assert_eq!(decode(opcode), None, "bare opcode {opcode:#x}");
            for _ in 0..10_000 {
                let word = (xorshift(&mut state) & !0x3F) | opcode;
                assert_eq!(decode(word), None, "{word:#010x}");
            }
        }
    }

    #[test]
    fn zero_and_all_ones_are_illegal() {
        assert_eq!(decode(0), None);
        assert_eq!(decode(u32::MAX), None);
    }

    #[test]
    fn immediates_sign_extend_from_bit_31() {
        let add = encode(Inst::AluImm { op: ImmOp::Add, a: 1, b: 2, imm: -1 });
        assert_eq!(add >> 31, 1);
        assert_eq!(decode(add), Some(Inst::AluImm { op: ImmOp::Add, a: 1, b: 2, imm: -1 }));

        let load = encode(Inst::Load { size: Size::D, a: 1, b: 2, imm: -2 });
        assert_eq!(decode(load), Some(Inst::Load { size: Size::D, a: 1, b: 2, imm: -2 }));

        let jump = encode(Inst::J { imm: -3 });
        assert_eq!(decode(jump), Some(Inst::J { imm: -3 }));

        let call = encode(Inst::Call { a: 1, imm: -4 });
        assert_eq!(decode(call), Some(Inst::Call { a: 1, imm: -4 }));
    }

    #[test]
    fn illegal_combinations_are_rejected() {
        // A pair load naming the same destination twice.
        assert_eq!(decode(r3(0x13, 0, 5, 1, 5)), None);
        assert!(decode(r3(0x13, 0, 0, 1, 0)).is_some());
        // Store with the signed-word size.
        assert_eq!(decode(mem(op::STORE, Size::Ws, 1, 2, 0)), None);
        // Bitfield running past bit 63.
        assert_eq!(decode(op::BITFIELD | 60 << 16 | 8 << 22 | 3 << 28), None);
        // Immediate shifts must have a zero width field.
        assert_eq!(decode(op::BITFIELD | 1 << 22), None);
        // Min at capability size.
        assert_eq!(decode(r3(op::ATOMIC, 8 | 2 << 4, 1, 2, 3)), None);
        // Atomic size 3.
        assert_eq!(decode(r3(op::ATOMIC, 3 << 4, 1, 2, 3)), None);
        // Unknown cget field and system register.
        assert_eq!(decode(r3(op::CAP, 2, 1, 2, 6)), None);
        assert_eq!(decode(r3(op::SYSTEM, 0, 1, 0, 12)), None);
    }
}
