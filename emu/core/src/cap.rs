//! Capability values. The memory layout and bounds format are in
//! `spec/capabilities.md`.

pub mod perm {
    pub const R: u64 = 1 << 0;
    pub const W: u64 = 1 << 1;
    pub const X: u64 = 1 << 2;
    pub const LC: u64 = 1 << 3;
    pub const SC: u64 = 1 << 4;
    pub const LM: u64 = 1 << 5;
    pub const G: u64 = 1 << 6;
    pub const SL: u64 = 1 << 7;
    pub const SEAL: u64 = 1 << 8;
    pub const UNSEAL: u64 = 1 << 9;
    pub const SYS: u64 = 1 << 10;
    /// Every defined permission. Bit 11 is reserved.
    pub const ALL: u64 = (1 << 11) - 1;
}

pub mod otype {
    pub const UNSEALED: u64 = 0;
    pub const FUNCTION: u64 = 1;
    pub const RETURN: u64 = 2;
    /// First value `invoke` accepts.
    pub const FIRST_INVOKE: u64 = 3;
    /// One past the largest value `seal` can apply.
    pub const LIMIT: u64 = 1 << 16;
}

const PERMS_SHIFT: u32 = 52;
const OTYPE_SHIFT: u32 = 36;
const OTYPE_MASK: u64 = 0xFFFF << OTYPE_SHIFT;
const E_SHIFT: u32 = 30;
const B_SHIFT: u32 = 16;
const T_SHIFT: u32 = 2;
const MANTISSA_BITS: u32 = 14;
const MANTISSA_MASK: u64 = (1 << MANTISSA_BITS) - 1;
const MAX_E: u32 = 52;
/// `len >> E` must stay below this, which leaves a quarter of the mantissa
/// range as margin on each side of the bounds.
const LENGTH_LIMIT: u128 = 1 << (MANTISSA_BITS - 1);
const LOWER_MARGIN: u64 = 1 << (MANTISSA_BITS - 2);
const ADDRESS_SPACE: u128 = 1 << 64;

/// A 129-bit value: an address, 64 bits of metadata, and a tag. Both registers
/// and memory hold these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cap {
    pub addr: u64,
    pub meta: u64,
    pub tag: bool,
}

/// The arithmetic operations that carry capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carry {
    Add,
    Sub,
    And,
    Or,
    Xor,
}

impl Carry {
    fn apply(self, x: u64, y: u64) -> u64 {
        match self {
            Carry::Add => x.wrapping_add(y),
            Carry::Sub => x.wrapping_sub(y),
            Carry::And => x & y,
            Carry::Or => x | y,
            Carry::Xor => x ^ y,
        }
    }
}

fn encode_bounds(base: u128, top: u128) -> Option<u64> {
    let len = top.checked_sub(base)?;
    if top > ADDRESS_SPACE {
        return None;
    }
    let mut e = 0;
    while (len >> e) >= LENGTH_LIMIT {
        e += 1;
    }
    if e > MAX_E {
        return None;
    }
    let unit = (1u128 << e) - 1;
    if base & unit != 0 || top & unit != 0 {
        return None;
    }
    let b = ((base >> e) as u64) & MANTISSA_MASK;
    let t = ((top >> e) as u64) & MANTISSA_MASK;
    Some((e as u64) << E_SHIFT | b << B_SHIFT | t << T_SHIFT)
}

/// Decodes `[base, top)` from metadata at an address. Results outside the
/// address space don't compare equal to any valid bounds, which is how an
/// address past the representable region is detected.
fn decode_bounds(meta: u64, addr: u64) -> (i128, i128) {
    let e = ((meta >> E_SHIFT) & 0x3F) as u32;
    if e > MAX_E {
        return (0, 0);
    }
    let b = (meta >> B_SHIFT) & MANTISSA_MASK;
    let t = (meta >> T_SHIFT) & MANTISSA_MASK;
    let a = addr as i128;
    let a_mid = ((a >> e) as u64) & MANTISSA_MASK;
    let lower = b.wrapping_sub(LOWER_MARGIN) & MANTISSA_MASK;
    let a_hi = (a_mid < lower) as i128;
    let b_hi = (b < lower) as i128;
    let t_hi = (t < lower) as i128;
    let high = a >> (e + MANTISSA_BITS);
    let base = ((high + b_hi - a_hi) << (e + MANTISSA_BITS)) + ((b as i128) << e);
    let top = ((high + t_hi - a_hi) << (e + MANTISSA_BITS)) + ((t as i128) << e);
    (base, top)
}

