-- Hardware ID / tag / slot free-lists:
--   BitmapFreeList<`N>: single-cycle alloc/free for N in 1..=64 via BitSet<`N>.
--   BramFreeList<`N>:   large N (power-of-2 >= 2) using a high-watermark counter
--                       plus a nested BramStack of recycled IDs (zero reset loop!).

import "std/option.ddl"
import "std/bitset.ddl"
import "std/stack.ddl"

state BitmapFreeList<`N>
    @static_assert(`N >= 1 && `N <= 64, "BitmapFreeList N must be in 1..=64")
    used: BitSet<`N> = BitSet::<`N>::empty()

impl BitmapFreeList<`N>
    const CAPACITY = `N

    fun alloc (inout self) -> Option<u<@bits(`N - 1)>>
        match self.used.first_clear()
            .Some id =>
                self.used.set(id)
                return .Some(id)
            .None =>
                return .None

    fun free (inout self, id: u<@bits(`N - 1)>) -> u1
        return self.used.try_clear(id)

    fun is_allocated (self, id: u<@bits(`N - 1)>) -> u1
        return self.used.test(id)

    fun used_count (self) -> u<@bits(`N)>
        return self.used.count()

    fun is_empty (self) -> u1
        return self.used.is_full()

    fun clear (inout self)
        self.used = BitSet::<`N>::empty()

state BramFreeList<`N>
    @static_assert(@is_pow2(`N) && `N >= 2, "BramFreeList N must be a power of 2 >= 2")
    recycled: BramStack<u<@clog2(`N)>, `N>
    watermark: u<@bits(`N)> = @zeroed()

impl BramFreeList<`N>
    const CAPACITY = `N

    fun available (self) -> u<@bits(`N)>
        let never_used: u<@bits(`N)> = `N - self.watermark
        return never_used + self.recycled.len()

    fun is_empty (self) -> u1
        return self.recycled.is_empty() & (self.watermark == `N)

    proc alloc (inout self) -> Option<u<@clog2(`N)>>
        if !self.recycled.is_empty() then
            let id = self.recycled.pop()
            return id
        if self.watermark == `N then
            return .None
        let fresh: u<@clog2(`N)> = @trunc(self.watermark, @clog2(`N))
        self.watermark = self.watermark + 1
        return .Some(fresh)

    fun free (inout self, id: u<@clog2(`N)>) -> u1
        let ok = self.recycled.push(id)
        return ok

    fun clear (inout self)
        self.watermark = @zeroed()
        self.recycled.clear()
