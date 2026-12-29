//! Arbitrary-width compile-time bit vectors (`BitVal`) and two-domain
//! compile-time values (`ConstVal`).
//!
//! Hardware widths `<= 128` stay inline in `[u64; 2]` with zero heap
//! allocation; wider values (structs, arrays, wide strict-enum registers) spill
//! cleanly to `Vec<u64>`. All unused high bits above `width` are kept zero.

use std::cmp::Ordering;
use std::fmt;

use crate::ty::{Ty, bits_for, literal_fits};

/// Default instruction-step budget for compile-time constant evaluation.
/// Generous enough for lookup-table generation while still terminating
/// runaway loops cleanly; overridable from the CLI via `--const-steps <N>`.
pub const DEFAULT_MAX_CONST_STEPS: usize = 10_000_000;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum BitStorage {
    /// Little-endian 64-bit limbs for `width <= 128`.
    Inline([u64; 2]),
    /// Little-endian 64-bit limbs for `width > 128`, length `width.div_ceil(64)`.
    Heap(Vec<u64>),
}

/// A fixed-width unsigned bit pattern (`width >= 0`, high bits masked to 0).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct BitVal {
    width: u32,
    storage: BitStorage,
}

impl BitVal {
    fn limb_count(width: u32) -> usize {
        width.div_ceil(64) as usize
    }

    fn from_limbs(width: u32, mut limbs: Vec<u64>) -> Self {
        let need = Self::limb_count(width);
        limbs.resize(need, 0);
        let mut out = if width <= 128 {
            let lo = limbs.first().copied().unwrap_or(0);
            let hi = limbs.get(1).copied().unwrap_or(0);
            Self { width, storage: BitStorage::Inline([lo, hi]) }
        } else {
            Self { width, storage: BitStorage::Heap(limbs) }
        };
        out.mask_top();
        out
    }

    fn mask_top(&mut self) {
        if self.width == 0 {
            match &mut self.storage {
                BitStorage::Inline(w) => *w = [0, 0],
                BitStorage::Heap(w) => w.fill(0),
            }
            return;
        }
        let rem = self.width % 64;
        match &mut self.storage {
            BitStorage::Inline(w) => {
                if self.width <= 64 {
                    if rem != 0 {
                        w[0] &= (1u64 << rem) - 1;
                    }
                    w[1] = 0;
                } else if rem != 0 {
                    w[1] &= (1u64 << rem) - 1;
                }
            }
            BitStorage::Heap(w) => {
                if rem != 0
                    && let Some(last) = w.last_mut()
                {
                    *last &= (1u64 << rem) - 1;
                }
            }
        }
    }

    fn limbs(&self) -> &[u64] {
        match &self.storage {
            BitStorage::Inline(w) => {
                let n = Self::limb_count(self.width);
                &w[..n]
            }
            BitStorage::Heap(w) => w.as_slice(),
        }
    }

    fn limbs_mut(&mut self) -> &mut [u64] {
        let n = Self::limb_count(self.width);
        match &mut self.storage {
            BitStorage::Inline(w) => &mut w[..n],
            BitStorage::Heap(w) => w.as_mut_slice(),
        }
    }

    pub fn zero(width: u32) -> Self {
        if width <= 128 {
            Self { width, storage: BitStorage::Inline([0, 0]) }
        } else {
            Self { width, storage: BitStorage::Heap(vec![0; Self::limb_count(width)]) }
        }
    }

    pub fn ones(width: u32) -> Self {
        let mut out = if width <= 128 {
            Self { width, storage: BitStorage::Inline([u64::MAX, u64::MAX]) }
        } else {
            Self { width, storage: BitStorage::Heap(vec![u64::MAX; Self::limb_count(width)]) }
        };
        out.mask_top();
        out
    }

    pub fn from_bool(b: bool) -> Self {
        Self::from_u128(b as u128, 1)
    }

    pub fn from_u128(val: u128, width: u32) -> Self {
        let lo = val as u64;
        let hi = (val >> 64) as u64;
        let mut out = if width <= 128 {
            Self { width, storage: BitStorage::Inline([lo, hi]) }
        } else {
            let mut limbs = vec![0u64; Self::limb_count(width)];
            limbs[0] = lo;
            limbs[1] = hi;
            Self { width, storage: BitStorage::Heap(limbs) }
        };
        out.mask_top();
        out
    }

