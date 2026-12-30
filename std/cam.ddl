-- Fully associative register-backed Content-Addressable Memory (CAM).
-- Supports 0-cycle parallel lookup and 1-cycle insert/update/remove for 1..=64 entries.
--
-- Timing note: `state` methods inline sequentially in SSA within a cycle.
-- Call `get` / `contains` BEFORE mutating (`put` / `remove` / `remove_and_put`)
-- so lookups read directly from the CAM registers rather than chaining behind
-- the update mux network. When both removing and inserting in the same cycle,
-- prefer `remove_and_put` over calling `remove` followed by `put`.

import "std/option.ddl"

struct MapEntry<`K, `V>
    key: `K
    val: `V

enum MapOp<`K, `V>
    Get(`K)
    Put(MapEntry<`K, `V>)
    Remove(`K)
    Clear

enum MapRsp<`V>
    Found(`V)
    Miss
    Ok
    Full

state Cam<`K, `V, `N>
    @static_assert(`N >= 1 && `N <= 64, "Cam size N must be in 1..=64")
    valid: u<`N> = @zeroed()
    keys: [`K; `N] = @zeroed()
    vals: [`V; `N] = @zeroed()

impl Cam<`K, `V, `N>
    const CAPACITY = `N

    fun get (self, key: `K) -> Option<`V>
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let hit_mask: u<`N> = @cast(hits)
        let found: u1 = hit_mask != @zeroed()
        let out_val: `V = @onehot_mux(hits, self.vals)
        return if found then .Some(out_val) else .None

    fun contains (self, key: `K) -> u1
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let hit_mask: u<`N> = @cast(hits)
        return hit_mask != @zeroed()

    fun put (inout self, key: `K, val: `V) -> u1
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let (h_idx, found) = @first_one(hits)
        let (free_idx, has_free) = @first_one(~self.valid)
        let do_insert: u1 = (!found) & has_free
        let ok: u1 = found | has_free
        let wr_idx = if found then h_idx else free_idx
        if ok then
            self.vals[wr_idx] = val
        if do_insert then
            self.valid = self.valid | (@zext(1'b1, `N) << free_idx)
            self.keys[free_idx] = key
        return ok

    fun remove (inout self, key: `K) -> u1
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let rm_mask: u<`N> = @cast(hits)
        let found: u1 = rm_mask != @zeroed()
        self.valid = self.valid & (~rm_mask)
        return found

    -- Atomically removes `rm_key` (when `do_remove`) and inserts or updates
    -- `(put_key, put_val)` (when `do_put`) in one cycle without chaining
    -- `remove` into `put`. If both target the same key, `(put_key, put_val)`
    -- wins (equivalent to `remove` followed by `put`).
    -- Returns 1 if `do_put` succeeded (or was not requested), 0 on overflow.
    fun remove_and_put (inout self, do_remove: u1, rm_key: `K, do_put: u1, put_key: `K, put_val: `V) -> u1
        var rm_hits: [u1; `N] = @zeroed()
        var put_hits: [u1; `N] = @zeroed()
        for i in 0..`N
            let v_i: u1 = @trunc(self.valid >> i, 1)
            rm_hits[i] = do_remove & v_i & (self.keys[i] == rm_key)
            put_hits[i] = v_i & (self.keys[i] == put_key)
        let rm_mask: u<`N> = @cast(rm_hits)
        let (rm_idx, rm_found) = @first_one(rm_hits)
        let (put_idx, put_found) = @first_one(put_hits)
        let (free_idx, has_free) = @first_one(~self.valid)

        let can_alloc: u1 = has_free | rm_found
        let put_ok: u1 = put_found | can_alloc
        let do_write_val: u1 = do_put & put_ok
        let do_write_key: u1 = do_put & (!put_found) & can_alloc

        let alloc_idx = if has_free then free_idx else rm_idx
        let wr_idx = if put_found then put_idx else alloc_idx

        if do_write_val then
            self.vals[wr_idx] = put_val
        if do_write_key then
            self.keys[wr_idx] = put_key

        let after_rm: u<`N> = self.valid & (~rm_mask)
        if do_write_val then
            self.valid = after_rm | (@zext(1'b1, `N) << wr_idx)
        else
            self.valid = after_rm

        return (!do_put) | put_ok

    fun clear (inout self)
        self.valid = @zeroed()

    fun len (self) -> u<@bits(`N)>
        return @popcount(self.valid)

    fun is_empty (self) -> u1
        return self.valid == @zeroed()

    fun is_full (self) -> u1
        return (~self.valid) == @zeroed()

process CamServer<`K, `V, `N> (req: buffer in MapOp<`K, `V>, rsp: buffer out MapRsp<`V>)
    var table: Cam<`K, `V, `N>
    loop
        let op = @rcv(req)
        match op
            .Get k =>
                match table.get(k)
                    .Some v => @send(rsp, .Found(v))
                    .None => @send(rsp, .Miss)
            .Put e =>
                let ok = table.put(e.key, e.val)
                if ok then
                    @send(rsp, .Ok)
                else
                    @send(rsp, .Full)
            .Remove k =>
                let ok = table.remove(k)
                if ok then
                    @send(rsp, .Ok)
                else
                    @send(rsp, .Miss)
            .Clear =>
                table.clear()
                @send(rsp, .Ok)