impl Cap {
    pub const NULL: Cap = Cap { addr: 0, meta: 0, tag: false };

    /// An integer: no tag and zero metadata.
    pub const fn int(addr: u64) -> Cap {
        Cap { addr, meta: 0, tag: false }
    }

    /// The capability the machine resets with, covering all of memory.
    pub fn root(addr: u64) -> Cap {
        let bounds = encode_bounds(0, ADDRESS_SPACE).expect("the full address space is representable");
        Cap { addr, meta: perm::ALL << PERMS_SHIFT | bounds, tag: true }
    }

    pub const fn perms(self) -> u64 {
        self.meta >> PERMS_SHIFT
    }

    pub const fn otype(self) -> u64 {
        (self.meta & OTYPE_MASK) >> OTYPE_SHIFT
    }

    pub const fn is_sealed(self) -> bool {
        self.otype() != otype::UNSEALED
    }

    pub const fn has(self, permissions: u64) -> bool {
        self.perms() & permissions == permissions
    }

    /// `[base, top)`. `top` can be 2^64, so these are wider than an address.
    pub fn bounds(self) -> (u128, u128) {
        let (base, top) = decode_bounds(self.meta, self.addr);
        (base.max(0) as u128, top.max(0) as u128)
    }

    /// True when `[addr, addr + size)` is inside the bounds.
    pub fn covers(self, addr: u64, size: u64) -> bool {
        let (base, top) = self.bounds();
        (addr as u128) >= base && (addr as u128) + (size as u128) <= top
    }

    fn with_otype(self, otype: u64) -> Cap {
        Cap { meta: (self.meta & !OTYPE_MASK) | otype << OTYPE_SHIFT, ..self }
    }

    fn with_perms(self, perms: u64) -> Cap {
        Cap { meta: (self.meta & !(0xFFF << PERMS_SHIFT)) | perms << PERMS_SHIFT, ..self }
    }

    /// Removes permissions, keeping everything else. Internal: callers have
    /// already checked the sealing rules.
    pub(crate) fn without_perms(self, removed: u64) -> Cap {
        self.with_perms(self.perms() & !removed)
    }

    /// Moves the address. The result loses its tag if the address can't be
    /// represented, or if the capability is sealed and the address changes.
    pub fn with_addr(self, addr: u64) -> Cap {
        if !self.tag {
            return Cap::int(addr);
        }
        if addr == self.addr {
            return self;
        }
        if self.is_sealed() || decode_bounds(self.meta, addr) != decode_bounds(self.meta, self.addr) {
            return Cap::int(addr);
        }
        Cap { addr, ..self }
    }

    /// `bound a, b, c`.
    pub fn bound(self, len: u64) -> Cap {
        let fail = Cap::int(self.addr);
        if !self.tag || self.is_sealed() {
            return fail;
        }
        let new_base = self.addr as u128;
        let new_top = new_base + len as u128;
        let (base, top) = self.bounds();
        if new_base < base || new_top > top {
            return fail;
        }
        match encode_bounds(new_base, new_top) {
            Some(bounds) => {
                const BOUNDS_MASK: u64 = (1 << OTYPE_SHIFT) - 1;
                Cap { meta: (self.meta & !BOUNDS_MASK) | bounds, ..self }
            }
            None => fail,
        }
    }

    /// `perm a, b, c`.
    pub fn and_perms(self, mask: u64) -> Cap {
        if !self.tag || self.is_sealed() {
            return Cap::int(self.addr);
        }
        self.with_perms(self.perms() & mask & 0xFFF)
    }

    /// Checks `authority` for sealing with `need`, returning the `otype` it
    /// grants.
    fn seal_authority(authority: Cap, need: u64) -> Option<u64> {
        let otype = authority.addr;
        let usable = authority.tag
            && !authority.is_sealed()
            && authority.has(need)
            && authority.covers(otype, 1)
            && otype != otype::UNSEALED
            && otype < otype::LIMIT;
        usable.then_some(otype)
    }

    /// `seal a, b, c`.
    pub fn seal(self, authority: Cap) -> Cap {
        match Self::seal_authority(authority, perm::SEAL) {
            Some(otype) if self.tag && !self.is_sealed() => self.with_otype(otype),
            _ => Cap::int(self.addr),
        }
    }