    pub fn from_i128(val: i128, width: u32) -> Self {
        let raw = val as u128;
        if width <= 128 || val >= 0 {
            Self::from_u128(raw, width)
        } else {
            let mut limbs = vec![u64::MAX; Self::limb_count(width)];
            limbs[0] = raw as u64;
            limbs[1] = (raw >> 64) as u64;
            let mut out = Self { width, storage: BitStorage::Heap(limbs) };
            out.mask_top();
            out
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn is_zero(&self) -> bool {
        self.limbs().iter().all(|&w| w == 0)
    }

    pub fn is_one(&self) -> bool {
        self.eq_u128(1)
    }

    pub fn eq_u128(&self, v: u128) -> bool {
        self.to_u128() == Some(v)
    }

    pub fn to_u128(&self) -> Option<u128> {
        let limbs = self.limbs();
        if limbs.len() > 2 && limbs[2..].iter().any(|&w| w != 0) {
            return None;
        }
        let lo = limbs.first().copied().unwrap_or(0) as u128;
        let hi = limbs.get(1).copied().unwrap_or(0) as u128;
        Some(lo | (hi << 64))
    }

    pub fn to_u128_lossy(&self) -> u128 {
        let limbs = self.limbs();
        let lo = limbs.first().copied().unwrap_or(0) as u128;
        let hi = limbs.get(1).copied().unwrap_or(0) as u128;
        lo | (hi << 64)
    }

    /// Reinterprets the bit pattern as a two's-complement `i128` if it fits.
    pub fn to_i128(&self) -> Option<i128> {
        if self.width == 0 {
            return Some(0);
        }
        if self.width <= 128 {
            let v = self.to_u128_lossy();
            let shift = 128 - self.width;
            return Some(((v << shift) as i128) >> shift);
        }
        let neg = self.sign_bit();
        let limbs = self.limbs();
        let top_fill = if neg { u64::MAX } else { 0 };
        let last_ix = limbs.len() - 1;
        for (ix, &w) in limbs[2..].iter().enumerate() {
            let abs_ix = ix + 2;
            if abs_ix == last_ix && !self.width.is_multiple_of(64) {
                let mask = (1u64 << (self.width % 64)) - 1;
                if w != (top_fill & mask) {
                    return None;
                }
            } else if w != top_fill {
                return None;
            }
        }
        let low = self.to_u128_lossy() as i128;
        if (low < 0) != neg {
            return None;
        }
        Some(low)
    }

    pub fn bit(&self, idx: u32) -> bool {
        if idx >= self.width {
            return false;
        }
        let limb = (idx / 64) as usize;
        let off = idx % 64;
        ((self.limbs()[limb] >> off) & 1) != 0
    }

    pub fn set_bit(&mut self, idx: u32, val: bool) {
        if idx >= self.width {
            return;
        }
        let limb = (idx / 64) as usize;
        let off = idx % 64;
        if val {
            self.limbs_mut()[limb] |= 1u64 << off;
        } else {
            self.limbs_mut()[limb] &= !(1u64 << off);
        }
    }

    pub fn sign_bit(&self) -> bool {
        self.width > 0 && self.bit(self.width - 1)
    }

    pub fn slice(&self, hi: u32, lo: u32) -> Self {
        debug_assert!(hi >= lo && hi < self.width);
        let out_w = hi - lo + 1;
        if self.width <= 128 {
            let v = self.to_u128_lossy();
            let shifted = if lo >= 128 { 0 } else { v >> lo };
            return Self::from_u128(shifted, out_w);
        }
        let mut out = Self::zero(out_w);
        let limb_shift = (lo / 64) as usize;
        let bit_shift = lo % 64;
        let src = self.limbs();
        let dst = out.limbs_mut();
        for (i, slot) in dst.iter_mut().enumerate() {
            let s0 = src.get(i + limb_shift).copied().unwrap_or(0);
            let val = if bit_shift == 0 {
                s0
            } else {
                let s1 = src.get(i + limb_shift + 1).copied().unwrap_or(0);
                (s0 >> bit_shift) | (s1 << (64 - bit_shift))
            };
            *slot = val;
        }
        out.mask_top();
        out
    }

    /// Returns a copy of `self` with bits `lo..=hi` replaced by `rhs`.
    pub fn splice(&self, hi: u32, lo: u32, rhs: &BitVal) -> Self {
        debug_assert!(hi >= lo && hi < self.width && rhs.width == hi - lo + 1);
        let mut out = self.clone();
        for i in 0..rhs.width {
            out.set_bit(lo + i, rhs.bit(i));
        }
        out
    }

    /// Concatenates parts MSB-first, matching Verilog `{a, b, c}`.
    pub fn concat(parts: &[BitVal]) -> Self {
        let total: u32 = parts.iter().map(|p| p.width).sum();
        if total <= 128 {
            let mut acc: u128 = 0;
            for p in parts {
                if p.width == 0 {
                    continue;
                }
                if p.width >= 128 {
                    acc = p.to_u128_lossy();
                } else {
                    acc = (acc << p.width) | p.to_u128_lossy();
                }
            }
            return Self::from_u128(acc, total);
        }
        let mut out = Self::zero(total);
        let mut pos = 0u32;
        for p in parts.iter().rev() {
            for i in 0..p.width {
                if p.bit(i) {
                    out.set_bit(pos + i, true);
                }
            }
            pos += p.width;
        }
        out
    }

    pub fn repeat(&self, times: u32) -> Self {
        let total = self.width.saturating_mul(times);
        if total == 0 || self.is_zero() {
            return Self::zero(total);
        }
        if total <= 128 {
            let v = self.to_u128_lossy();
            let mut acc: u128 = 0;
            for _ in 0..times {
                if self.width >= 128 {
                    acc = v;
                } else {
                    acc = (acc << self.width) | v;
                }
            }
            return Self::from_u128(acc, total);
        }
        let mut out = Self::zero(total);
        for t in 0..times {
            let base = t * self.width;
            for i in 0..self.width {
                if self.bit(i) {
                    out.set_bit(base + i, true);
                }
            }
        }
        out
    }

    pub fn zext(&self, to: u32) -> Self {
        debug_assert!(to >= self.width);
        if to <= 128 {
            return Self::from_u128(self.to_u128_lossy(), to);
        }
        let mut limbs = vec![0u64; Self::limb_count(to)];
        let src = self.limbs();
        limbs[..src.len()].copy_from_slice(src);
        Self::from_limbs(to, limbs)
    }

    pub fn sext(&self, to: u32) -> Self {
        debug_assert!(to >= self.width);
        if !self.sign_bit() {
            return self.zext(to);
        }
        let mut out = self.zext(to);
        for i in self.width..to {
            out.set_bit(i, true);
        }
        out
    }

    pub fn trunc(&self, to: u32) -> Self {
        debug_assert!(to <= self.width);
        if to == 0 {
            return Self::zero(0);
        }
        self.slice(to - 1, 0)
    }

    pub fn bit_not(&self) -> Self {
        let mut out = self.clone();
        for w in out.limbs_mut() {
            *w = !*w;
        }
        out.mask_top();
        out
    }

    pub fn and(&self, rhs: &Self) -> Self {
        debug_assert_eq!(self.width, rhs.width);
        let mut out = self.clone();
        for (a, &b) in out.limbs_mut().iter_mut().zip(rhs.limbs()) {
            *a &= b;
        }
        out
    }

    pub fn or(&self, rhs: &Self) -> Self {
        debug_assert_eq!(self.width, rhs.width);
        let mut out = self.clone();
        for (a, &b) in out.limbs_mut().iter_mut().zip(rhs.limbs()) {
            *a |= b;
        }
        out
    }

    pub fn xor(&self, rhs: &Self) -> Self {
        debug_assert_eq!(self.width, rhs.width);
        let mut out = self.clone();
        for (a, &b) in out.limbs_mut().iter_mut().zip(rhs.limbs()) {
            *a ^= b;
        }
        out
    }

    pub fn shl(&self, shift: u32) -> Self {
        if shift >= self.width {
            return Self::zero(self.width);
        }
        if self.width <= 128 {
            return Self::from_u128(self.to_u128_lossy() << shift, self.width);
        }
        let limb_shift = (shift / 64) as usize;
        let bit_shift = shift % 64;
        let src = self.limbs();
        let mut dst = vec![0u64; src.len()];
        for i in limb_shift..src.len() {
            let s0 = src[i - limb_shift];
            dst[i] = if bit_shift == 0 {
                s0
            } else {
                let prev = if i > limb_shift { src[i - limb_shift - 1] } else { 0 };
                (s0 << bit_shift) | (prev >> (64 - bit_shift))
            };
        }
        Self::from_limbs(self.width, dst)
    }

    pub fn shl_by(&self, rhs: &Self) -> Self {
        match rhs.to_u128().and_then(|v| u32::try_from(v).ok()) {
            Some(s) => self.shl(s),
            None => Self::zero(self.width),
        }
    }

    pub fn lshr(&self, shift: u32) -> Self {
        if shift >= self.width {
            return Self::zero(self.width);
        }
        if self.width <= 128 {
            return Self::from_u128(self.to_u128_lossy() >> shift, self.width);
        }
        let limb_shift = (shift / 64) as usize;
        let bit_shift = shift % 64;
        let src = self.limbs();
        let mut dst = vec![0u64; src.len()];
        for i in 0..(src.len() - limb_shift) {
            let s0 = src[i + limb_shift];
            dst[i] = if bit_shift == 0 {
                s0
            } else {
                let next = src.get(i + limb_shift + 1).copied().unwrap_or(0);
                (s0 >> bit_shift) | (next << (64 - bit_shift))
            };
        }
        Self::from_limbs(self.width, dst)
    }

    pub fn lshr_by(&self, rhs: &Self) -> Self {
        match rhs.to_u128().and_then(|v| u32::try_from(v).ok()) {
            Some(s) => self.lshr(s),
            None => Self::zero(self.width),
        }
    }

    pub fn ashr(&self, shift: u32) -> Self {
        if !self.sign_bit() {
            return self.lshr(shift);
        }
        if shift >= self.width {
            return Self::ones(self.width);
        }
        let mut out = self.lshr(shift);
        for i in (self.width - shift)..self.width {
            out.set_bit(i, true);
        }
        out
    }

    pub fn ashr_by(&self, rhs: &Self) -> Self {
        match rhs.to_u128().and_then(|v| u32::try_from(v).ok()) {
            Some(s) => self.ashr(s),
            None if self.sign_bit() => Self::ones(self.width),
            None => Self::zero(self.width),
        }
    }

    pub fn add(&self, rhs: &Self) -> Self {
        debug_assert_eq!(self.width, rhs.width);
        if self.width <= 128 {
            return Self::from_u128(
                self.to_u128_lossy().wrapping_add(rhs.to_u128_lossy()),
                self.width,
            );
        }
        let a = self.limbs();
        let b = rhs.limbs();
        let mut dst = vec![0u64; a.len()];
        let mut carry = 0u128;
        for i in 0..a.len() {
            let sum = (a[i] as u128) + (b[i] as u128) + carry;
            dst[i] = sum as u64;
            carry = sum >> 64;
        }
        Self::from_limbs(self.width, dst)
    }

    pub fn sub(&self, rhs: &Self) -> Self {
        debug_assert_eq!(self.width, rhs.width);
        if self.width <= 128 {
            return Self::from_u128(
                self.to_u128_lossy().wrapping_sub(rhs.to_u128_lossy()),
                self.width,
            );
        }
        let a = self.limbs();
        let b = rhs.limbs();
        let mut dst = vec![0u64; a.len()];
        let mut borrow = 0u128;
        for i in 0..a.len() {
            let lhs_v = a[i] as u128;
            let rhs_v = (b[i] as u128) + borrow;
            if lhs_v >= rhs_v {
                dst[i] = (lhs_v - rhs_v) as u64;
                borrow = 0;
            } else {
                dst[i] = ((1u128 << 64) + lhs_v - rhs_v) as u64;
                borrow = 1;
            }
        }
        Self::from_limbs(self.width, dst)
    }

    pub fn neg(&self) -> Self {
        Self::zero(self.width).sub(self)
    }

    /// Full-width product (`self.width + rhs.width` bits), matching DDL's `*`.
    pub fn mul_full(&self, rhs: &Self, lhs_signed: bool, rhs_signed: bool) -> Self {
        let out_w = self.width + rhs.width;
        let a = if lhs_signed { self.sext(out_w) } else { self.zext(out_w) };
        let b = if rhs_signed { rhs.sext(out_w) } else { rhs.zext(out_w) };
        if out_w <= 128 {
            return Self::from_u128(
                a.to_u128_lossy().wrapping_mul(b.to_u128_lossy()),
                out_w,
            );
        }
        let al = a.limbs();
        let bl = b.limbs();
        let n = al.len();
        let mut dst = vec![0u64; n];
        for i in 0..n {
            let mut carry = 0u128;
            for j in 0..(n - i) {
                let prod = (al[i] as u128) * (bl[j] as u128) + (dst[i + j] as u128) + carry;
                dst[i + j] = prod as u64;
                carry = prod >> 64;
            }
        }
        Self::from_limbs(out_w, dst)
    }

    pub fn ucmp(&self, rhs: &Self) -> Ordering {
        debug_assert_eq!(self.width, rhs.width);
        let a = self.limbs();
        let b = rhs.limbs();
        for i in (0..a.len()).rev() {
            match a[i].cmp(&b[i]) {
                Ordering::Equal => continue,
                ord => return ord,
            }
        }
        Ordering::Equal
    }

    pub fn scmp(&self, rhs: &Self) -> Ordering {
        debug_assert_eq!(self.width, rhs.width);
        match (self.sign_bit(), rhs.sign_bit()) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => self.ucmp(rhs),
        }
    }

    /// Unsigned division and remainder; `None` if `rhs == 0`.
    pub fn udiv_rem(&self, rhs: &Self) -> Option<(Self, Self)> {
        debug_assert_eq!(self.width, rhs.width);
        if rhs.is_zero() {
            return None;
        }
        if self.width <= 128 {
            let a = self.to_u128_lossy();
            let b = rhs.to_u128_lossy();
            return Some((
                Self::from_u128(a / b, self.width),
                Self::from_u128(a % b, self.width),
            ));
        }
        let mut q = Self::zero(self.width);
        let mut r = Self::zero(self.width);
        for i in (0..self.width).rev() {
            r = r.shl(1);
            if self.bit(i) {
                r.set_bit(0, true);
            }
            if r.ucmp(rhs) != Ordering::Less {
                r = r.sub(rhs);
                q.set_bit(i, true);
            }
        }
        Some((q, r))
    }

    /// Signed truncating-toward-zero division & remainder (Verilog semantics).
    /// `None` if `rhs == 0`. Wraps `MIN / -1` to `MIN` with remainder `0`.
    pub fn sdiv_rem(&self, rhs: &Self) -> Option<(Self, Self)> {
        debug_assert_eq!(self.width, rhs.width);
        if rhs.is_zero() {
            return None;
        }
        let neg_a = self.sign_bit();
        let neg_b = rhs.sign_bit();
        let abs_a = if neg_a { self.neg() } else { self.clone() };
        let abs_b = if neg_b { rhs.neg() } else { rhs.clone() };
        let (uq, ur) = abs_a.udiv_rem(&abs_b)?;
        let q = if neg_a != neg_b { uq.neg() } else { uq };
        let r = if neg_a { ur.neg() } else { ur };
        Some((q, r))
    }

    pub fn popcount(&self) -> u32 {
        self.limbs().iter().map(|w| w.count_ones()).sum()
    }

    pub fn first_one(&self) -> Option<u32> {
        for (ix, &w) in self.limbs().iter().enumerate() {
            if w != 0 {
                return Some((ix as u32) * 64 + w.trailing_zeros());
            }
        }
        None
    }

    pub fn last_one(&self) -> Option<u32> {
        for (ix, &w) in self.limbs().iter().enumerate().rev() {
            if w != 0 {
                return Some((ix as u32) * 64 + (63 - w.leading_zeros()));
            }
        }
        None
    }

    /// Formats this constant as a Verilog-2005 sized literal for `ty`.
    pub fn render_verilog(&self, ty: &Ty) -> String {
        let w = ty.bit_width();
        if w == 1 {
            return format!("1'b{}", u8::from(self.bit(0)));
        }
        let val = if self.width == w {
            self.clone()
        } else if self.width < w {
            self.zext(w)
        } else {
            self.trunc(w)
        };
        if let Some(small) = val.to_u128() {
            if small < 10 {
                return format!("{}'d{}", w, small);
            }
            return format!("{}'h{:X}", w, small);
        }
        // Arbitrary-width hex, stripping leading zero limbs.
        let limbs = val.limbs();
        let top = limbs.iter().rposition(|&x| x != 0).unwrap_or(0);
        let mut hex = format!("{:X}", limbs[top]);
        for &limb in limbs[..top].iter().rev() {
            hex.push_str(&format!("{:016X}", limb));
        }
        format!("{}'h{}", w, hex)
    }
}

impl fmt::Display for BitVal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(v) = self.to_u128() {
            write!(f, "{}", v)
        } else {
            let limbs = self.limbs();
            let top = limbs.iter().rposition(|&x| x != 0).unwrap_or(0);
            write!(f, "0x{:X}", limbs[top])?;
            for &limb in limbs[..top].iter().rev() {
                write!(f, "{:016X}", limb)?;
            }
            Ok(())
        }
    }
}

