-- Fixed-capacity LIFO stacks backed by LUTRAM or BRAM, plus StackServer.

import "std/option.ddl"
import "std/ringbuf.ddl"

state LutStack<`T, `N>
    @static_assert(`N >= 2, "LutStack N must be >= 2")
    mem: #[impl(lutram)] [`T; `N]
    sp: u<@bits(`N)> = @zeroed()

impl LutStack<`T, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.sp

    fun is_empty (self) -> u1
        return self.sp == @zeroed()

    fun is_full (self) -> u1
        return self.sp == `N

    fun peek (self) -> Option<`T>
        if self.is_empty() then
            return .None
        let top_idx: u<@bits(`N - 1)> = @trunc(self.sp - 1, @bits(`N - 1))
        return .Some(self.mem[top_idx])

    fun push (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        let idx: u<@bits(`N - 1)> = @trunc(self.sp, @bits(`N - 1))
        self.mem[idx] = val
        self.sp = self.sp + 1
        return 1'b1

    fun pop (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let next_sp = self.sp - 1
        let idx: u<@bits(`N - 1)> = @trunc(next_sp, @bits(`N - 1))
        let v = self.mem[idx]
        self.sp = next_sp
        return .Some(v)

    fun clear (inout self)
        self.sp = @zeroed()

state BramStack<`T, `N>
    @static_assert(`N >= 2, "BramStack N must be >= 2")
    mem: #[impl(bram)] [`T; `N]
    sp: u<@bits(`N)> = @zeroed()

impl BramStack<`T, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.sp

    fun is_empty (self) -> u1
        return self.sp == @zeroed()

    fun is_full (self) -> u1
        return self.sp == `N

    fun push (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        let idx: u<@bits(`N - 1)> = @trunc(self.sp, @bits(`N - 1))
        self.mem[idx] = val
        self.sp = self.sp + 1
        return 1'b1

    proc pop (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let next_sp = self.sp - 1
        let idx: u<@bits(`N - 1)> = @trunc(next_sp, @bits(`N - 1))
        let v = self.mem[idx]
        self.sp = next_sp
        return .Some(v)

    proc peek (self) -> Option<`T>
        if self.is_empty() then
            return .None
        let idx: u<@bits(`N - 1)> = @trunc(self.sp - 1, @bits(`N - 1))
        let v = self.mem[idx]
        return .Some(v)

    fun clear (inout self)
        self.sp = @zeroed()

process StackServer<`T, `N> (req: buffer in QueueOp<`T>, rsp: buffer out QueueRsp<`T>)
    var stk: BramStack<`T, `N>
    loop
        let op = @rcv(req)
        match op
            .Push v =>
                let ok = stk.push(v)
                if ok then
                    @send(rsp, .Ok)
                else
                    @send(rsp, .Full)
            .Pop =>
                let res = stk.pop()
                match res
                    .Some v => @send(rsp, .Item(v))
                    .None => @send(rsp, .Empty)
            .Peek =>
                let res = stk.peek()
                match res
                    .Some v => @send(rsp, .Item(v))
                    .None => @send(rsp, .Empty)
            .Clear =>
                stk.clear()
                @send(rsp, .Ok)
