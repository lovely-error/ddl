-- Hardware replacement policies:
--   Lru<`N>:      True LRU via an N x N age matrix (2..=8 ways).
--   TreePlru<`N>: Binary-tree pseudo-LRU in N - 1 bits (power-of-2, 2..=64 ways).

struct Lru<`N>
    @static_assert(`N >= 2 && `N <= 8, "Lru way count N must be in 2..=8")
    mat: [u<`N>; `N]

impl Lru<`N>
    fun empty () -> Lru<`N>
        return Lru::<`N>(@zeroed())

    fun touch (inout self, way: u<@bits(`N - 1)>)
        let bit_mask: u<`N> = @zext(1'b1, `N) << way
        let clear_mask: u<`N> = ~bit_mask
        self.mat[way] = clear_mask
        for r in 0..`N
            self.mat[r] = self.mat[r] & clear_mask

    fun victim (self) -> u<@bits(`N - 1)>
        var zeros: [u1; `N] = @zeroed()
        for r in 0..`N
            zeros[r] = self.mat[r] == @zeroed()
        let (idx, _) = @first_one(zeros)
        return idx

struct TreePlru<`N>
    @static_assert(@is_pow2(`N) && `N >= 2 && `N <= 64, "TreePlru N must be a power of 2 in 2..=64")
    bits: u<`N - 1>

impl TreePlru<`N>
    fun empty () -> TreePlru<`N>
        return TreePlru::<`N>(@zeroed())

    fun victim (self) -> u<@clog2(`N)>
        const DEPTH = @clog2(`N)
        const NODE_W = @bits(2 * `N)
        var node: u<NODE_W> = @zeroed()
        var way: u<DEPTH> = @zeroed()
        for lvl in 0..DEPTH
            let dir: u1 = @trunc(self.bits >> node, 1)
            way = (way << 1) | @zext(dir, DEPTH)
            node = (node << 1) + 1 + @zext(dir, NODE_W)
        return way

    fun touch (inout self, way: u<@clog2(`N)>)
        const DEPTH = @clog2(`N)
        const NODE_W = @bits(2 * `N)
        var node: u<NODE_W> = @zeroed()
        for lvl in 0..DEPTH
            let shift_amt = DEPTH - 1 - lvl
            let b: u1 = @trunc(way >> shift_amt, 1)
            let mask: u<`N - 1> = @zext(1'b1, `N - 1) << node
            if b then
                self.bits = self.bits & ~mask
            else
                self.bits = self.bits | mask
            node = (node << 1) + 1 + @zext(b, NODE_W)