/// Two-domain compile-time constant value used by `SemaDb`, `typeck`, and
/// `const_eval`.
///
/// - `UnsizedInt` lives in the mathematical integer domain (widths, array
///   lengths, loop bounds, unsized literals) where overflow is an error.
/// - `Typed` lives in the hardware bit-vector domain with an exact concrete
///   `Ty` (`uN`, `iN`, `Enum`, `Struct`, `Array`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ConstVal {
    UnsizedInt { neg: bool, mag: u128 },
    Typed { ty: Ty, bits: BitVal },
}

impl ConstVal {
    pub fn unsized_uint(v: u128) -> Self {
        Self::UnsizedInt { neg: false, mag: v }
    }

    pub fn typed(ty: Ty, bits: BitVal) -> Self {
        debug_assert_eq!(ty.bit_width(), bits.width());
        Self::Typed { ty, bits }
    }

    pub fn bool(b: bool) -> Self {
        Self::Typed { ty: Ty::BOOL, bits: BitVal::from_bool(b) }
    }

    /// Extracts a non-negative `u128` integer (valid for widths, array lengths,
    /// loop bounds, and generic const arguments).
    pub fn to_nonneg_u128(&self) -> Result<u128, &'static str> {
        match self {
            ConstVal::UnsizedInt { neg: true, mag } if *mag != 0 => {
                Err("cannot be negative")
            }
            ConstVal::UnsizedInt { mag, .. } => Ok(*mag),
            ConstVal::Typed { ty, bits } => match ty {
                Ty::UInt(_) => bits
                    .to_u128()
                    .ok_or("constant integer exceeds 128 bits"),
                Ty::SInt(_) => {
                    if bits.sign_bit() {
                        Err("cannot be negative")
                    } else {
                        bits.to_u128()
                            .ok_or("constant integer exceeds 128 bits")
                    }
                }
                _ => Err("must be an integer constant"),
            },
        }
    }

    /// Coerces an `UnsizedInt` to a target integer `Ty`, or returns `Err` if
    /// the value does not fit or the target is not an integer.
    pub fn coerce_unsized_to(&self, want: &Ty) -> Option<BitVal> {
        let ConstVal::UnsizedInt { neg, mag } = *self else {
            return None;
        };
        let w = want.bit_width();
        if !neg {
            if !literal_fits(mag, want) {
                return None;
            }
            Some(BitVal::from_u128(mag, w))
        } else {
            if !want.is_signed() {
                return None;
            }
            let max_neg: u128 = if w >= 128 {
                1u128 << 127
            } else {
                1u128 << (w - 1)
            };
            if mag > max_neg {
                return None;
            }
            let raw = 0u128.wrapping_sub(mag);
            if w <= 128 {
                Some(BitVal::from_u128(raw, w))
            } else {
                // Sign-extend from 128-bit negative two's complement to `w`.
                Some(BitVal::from_u128(raw, 128).sext(w))
            }
        }
    }

    /// Converts an `UnsizedInt` into its provisional minimal hardware `Ty` and
    /// `BitVal` (matching `ir.rs`'s literal lowering).
    pub fn provisional_typed(&self) -> Result<(Ty, BitVal), &'static str> {
        match self {
            ConstVal::Typed { ty, bits } => Ok((ty.clone(), bits.clone())),
            ConstVal::UnsizedInt { neg: false, mag } => {
                let w = bits_for(*mag);
                Ok((Ty::UInt(w), BitVal::from_u128(*mag, w)))
            }
            ConstVal::UnsizedInt { neg: true, mag } => {
                if *mag > (1u128 << 127) {
                    return Err("negative constant overflows 128 bits");
                }
                let w = if *mag == (1u128 << 127) {
                    128
                } else {
                    bits_for(*mag - 1) + 1
                };
                let raw = 0u128.wrapping_sub(*mag);
                Ok((Ty::SInt(w), BitVal::from_u128(raw, w)))
            }
        }
    }

    /// Negates an `UnsizedInt` in the mathematical domain.
    pub fn unsized_neg(neg: bool, mag: u128) -> Self {
        if mag == 0 {
            Self::UnsizedInt { neg: false, mag: 0 }
        } else {
            Self::UnsizedInt { neg: !neg, mag }
        }
    }

    pub fn unsized_add(a: (bool, u128), b: (bool, u128)) -> Result<Self, &'static str> {
        if a.0 == b.0 {
            let mag = a.1.checked_add(b.1).ok_or("constant expression overflows 128 bits")?;
            Ok(Self::UnsizedInt { neg: a.0 && mag != 0, mag })
        } else if a.1 >= b.1 {
            let mag = a.1 - b.1;
            Ok(Self::UnsizedInt { neg: a.0 && mag != 0, mag })
        } else {
            let mag = b.1 - a.1;
            Ok(Self::UnsizedInt { neg: b.0 && mag != 0, mag })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_and_wide_render_verilog() {
        assert_eq!(BitVal::from_u128(1, 1).render_verilog(&Ty::UInt(1)), "1'b1");
        assert_eq!(BitVal::from_u128(0, 1).render_verilog(&Ty::UInt(1)), "1'b0");
        assert_eq!(BitVal::from_u128(5, 32).render_verilog(&Ty::UInt(32)), "32'd5");
        assert_eq!(BitVal::from_u128(255, 32).render_verilog(&Ty::UInt(32)), "32'hFF");
        assert_eq!(BitVal::from_u128(u128::MAX, 8).render_verilog(&Ty::UInt(8)), "8'hFF");
        assert_eq!(BitVal::zero(256).render_verilog(&Ty::UInt(256)), "256'd0");

        let wide = BitVal::concat(&[
            BitVal::from_u128(1, 64),
            BitVal::from_u128(2, 64),
            BitVal::from_u128(3, 64),
        ]);
        assert_eq!(wide.width(), 192);
        assert_eq!(
            wide.render_verilog(&Ty::UInt(192)),
            "192'h100000000000000020000000000000003"
        );
    }

    #[test]
    fn wide_arithmetic_shifts_slices_and_repeat() {
        let a = BitVal::from_u128(1, 192).shl(130);
        let b = BitVal::from_u128(7, 192);
        let sum = a.add(&b);
        assert_eq!(sum.slice(3, 0), BitVal::from_u128(7, 4));
        assert_eq!(sum.slice(131, 129), BitVal::from_u128(2, 3));
        assert_eq!(sum.sub(&b), a);
        assert_eq!(sum.popcount(), 4);
        assert_eq!(sum.first_one(), Some(0));
        assert_eq!(sum.last_one(), Some(130));

        // Wide repeat (>128 bits, e.g. 65 x 2-bit enum)
        let rep = BitVal::from_u128(0b01, 2).repeat(65);
        assert_eq!(rep.width(), 130);
        assert_eq!(rep.popcount(), 65);
        assert_eq!(rep.slice(129, 128), BitVal::from_u128(0b01, 2));

        // Wide multiplication & division
        let x = BitVal::from_u128(1, 160).shl(80).add(&BitVal::from_u128(5, 160));
        let y = BitVal::from_u128(3, 160);
        let prod = x.mul_full(&y, false, false);
        assert_eq!(prod.width(), 320);
        let (q, r) = prod.udiv_rem(&y.zext(320)).unwrap();
        assert_eq!(q, x.zext(320));
        assert!(r.is_zero());

        // Signed division & sign extension
        let neg = BitVal::from_i128(-13, 160);
        let pos = BitVal::from_i128(4, 160);
        let (sq, sr) = neg.sdiv_rem(&pos).unwrap();
        assert_eq!(sq, BitVal::from_i128(-3, 160));
        assert_eq!(sr, BitVal::from_i128(-1, 160));
        assert_eq!(neg.ashr(2), BitVal::from_i128(-4, 160));
    }
}
