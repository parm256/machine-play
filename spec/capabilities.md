# Capabilities

This defines how a capability is stored. The instructions that use them are in the [ISA](isa.md), and the reasons are in [DECISIONS.md](../DECISIONS.md).

## Layout

A capability is 128 bits plus a hidden tag, stored little-endian and 16-byte aligned.

| Bits | Field |
|---|---|
| 63–0 | Address |
| 127–116 | Permissions (12) |
| 115–100 | `otype` (16) |
| 99–94 | `E`, the bounds exponent (6) |
| 93–80 | `B`, the base mantissa (14) |
| 79–66 | `T`, the top mantissa (14) |
| 65–64 | Reserved (2) |

## Permissions

| Bit | Name | Grants |
|---|---|---|
| 0 | `R` | Load |
| 1 | `W` | Store |
| 2 | `X` | Execute |
| 3 | `LC` | Load capabilities with their tags |
| 4 | `SC` | Store tagged capabilities |
| 5 | `LM` | Loaded capabilities keep `W` and `LM` |
| 6 | `G` | Can be stored through a capability without `SL` |
| 7 | `SL` | Store capabilities that lack `G` |
| 8 | `Seal` | Seal |
| 9 | `Unseal` | Unseal |
| 10 | `Sys` | Privileged instructions, when on PCC |
| 11 | | Reserved |

## Seal types

| `otype` | Meaning |
|---|---|
| 0 | Unsealed |
| 1 | Function: accepted by `j b` and `call a, b` |
| 2 | Return: accepted only by `ret` |
| 3 and up | Available to software, and the only values `invoke` accepts |

`seal` and `unseal` take the `otype` from the authority's address, which must be nonzero and below 65536. Authority over 1 or 2 can create those seal types directly.

## Bounds

Bounds are `[base, top)`, where `top` can be 2^64. They are stored like a floating-point number: `E` is the scale, and `B` and `T` are the 14 bits of `base` and `top` starting at bit `E`.

### Encoding

`E` is the smallest value for which `length >> E` is below 2^13, and it's never above 52. The bounds are representable only if `base` and `top` are both multiples of 2^`E`. Otherwise `bound` clears the tag.

So lengths below 8 KiB are always exact. For larger ones, an allocator rounds the length up and aligns the base to 2^`E`, and it can do that in software from this rule.

### Decoding

The upper bits of `base` and `top` come from the address, using wider-than-64-bit arithmetic:

```
amid = (address >> E) & 0x3FFF
R    = (B - 0x1000) & 0x3FFF
ahi  = amid < R
bhi  = B < R
thi  = T < R
high = address >> (E + 14)
base = ((high + bhi - ahi) << (E + 14)) + (B << E)
top  = ((high + thi - ahi) << (E + 14)) + (T << E)
```

An `E` above 52 decodes as empty bounds at 0.

### Representability

An address is representable if decoding with it gives the same `base` and `top` as the capability's current address. Every address within the bounds is representable, and so is a margin of about a quarter of the mantissa range on each side.

An unrepresentable result loses its tag. It must, because the decoded bounds would otherwise shift.

## Root

The machine resets with a root capability in PCC: every permission except the reserved bit, `otype` 0, `E` = 52, `B` = 0, and `T` = 0x1000, which covers `[0, 2^64)`.
