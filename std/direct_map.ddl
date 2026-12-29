-- Direct-mapped associative tables backed by LUTRAM or BRAM, with a
-- multiplier-free XOR-folding index hash.

import "std/option.ddl"
import "std/cam.ddl"

-- XOR-folds an arbitrary key type `K into a power-of-two table index `0..N-1`.
fun hash_index<`K, `N> (key: `K) -> u<@clog2(`N)>
    @static_assert(@is_pow2(`N) && `N >= 2, "hash_index table size N must be a power of 2 >= 2")
    const IDX_W = @clog2(`N)
    const KEY_W = @width(`K)
    const PAD_W = KEY_W + IDX_W
    const CHUNKS = (KEY_W + IDX_W - 1) / IDX_W
    let raw: u<KEY_W> = @cast(key)
    let padded: u<PAD_W> = @zext(raw, PAD_W)
    var acc: u<IDX_W> = @zeroed()
    for c in 0..CHUNKS
        acc = acc ^ @trunc(padded >> (c * IDX_W), IDX_W)
    return acc

struct DirectSlot<`K, `V>
    valid: u1
    key: `K
    val: `V

-- Distributed-RAM (LUTRAM) direct-mapped table: 0-cycle lookup, 1-cycle put/remove.
state LutDirectMap<`K, `V, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, "LutDirectMap N must be a power of 2 >= 2")
    slots: #[impl(lutram)] [DirectSlot<`K, `V>; `N] = @zeroed()

impl LutDirectMap<`K, `V, `N>
    const CAPACITY = `N

    fun get (self, key: `K) -> Option<`V>
        let idx = hash_index::<`K, `N>(key)
        let s = self.slots[idx]
        if s.valid & (s.key == key) then
            return .Some(s.val)
        return .None

    fun put (inout self, key: `K, val: `V)
        let idx = hash_index::<`K, `N>(key)
        self.slots[idx] = DirectSlot::<`K, `V>(1'b1, key, val)

    fun remove (inout self, key: `K) -> u1
        let idx = hash_index::<`K, `N>(key)
        let s = self.slots[idx]
        if s.valid & (s.key == key) then
            self.slots[idx] = DirectSlot::<`K, `V>(1'b0, s.key, s.val)
            return 1'b1
        return 1'b0

-- Block-RAM (BRAM) direct-mapped table:
--   - `valid` lives in resettable LUTRAM so misses cost 0 BRAM cycles.
--   - `entries` packs (key, val) in one BRAM so hits cost 1 BRAM cycle.
--   - `read_slot` + `check_slot` also support 2-stage `sequence` pipelines across `|||`.
state BramDirectMap<`K, `V, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, "BramDirectMap N must be a power of 2 >= 2")
    valid: #[impl(lutram)] [u1; `N] = @zeroed()
    entries: #[impl(bram)] [MapEntry<`K, `V>; `N]

impl BramDirectMap<`K, `V, `N>
    const CAPACITY = `N

    -- Stage k helper for `sequence`: issues the 1-cycle BRAM read.
    fun read_slot (self, key: `K) -> MapEntry<`K, `V>
        let idx = hash_index::<`K, `N>(key)
        return self.entries[idx]

    -- Stage k+1 helper for `sequence`: validates tag match on the BRAM output.
    fun check_slot (self, raw: MapEntry<`K, `V>, key: `K) -> Option<`V>
        let idx = hash_index::<`K, `N>(key)
        if self.valid[idx] & (raw.key == key) then
            return .Some(raw.val)
        return .None

    proc get (self, key: `K) -> Option<`V>
        let idx = hash_index::<`K, `N>(key)
        if !self.valid[idx] then
            return .None
        let e = self.entries[idx]
        if e.key == key then
            return .Some(e.val)
        return .None

    fun put (inout self, key: `K, val: `V)
        let idx = hash_index::<`K, `N>(key)
        self.valid[idx] = 1'b1
        self.entries[idx] = MapEntry::<`K, `V>(key, val)

    proc remove (inout self, key: `K) -> u1
        let idx = hash_index::<`K, `N>(key)
        if !self.valid[idx] then
            return 1'b0
        let e = self.entries[idx]
        if e.key == key then
            self.valid[idx] = 1'b0
            return 1'b1
        return 1'b0

process DirectMapServer<`K, `V, `N> (req: buffer in MapOp<`K, `V>, rsp: buffer out MapRsp<`V>)
    var table: BramDirectMap<`K, `V, `N>
    loop
        let op = @rcv(req)
        match op
            .Get k =>
                let res = table.get(k)
                match res
                    .Some v => @send(rsp, .Found(v))
                    .None => @send(rsp, .Miss)
            .Put e =>
                table.put(e.key, e.val)
                @send(rsp, .Ok)
            .Remove k =>
                let ok = table.remove(k)
                if ok then
                    @send(rsp, .Ok)
                else
                    @send(rsp, .Miss)
            .Clear =>
                @send(rsp, .Ok)