    /// `unseal a, b, c`.
    pub fn unseal(self, authority: Cap) -> Cap {
        match Self::seal_authority(authority, perm::UNSEAL) {
            Some(otype) if self.tag && self.otype() == otype => {
                let unsealed = self.with_otype(otype::UNSEALED);
                if authority.has(perm::G) {
                    unsealed
                } else {
                    unsealed.without_perms(perm::G)
                }
            }
            _ => Cap::int(self.addr),
        }
    }

    /// Seals with a reserved `otype`, as `call` does for its link.
    pub(crate) fn seal_reserved(self, otype: u64) -> Cap {
        if self.tag {
            self.with_otype(otype)
        } else {
            self
        }
    }

    /// Removes a seal after the caller has checked the `otype`.
    pub(crate) fn unseal_checked(self) -> Cap {
        self.with_otype(otype::UNSEALED)
    }

    /// The carry rule for `add`, `sub`, `and`, `or`, `xor`.
    pub fn carry(op: Carry, b: Cap, c: Cap) -> Cap {
        let result = op.apply(b.addr, c.addr);
        let carrier = match (b.tag, c.tag) {
            (true, false) => Some(b),
            (false, true) if op != Carry::Sub => Some(c),
            _ => None,
        };
        match carrier {
            Some(cap) => cap.with_addr(result),
            None => Cap::int(result),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAM: u64 = 0x8000_0000;

    fn sealing_authority(otype: u64) -> Cap {
        Cap::root(otype)
    }

    #[test]
    fn root_covers_the_whole_address_space() {
        let root = Cap::root(RAM);
        assert_eq!(root.bounds(), (0, ADDRESS_SPACE));
        for addr in [0, 1, RAM, u64::MAX] {
            assert_eq!(root.with_addr(addr).bounds(), (0, ADDRESS_SPACE));
            assert!(root.with_addr(addr).tag);
        }
        assert!(root.covers(u64::MAX, 1));
        assert!(!root.covers(u64::MAX, 2));
    }

    #[test]
    fn small_lengths_are_always_exact() {
        for len in [0u64, 1, 15, 16, 4097, 8191] {
            let cap = Cap::root(RAM + 3).bound(len);
            assert!(cap.tag, "length {len}");
            assert_eq!(cap.bounds(), ((RAM + 3) as u128, (RAM + 3 + len) as u128));
        }
    }

    #[test]
    fn large_lengths_need_alignment() {
        // 8192 needs E = 1, so the base and top must be even.
        assert!(Cap::root(RAM).bound(8192).tag);
        assert!(!Cap::root(RAM + 1).bound(8192).tag);
        assert!(!Cap::root(RAM).bound(8193).tag);
        assert!(Cap::root(RAM).bound(8194).tag);
    }

    #[test]
    fn bounds_round_trip_across_exponents() {
        for e in 0..=50u32 {
            for mantissa in [1u128, 4096, 8191] {
                let len = mantissa << e;
                let base: u128 = 0x4000_0000_0000_0000u128 >> 12 << 12 & !((1u128 << e) - 1);
                let meta = encode_bounds(base, base + len).expect("aligned bounds encode");
                let (b, t) = decode_bounds(meta, base as u64);
                assert_eq!((b as u128, t as u128), (base, base + len), "e {e}");
            }
        }
    }

    #[test]
    fn every_in_bounds_address_is_representable() {
        let cases = [(0u64, 16u64), (RAM, 8191), (RAM, 1 << 20), (1 << 40, 1 << 39), (u64::MAX - 15, 16)];
        for (base, len) in cases {
            let cap = Cap::root(base).bound(len);
            assert!(cap.tag, "{base:#x} + {len:#x}");
            let expected = cap.bounds();
            let step = (len / 977).max(1);
            let mut offset = 0;
            while offset <= len && base.checked_add(offset).is_some() {
                let moved = cap.with_addr(base.wrapping_add(offset));
                assert!(moved.tag, "offset {offset:#x} of {base:#x}");
                assert_eq!(moved.bounds(), expected);
                offset += step;
            }
        }
    }

    #[test]
    fn far_addresses_lose_the_tag_instead_of_shifting_bounds() {
        let cap = Cap::root(RAM).bound(16);
        for addr in [0, RAM - (1 << 20), RAM + (1 << 20), u64::MAX] {
            assert!(!cap.with_addr(addr).tag, "{addr:#x}");
        }
        // Wrapping below zero can't land back inside the bounds.
        let low = Cap::root(0).bound(16);
        assert!(!low.with_addr(u64::MAX - (1 << 20)).tag);
    }

    #[test]
    fn carry_follows_the_tagged_operand() {
        let cap = Cap::root(RAM).bound(4096);
        let moved = Cap::carry(Carry::Add, cap, Cap::int(8));
        assert_eq!((moved.addr, moved.tag), (RAM + 8, true));
        assert_eq!(Cap::carry(Carry::Add, Cap::int(8), cap), moved);
        let lowered = Cap::carry(Carry::Sub, moved, Cap::int(8));
        assert_eq!((lowered.addr, lowered.tag), (RAM, true));
        let flagged = Cap::carry(Carry::Or, cap, Cap::int(1));
        assert_eq!((flagged.addr, flagged.tag), (RAM + 1, true));
        let toggled = Cap::carry(Carry::Xor, flagged, Cap::int(1));
        assert_eq!((toggled.addr, toggled.tag), (RAM, true));
        let aligned = Cap::carry(Carry::And, flagged, Cap::int(!15));
        assert_eq!((aligned.addr, aligned.tag), (RAM, true));
    }

    #[test]
    fn two_tagged_operands_and_int_minus_cap_give_integers() {
        let p = Cap::root(RAM + 32);
        let q = Cap::root(RAM);
        assert_eq!(Cap::carry(Carry::Sub, p, q), Cap::int(32));
        assert!(!Cap::carry(Carry::Add, p, q).tag);
        assert!(!Cap::carry(Carry::Or, p, q).tag);
        let result = Cap::carry(Carry::Sub, Cap::int(5), p);
        assert!(!result.tag);
        assert_eq!(result.meta, 0);
    }

    #[test]
    fn sealed_capabilities_survive_moves_but_not_address_changes() {
        let sealed = Cap::root(RAM).bound(16).seal(sealing_authority(77));
        assert!(sealed.tag && sealed.is_sealed());
        assert_eq!(Cap::carry(Carry::Add, sealed, Cap::int(0)), sealed);
        assert_eq!(Cap::carry(Carry::Or, sealed, Cap::NULL), sealed);
        let moved = Cap::carry(Carry::Add, sealed, Cap::int(4));
        assert!(!moved.tag);
        assert_eq!(moved.meta, 0);
    }

    #[test]
    fn perm_only_shrinks() {
        let cap = Cap::root(RAM).and_perms(perm::R | perm::W);
        assert_eq!(cap.perms(), perm::R | perm::W);
        assert_eq!(cap.and_perms(perm::ALL).perms(), perm::R | perm::W);
        assert_eq!(cap.and_perms(perm::R).perms(), perm::R);
    }

    #[test]
    fn bound_cannot_grow() {
        let cap = Cap::root(RAM).bound(32);
        assert!(cap.bound(32).tag);
        assert!(!cap.bound(33).tag);
        assert!(!cap.with_addr(RAM + 16).bound(32).tag);
    }

    #[test]
    fn seal_and_unseal_need_matching_authority() {
        let cap = Cap::root(RAM).bound(16);
        let sealed = cap.seal(sealing_authority(77));
        assert_eq!(sealed.otype(), 77);
        assert_eq!(sealed.unseal(sealing_authority(77)), cap);
        assert!(!sealed.unseal(sealing_authority(78)).tag);

        // Authority needs the right permission, and otype 0 means unsealed.
        let no_unseal = sealing_authority(77).and_perms(perm::SEAL);
        assert!(!sealed.unseal(no_unseal).tag);
        assert!(cap.seal(no_unseal).tag);
        assert!(!cap.seal(sealing_authority(0)).tag);
        assert!(!cap.seal(sealing_authority(otype::LIMIT)).tag);
        // Sealing twice fails.
        assert!(!sealed.seal(sealing_authority(78)).tag);
    }

    #[test]
    fn unseal_keeps_global_only_if_the_authority_has_it() {
        let sealed = Cap::root(RAM).bound(16).seal(sealing_authority(77));
        let local_authority = sealing_authority(77).and_perms(perm::ALL & !perm::G);
        assert!(!sealed.unseal(local_authority).has(perm::G));
        assert!(sealed.unseal(sealing_authority(77)).has(perm::G));
    }
}
