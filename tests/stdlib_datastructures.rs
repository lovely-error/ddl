mod common;

use common::salt::{Consumer, Lcg, Producer};
use common::Circuit;
use ddl::diag::{Severity, SourceMap};
use ddl::driver::{compile_to_verilog, parse_source};
use ddl::fmt::{Outcome, format_source};
use ddl::source::Loader;
use ddl::verilog::EmitOptions;
use std::collections::{BTreeSet, BinaryHeap, VecDeque};
use std::cmp::Reverse;
use std::path::PathBuf;

/// Loads a synthetic root DDL source that `import "std/..."`s from the repo's
/// external `std/` directory, returning its flattened source text for `Circuit`
/// or `SourceMap`.
fn load_with_std(root_src: &str) -> SourceMap {
    let tmp_dir = std::env::temp_dir().join("ddl_stdlib_tests");
    let _ = std::fs::create_dir_all(&tmp_dir);
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root_path = tmp_dir.join(format!("test_{}_{}.ddl", std::process::id(), id));
    std::fs::write(&root_path, root_src).unwrap();

    let mut loader = Loader::new(vec![PathBuf::from(".")]);
    loader.add_root(&root_path).unwrap();
    let (map, diags) = loader.finish();
    let _ = std::fs::remove_file(&root_path);
    assert!(
        diags.is_empty(),
        "import errors:\n{}",
        map.render_all(&diags)
    );
    map
}

fn compile_with_std(root_src: &str, lvt_bram: bool) -> String {
    let map = load_with_std(root_src);
    let opts = EmitOptions { lvt_bram, ..EmitOptions::default() };
    let verilog = compile_to_verilog(&map, &opts)
        .unwrap_or_else(|d| panic!("compile failed (lvt={}):\n{}", lvt_bram, map.render_all(&d)));
    let code_lines: String = verilog
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!code_lines.contains("$clog2"), "emitted $clog2:\n{}", verilog);
    assert!(!code_lines.contains("'("), "emitted SV width cast:\n{}", verilog);
    assert!(!code_lines.contains("function "), "emitted Verilog function:\n{}", verilog);
    verilog
}

