-- Fixed-capacity double-ended queues (deques) backed by LUTRAM or BRAM.

import "std/option.ddl"

state LutDeque<`T, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, "LutDeque N must be a power of 2 >= 2")
    mem: #[impl(lutram)] [`T; `N]
    head: u<@clog2(`N)> = @zeroed()
    tail: u<@clog2(`N)> = @zeroed()
    count: u<@bits(`N)> = @zeroed()

impl LutDeque<`T, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.count

    fun is_empty (self) -> u1
        return self.count == @zeroed()

    fun is_full (self) -> u1
        return self.count == `N

    fun push_back (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        self.mem[self.tail] = val
        self.tail = self.tail + 1
        self.count = self.count + 1
        return 1'b1

    fun push_front (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        let new_head = self.head - 1
        self.mem[new_head] = val
        self.head = new_head
        self.count = self.count + 1
        return 1'b1

    fun pop_front (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.head]
        self.head = self.head + 1
        self.count = self.count - 1
        return .Some(v)

    fun pop_back (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let new_tail = self.tail - 1
        let v = self.mem[new_tail]
        self.tail = new_tail
        self.count = self.count - 1
        return .Some(v)

    fun peek_front (self) -> Option<`T>
        if self.is_empty() then
            return .None
        return .Some(self.mem[self.head])

    fun peek_back (self) -> Option<`T>
        if self.is_empty() then
            return .None
        return .Some(self.mem[self.tail - 1])

    fun clear (inout self)
        self.head = @zeroed()
        self.tail = @zeroed()
        self.count = @zeroed()

state BramDeque<`T, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, "BramDeque N must be a power of 2 >= 2")
    mem: #[impl(bram)] [`T; `N]
    head: u<@clog2(`N)> = @zeroed()
    tail: u<@clog2(`N)> = @zeroed()
    count: u<@bits(`N)> = @zeroed()

impl BramDeque<`T, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.count

    fun is_empty (self) -> u1
        return self.count == @zeroed()

    fun is_full (self) -> u1
        return self.count == `N

    fun push_back (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        self.mem[self.tail] = val
        self.tail = self.tail + 1
        self.count = self.count + 1
        return 1'b1

    fun push_front (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        let new_head = self.head - 1
        self.mem[new_head] = val
        self.head = new_head
        self.count = self.count + 1
        return 1'b1

    proc pop_front (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.head]
        self.head = self.head + 1
        self.count = self.count - 1
        return .Some(v)

    proc pop_back (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let new_tail = self.tail - 1
        let v = self.mem[new_tail]
        self.tail = new_tail
        self.count = self.count - 1
        return .Some(v)

    proc peek_front (self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.head]
        return .Some(v)

    proc peek_back (self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.tail - 1]
        return .Some(v)

    fun clear (inout self)
        self.head = @zeroed()
        self.tail = @zeroed()
        self.count = @zeroed()
