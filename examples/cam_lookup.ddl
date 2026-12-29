-- 8-entry Content-Addressable Memory (CAM) lookup server built from `std/cam.ddl`.

import "std/cam.ddl"

graph cam_lookup (req: buffer in MapOp<u16, u32>, rsp: buffer out MapRsp<u32>)
    CamServer<u16, u32, 8>(req, rsp)
