-- Fixed-capacity FIFO ring buffers backed by LUTRAM or BRAM, plus a
-- request/response FIFO server and a streaming FIFO process.

import "std/option.ddl"

-- Distributed-RAM (LUTRAM) ring buffer: 0-cycle peek, 1-cycle push/pop.
state LutRingBuf<`T, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, "LutRingBuf N must be a power of 2 >= 2")
    mem: #[impl(lutram)] [`T; `N]
    head: u<@clog2(`N)> = @zeroed()
    tail: u<@clog2(`N)> = @zeroed()
    count: u<@bits(`N)> = @zeroed()

impl LutRingBuf<`T, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.count

    fun is_empty (self) -> u1
        return self.count == @zeroed()

    fun is_full (self) -> u1
        return self.count == `N

    fun peek (self) -> Option<`T>
        if self.is_empty() then
            return .None
        return .Some(self.mem[self.head])

    fun push (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        self.mem[self.tail] = val
        self.tail = self.tail + 1
        self.count = self.count + 1
        return 1'b1

    fun pop (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.head]
        self.head = self.head + 1
        self.count = self.count - 1
        return .Some(v)

    fun clear (inout self)
        self.head = @zeroed()
        self.tail = @zeroed()
        self.count = @zeroed()

-- Block-RAM (BRAM) ring buffer: 1-cycle push, 1-cycle BRAM `proc pop`/`peek`.
state BramRingBuf<`T, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, "BramRingBuf N must be a power of 2 >= 2")
    mem: #[impl(bram)] [`T; `N]
    head: u<@clog2(`N)> = @zeroed()
    tail: u<@clog2(`N)> = @zeroed()
    count: u<@bits(`N)> = @zeroed()

impl BramRingBuf<`T, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.count

    fun is_empty (self) -> u1
        return self.count == @zeroed()

    fun is_full (self) -> u1
        return self.count == `N

    fun push (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        self.mem[self.tail] = val
        self.tail = self.tail + 1
        self.count = self.count + 1
        return 1'b1

    proc pop (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.head]
        self.head = self.head + 1
        self.count = self.count - 1
        return .Some(v)

    proc peek (self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.head]
        return .Some(v)

    fun clear (inout self)
        self.head = @zeroed()
        self.tail = @zeroed()
        self.count = @zeroed()

enum QueueOp<`T>
    Push(`T)
    Pop
    Peek
    Clear

enum QueueRsp<`T>
    Item(`T)
    Empty
    Ok
    Full

process FifoServer<`T, `N> (req: buffer in QueueOp<`T>, rsp: buffer out QueueRsp<`T>)
    var q: BramRingBuf<`T, `N>
    loop
        let op = @rcv(req)
        match op
            .Push v =>
                let ok = q.push(v)
                if ok then
                    @send(rsp, .Ok)
                else
                    @send(rsp, .Full)
            .Pop =>
                let res = q.pop()
                match res
                    .Some v => @send(rsp, .Item(v))
                    .None => @send(rsp, .Empty)
            .Peek =>
                let res = q.peek()
                match res
                    .Some v => @send(rsp, .Item(v))
                    .None => @send(rsp, .Empty)
            .Clear =>
                q.clear()
                @send(rsp, .Ok)
