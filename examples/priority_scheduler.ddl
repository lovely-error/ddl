-- 16-entry BRAM binary min-heap priority scheduler built from `std/pqueue.ddl`.

import "std/pqueue.ddl"

graph priority_scheduler (req: buffer in HeapOp<u16, u16>, rsp: buffer out HeapRsp<u16, u16>)
    HeapServer<u16, u16, 16>(req, rsp)
