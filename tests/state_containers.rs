mod common;

use common::salt::{Consumer, Lcg, Producer};
use common::Circuit;
use ddl::diag::{Severity, SourceMap};
use ddl::driver::{check, compile_to_verilog};
use ddl::fmt::{Outcome, format_source};
use ddl::verilog::EmitOptions;
use std::collections::{HashMap, VecDeque};

fn compile_err(src: &str) -> String {
    let map = SourceMap::new("state_containers.ddl", src);
    let diags = check(&map, &EmitOptions::default()).expect_err("expected compilation error");
    assert!(diags.iter().any(|d| d.severity == Severity::Error));
    map.render_all(&diags)
}

fn run_pipe_server(
    src: &str,
    mod_name: &str,
    in_w: u32,
    out_w: u32,
    inputs: Vec<u128>,
    expected_outputs: usize,
    max_cycles: usize,
    seed: u64,
) -> Vec<u128> {
    let mut c = Circuit::new(src, mod_name);
    let mut prod = Producer::new("req", in_w, inputs);
    let mut cons = Consumer::new("rsp", out_w);
    let mut rng = Lcg(seed);
    let mut got = Vec::new();
    for _ in 0..max_cycles {
        let want_in = rng.chance(70);
        let want_out = rng.chance(70);
        prod.offer(&mut c, want_in);
        if let Some(v) = cons.take(&mut c, want_out) {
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
        "timed out after {} cycles: got {}/{} outputs",
        max_cycles,
        got.len(),
        expected_outputs
    );
    got
}

#[test]
fn cam_state_container_in_process_behavioral_simulation() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

impl Option<`T>
    fun unwrap_or (self, fallback: `T) -> `T
        match self
            .Some v => return v
            .None => return fallback

    fun is_some (self) -> u1
        match self
            .Some _ => return 1'b1
            .None => return 1'b0

state Cam<`K, `V, `N>
    @static_assert(`N >= 1 && `N <= 64, \"Cam size N must be in 1..=64\")
    valid: u<`N> = @zeroed()
    keys: [`K; `N] = @zeroed()
    vals: [`V; `N] = @zeroed()

impl Cam<`K, `V, `N>
    fun get (self, key: `K) -> Option<`V>
        var hits: [u1; `N] = @zeroed()
        for i in 0..`N
            hits[i] = @trunc(self.valid >> i, 1) & (self.keys[i] == key)
        let (_, found) = @first_one(hits)
        if found then
            return .Some(@onehot_mux(hits, self.vals))
        return .None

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

-- Packed request: [op:2 | key:6 | val:8] (op: 0=Get, 1=Put, 2=Remove)
-- Packed response: [ok_or_found:1 | val:8] (9 bits)
process CamServer (req: buffer in u16, rsp: buffer out u9)
    var table: Cam<u6, u8, 4>
    loop
        let r = @rcv(req)
        let op: u2 = @slice(r, 14, 2)
        let key: u6 = @slice(r, 8, 6)
        let val: u8 = @slice(r, 0, 8)
        if op == 2'd0 then
            let res = table.get(key)
            let out: u9 = (@zext(res.is_some(), 9) << 8) | @zext(res.unwrap_or(8'd0), 9)
            @send(rsp, out)
        else if op == 2'd1 then
            let ok = table.put(key, val)
            @send(rsp, @zext(ok, 9) << 8)
        else
            let ok = table.remove(key)
            @send(rsp, @zext(ok, 9) << 8)
";

    let ops: Vec<(u8, u8, u8)> = vec![
        (0, 5, 0),   // get(5) -> None
        (1, 5, 11),  // put(5, 11) -> ok
        (1, 9, 22),  // put(9, 22) -> ok
        (1, 13, 33), // put(13, 33) -> ok
        (1, 17, 44), // put(17, 44) -> ok (full!)
        (1, 21, 55), // put(21, 55) -> full -> fail (0)
        (1, 9, 99),  // update existing key 9 -> 99 -> ok (1)
        (0, 9, 0),   // get(9) -> Some(99)
        (0, 21, 0),  // get(21) -> None
        (2, 13, 0),  // remove(13) -> ok (1)
        (2, 13, 0),  // remove(13) again -> fail (0)
        (0, 13, 0),  // get(13) -> None
        (1, 21, 55), // put(21, 55) -> now succeeds (1)
        (0, 21, 0),  // get(21) -> Some(55)
        (0, 5, 0),   // get(5) -> Some(11)
        (0, 17, 0),  // get(17) -> Some(44)
    ];

    let mut model: HashMap<u8, u8> = HashMap::new();
    let mut expected = Vec::new();
    let mut raw_reqs = Vec::new();
    for &(op, k, v) in &ops {
        raw_reqs.push(((op as u128) << 14) | ((k as u128) << 8) | (v as u128));
        match op {
            0 => match model.get(&k) {
                Some(&val) => expected.push((1u128 << 8) | (val as u128)),
                None => expected.push(0),
            },
            1 => {
                if model.contains_key(&k) || model.len() < 4 {
                    model.insert(k, v);
                    expected.push(1u128 << 8);
                } else {
                    expected.push(0);
                }
            }
            _ => {
                let ok = model.remove(&k).is_some() as u128;
                expected.push(ok << 8);
            }
        }
    }

    let got = run_pipe_server(src, "CamServer", 16, 9, raw_reqs, expected.len(), 2000, 0xC0FFEE);
    assert_eq!(got, expected);
}

#[test]
fn bram_ringbuf_proc_pop_early_return_and_nested_state() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

impl Option<`T>
    fun is_some (self) -> u1
        match self
            .Some _ => return 1'b1
            .None => return 1'b0

    fun unwrap_or (self, fallback: `T) -> `T
        match self
            .Some v => return v
            .None => return fallback

state BramRingBuf<`T, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, \"BramRingBuf N must be a power of 2 >= 2\")
    mem: #[impl(bram)] [`T; `N]
    head: u<@clog2(`N)> = @zeroed()
    tail: u<@clog2(`N)> = @zeroed()
    len: u<@bits(`N)> = @zeroed()

impl BramRingBuf<`T, `N>
    fun is_empty (self) -> u1
        return self.len == @zeroed()

    fun is_full (self) -> u1
        return self.len == `N

    fun push (inout self, val: `T) -> u1
        if self.is_full() then
            return 1'b0
        self.mem[self.tail] = val
        self.tail = self.tail + 1
        self.len = self.len + 1
        return 1'b1

    proc pop (inout self) -> Option<`T>
        if self.is_empty() then
            return .None
        let v = self.mem[self.head]
        self.head = self.head + 1
        self.len = self.len - 1
        return .Some(v)

state TrackedQueue<`T, `N>
    q: BramRingBuf<`T, `N>
    ops: u8 = 8'd0

impl TrackedQueue<`T, `N>
    fun enqueue (inout self, v: `T) -> u1
        self.ops = self.ops + 8'd1
        let ok = self.q.push(v)
        return ok

    proc dequeue (inout self) -> Option<`T>
        self.ops = self.ops + 8'd1
        let res = self.q.pop()
        return res

    fun op_count (self) -> u8
        return self.ops

-- req: [is_push:1 | val:8] (9 bits)
-- rsp: [ok:1 | ops:8 | val:8] (17 bits)
process QueueServer (req: buffer in u9, rsp: buffer out u17)
    var tq: TrackedQueue<u8, 4>
    loop
        let r = @rcv(req)
        let is_push: u1 = @slice(r, 8, 1)
        let val: u8 = @slice(r, 0, 8)
        if is_push then
            let ok = tq.enqueue(val)
            let cnt = tq.op_count()
            @send(rsp, (@zext(ok, 17) << 16) | (@zext(cnt, 17) << 8))
        else
            let got = tq.dequeue()
            let cnt = tq.op_count()
            let out: u17 = (@zext(got.is_some(), 17) << 16) | (@zext(cnt, 17) << 8) | @zext(got.unwrap_or(8'd0), 17)
            @send(rsp, out)
";

    let ops: Vec<(bool, u8)> = vec![
        (false, 0),  // pop empty -> None
        (true, 10),  // push 10 -> ok
        (true, 20),  // push 20 -> ok
        (true, 30),  // push 30 -> ok
        (true, 40),  // push 40 -> ok (full)
        (true, 50),  // push 50 -> fail
        (false, 0),  // pop -> 10
        (false, 0),  // pop -> 20
        (true, 60),  // push 60 -> ok (wrap!)
        (true, 70),  // push 70 -> ok
        (false, 0),  // pop -> 30
        (false, 0),  // pop -> 40
        (false, 0),  // pop -> 60
        (false, 0),  // pop -> 70
        (false, 0),  // pop -> None
    ];

    let mut q: VecDeque<u8> = VecDeque::new();
    let mut cnt = 0u8;
    let mut raw_reqs = Vec::new();
    let mut expected = Vec::new();
    for &(is_push, v) in &ops {
        raw_reqs.push(((is_push as u128) << 8) | (v as u128));
        cnt = cnt.wrapping_add(1);
        if is_push {
            let ok = if q.len() < 4 {
                q.push_back(v);
                1u128
            } else {
                0u128
            };
            expected.push((ok << 16) | ((cnt as u128) << 8));
        } else {
            match q.pop_front() {
                Some(val) => expected.push((1u128 << 16) | ((cnt as u128) << 8) | (val as u128)),
                None => expected.push((cnt as u128) << 8),
            }
        }
    }

    let got = run_pipe_server(src, "QueueServer", 9, 17, raw_reqs, expected.len(), 3000, 0x12345);
    assert_eq!(got, expected);
}

#[test]
fn proc_with_inner_loop_and_early_return_from_loop() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

impl Option<`T>
    fun is_some (self) -> u1
        match self
            .Some _ => return 1'b1
            .None => return 1'b0

    fun unwrap_or (self, fallback: `T) -> `T
        match self
            .Some v => return v
            .None => return fallback

state BramScan<`N>
    mem: #[impl(bram)] [u8; `N]
    count: u<@bits(`N)> = @zeroed()

impl BramScan<`N>
    fun append (inout self, v: u8) -> u1
        if self.count == `N then
            return 1'b0
        self.mem[@trunc(self.count, @clog2(`N))] = v
        self.count = self.count + 1
        return 1'b1

    proc find (self, target: u8) -> Option<u<@clog2(`N)>>
        var i: u<@bits(`N)> = @zeroed()
        loop
            if i == self.count then
                break
            let cur = self.mem[@trunc(i, @clog2(`N))]
            if cur == target then
                return .Some(@trunc(i, @clog2(`N)))
            i = i + 1
        return .None

-- req: [is_append:1 | val:8] (9 bits)
-- rsp: [ok:1 | idx:3] (4 bits)
process ScanServer (req: buffer in u9, rsp: buffer out u4)
    var s: BramScan<8>
    loop
        let r = @rcv(req)
        let is_append: u1 = @slice(r, 8, 1)
        let val: u8 = @slice(r, 0, 8)
        if is_append then
            let ok = s.append(val)
            @send(rsp, @zext(ok, 4) << 3)
        else
            let found = s.find(val)
            @send(rsp, (@zext(found.is_some(), 4) << 3) | @zext(found.unwrap_or(3'd0), 4))
";

    let raw_reqs = vec![
        42u128,            // find(42) on empty -> None
        (1u128 << 8) | 10, // append(10) -> idx 0
        (1u128 << 8) | 20, // append(20) -> idx 1
        (1u128 << 8) | 30, // append(30) -> idx 2
        20u128,            // find(20) -> Some(1)
        30u128,            // find(30) -> Some(2)
        99u128,            // find(99) -> None
    ];
    let expected = vec![
        0,          // None
        1 << 3,     // ok
        1 << 3,     // ok
        1 << 3,     // ok
        (1 << 3) | 1,
        (1 << 3) | 2,
        0,          // None
    ];

    let got = run_pipe_server(src, "ScanServer", 9, 4, raw_reqs, expected.len(), 3000, 0xBEEF);
    assert_eq!(got, expected);
}

#[test]
fn sequence_persistent_state_under_backpressure_and_bram_split() {
    // Part A: Mutable `state` with persistent register + lutram in a 2-stage `sequence`,
    // verified under irregular stall/backpressure (must update strictly once per item).
    let src_a = "\
state RunningSum
    acc: u16 = 16'd0
    hist: #[impl(lutram)] [u16; 8] = @zeroed()
    idx: u3 = 3'd0

impl RunningSum
    fun add (inout self, x: u16) -> u16
        self.acc = self.acc + x
        self.hist[self.idx] = self.acc
        self.idx = self.idx + 3'd1
        return self.acc

sequence AccumPipe (req: buffer in u16, rsp: buffer out u16)
    var sum: RunningSum
    let x = @rcv(req)
    let cur = sum.add(x)
    |||
    @send(rsp, cur)
";
    let inputs: Vec<u128> = vec![1, 2, 3, 4, 5, 10, 20, 30, 7, 8];
    let mut expected = Vec::new();
    let mut acc = 0u128;
    for &x in &inputs {
        acc += x;
        expected.push(acc);
    }
    // Use low consumer willingness (35%) to stress-test stalling without double-updates!
    let mut c = Circuit::new(src_a, "AccumPipe");
    let mut prod = Producer::new("req", 16, inputs);
    let mut cons = Consumer::new("rsp", 16);
    let mut rng = Lcg(0x5A5A);
    let mut got = Vec::new();
    for _ in 0..2000 {
        prod.offer(&mut c, rng.chance(80));
        if let Some(v) = cons.take(&mut c, rng.chance(35)) {
            got.push(v);
            if got.len() == expected.len() {
                break;
            }
        }
        c.tick();
    }
    assert_eq!(got, expected, "persistent state in sequence miscounted under backpressure");

    // Part B: Pipeline-split `fun read_slot` returning `self.mem[idx]` across `|||`
    // must compile cleanly into a 1-cycle BRAM read in stage 0 -> used in stage 1!
    let src_b = "\
state BramRom<`V, `N>
    mem: #[impl(bram)] [`V; `N]

impl BramRom<`V, `N>
    fun read_slot (self, idx: u<@clog2(`N)>) -> `V
        return self.mem[idx]

sequence LookupPipe (req: buffer in u4, rsp: buffer out u16)
    var rom: BramRom<u16, 16>
    let k = @rcv(req)
    let raw = rom.read_slot(k)
    |||
    @send(rsp, raw + 16'd1)
";
    let map = SourceMap::new("bram_split.ddl", src_b);
    let verilog = compile_to_verilog(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("compile failed:\n{}", map.render_all(&d)));
    assert!(verilog.contains("rom__mem"), "expected flattened BRAM name:\n{}", verilog);
}

#[test]
fn state_value_separation_and_timing_diagnostics() {
    // 1. State inside struct is refused.
    let err1 = compile_err(
        "\
state S
    x: u8 = 8'd0

struct Bad
    s: S

fun f (b: Bad) -> u8
    return 8'd0
",
    );
    assert!(err1.contains("state") && err1.contains("struct"), "got:\n{}", err1);

    // 2. State inside pipe is refused.
    let err2 = compile_err(
        "\
state S
    x: u8 = 8'd0

process Bad (p: buffer in S)
    loop
        let _ = @rcv(p)
",
    );
    assert!(err2.contains("state") && err2.contains("pipe"), "got:\n{}", err2);

    // 3. Copying a state container with `let` is refused.
    let err3 = compile_err(
        "\
state S
    x: u8 = 8'd0

process Bad (p: buffer in u8, q: buffer out u8)
    var s: S
    loop
        let v = @rcv(p)
        let copy = s
        @send(q, v)
",
    );
    assert!(err3.contains("state") && err3.contains("copied"), "got:\n{}", err3);

    // 4. `proc` method called in a `sequence` is refused.
    let err4 = compile_err(
        "\
state S
    mem: #[impl(bram)] [u8; 4]

impl S
    proc read (self, i: u2) -> u8
        let v = self.mem[i]
        return v

sequence Bad (a: buffer in u2, b: buffer out u8)
    var s: S
    let i = @rcv(a)
    let v = s.read(i)
    |||
    @send(b, v)
",
    );
    assert!(err4.contains("proc") && err4.contains("sequence"), "got:\n{}", err4);

    // 5. `proc` method called in expression position is refused.
    let err5 = compile_err(
        "\
state S
    mem: #[impl(bram)] [u8; 4]

impl S
    proc read (self, i: u2) -> u8
        let v = self.mem[i]
        return v

process Bad (a: buffer in u2, b: buffer out u8)
    var s: S
    loop
        let i = @rcv(a)
        @send(b, s.read(i))
",
    );
    assert!(err5.contains("proc") && err5.contains("statement"), "got:\n{}", err5);

    // 6. Non-tail BRAM read inside combinational `fun` method is refused.
    let err6 = compile_err(
        "\
state S
    mem: #[impl(bram)] [u8; 4]

impl S
    fun bad_read (self, i: u2) -> u8
        let v = self.mem[i]
        return v + 8'd1

process Bad (a: buffer in u2, b: buffer out u8)
    var s: S
    loop
        let i = @rcv(a)
        let v = s.bad_read(i)
        @send(b, v)
",
    );
    assert!(err6.contains("bram") && err6.contains("proc"), "got:\n{}", err6);

    // 7. Mutating `self.x` inside a read-only `self` method is refused.
    let err7 = compile_err(
        "\
state S
    x: u8 = 8'd0

impl S
    fun bad (self) -> u8
        self.x = self.x + 8'd1
        return self.x

process Bad (a: buffer in u8, b: buffer out u8)
    var s: S
    loop
        let _ = @rcv(a)
        let v = s.bad()
        @send(b, v)
",
    );
    assert!(err7.contains("inout self"), "got:\n{}", err7);

    // 8. Mutable state register touched in two stages of a `sequence` is refused.
    let err8 = compile_err(
        "\
state S
    x: u8 = 8'd0

impl S
    fun inc (inout self)
        self.x = self.x + 8'd1

    fun read (self) -> u8
        return self.x

sequence Bad (a: buffer in u8, b: buffer out u8)
    var s: S
    let _ = @rcv(a)
    s.inc()
    |||
    @send(b, s.read())
",
    );
    assert!(err8.contains("stage 0") && err8.contains("stage 1"), "got:\n{}", err8);

    // 9. State `@static_assert` failure reports custom message.
    let err9 = compile_err(
        "\
state Fixed<`N>
    @static_assert(`N <= 8, \"Fixed N too big\")
    x: u<`N> = @zeroed()

process Bad (a: buffer in u8, b: buffer out u8)
    var f: Fixed<16>
    loop
        let v = @rcv(a)
        @send(b, v)
",
    );
    assert!(err9.contains("Fixed N too big"), "got:\n{}", err9);
}

#[test]
fn lvt_bram_verilator_lint_and_formatter_on_state_containers() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

state BramRingBuf<`T, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, \"N must be pow2\")
    mem: #[impl(bram)] [`T; `N]
    head: u<@clog2(`N)> = @zeroed()
    tail: u<@clog2(`N)> = @zeroed()
    len: u<@bits(`N)> = @zeroed()

impl BramRingBuf<`T, `N>
    fun push (inout self, v: `T) -> u1
        if self.len == `N then
            return 1'b0
        self.mem[self.tail] = v
        self.tail = self.tail + 1
        self.len = self.len + 1
        return 1'b1

    proc pop (inout self) -> Option<`T>
        if self.len == @zeroed() then
            return .None
        let v = self.mem[self.head]
        self.head = self.head + 1
        self.len = self.len - 1
        return .Some(v)

process FifoTop (req: buffer in u9, rsp: buffer out Option<u8>)
    var q: BramRingBuf<u8, 8>
    loop
        let r = @rcv(req)
        if @slice(r, 8, 1) then
            let _ = q.push(@slice(r, 0, 8))
            @send(rsp, .None)
        else
            let got = q.pop()
            @send(rsp, got)
";
    let map = SourceMap::new("fifo_top.ddl", src);
    for lvt in [false, true] {
        let opts = EmitOptions { lvt_bram: lvt, ..EmitOptions::default() };
        let verilog = compile_to_verilog(&map, &opts)
            .unwrap_or_else(|d| panic!("compile (lvt={}) failed:\n{}", lvt, map.render_all(&d)));
        let code_lines: String = verilog
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!code_lines.contains("$clog2"));
        assert!(!code_lines.contains("'("));
        assert!(!code_lines.contains("function "));

        if let Some(verilator) = std::env::var_os("VERILATOR") {
            let tmp = std::env::temp_dir().join(format!("ddl_phase4_fifo_lvt_{}.v", lvt));
            std::fs::write(&tmp, &verilog).unwrap();
            let out = std::process::Command::new(&verilator)
                .args(["--lint-only", "-Wall", "examples/lint.vlt"])
                .arg(&tmp)
                .output()
                .expect("invoke verilator");
            let _ = std::fs::remove_file(&tmp);
            assert!(
                out.status.success(),
                "verilator -Wall (lvt={}) failed:\n{}\n{}",
                lvt,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    let messy = format!("{}  \n", src);
    match format_source(&messy) {
        Outcome::Changed(out) => {
            assert!(out.contains("state BramRingBuf<`T, `N>"));
            assert!(out.contains("proc pop (inout self)"));
        }
        other => panic!("expected Changed, got {:?}", other),
    }
}

#[test]
fn chained_state_calls_emit_non_fatal_warnings_with_branch_and_cycle_precision() {
    let base_state = "\
state RegBox
    val: u8 = 8'd0

impl RegBox
    fun read (self) -> u8
        return self.val

    fun bump (inout self, d: u8)
        self.val = self.val + d

    fun set (inout self, v: u8)
        self.val = v

state OuterBox
    inner: RegBox

impl OuterBox
    fun reset_all (inout self)
        self.inner.val = 8'd0
";

    // 1. Chained mutate->mutate and mutate->read in one cycle MUST warn (non-fatal).
    let bad_src = format!(
        "{}\n{}",
        base_state,
        concat!(
            "process Chained (a: buffer in u8, b: buffer in u8, o: buffer out u8)\n",
            "    var box: RegBox\n",
            "    loop\n",
            "        let (x, hx) = @try_rcv(a)\n",
            "        if hx then\n",
            "            box.bump(x)\n",
            "        let (y, hy) = @try_rcv(b)\n",
            "        if hy then\n",
            "            box.set(y)\n",
            "        let v = box.read()\n",
            "        let _ = @try_send(o, v)\n",
        )
    );
    let map = SourceMap::new("chained.ddl", &bad_src);
    let warnings = ddl::driver::check_with_warnings(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("chained warning must be non-fatal:\n{}", map.render_all(&d)));
    assert_eq!(warnings.len(), 2, "expected 2 warnings:\n{}", map.render_all(&warnings));
    assert!(warnings.iter().all(|w| w.severity == ddl::diag::Severity::Warning));
    let rendered = map.render_all(&warnings);
    assert!(
        rendered.contains("chained mutating state call `box.set(...)` after `box.bump(...)`"),
        "{}",
        rendered
    );
    assert!(
        rendered.contains("state read `box.read(...)` follows mutating call `box.set(...)`"),
        "{}",
        rendered
    );

    // 2. Read-before-mutate, mutually exclusive branches, distinct states,
    //    blocking cycle boundaries, early returns, and clean single-stage
    //    `sequence` read-before-mutate MUST NOT emit any warnings.
    let clean_src = format!(
        "{}\n{}",
        base_state,
        concat!(
            "impl RegBox\n",
            "    fun early_ret_mut (inout self, c: u1, x: u8)\n",
            "        if c then\n",
            "            self.bump(x)\n",
            "            return\n",
            "        self.set(x)\n",
            "\n",
            "process CleanProc (inp: buffer in u8, outp: buffer out u8)\n",
            "    var a: RegBox\n",
            "    var b: RegBox\n",
            "    loop\n",
            "        let x = @rcv(inp)\n",
            "        let r = a.read()\n",
            "        if x[0] then\n",
            "            a.bump(x)\n",
            "        else\n",
            "            a.set(x)\n",
            "        let rb = b.read()\n",
            "        @send(outp, r + rb)\n",
            "        let y = @rcv(inp)\n",
            "        let after_cycle = a.read()\n",
            "        b.early_ret_mut(y[0], y)\n",
            "        @send(outp, after_cycle + y)\n",
            "\n",
            "sequence CleanSeq (inp: buffer in u8, outp: buffer out u8)\n",
            "    var s: RegBox\n",
            "    let x = @rcv(inp)\n",
            "    let v = s.read()\n",
            "    s.bump(x)\n",
            "    |||\n",
            "    @send(outp, v + x)\n",
        )
    );
    let clean_map = SourceMap::new("clean.ddl", &clean_src);
    let clean_warnings = ddl::driver::check_with_warnings(&clean_map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("clean failed:\n{}", clean_map.render_all(&d)));
    assert!(
        clean_warnings.is_empty(),
        "expected 0 warnings for clean patterns, got:\n{}",
        clean_map.render_all(&clean_warnings)
    );

    // 3. Unrolled `for` loop mutating the same state >= 2 times and nested
    //    sub-state overlap MUST warn.
    let loop_and_nested_src = format!(
        "{}\n{}",
        base_state,
        concat!(
            "process LoopAndNested (inp: buffer in u8, outp: buffer out u8)\n",
            "    var b: RegBox\n",
            "    var o: OuterBox\n",
            "    loop\n",
            "        let x = @rcv(inp)\n",
            "        for i in 0..3\n",
            "            b.bump(x)\n",
            "        o.inner.bump(x)\n",
            "        o.reset_all()\n",
            "        @send(outp, x)\n",
        )
    );
    let ln_map = SourceMap::new("loop_nested.ddl", &loop_and_nested_src);
    let ln_warnings = ddl::driver::check_with_warnings(&ln_map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("loop_nested failed:\n{}", ln_map.render_all(&d)));
    let ln_rendered = ln_map.render_all(&ln_warnings);
    assert_eq!(ln_warnings.len(), 2, "expected 2 warnings:\n{}", ln_rendered);
    assert!(ln_rendered.contains("`b.bump(...)` after `b.bump(...)`"), "{}", ln_rendered);
    assert!(
        ln_rendered.contains("`o.reset_all(...)` after `o.inner.bump(...)`"),
        "{}",
        ln_rendered
    );
    assert!(ln_rendered.contains("`o.inner.val`"), "{}", ln_rendered);

    // 4. Disjoint leaf fields on the SAME `state` (and disjoint sibling
    //    sub-states) MUST NOT warn, while reading/mutating a shared field
    //    MUST warn and name the exact overlapping field(s).
    let disjoint_src = format!(
        "{}\n{}",
        base_state,
        concat!(
            "state DualCounters\n",
            "    rx: u8 = 8'd0\n",
            "    tx: u8 = 8'd0\n",
            "\n",
            "impl DualCounters\n",
            "    fun inc_rx (inout self, d: u8)\n",
            "        self.rx = self.rx + d\n",
            "    fun inc_tx (inout self, d: u8)\n",
            "        self.tx = self.tx + d\n",
            "    fun get_tx (self) -> u8\n",
            "        return self.tx\n",
            "    fun sum (self) -> u8\n",
            "        return self.rx + self.tx\n",
            "\n",
            "state PairBox\n",
            "    left: RegBox\n",
            "    right: RegBox\n",
            "\n",
            "process DisjointOk (inp: buffer in u8, outp: buffer out u8)\n",
            "    var dc: DualCounters\n",
            "    var pb: PairBox\n",
            "    loop\n",
            "        let x = @rcv(inp)\n",
            "        dc.inc_rx(x)\n",
            "        let tx_before = dc.get_tx()\n",
            "        dc.inc_tx(x)\n",
            "        pb.left.bump(x)\n",
            "        pb.right.bump(x)\n",
            "        @send(outp, tx_before)\n",
        )
    );
    let disj_map = SourceMap::new("disjoint.ddl", &disjoint_src);
    let disj_warnings = ddl::driver::check_with_warnings(&disj_map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("disjoint failed:\n{}", disj_map.render_all(&d)));
    assert!(
        disj_warnings.is_empty(),
        "expected 0 warnings for disjoint fields/sub-states, got:\n{}",
        disj_map.render_all(&disj_warnings)
    );

    let shared_src = format!(
        "{}\n{}",
        disjoint_src,
        concat!(
            "process SharedOverlap (inp: buffer in u8, outp: buffer out u8)\n",
            "    var dc: DualCounters\n",
            "    loop\n",
            "        let x = @rcv(inp)\n",
            "        dc.inc_rx(x)\n",
            "        dc.inc_tx(x)\n",
            "        let s = dc.sum()\n",
            "        @send(outp, s)\n",
        )
    );
    let shared_map = SourceMap::new("shared.ddl", &shared_src);
    let shared_warnings = ddl::driver::check_with_warnings(&shared_map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("shared failed:\n{}", shared_map.render_all(&d)));
    let shared_rendered = shared_map.render_all(&shared_warnings);
    assert_eq!(
        shared_warnings.len(),
        1,
        "expected exactly 1 warning (on dc.sum reading both mutated fields):\n{}",
        shared_rendered
    );
    assert!(shared_rendered.contains("`dc.sum(...)`"), "{}", shared_rendered);
    assert!(shared_rendered.contains("`dc.rx`, `dc.tx`"), "{}", shared_rendered);

    // 5. CLI `ddl check` surfaces warnings on stderr and exits 0.
    let tmp = std::env::temp_dir().join("ddl_state_chain_warn_cli.ddl");
    std::fs::write(&tmp, &bad_src).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ddl"))
        .arg("check")
        .arg(&tmp)
        .output()
        .expect("invoke ddl check");
    let _ = std::fs::remove_file(&tmp);
    assert!(out.status.success(), "ddl check must succeed on warnings");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("warning:"), "expected warning on stderr, got:\n{}", stderr);
}
