-- Fully associative register-backed Content-Addressable Memory (CAM).
-- Supports 0-cycle parallel lookup and 1-cycle insert/update/remove for 1..=64 entries.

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
        let (_, found) = @first_one(hits)
        if found then
            return .Some(@onehot_mux(hits, self.vals))
        return .None

    fun contains (self, key: `K) -> u1
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let (_, found) = @first_one(hits)
        return found

    fun put (inout self, key: `K, val: `V) -> u1
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let (h_idx, found) = @first_one(hits)
        if found then
            self.vals[h_idx] = val
            return 1'b1
        let (free_idx, has_free) = @first_one(~self.valid)
        if !has_free then
            return 1'b0
        self.valid = self.valid | (@zext(1'b1, `N) << free_idx)
        self.keys[free_idx] = key
        self.vals[free_idx] = val
        return 1'b1

    fun remove (inout self, key: `K) -> u1
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let (h_idx, found) = @first_one(hits)
        if !found then
            return 1'b0
        self.valid = self.valid & ~(@zext(1'b1, `N) << h_idx)
        return 1'b1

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
