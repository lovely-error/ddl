-- Bounded min-priority queues:
--   ParallelPQueue<`K, `V, `N>: sorted shift-register array (1..=32), 0-cycle peek,
--                               1-cycle push and pop.
--   BramHeap<`K, `V, `N>:       BRAM binary min-heap (power-of-2 >= 4) with shadow
--                               root register (0-cycle peek, O(log N) `proc push`/`pop`).

import "std/option.ddl"

struct PqEntry<`K, `V>
    key: `K
    val: `V

enum HeapOp<`K, `V>
    Push(PqEntry<`K, `V>)
    Pop
    Peek
    Clear

enum HeapRsp<`K, `V>
    Item(PqEntry<`K, `V>)
    Empty
    Ok
    Full

-- Small-N parallel sorted min-priority queue (smallest `key` at index 0).
state ParallelPQueue<`K, `V, `N>
    @static_assert(`N >= 1 && `N <= 32, "ParallelPQueue N must be in 1..=32")
    entries: [PqEntry<`K, `V>; `N] = @zeroed()
    count: u<@bits(`N)> = @zeroed()

impl ParallelPQueue<`K, `V, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.count

    fun is_empty (self) -> u1
        return self.count == @zeroed()

    fun is_full (self) -> u1
        return self.count == `N

    fun peek (self) -> Option<PqEntry<`K, `V>>
        if self.is_empty() then
            return .None
        return .Some(self.entries[0])

    fun push (inout self, key: `K, val: `V) -> u1
        if self.is_full() then
            return 1'b0
        let item = PqEntry::<`K, `V>(key, val)
        var next_entries: [PqEntry<`K, `V>; `N] = self.entries
        var ge_mask: [u1; `N] = @zeroed()
        for i in 0..`N
            ge_mask[i] = (i >= self.count) | (key < self.entries[i].key)
        let (pos, _) = @first_one(ge_mask)
        if 0 == pos then
            next_entries[0] = item
        for i in 1..`N
            if i == pos then
                next_entries[i] = item
            else if i > pos then
                next_entries[i] = self.entries[i - 1]
        self.entries = next_entries
        self.count = self.count + 1
        return 1'b1

    fun pop (inout self) -> Option<PqEntry<`K, `V>>
        if self.is_empty() then
            return .None
        let top = self.entries[0]
        var next_entries: [PqEntry<`K, `V>; `N] = self.entries
        for i in 1..`N
            next_entries[i - 1] = self.entries[i]
        self.entries = next_entries
        self.count = self.count - 1
        return .Some(top)

    fun clear (inout self)
        self.count = @zeroed()

-- Large-N BRAM binary min-heap with shadow root flop (0-cycle peek, O(log N) push/pop).
state BramHeap<`K, `V, `N>
    @static_assert(@is_pow2(`N) && `N >= 4, "BramHeap N must be a power of 2 >= 4")
    mem: #[impl(bram)] [PqEntry<`K, `V>; `N]
    root: PqEntry<`K, `V> = @zeroed()
    count: u<@bits(`N)> = @zeroed()

impl BramHeap<`K, `V, `N>
    const CAPACITY = `N

    fun len (self) -> u<@bits(`N)>
        return self.count

    fun is_empty (self) -> u1
        return self.count == @zeroed()

    fun is_full (self) -> u1
        return self.count == `N

    fun peek (self) -> Option<PqEntry<`K, `V>>
        if self.is_empty() then
            return .None
        return .Some(self.root)

    fun clear (inout self)
        self.count = @zeroed()

    proc push (inout self, key: `K, val: `V) -> u1
        if self.is_full() then
            return 1'b0
        const IDX_W = @clog2(`N)
        const LOOP_W = @bits(`N) + 1
        let entry = PqEntry::<`K, `V>(key, val)
        if self.count == @zeroed() then
            let z: u<IDX_W> = @zeroed()
            self.mem[z] = entry
            self.root = entry
            self.count = 1
            return 1'b1
        var cur: u<LOOP_W> = @zext(self.count, LOOP_W)
        self.count = self.count + 1
        loop
            if cur == @zeroed() then
                break
            let parent: u<LOOP_W> = (cur - 1) >> 1
            let p_entry = self.mem[@trunc(parent, IDX_W)]
            if entry.key < p_entry.key then
                self.mem[@trunc(cur, IDX_W)] = p_entry
                cur = parent
            else
                break
        self.mem[@trunc(cur, IDX_W)] = entry
        if cur == @zeroed() then
            self.root = entry
        return 1'b1

    proc pop (inout self) -> Option<PqEntry<`K, `V>>
        if self.is_empty() then
            return .None
        const IDX_W = @clog2(`N)
        const LOOP_W = @bits(`N) + 1
        let top = self.root
        let new_len: u<@bits(`N)> = self.count - 1
        self.count = new_len
        if new_len == @zeroed() then
            return .Some(top)
        let last = self.mem[@trunc(new_len, IDX_W)]
        let limit: u<LOOP_W> = @zext(new_len, LOOP_W)
        var cur: u<LOOP_W> = @zeroed()
        loop
            let left_idx: u<LOOP_W> = (cur << 1) + 1
            if left_idx >= limit then
                break
            let left_e = self.mem[@trunc(left_idx, IDX_W)]
            let right_idx: u<LOOP_W> = left_idx + 1
            var best_idx: u<LOOP_W> = left_idx
            var best_e: PqEntry<`K, `V> = left_e
            if right_idx < limit then
                let right_e = self.mem[@trunc(right_idx, IDX_W)]
                if right_e.key < left_e.key then
                    best_idx = right_idx
                    best_e = right_e
            if best_e.key < last.key then
                self.mem[@trunc(cur, IDX_W)] = best_e
                if cur == @zeroed() then
                    self.root = best_e
                cur = best_idx
            else
                break
        self.mem[@trunc(cur, IDX_W)] = last
        if cur == @zeroed() then
            self.root = last
        return .Some(top)

process HeapServer<`K, `V, `N> (req: buffer in HeapOp<`K, `V>, rsp: buffer out HeapRsp<`K, `V>)
    var heap: BramHeap<`K, `V, `N>
    loop
        let op = @rcv(req)
        match op
            .Push e =>
                let ok = heap.push(e.key, e.val)
                if ok then
                    @send(rsp, .Ok)
                else
                    @send(rsp, .Full)
            .Pop =>
                let res = heap.pop()
                match res
                    .Some e => @send(rsp, .Item(e))
                    .None => @send(rsp, .Empty)
            .Peek =>
                let res = heap.peek()
                match res
                    .Some e => @send(rsp, .Item(e))
                    .None => @send(rsp, .Empty)
            .Clear =>
                heap.clear()
                @send(rsp, .Ok)
