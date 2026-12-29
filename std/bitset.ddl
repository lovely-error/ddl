-- Fixed-capacity bitset (1..=64 bits) with balanced priority-encoder and
-- popcount queries.

import "std/option.ddl"

struct BitSet<`N>
    @static_assert(`N >= 1 && `N <= 64, "BitSet size N must be in 1..=64")
    bits: u<`N>

impl BitSet<`N>
    const CAPACITY = `N

    fun empty () -> BitSet<`N>
        return BitSet::<`N>(@zeroed())

    fun full () -> BitSet<`N>
        let zero: u<`N> = @zeroed()
        return BitSet::<`N>(~zero)

    fun from_bits (raw: u<`N>) -> BitSet<`N>
        return BitSet::<`N>(raw)

    fun set (inout self, i: u<@bits(`N - 1)>)
        self.bits = self.bits | (@zext(1'b1, `N) << i)

    fun clear (inout self, i: u<@bits(`N - 1)>)
        self.bits = self.bits & ~(@zext(1'b1, `N) << i)

    fun toggle (inout self, i: u<@bits(`N - 1)>)
        self.bits = self.bits ^ (@zext(1'b1, `N) << i)

    fun test (self, i: u<@bits(`N - 1)>) -> u1
        return @trunc(self.bits >> i, 1)

    fun try_set (inout self, i: u<@bits(`N - 1)>) -> u1
        let already = self.test(i)
        self.set(i)
        return !already

    fun try_clear (inout self, i: u<@bits(`N - 1)>) -> u1
        let present = self.test(i)
        self.clear(i)
        return present

    fun first_set (self) -> Option<u<@bits(`N - 1)>>
        let (idx, found) = @first_one(self.bits)
        if found then
            return .Some(idx)
        return .None

    fun first_clear (self) -> Option<u<@bits(`N - 1)>>
        let (idx, found) = @first_one(~self.bits)
        if found then
            return .Some(idx)
        return .None

    fun last_set (self) -> Option<u<@bits(`N - 1)>>
        let (idx, found) = @last_one(self.bits)
        if found then
            return .Some(idx)
        return .None

    fun count (self) -> u<@bits(`N)>
        return @popcount(self.bits)

    fun is_empty (self) -> u1
        return self.bits == @zeroed()

    fun is_full (self) -> u1
        return (~self.bits) == @zeroed()

    fun union (self, other: BitSet<`N>) -> BitSet<`N>
        return BitSet::<`N>(self.bits | other.bits)

    fun intersect (self, other: BitSet<`N>) -> BitSet<`N>
        return BitSet::<`N>(self.bits & other.bits)

    fun diff (self, other: BitSet<`N>) -> BitSet<`N>
        return BitSet::<`N>(self.bits & ~other.bits)
