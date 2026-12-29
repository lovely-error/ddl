-- 16-set, 4-way BRAM set-associative cache server with Tree-PLRU replacement,
-- built from `std/set_assoc_map.ddl`.

import "std/set_assoc_map.ddl"

graph set_assoc_cache (req: buffer in MapOp<u16, u32>, rsp: buffer out MapRsp<u32>)
    SetAssocServer<u16, u32, 16, 4>(req, rsp)
