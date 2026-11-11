//! A tiny assembler for tests and examples, with labels and fixups over `Inst`.
//! The real assembler is `tools/asm`.
#![allow(dead_code)]

use arch::{encode, AluOp, BranchCond, CapOp, CgetField, ImmOp, Inst, Size, SysReg, R};
use std::collections::HashMap;

#[derive(Clone, Copy)]
enum Fix {
    J,
    Call(R),
    Adr(R),
    Branch(BranchCond, R, R),
}

#[derive(Default)]
pub struct Asm {
    words: Vec<u32>,
    labels: HashMap<String, usize>,
    fixups: Vec<(usize, String, Fix)>,
}

impl Asm {
    pub fn new() -> Asm {
        Asm::default()
    }

    pub fn i(&mut self, inst: Inst) -> &mut Asm {
        self.words.push(encode(inst));
        self
    }

    pub fn word(&mut self, word: u32) -> &mut Asm {
        self.words.push(word);
        self
    }

    /// Emits bytes as data, padded to a word boundary.
    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Asm {
        for chunk in bytes.chunks(4) {
            let mut word = [0; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            self.words.push(u32::from_le_bytes(word));
        }
        self
    }

    pub fn label(&mut self, name: &str) -> &mut Asm {
        let previous = self.labels.insert(name.to_string(), self.words.len());
        assert!(previous.is_none(), "duplicate label {name}");
        self
    }

    fn fixup(&mut self, name: &str, fix: Fix) -> &mut Asm {
        self.fixups.push((self.words.len(), name.to_string(), fix));
        self.words.push(0);
        self
    }

    pub fn j(&mut self, name: &str) -> &mut Asm {
        self.fixup(name, Fix::J)
    }

    pub fn call(&mut self, a: R, name: &str) -> &mut Asm {
        self.fixup(name, Fix::Call(a))
    }

    pub fn adr(&mut self, a: R, name: &str) -> &mut Asm {
        self.fixup(name, Fix::Adr(a))
    }

    pub fn branch(&mut self, cond: BranchCond, a: R, b: R, name: &str) -> &mut Asm {
        self.fixup(name, Fix::Branch(cond, a, b))
    }

    pub fn alu(&mut self, op: AluOp, a: R, b: R, c: R) -> &mut Asm {
        self.i(Inst::Alu { op, a, b, c })
    }

    pub fn add(&mut self, a: R, b: R, imm: i16) -> &mut Asm {
        self.i(Inst::AluImm { op: ImmOp::Add, a, b, imm })
    }

    /// Loads a 64-bit constant, using as few `movk`s as it can.
    pub fn movi(&mut self, a: R, value: u64) -> &mut Asm {
        self.i(Inst::Movz { a, imm: value as u16, hw: 0 });
        for hw in 1..4u8 {
            let imm = (value >> (16 * hw as u32)) as u16;
            if imm != 0 {
                self.i(Inst::Movk { a, imm, hw });
            }
        }
        self
    }

    pub fn load(&mut self, size: Size, a: R, b: R, imm: i16) -> &mut Asm {
        self.i(Inst::Load { size, a, b, imm })
    }

    pub fn store(&mut self, size: Size, a: R, b: R, imm: i16) -> &mut Asm {
        self.i(Inst::Store { size, a, b, imm })
    }

    pub fn cap(&mut self, op: CapOp, a: R, b: R, c: R) -> &mut Asm {
        self.i(Inst::Cap { op, a, b, c })
    }

    pub fn cget(&mut self, a: R, b: R, field: CgetField) -> &mut Asm {
        self.i(Inst::Cget { a, b, field })
    }

    pub fn sysr(&mut self, a: R, n: SysReg) -> &mut Asm {
        self.i(Inst::Sysr { a, n })
    }

    pub fn sysw(&mut self, n: SysReg, b: R) -> &mut Asm {
        self.i(Inst::Sysw { n, b })
    }

    /// Resolves labels and returns the little-endian image.
    pub fn finish(mut self) -> Vec<u8> {
        for (at, name, fix) in std::mem::take(&mut self.fixups) {
            let target = *self.labels.get(&name).unwrap_or_else(|| panic!("no label {name}"));
            let offset = target as i64 - at as i64;
            let fits = |bits: u32| offset >= -(1 << (bits - 1)) && offset < 1 << (bits - 1);
            let inst = match fix {
                Fix::J => {
                    assert!(fits(26), "{name} out of range");
                    Inst::J { imm: offset as i32 }
                }
                Fix::Call(a) => {
                    assert!(fits(21), "{name} out of range");
                    Inst::Call { a, imm: offset as i32 }
                }
                Fix::Adr(a) => {
                    assert!(fits(21), "{name} out of range");
                    Inst::Adr { a, imm: offset as i32 }
                }
                Fix::Branch(cond, a, b) => {
                    assert!(fits(16), "{name} out of range");
                    Inst::Branch { cond, a, b, imm: offset as i16 }
                }
            };
            self.words[at] = encode(inst);
        }
        self.words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }
}