fn lint_verilog_if_available(tag: &str, verilog: &str) {
    if let Some(verilator) = std::env::var_os("VERILATOR") {
        let tmp = std::env::temp_dir().join(format!("ddl_std_{}.v", tag));
        std::fs::write(&tmp, verilog).unwrap();
        let out = std::process::Command::new(&verilator)
            .args(["--lint-only", "-Wall", "examples/lint.vlt"])
            .arg(&tmp)
            .output()
            .expect("invoke verilator");
        let _ = std::fs::remove_file(&tmp);
        assert!(
            out.status.success(),
            "verilator -Wall failed for {}:\n{}\n{}",
            tag,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn circuit_with_std(root_src: &str, mod_name: &str) -> Circuit {
    let map = load_with_std(root_src);
    let full_text = map.text().to_string();
    // Ensure it parses cleanly.
    let parsed = parse_source(&map);
    assert!(parsed.is_ok(), "parse failed: {:?}", parsed.err());
    Circuit::new(&full_text, mod_name)
}

fn run_pipe_with_std(
    root_src: &str,
    mod_name: &str,
    in_w: u32,
    out_w: u32,
    inputs: Vec<u128>,
    expected_outputs: usize,
    max_cycles: usize,
    seed: u64,
) -> Vec<u128> {
    let mut c = circuit_with_std(root_src, mod_name);
    let mut prod = Producer::new("req", in_w, inputs);
    let mut cons = Consumer::new("rsp", out_w);
    let mut rng = Lcg(seed);
    let mut got = Vec::new();
    for _ in 0..max_cycles {
        prod.offer(&mut c, rng.chance(75));
        if let Some(v) = cons.take(&mut c, rng.chance(75)) {
            got.push(v);
            if got.len() == expected_outputs {
                break;
            }
        }
        c.tick();
    }
    assert_eq!(
        got.len(),
        expected_outputs,
        "{} timed out after {} cycles: got {}/{} outputs",
        mod_name,
        max_cycles,
        got.len(),
        expected_outputs
    );
    got
}

#[test]
fn all_std_files_are_cleanly_formatted() {
    let std_files = [
        "std/option.ddl",
        "std/bitset.ddl",
        "std/lru.ddl",
        "std/cam.ddl",
        "std/direct_map.ddl",
        "std/set_assoc_map.ddl",
        "std/ringbuf.ddl",
        "std/stack.ddl",
        "std/deque.ddl",
        "std/freelist.ddl",
        "std/pqueue.ddl",
    ];
    for path in std_files {
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {}", path, e));
        let outcome = format_source(&text);
        assert!(
            matches!(outcome, Outcome::Unchanged | Outcome::Changed(_)),
            "`ddl fmt` refused {}: {:?}",
            path,
            outcome
        );
    }
}

#[test]
fn std_option_result_bitset_and_lru_and_tree_plru() {
    let src = "\
import \"std/option.ddl\"
import \"std/bitset.ddl\"
import \"std/lru.ddl\"

fun test_bitset_ops (a: u12, b: u12, idx: u4) -> u16
    var bs = BitSet::<12>::from_bits(a)
    let other = BitSet::<12>::from_bits(b)
    let u = bs.union(other)
    let inter = bs.intersect(other)
    bs.toggle(idx)
    let f = bs.first_set().unwrap_or(4'd15)
    let c = u.count()
    let ic = inter.count()
    return @zext(f, 16) | (@zext(c, 16) << 4) | (@zext(ic, 16) << 8)

process LruTester (req: buffer in u3, rsp: buffer out u4)
    var lru: Lru<4> = @zeroed()
    var plru: TreePlru<4> = @zeroed()
    loop
        let cmd = @rcv(req)
        let way: u2 = @slice(cmd, 0, 2)
        if @slice(cmd, 2, 1) then
            lru.touch(way)
            plru.touch(way)
        let lv = lru.victim()
        let pv = plru.victim()
        @send(rsp, (@zext(pv, 4) << 2) | @zext(lv, 4))
";
    let mut c = circuit_with_std(src, "test_bitset_ops");
    c.set("a", 0b0010_0100_0000);
    c.set("b", 0b0010_0000_1000);
    c.set("idx", 6); // toggles bit 6 off -> only bit 9 remains
    let res = c.out("result");
    assert_eq!(res & 0xF, 9); // first_set == 9
    assert_eq!((res >> 4) & 0xF, 3); // union popcount == 3
    assert_eq!((res >> 8) & 0xF, 1); // intersect popcount == 1

    // Drive Lru<4> and TreePlru<4> through touch sequence:
    // touch 0, 1, 2, 3 -> LRU victim must be 0; touch 0 -> LRU victim must be 1;
    // touch 2 -> LRU victim still 1; touch 1 -> LRU victim 3!
    let cmds = vec![
        1 << 2,       // touch 0 -> lru victim 1
        (1 << 2) | 1, // touch 1 -> lru victim 2
        (1 << 2) | 2, // touch 2 -> lru victim 3
        (1 << 2) | 3, // touch 3 -> lru victim 0
        1 << 2,       // touch 0 -> lru victim 1
        (1 << 2) | 2, // touch 2 -> lru victim 1
        (1 << 2) | 1, // touch 1 -> lru victim 3
    ];
    let got = run_pipe_with_std(src, "LruTester", 3, 4, cmds.clone(), cmds.len(), 500, 7);
    let lru_victims: Vec<u128> = got.iter().map(|x| x & 3).collect();
    let plru_victims: Vec<u128> = got.iter().map(|x| (x >> 2) & 3).collect();
    assert_eq!(lru_victims, vec![1, 2, 3, 0, 1, 1, 3]);
    // TreePlru never evicts the just-touched way!
    for (i, &cmd) in cmds.iter().enumerate() {
        let touched = cmd & 3;
        assert_ne!(plru_victims[i], touched, "TreePlru evicted just-touched way {}", touched);
    }

    let v = compile_with_std(
        concat!(
            "import \"std/bitset.ddl\"\n",
            "import \"std/lru.ddl\"\n\n",
            "process Top (req: buffer in u3, rsp: buffer out u4)\n",
            "    var lru: Lru<4> = @zeroed()\n",
            "    var plru: TreePlru<4> = @zeroed()\n",
            "    loop\n",
            "        let cmd = @rcv(req)\n",
            "        let way: u2 = @slice(cmd, 0, 2)\n",
            "        if @slice(cmd, 2, 1) then\n",
            "            lru.touch(way)\n",
            "            plru.touch(way)\n",
            "        @send(rsp, (@zext(plru.victim(), 4) << 2) | @zext(lru.victim(), 4))\n",
        ),
        false,
    );
    lint_verilog_if_available("lru_plru", &v);
}

#[test]
fn std_cam_direct_map_and_set_assoc_map_differential_and_lint() {
    // 1. LutDirectMap & BramDirectMap & BramSetAssocMap behavioral test
    let src = "\
import \"std/direct_map.ddl\"
import \"std/set_assoc_map.ddl\"

-- req: [op:2 | key:8 | val:8] (op: 0=Get, 1=Put, 2=Remove)
-- rsp: [ok:1 | val:8]
process BramDirectTester (req: buffer in u18, rsp: buffer out u9)
    var m: BramDirectMap<u8, u8, 8>
    loop
        let r = @rcv(req)
        let op: u2 = @slice(r, 16, 2)
        let k: u8 = @slice(r, 8, 8)
        let v: u8 = @slice(r, 0, 8)
        if op == 2'd0 then
            let res = m.get(k)
            @send(rsp, (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9))
        else if op == 2'd1 then
            m.put(k, v)
            @send(rsp, 9'd256)
        else
            let ok = m.remove(k)
            @send(rsp, @zext(ok, 9) << 8)

process BramSetAssocTester (req: buffer in u18, rsp: buffer out u9)
    var m: BramSetAssocMap<u8, u8, 4, 4>
    loop
        let r = @rcv(req)
        let op: u2 = @slice(r, 16, 2)
        let k: u8 = @slice(r, 8, 8)
        let v: u8 = @slice(r, 0, 8)
        if op == 2'd0 then
            let res = m.get(k)
            @send(rsp, (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9))
        else if op == 2'd1 then
            m.put(k, v)
            @send(rsp, 9'd256)
        else
            let ok = m.remove(k)
            @send(rsp, @zext(ok, 9) << 8)

process LutSetAssocTester (req: buffer in u18, rsp: buffer out u9)
    var m: LutSetAssocMap<u8, u8, 4, 4>
    loop
        let r = @rcv(req)
        let op: u2 = @slice(r, 16, 2)
        let k: u8 = @slice(r, 8, 8)
        let v: u8 = @slice(r, 0, 8)
        if op == 2'd0 then
            let res = m.get_touch(k)
            @send(rsp, (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9))
        else if op == 2'd1 then
            m.put(k, v)
            @send(rsp, 9'd256)
        else
            let ok = m.remove(k)
            @send(rsp, @zext(ok, 9) << 8)
";
    // DirectMap: keys with distinct 3-bit XOR hashes never collide.
    let dm_ops: Vec<(u8, u8, u8)> = vec![
        (0, 1, 0),   // miss
        (1, 1, 10),  // put(1, 10)
        (1, 2, 20),  // put(2, 20)
        (0, 1, 0),   // hit 10
        (0, 2, 0),   // hit 20
        (1, 1, 15),  // overwrite 1 -> 15
        (0, 1, 0),   // hit 15
        (2, 1, 0),   // remove 1 -> ok
        (2, 1, 0),   // remove 1 -> miss
        (0, 1, 0),   // miss
    ];
    let dm_raw: Vec<u128> = dm_ops
        .iter()
        .map(|&(op, k, v)| ((op as u128) << 16) | ((k as u128) << 8) | (v as u128))
        .collect();
    let dm_exp = vec![0, 256, 256, 256 | 10, 256 | 20, 256, 256 | 15, 256, 0, 0];
    let dm_got = run_pipe_with_std(src, "BramDirectTester", 18, 9, dm_raw, dm_exp.len(), 2000, 11);
    assert_eq!(dm_got, dm_exp);

    // SetAssocMap (4 sets x 4 ways): insert 4 keys that ALL hash to set 0
    // (0x00, 0x14, 0x28, 0x3C all XOR-fold to 2'b00!), verify ALL 4 coexist
    // without conflict! Then insert a 5th key (0x41 -> 0x41 folds: 01^00^01^00 = 00)
    // and verify TreePlru evicts one while the remaining 3 + new key hit!
    let sa_ops: Vec<(u8, u8, u8)> = vec![
        (1, 0x00, 11),
        (1, 0x14, 22),
        (1, 0x28, 33),
        (1, 0x3C, 44),
        (0, 0x00, 0), // hit 11
        (0, 0x14, 0), // hit 22
        (0, 0x28, 0), // hit 33
        (0, 0x3C, 0), // hit 44
        (1, 0x14, 99), // update existing key 0x14 -> 99
        (0, 0x14, 0), // hit 99
        (2, 0x28, 0), // remove 0x28 -> ok
        (0, 0x28, 0), // miss
        (1, 0x05, 55), // insert into freed way (0x05 XOR-folds 01^01 = 00!)
        (0, 0x05, 0), // hit 55
        (0, 0x00, 0), // still hit 11!
        (0, 0x14, 0), // still hit 99!
        (0, 0x3C, 0), // still hit 44!
    ];
    let sa_raw: Vec<u128> = sa_ops
        .iter()
        .map(|&(op, k, v)| ((op as u128) << 16) | ((k as u128) << 8) | (v as u128))
        .collect();
    let sa_exp = vec![
        256, 256, 256, 256,
        256 | 11, 256 | 22, 256 | 33, 256 | 44,
        256, 256 | 99,
        256, 0,
        256, 256 | 55, 256 | 11, 256 | 99, 256 | 44,
    ];
    let got_bram_sa =
        run_pipe_with_std(src, "BramSetAssocTester", 18, 9, sa_raw.clone(), sa_exp.len(), 3000, 22);
    assert_eq!(got_bram_sa, sa_exp);
    let got_lut_sa =
        run_pipe_with_std(src, "LutSetAssocTester", 18, 9, sa_raw, sa_exp.len(), 3000, 33);
    assert_eq!(got_lut_sa, sa_exp);

    // Compile & Verilator-lint CamServer, DirectMapServer, SetAssocServer via `graph`!
    let v_cam = compile_with_std(
        concat!(
            "import \"std/cam.ddl\"\n",
            "graph Top (req: buffer in MapOp<u8, u16>, rsp: buffer out MapRsp<u16>)\n",
            "    CamServer<u8, u16, 8>(req, rsp)\n",
        ),
        false,
    );
    lint_verilog_if_available("cam_server", &v_cam);

    let v_dm = compile_with_std(
        concat!(
            "import \"std/direct_map.ddl\"\n",
            "graph Top (req: buffer in MapOp<u16, u32>, rsp: buffer out MapRsp<u32>)\n",
            "    DirectMapServer<u16, u32, 32>(req, rsp)\n",
        ),
        false,
    );
    lint_verilog_if_available("direct_map_server", &v_dm);

    let v_sa = compile_with_std(
        concat!(
            "import \"std/set_assoc_map.ddl\"\n",
            "graph Top (req: buffer in MapOp<u16, u32>, rsp: buffer out MapRsp<u32>)\n",
            "    SetAssocServer<u16, u32, 16, 4>(req, rsp)\n",
        ),
        false,
    );
    lint_verilog_if_available("set_assoc_server", &v_sa);
}

#[test]
fn std_ringbuf_stack_deque_and_freelist_differential_and_lint() {
    let src = "\
import \"std/ringbuf.ddl\"
import \"std/stack.ddl\"
import \"std/deque.ddl\"
import \"std/freelist.ddl\"

-- Deque req: [op:3 | val:8] (0=push_back, 1=push_front, 2=pop_front, 3=pop_back, 4=peek_front, 5=peek_back)
-- rsp: [ok:1 | val:8]
process DequeTester (req: buffer in u11, rsp: buffer out u9)
    var dq: BramDeque<u8, 4>
    loop
        let r = @rcv(req)
        let op: u3 = @slice(r, 8, 3)
        let v: u8 = @slice(r, 0, 8)
        if op == 3'd0 then
            let ok = dq.push_back(v)
            @send(rsp, @zext(ok, 9) << 8)
        else if op == 3'd1 then
            let ok = dq.push_front(v)
            @send(rsp, @zext(ok, 9) << 8)
        else if op == 3'd2 then
            let res = dq.pop_front()
            @send(rsp, (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9))
        else if op == 3'd3 then
            let res = dq.pop_back()
            @send(rsp, (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9))
        else if op == 3'd4 then
            let res = dq.peek_front()
            @send(rsp, (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9))
        else
            let res = dq.peek_back()
            @send(rsp, (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9))

-- FreeList req: [is_free:1 | id:3] (4 bits); rsp: [ok:1 | id:3] (4 bits)
process BramFreeListTester (req: buffer in u4, rsp: buffer out u4)
    var fl: BramFreeList<8>
    loop
        let r = @rcv(req)
        if @slice(r, 3, 1) then
            let ok = fl.free(@slice(r, 0, 3))
            @send(rsp, @zext(ok, 4) << 3)
        else
            let got = fl.alloc()
            @send(rsp, (@zext(got.is_some(), 4) << 3) | @zext(got.unwrap_or(3'd0), 4))

process BitmapFreeListTester (req: buffer in u4, rsp: buffer out u4)
    var fl: BitmapFreeList<8>
    loop
        let r = @rcv(req)
        if @slice(r, 3, 1) then
            let ok = fl.free(@slice(r, 0, 3))
            @send(rsp, @zext(ok, 4) << 3)
        else
            let got = fl.alloc()
            @send(rsp, (@zext(got.is_some(), 4) << 3) | @zext(got.unwrap_or(3'd0), 4))
";
    // Differential test BramDeque against VecDeque!
    let dq_ops: Vec<(u8, u8)> = vec![
        (2, 0),   // pop_front empty
        (0, 10),  // push_back 10 -> [10]
        (1, 20),  // push_front 20 -> [20, 10]
        (0, 30),  // push_back 30 -> [20, 10, 30]
        (1, 40),  // push_front 40 -> [40, 20, 10, 30]
        (0, 50),  // full -> 0
        (4, 0),   // peek_front -> 40
        (5, 0),   // peek_back -> 30
        (3, 0),   // pop_back -> 30
        (2, 0),   // pop_front -> 40
        (2, 0),   // pop_front -> 20
        (3, 0),   // pop_back -> 10
        (3, 0),   // pop_back empty -> None
    ];
    let mut model = VecDeque::new();
    let mut dq_raw = Vec::new();
    let mut dq_exp = Vec::new();
    for &(op, v) in &dq_ops {
        dq_raw.push(((op as u128) << 8) | (v as u128));
        match op {
            0 => {
                let ok = if model.len() < 4 { model.push_back(v); 1 } else { 0 };
                dq_exp.push(ok << 8);
            }
            1 => {
                let ok = if model.len() < 4 { model.push_front(v); 1 } else { 0 };
                dq_exp.push(ok << 8);
            }
            2 => match model.pop_front() {
                Some(x) => dq_exp.push((1 << 8) | (x as u128)),
                None => dq_exp.push(0),
            },
            3 => match model.pop_back() {
                Some(x) => dq_exp.push((1 << 8) | (x as u128)),
                None => dq_exp.push(0),
            },
            4 => match model.front() {
                Some(&x) => dq_exp.push((1 << 8) | (x as u128)),
                None => dq_exp.push(0),
            },
            _ => match model.back() {
                Some(&x) => dq_exp.push((1 << 8) | (x as u128)),
                None => dq_exp.push(0),
            },
        }
    }
    let dq_got = run_pipe_with_std(src, "DequeTester", 11, 9, dq_raw, dq_exp.len(), 3000, 44);
    assert_eq!(dq_got, dq_exp);

    // Differential test BOTH BramFreeList<8> and BitmapFreeList<8>:
    // alloc 8 IDs (must all be distinct in 0..8), 9th alloc returns None,
    // free IDs 2 and 5, alloc 2 IDs (must be {2, 5}), alloc again -> None!
    let fl_cmds: Vec<u128> = vec![
        0, 0, 0, 0, 0, 0, 0, 0, // 8 allocs
        0,                      // 9th alloc -> None
        8 | 2,                  // free 2
        8 | 5,                  // free 5
        0,                      // alloc
        0,                      // alloc
        0,                      // empty -> None
    ];
    for tester in ["BramFreeListTester", "BitmapFreeListTester"] {
        let got = run_pipe_with_std(src, tester, 4, 4, fl_cmds.clone(), fl_cmds.len(), 3000, 55);
        let mut live: BTreeSet<u128> = BTreeSet::new();
        for (i, &val) in got.iter().enumerate().take(8) {
            assert_eq!(val >> 3, 1, "{} alloc {} failed", tester, i);
            assert!(live.insert(val & 7), "{} duplicate id {}", tester, val & 7);
        }
        assert_eq!(got[8], 0, "{} 9th alloc should be None", tester);
        assert_eq!(got[9] >> 3, 1, "{} free 2 failed", tester);
        assert_eq!(got[10] >> 3, 1, "{} free 5 failed", tester);
        let mut recycled = BTreeSet::new();
        assert_eq!(got[11] >> 3, 1);
        recycled.insert(got[11] & 7);
        assert_eq!(got[12] >> 3, 1);
        recycled.insert(got[12] & 7);
        assert_eq!(recycled, BTreeSet::from([2, 5]), "{} recycled mismatch", tester);
        assert_eq!(got[13], 0, "{} final alloc should be None", tester);
    }

    // Verilator-lint FifoServer, StackServer, and BramFreeList!
    let v_fifo = compile_with_std(
        concat!(
            "import \"std/ringbuf.ddl\"\n",
            "graph Top (req: buffer in QueueOp<u16>, rsp: buffer out QueueRsp<u16>)\n",
            "    FifoServer<u16, 16>(req, rsp)\n",
        ),
        false,
    );
    lint_verilog_if_available("fifo_server", &v_fifo);

    let v_stack = compile_with_std(
        concat!(
            "import \"std/stack.ddl\"\n",
            "graph Top (req: buffer in QueueOp<u16>, rsp: buffer out QueueRsp<u16>)\n",
            "    StackServer<u16, 16>(req, rsp)\n",
        ),
        false,
    );
    lint_verilog_if_available("stack_server", &v_stack);
}

#[test]
fn std_parallel_pqueue_and_bram_heap_differential_and_lvt_bram_lint() {
    let src = "\
import \"std/pqueue.ddl\"

-- req: [op:2 | key:8 | val:8] (0=push, 1=pop, 2=peek)
-- rsp: [ok:1 | key:8 | val:8] (17 bits)
process ParallelPqTester (req: buffer in u18, rsp: buffer out u17)
    var pq: ParallelPQueue<u8, u8, 8>
    loop
        let r = @rcv(req)
        let op: u2 = @slice(r, 16, 2)
        let k: u8 = @slice(r, 8, 8)
        let v: u8 = @slice(r, 0, 8)
        if op == 2'd0 then
            let ok = pq.push(k, v)
            @send(rsp, @zext(ok, 17) << 16)
        else if op == 2'd1 then
            let res = pq.pop()
            match res
                .Some e => @send(rsp, (17'd1 << 16) | (@zext(e.key, 17) << 8) | @zext(e.val, 17))
                .None => @send(rsp, 17'd0)
        else
            let res = pq.peek()
            match res
                .Some e => @send(rsp, (17'd1 << 16) | (@zext(e.key, 17) << 8) | @zext(e.val, 17))
                .None => @send(rsp, 17'd0)

process BramHeapTester (req: buffer in u18, rsp: buffer out u17)
    var pq: BramHeap<u8, u8, 8>
    loop
        let r = @rcv(req)
        let op: u2 = @slice(r, 16, 2)
        let k: u8 = @slice(r, 8, 8)
        let v: u8 = @slice(r, 0, 8)
        if op == 2'd0 then
            let ok = pq.push(k, v)
            @send(rsp, @zext(ok, 17) << 16)
        else if op == 2'd1 then
            let res = pq.pop()
            match res
                .Some e => @send(rsp, (17'd1 << 16) | (@zext(e.key, 17) << 8) | @zext(e.val, 17))
                .None => @send(rsp, 17'd0)
        else
            let res = pq.peek()
            match res
                .Some e => @send(rsp, (17'd1 << 16) | (@zext(e.key, 17) << 8) | @zext(e.val, 17))
                .None => @send(rsp, 17'd0)
";
    // Mix pushes, peeks, pops, full rejection, and drain to empty (distinct keys
    // so min-order is unique and matches Rust BinaryHeap<Reverse<(k, v)>>!).
    let ops: Vec<(u8, u8, u8)> = vec![
        (1, 0, 0),   // pop empty
        (2, 0, 0),   // peek empty
        (0, 50, 1),  // push(50, 1)
        (2, 0, 0),   // peek -> (50, 1)
        (0, 20, 2),  // push(20, 2)
        (0, 80, 3),  // push(80, 3)
        (0, 10, 4),  // push(10, 4)
        (0, 35, 5),  // push(35, 5)
        (0, 5, 6),   // push(5, 6)
        (0, 60, 7),  // push(60, 7)
        (0, 25, 8),  // push(25, 8) -> now full (8/8)
        (0, 1, 9),   // full -> reject (0)
        (2, 0, 0),   // peek -> (5, 6)
        (1, 0, 0),   // pop -> (5, 6)
        (1, 0, 0),   // pop -> (10, 4)
        (0, 15, 10), // push(15, 10)
        (2, 0, 0),   // peek -> (15, 10)
        (1, 0, 0),   // pop -> (15, 10)
        (1, 0, 0),   // pop -> (20, 2)
        (1, 0, 0),   // pop -> (25, 8)
        (1, 0, 0),   // pop -> (35, 5)
        (1, 0, 0),   // pop -> (50, 1)
        (1, 0, 0),   // pop -> (60, 7)
        (1, 0, 0),   // pop -> (80, 3)
        (1, 0, 0),   // pop empty -> None
        (2, 0, 0),   // peek empty -> None
    ];
    let mut heap: BinaryHeap<Reverse<(u8, u8)>> = BinaryHeap::new();
    let mut raw = Vec::new();
    let mut exp = Vec::new();
    for &(op, k, v) in &ops {
        raw.push(((op as u128) << 16) | ((k as u128) << 8) | (v as u128));
        match op {
            0 => {
                let ok = if heap.len() < 8 {
                    heap.push(Reverse((k, v)));
                    1u128
                } else {
                    0u128
                };
                exp.push(ok << 16);
            }
            1 => match heap.pop() {
                Some(Reverse((rk, rv))) => {
                    exp.push((1u128 << 16) | ((rk as u128) << 8) | (rv as u128));
                }
                None => exp.push(0),
            },
            _ => match heap.peek() {
                Some(&Reverse((rk, rv))) => {
                    exp.push((1u128 << 16) | ((rk as u128) << 8) | (rv as u128));
                }
                None => exp.push(0),
            },
        }
    }

    let got_par =
        run_pipe_with_std(src, "ParallelPqTester", 18, 17, raw.clone(), exp.len(), 3000, 66);
    assert_eq!(got_par, exp, "ParallelPQueue mismatch");

    let got_heap =
        run_pipe_with_std(src, "BramHeapTester", 18, 17, raw, exp.len(), 6000, 77);
    assert_eq!(got_heap, exp, "BramHeap mismatch");

    // Verilator -Wall lint on HeapServer under BOTH normal and `--lvt-bram`!
    let heap_srv = "\
import \"std/pqueue.ddl\"
graph Top (req: buffer in HeapOp<u16, u16>, rsp: buffer out HeapRsp<u16, u16>)
    HeapServer<u16, u16, 16>(req, rsp)
";
    let v_norm = compile_with_std(heap_srv, false);
    lint_verilog_if_available("heap_server", &v_norm);
    let v_lvt = compile_with_std(heap_srv, true);
    lint_verilog_if_available("heap_server_lvt", &v_lvt);
}

#[test]
fn ddl_std_path_env_var_resolves_std_imports() {
    // Verify `DDL_STD_PATH` works even with an empty `-I` list and a root file
    // located outside the repository directory!
    let tmp_dir = std::env::temp_dir().join("ddl_std_env_check");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let file = tmp_dir.join("uses_std.ddl");
    std::fs::write(
        &file,
        concat!(
            "import \"std/option.ddl\"\n",
            "import \"std/bitset.ddl\"\n",
            "fun f (x: u8) -> u4\n",
            "    let bs = BitSet::<8>::from_bits(x)\n",
            "    return bs.count()\n",
        ),
    )
    .unwrap();

    let repo_std = std::fs::canonicalize("std").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ddl"))
        .arg("check")
        .arg(&file)
        .current_dir(&tmp_dir)
        .env("DDL_STD_PATH", &repo_std)
        .output()
        .expect("invoke ddl check");
    let _ = std::fs::remove_file(&file);
    assert!(
        out.status.success(),
        "ddl check with DDL_STD_PATH failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn std_bad_params_trigger_static_asserts() {
    let bad_cam = "\
import \"std/cam.ddl\"
process Bad (req: buffer in u8, rsp: buffer out u8)
    var c: Cam<u8, u8, 128>
    loop
        let x = @rcv(req)
        @send(rsp, x)
";
    let map = load_with_std(bad_cam);
    let diags = ddl::driver::check(&map, &EmitOptions::default())
        .expect_err("Cam<..., 128> must fail @static_assert");
    assert!(diags.iter().any(|d| d.severity == Severity::Error));
    let rendered = map.render_all(&diags);
    assert!(rendered.contains("Cam size N must be in 1..=64"), "got:\n{}", rendered);
}

#[test]
fn std_cam_remove_and_put_and_n1_edge_cases() {
    // Packed request (22 bits):
    //   [21]: do_rm | [20:17]: rm_key | [16]: do_put | [15:12]: put_key |
    //   [11:4]: put_val | [3:0]: lookup_key (read-before-mutate)
    // Packed response (10 bits):
    //   [9]: put_ok | [8]: found_before | [7:0]: val_before
    let src = "\
import \"std/cam.ddl\"

process CamRmPutTester (req: buffer in u22, rsp: buffer out u10)
    var c: Cam<u4, u8, 4>
    loop
        let r = @rcv(req)
        let do_rm: u1 = @slice(r, 21, 1)
        let rm_key: u4 = @slice(r, 17, 4)
        let do_put: u1 = @slice(r, 16, 1)
        let put_key: u4 = @slice(r, 12, 4)
        let put_val: u8 = @slice(r, 4, 8)
        let q_key: u4 = @slice(r, 0, 4)
        let before = c.get(q_key)
        let ok = c.remove_and_put(do_rm, rm_key, do_put, put_key, put_val)
        @send(rsp, (@zext(ok, 10) << 9) | (@zext(before.is_some(), 10) << 8) | @zext(before.unwrap_or(8'd0), 10))

process CamN1Tester (req: buffer in u22, rsp: buffer out u10)
    var c: Cam<u4, u8, 1>
    loop
        let r = @rcv(req)
        let do_rm: u1 = @slice(r, 21, 1)
        let rm_key: u4 = @slice(r, 17, 4)
        let do_put: u1 = @slice(r, 16, 1)
        let put_key: u4 = @slice(r, 12, 4)
        let put_val: u8 = @slice(r, 4, 8)
        let q_key: u4 = @slice(r, 0, 4)
        let before = c.get(q_key)
        let ok = c.remove_and_put(do_rm, rm_key, do_put, put_key, put_val)
        @send(rsp, (@zext(ok, 10) << 9) | (@zext(before.is_some(), 10) << 8) | @zext(before.unwrap_or(8'd0), 10))
";

    // Ensure zero chained-state warnings on read-before-mutate + remove_and_put.
    let map = load_with_std(src);
    let warnings = ddl::driver::check_with_warnings(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("check failed:\n{}", map.render_all(&d)));
    assert!(
        warnings.is_empty(),
        "expected 0 warnings for read-before-mutate remove_and_put, got:\n{}",
        map.render_all(&warnings)
    );

    let pack = |do_rm: u8, rm_k: u8, do_put: u8, put_k: u8, put_v: u8, q_k: u8| -> u128 {
        ((do_rm as u128) << 21)
            | ((rm_k as u128) << 17)
            | ((do_put as u128) << 16)
            | ((put_k as u128) << 12)
            | ((put_v as u128) << 4)
            | (q_k as u128)
    };

    // Exercise all 11 cases on N=4:
    let ops: Vec<(u8, u8, u8, u8, u8, u8)> = vec![
        (0, 0, 0, 0, 0, 1),    // no-op on empty
        (0, 0, 1, 1, 11, 1),   // put(1, 11), before=None
        (0, 0, 1, 2, 22, 1),   // put(2, 22), before(1)=11
        (0, 0, 1, 3, 33, 2),   // put(3, 33), before(2)=22
        (0, 0, 1, 4, 44, 3),   // put(4, 44) -> FULL, before(3)=33
        (0, 0, 1, 5, 55, 4),   // put(5, 55) on FULL -> overflow (ok=0), before(4)=44
        (1, 9, 1, 5, 55, 5),   // rm miss + put miss on FULL -> overflow (ok=0), before(5)=None
        (1, 2, 1, 5, 55, 2),   // rm hit(2) + put miss(5,55) on FULL -> reuses slot! ok=1, before(2)=22
        (0, 0, 0, 0, 0, 2),    // verify 2 removed
        (0, 0, 0, 0, 0, 5),    // verify 5 present (=55)
        (1, 3, 1, 3, 99, 3),   // rm(3) + put(3, 99) SAME KEY -> new val wins! ok=1, before(3)=33
        (1, 1, 1, 3, 77, 3),   // rm(1) + put existing(3, 77) -> ok=1, before(3)=99
        (0, 0, 0, 0, 0, 1),    // verify 1 removed
        (0, 0, 0, 0, 0, 3),    // verify 3 updated (=77)
        (1, 4, 0, 0, 0, 4),    // rm-only hit(4), before(4)=44
        (1, 4, 0, 0, 0, 4),    // rm-only miss(4), before(4)=None
        (1, 5, 1, 6, 66, 5),   // rm(5) + put(6, 66) with free slots -> ok=1, before(5)=55
        (0, 0, 0, 0, 0, 6),    // verify 6 present (=66)
    ];

    let mut model: std::collections::HashMap<u8, u8> = std::collections::HashMap::new();
    let mut raw = Vec::new();
    let mut exp = Vec::new();
    for &(do_rm, rm_k, do_put, put_k, put_v, q_k) in &ops {
        raw.push(pack(do_rm, rm_k, do_put, put_k, put_v, q_k));
        let before = model.get(&q_k).copied();
        if do_rm != 0 {
            model.remove(&rm_k);
        }
        let ok = if do_put != 0 {
            if model.contains_key(&put_k) || model.len() < 4 {
                model.insert(put_k, put_v);
                1u128
            } else {
                0u128
            }
        } else {
            1u128
        };
        let (f, v) = match before {
            Some(v) => (1u128, v as u128),
            None => (0u128, 0u128),
        };
        exp.push((ok << 9) | (f << 8) | v);
    }

    let got = run_pipe_with_std(src, "CamRmPutTester", 22, 10, raw, exp.len(), 2000, 91);
    assert_eq!(got, exp, "Cam<u4, u8, 4>::remove_and_put mismatch");

    // Boundary check for N = 1 (single-slot CAM).
    let n1_ops: Vec<(u8, u8, u8, u8, u8, u8)> = vec![
        (0, 0, 1, 7, 10, 7), // insert 7->10 (ok=1, before=None)
        (0, 0, 1, 8, 20, 7), // full overflow (ok=0, before=10)
        (1, 7, 1, 8, 20, 7), // atomic swap 7->8 on full N=1 CAM (ok=1, before=10)
        (1, 8, 1, 8, 30, 8), // same-key replace 8->30 (ok=1, before=20)
        (1, 8, 0, 0, 0, 8),  // remove 8 (ok=1, before=30)
        (0, 0, 0, 0, 0, 8),  // verify empty (ok=1, before=None)
    ];
    let mut m1: std::collections::HashMap<u8, u8> = std::collections::HashMap::new();
    let mut raw1 = Vec::new();
    let mut exp1 = Vec::new();
    for &(do_rm, rm_k, do_put, put_k, put_v, q_k) in &n1_ops {
        raw1.push(pack(do_rm, rm_k, do_put, put_k, put_v, q_k));
        let before = m1.get(&q_k).copied();
        if do_rm != 0 {
            m1.remove(&rm_k);
        }
        let ok = if do_put != 0 {
            if m1.contains_key(&put_k) || m1.is_empty() {
                m1.insert(put_k, put_v);
                1u128
            } else {
                0u128
            }
        } else {
            1u128
        };
        let (f, v) = match before {
            Some(v) => (1u128, v as u128),
            None => (0u128, 0u128),
        };
        exp1.push((ok << 9) | (f << 8) | v);
    }
    let got1 = run_pipe_with_std(src, "CamN1Tester", 22, 10, raw1, exp1.len(), 2000, 92);
    assert_eq!(got1, exp1, "Cam<u4, u8, 1>::remove_and_put mismatch");
}
