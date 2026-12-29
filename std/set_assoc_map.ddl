-- N-way set-associative hash tables backed by LUTRAM or wide-word BRAM,
-- using TreePlru<`WAYS> replacement per set.

import "std/option.ddl"
import "std/lru.ddl"
import "std/cam.ddl"
import "std/direct_map.ddl"

-- Distributed-RAM (LUTRAM) set-associative map: 0-cycle lookup, 1-cycle put/remove.
state LutSetAssocMap<`K, `V, `SETS, `WAYS>
    @static_assert(@is_pow2(`SETS) && `SETS >= 2, "SETS must be a power of 2 >= 2")
    @static_assert(@is_pow2(`WAYS) && `WAYS >= 2 && `WAYS <= 16, "WAYS must be a power of 2 in 2..=16")
    slots: #[impl(lutram)] [[DirectSlot<`K, `V>; `WAYS]; `SETS] = @zeroed()
    plru: #[impl(lutram)] [TreePlru<`WAYS>; `SETS] = @zeroed()

impl LutSetAssocMap<`K, `V, `SETS, `WAYS>
    fun get (self, key: `K) -> Option<`V>
        let s = hash_index::<`K, `SETS>(key)
        let row = self.slots[s]
        var hits: [u1; `WAYS] = @zeroed()
        var vals: [`V; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = row[w].valid & (row[w].key == key)
            vals[w] = row[w].val
        let (_, found) = @first_one(hits)
        if found then
            return .Some(@onehot_mux(hits, vals))
        return .None

    fun get_touch (inout self, key: `K) -> Option<`V>
        let s = hash_index::<`K, `SETS>(key)
        let row = self.slots[s]
        var hits: [u1; `WAYS] = @zeroed()
        var vals: [`V; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = row[w].valid & (row[w].key == key)
            vals[w] = row[w].val
        let (way, found) = @first_one(hits)
        if found then
            var p = self.plru[s]
            p.touch(way)
            self.plru[s] = p
            return .Some(@onehot_mux(hits, vals))
        return .None

    fun put (inout self, key: `K, val: `V)
        let s = hash_index::<`K, `SETS>(key)
        var row = self.slots[s]
        var p = self.plru[s]
        var hits: [u1; `WAYS] = @zeroed()
        var empty: [u1; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = row[w].valid & (row[w].key == key)
            empty[w] = !row[w].valid
        let (h_way, found) = @first_one(hits)
        let (e_way, has_empty) = @first_one(empty)
        let target: u<@clog2(`WAYS)> = if found then h_way else (if has_empty then e_way else p.victim())
        row[target] = DirectSlot::<`K, `V>(1'b1, key, val)
        p.touch(target)
        self.slots[s] = row
        self.plru[s] = p

    fun remove (inout self, key: `K) -> u1
        let s = hash_index::<`K, `SETS>(key)
        var row = self.slots[s]
        var hits: [u1; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = row[w].valid & (row[w].key == key)
        let (h_way, found) = @first_one(hits)
        if !found then
            return 1'b0
        let cur = row[h_way]
        row[h_way] = DirectSlot::<`K, `V>(1'b0, cur.key, cur.val)
        self.slots[s] = row
        return 1'b1

-- Wide-word BRAM set-associative map:
--   - `valid` bitmask per set lives in resettable LUTRAM.
--   - `entries` packs all `WAYS` (key, val) entries of a set into one BRAM row,
--     so a lookup reads every way in a single 1-cycle BRAM read!
--   - Provides both pipeline-split `read_set`/`match_set` (for `sequence` across `|||`)
--     and multi-cycle `proc get`/`put`/`remove` (for `process`).
state BramSetAssocMap<`K, `V, `SETS, `WAYS>
    @static_assert(@is_pow2(`SETS) && `SETS >= 2, "SETS must be a power of 2 >= 2")
    @static_assert(@is_pow2(`WAYS) && `WAYS >= 2 && `WAYS <= 16, "WAYS must be a power of 2 in 2..=16")
    valid: #[impl(lutram)] [u<`WAYS>; `SETS] = @zeroed()
    entries: #[impl(bram)] [[MapEntry<`K, `V>; `WAYS]; `SETS]
    plru: #[impl(lutram)] [TreePlru<`WAYS>; `SETS] = @zeroed()

impl BramSetAssocMap<`K, `V, `SETS, `WAYS>
    -- Stage k helper for `sequence`: issues the 1-cycle wide BRAM read.
    fun read_set (self, key: `K) -> [MapEntry<`K, `V>; `WAYS]
        let s = hash_index::<`K, `SETS>(key)
        return self.entries[s]

    -- Stage k+1 helper for `sequence`: matches key across all ways in parallel.
    fun match_set (self, row: [MapEntry<`K, `V>; `WAYS], key: `K) -> Option<`V>
        let s = hash_index::<`K, `SETS>(key)
        let vmask = self.valid[s]
        var hits: [u1; `WAYS] = @zeroed()
        var vals: [`V; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = @trunc(vmask >> w, 1) & (row[w].key == key)
            vals[w] = row[w].val
        let (_, found) = @first_one(hits)
        if found then
            return .Some(@onehot_mux(hits, vals))
        return .None

    proc get (inout self, key: `K) -> Option<`V>
        let s = hash_index::<`K, `SETS>(key)
        let vmask = self.valid[s]
        if vmask == @zeroed() then
            return .None
        let row = self.entries[s]
        var hits: [u1; `WAYS] = @zeroed()
        var vals: [`V; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = @trunc(vmask >> w, 1) & (row[w].key == key)
            vals[w] = row[w].val
        let (way, found) = @first_one(hits)
        if found then
            var p = self.plru[s]
            p.touch(way)
            self.plru[s] = p
            return .Some(@onehot_mux(hits, vals))
        return .None

    proc put (inout self, key: `K, val: `V)
        let s = hash_index::<`K, `SETS>(key)
        let vmask = self.valid[s]
        let row_init = self.entries[s]
        var row = row_init
        var p = self.plru[s]
        var hits: [u1; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = @trunc(vmask >> w, 1) & (row[w].key == key)
        let (h_way, found) = @first_one(hits)
        let (e_way, has_empty) = @first_one(~vmask)
        let target: u<@clog2(`WAYS)> = if found then h_way else (if has_empty then e_way else p.victim())
        row[target] = MapEntry::<`K, `V>(key, val)
        p.touch(target)
        self.valid[s] = vmask | (@zext(1'b1, `WAYS) << target)
        self.entries[s] = row
        self.plru[s] = p

    proc remove (inout self, key: `K) -> u1
        let s = hash_index::<`K, `SETS>(key)
        let vmask = self.valid[s]
        if vmask == @zeroed() then
            return 1'b0
        let row = self.entries[s]
        var hits: [u1; `WAYS] = @zeroed()
        for w in 0..`WAYS
            hits[w] = @trunc(vmask >> w, 1) & (row[w].key == key)
        let (h_way, found) = @first_one(hits)
        if !found then
            return 1'b0
        self.valid[s] = vmask & ~(@zext(1'b1, `WAYS) << h_way)
        return 1'b1

process SetAssocServer<`K, `V, `SETS, `WAYS> (req: buffer in MapOp<`K, `V>, rsp: buffer out MapRsp<`V>)
    var cache: BramSetAssocMap<`K, `V, `SETS, `WAYS>
    loop
        let op = @rcv(req)
        match op
            .Get k =>
                let res = cache.get(k)
                match res
                    .Some v => @send(rsp, .Found(v))
                    .None => @send(rsp, .Miss)
            .Put e =>
                cache.put(e.key, e.val)
                @send(rsp, .Ok)
            .Remove k =>
                let ok = cache.remove(k)
                if ok then
                    @send(rsp, .Ok)
                else
                    @send(rsp, .Miss)
            .Clear =>
                @send(rsp, .Ok)
