//! End-to-end compile-time function evaluation (CTFE), arbitrary-width `BitVal`
//! resets, `SemaDb` query diagnostics, `--const-steps` fuel control, Tier A
//! eager checking, and regression tests for the three pre-existing reset bugs.

mod common;

use std::process::Command;

use ddl::diag::SourceMap;
use ddl::driver::{check, compile_to_verilog};
use ddl::source::load_program;
use ddl::verilog::EmitOptions;

fn compile_with_opts(src: &str, opts: &EmitOptions) -> String {
    let map = SourceMap::new("t.ddl", src);
    match compile_to_verilog(&map, opts) {
        Ok(v) => v,
        Err(diags) => panic!("compile failed:\n{}", map.render_all(&diags)),
    }
}

fn compile(src: &str) -> String {
    compile_with_opts(src, &EmitOptions::default())
}

fn compile_err_with_opts(src: &str, opts: &EmitOptions) -> String {
    let map = SourceMap::new("t.ddl", src);
    match compile_to_verilog(&map, opts) {
        Ok(v) => panic!("expected failure, got:\n{}", v),
        Err(diags) => map.render_all(&diags),
    }
}

fn compile_err(src: &str) -> String {
    compile_err_with_opts(src, &EmitOptions::default())
}

fn compile_with_std(src: &str) -> String {
    let tmp = std::env::temp_dir().join(format!(
        "ddl_ctfe_test_{}_{}.ddl",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&tmp, src).unwrap();
    let (map, load_diags) = load_program(
        &[tmp.to_string_lossy().to_string()],
        vec![std::path::PathBuf::from(".")],
    )
    .unwrap_or_else(|e| {
        let _ = std::fs::remove_file(&tmp);
        panic!("load_program failed: {}", e);
    });
    let _ = std::fs::remove_file(&tmp);
    assert!(load_diags.is_empty(), "load diags: {}", map.render_all(&load_diags));
    match compile_to_verilog(&map, &EmitOptions::default()) {
        Ok(v) => v,
        Err(diags) => panic!("compile failed:\n{}", map.render_all(&diags)),
    }
}

#[test]
fn fun_in_const_types_enum_tag_array_for_loop_and_resets() {
    let src = concat!(
        "fun width_of (lanes: u8) -> u8\n",
        "  return @trunc(lanes * 8'd2, 8)\n",
        "\n",
        "fun pow2_u8 (exp: u8) -> u8\n",
        "  return 8'd2 ** exp\n",
        "\n",
        "fun make_seed (base: u8, n: u8) -> u8\n",
        "  var acc: u8 = base\n",
        "  for i in 0..4\n",
        "    acc = acc + n\n",
        "  return acc\n",
        "\n",
        "const W = width_of(8'd4)\n",
        "const DEPTH = pow2_u8(8'd3)\n",
        "const INIT = make_seed(8'd10, 8'd3)\n",
        "\n",
        "enum Mode: u<width_of(8'd1)>\n",
        "  M_IDLE = 0\n",
        "  M_RUN = 1\n",
        "  M_DONE = 2\n",
        "\n",
        "process p (src: buffer in u<W>, o: buffer out u<W>)\n",
        "  var acc: u<W> = INIT\n",
        "  var tbl: #[impl(lutram)] [u<W>; DEPTH] = make_seed(8'd1, 8'd2)\n",
        "  var mode: Mode = Mode::M_RUN\n",
        "  loop\n",
        "    let (x, ok) = @try_rcv(src)\n",
        "    var sum: u<W> = acc\n",
        "    for k in 0..width_of(8'd2)\n",
        "      sum = sum + tbl[@trunc(x, 3)]\n",
        "    if ok then\n",
        "      acc = sum\n",
        "      mode = Mode::M_DONE\n",
        "    let _s = @try_send(o, if mode == Mode::M_DONE then acc else 8'd0)\n",
    );
    let v = compile(src);
    // INIT = 10 + 4*3 = 22 (8'h16), memory reset = 1 + 4*2 = 9 (8'd9), Mode::M_RUN = 2'd1.
    assert!(v.contains("v_acc <= 8'h16;"), "expected folded reg reset 22:\n{}", v);
    assert!(v.contains("v_tbl[v_tbl_ix] <= 8'd9;"), "expected folded mem reset 9:\n{}", v);
    assert!(v.contains("v_mode <= 2'd1;"), "expected Mode::M_RUN reset:\n{}", v);
    assert!(v.contains("reg [7:0] v_tbl [0:7];"), "expected DEPTH=8 memory:\n{}", v);
    // CTFE-only helper `pow2_u8` uses `**` and must not fail hardware lowering or leak as a module.
    assert!(!v.contains("module pow2_u8"), "CTFE helper must not be emitted:\n{}", v);
}

#[test]
fn stdlib_bitset_lru_and_tree_plru_ctfe_resets_and_circuit_sim() {
    let src = concat!(
        "import \"std/bitset.ddl\"\n",
        "import \"std/lru.ddl\"\n",
        "\n",
        "fun bs_bits (lanes: u8) -> u8\n",
        "  return @trunc(lanes * 8'd8, 8)\n",
        "\n",
        "const EMPTY_BS = BitSet::<32>::empty()\n",
        "const FULL_BS = BitSet::<32>::full()\n",
        "const EMPTY_LRU = Lru::<4>::empty()\n",
        "const EMPTY_PLRU = TreePlru::<8>::empty()\n",
        "\n",
        "process p (src: buffer in u5, o: buffer out u32)\n",
        "  var busy: BitSet<bs_bits(8'd4)> = BitSet::<32>::empty()\n",
        "  var full: BitSet<32> = FULL_BS\n",
        "  var lru: Lru<4> = Lru::<4>::empty()\n",
        "  var plru: TreePlru<8> = TreePlru::<8>::empty()\n",
        "  loop\n",
        "    let (idx, ok) = @try_rcv(src)\n",
        "    if ok then\n",
        "      busy.set(idx)\n",
        "      full.clear(idx)\n",
        "      lru.touch(@trunc(idx, 2))\n",
        "      plru.touch(@trunc(idx, 3))\n",
        "    let _s = @try_send(o, (busy.bits ^ full.bits) | @zext(lru.victim(), 32) | @zext(plru.victim(), 32))\n",
    );
    let v = compile_with_std(src);
    assert!(v.contains("v_busy <= 32'd0;"), "{}", v);
    assert!(v.contains("v_full <= 32'hFFFFFFFF;"), "{}", v);
    assert!(v.contains("v_lru <= 16'd0;"), "{}", v);
    assert!(v.contains("v_plru <= 7'd0;"), "{}", v);

    // Inline minimal BitSet simulator check via `common::Circuit`.
    let sim_src = concat!(
        "struct BitSet8\n",
        "  bits: u8\n",
        "impl BitSet8\n",
        "  fun empty () -> BitSet8\n",
        "    return BitSet8(@zeroed())\n",
        "  fun full () -> BitSet8\n",
        "    let z: u8 = @zeroed()\n",
        "    return BitSet8(~z)\n",
        "  fun set (inout self, i: u3)\n",
        "    self.bits = self.bits | (8'd1 << i)\n",
        "fun init_mask () -> BitSet8\n",
        "  var b: BitSet8 = BitSet8::empty()\n",
        "  b.set(3'd1)\n",
        "  b.set(3'd5)\n",
        "  return b\n",
        "process p (src: buffer in u3, o: buffer out u8)\n",
        "  var m: BitSet8 = init_mask()\n",
        "  var f: BitSet8 = BitSet8::full()\n",
        "  loop\n",
        "    let (i, ok) = @try_rcv(src)\n",
        "    if ok then\n",
        "      m.set(i)\n",
        "    let _s = @try_send(o, m.bits & f.bits)\n",
    );
    let c = common::Circuit::new(sim_src, "p");
    // Check register reset values directly: m = (1<<1)|(1<<5) = 0x22, f = 0xFF.
    let m_ix = c.m.regs.iter().position(|r| r.name == "m").unwrap();
    let f_ix = c.m.regs.iter().position(|r| r.name == "f").unwrap();
    assert_eq!(c.regs[m_ix], 0x22);
    assert_eq!(c.regs[f_ix], 0xFF);
}

#[test]
fn wide_struct_and_strict_enum_resets_exceeding_128_bits() {
    let src = concat!(
        "enum State: u2\n",
        "  S_INIT = 2'd1\n",
        "  S_ACTIVE = 2'd2\n",
        "struct Wide\n",
        "  st: State\n",
        "  hi: u64\n",
        "  mid: u64\n",
        "  lo: u64\n",
        "fun make_wide () -> Wide\n",
        "  return Wide(State::S_INIT, 64'h0123456789ABCDEF, 64'hFEDCBA9876543210, 64'h0000000000000042)\n",
        "process p (src: buffer in u1, o: buffer out Wide)\n",
        "  var w: Wide = make_wide()\n",
        "  var mem: #[impl(lutram)] [Wide; 4] = make_wide()\n",
        "  loop\n",
        "    let (x, ok) = @try_rcv(src)\n",
        "    if ok then\n",
        "      w.st = if x then State::S_ACTIVE else State::S_INIT\n",
        "    let _s = @try_send(o, if x then w else mem[2'd0])\n",
    );
    let v = compile(src);
    let expected = "194'h10123456789ABCDEFFEDCBA98765432100000000000000042";
    assert!(v.contains(&format!("v_w <= {};", expected)), "wide reg reset:\n{}", v);
    assert!(
        v.contains(&format!("v_mem[v_mem_ix] <= {};", expected)),
        "wide mem reset:\n{}",
        v
    );
}

#[test]
fn ctfe_inout_helper_nested_calls_match_if_and_for() {
    let src = concat!(
        "enum Op: u2\n",
        "  ADD = 2'd0\n",
        "  SUB = 2'd1\n",
        "  XOR = 2'd2\n",
        "fun apply_step (acc: inout u16, op: Op, delta: u16)\n",
        "  match op\n",
        "    .ADD =>\n",
        "      acc = acc + delta\n",
        "    .SUB =>\n",
        "      acc = acc - delta\n",
        "    .XOR =>\n",
        "      acc = acc ^ delta\n",
        "fun compute_reset () -> u16\n",
        "  var v: u16 = 16'd10\n",
        "  for i in 0..4\n",
        "    if (i % 2) == 0 then\n",
        "      apply_step(v, Op::ADD, 16'd5)\n",
        "    else\n",
        "      apply_step(v, Op::SUB, 16'd2)\n",
        "  apply_step(v, Op::XOR, 16'h00FF)\n",
        "  return v\n",
        "process p (src: buffer in u16, o: buffer out u16)\n",
        "  var r: u16 = compute_reset()\n",
        "  loop\n",
        "    let (x, ok) = @try_rcv(src)\n",
        "    if ok then\n",
        "      r = x\n",
        "    let _s = @try_send(o, r)\n",
    );
    // Start 10 -> +5(15) -> -2(13) -> +5(18) -> -2(16) -> ^0xFF = 0xEF (239)
    let v = compile(src);
    assert!(v.contains("v_r <= 16'hEF;"), "expected 0xEF reset:\n{}", v);
}

#[test]
fn ctfe_assert_succeeds_without_runtime_error_and_fails_on_false() {
    let ok_src = concat!(
        "fun checked_seed (n: u8) -> u8\n",
        "  @assert(n > 8'd0, \"seed must be positive\")\n",
        "  return n + 8'd1\n",
        "process p (src: buffer in u8, o: buffer out u8)\n",
        "  var r: u8 = checked_seed(8'd7)\n",
        "  loop\n",
        "    let (x, ok) = @try_rcv(src)\n",
        "    if ok then\n",
        "      r = x\n",
        "    let _s = @try_send(o, r)\n",
    );
    let v = compile(ok_src);
    assert!(v.contains("v_r <= 8'd8;"), "{}", v);
    assert!(
        !v.contains("$error") && !v.contains("$fatal"),
        "compile-time @assert must not leak runtime $error into Verilog:\n{}",
        v
    );

    let fail_assert = concat!(
        "fun checked_seed (n: u8) -> u8\n",
        "  @assert(n > 8'd0, \"boom_assert\")\n",
        "  return n\n",
        "process p (src: buffer in u8, o: buffer out u8)\n",
        "  var r: u8 = checked_seed(8'd0)\n",
        "  loop\n",
        "    let (x, ok) = @try_rcv(src)\n",
        "    let _s = @try_send(o, if ok then x else r)\n",
    );
    let err = compile_err(fail_assert);
    assert!(err.contains("boom_assert"), "{}", err);

    let fail_fatal = concat!(
        "fun bad_fatal () -> u8\n",
        "  @fatal(1'b0, \"boom_fatal\")\n",
        "  return 8'd0\n",
        "const X = bad_fatal()\n",
        "fun f (o: out u8)\n",
        "  o = X\n",
    );
    let err2 = compile_err(fail_fatal);
    assert!(err2.contains("boom_fatal"), "{}", err2);
}

#[test]
fn const_steps_fuel_limit_via_options_and_cli_flag() {
    let src = concat!(
        "fun work () -> u16\n",
        "  var acc: u16 = 16'd0\n",
        "  for i in 0..32\n",
        "    acc = acc + 16'd1\n",
        "  return acc\n",
        "const K = work()\n",
        "fun f (o: out u16)\n",
        "  o = K\n",
    );
    let low_opts = EmitOptions { max_const_steps: 20, ..EmitOptions::default() };
    let err = compile_err_with_opts(src, &low_opts);
    assert!(err.contains("step limit") || err.contains("--const-steps"), "{}", err);

    let high_opts = EmitOptions { max_const_steps: 10_000, ..EmitOptions::default() };
    let v = compile_with_opts(src, &high_opts);
    assert!(v.contains("16'h20"), "{}", v);

    // Also test the CLI `--const-steps` flag end-to-end on `ddl check`.
    let tmp = std::env::temp_dir().join(format!("ddl_cli_steps_{}.ddl", std::process::id()));
    std::fs::write(&tmp, src).unwrap();
    let exe = env!("CARGO_BIN_EXE_ddl");

    let fail_out = Command::new(exe)
        .args(["check", "--const-steps", "20"])
        .arg(&tmp)
        .output()
        .expect("spawn ddl");
    assert!(!fail_out.status.success(), "expected failure with --const-steps 20");
    let stderr = String::from_utf8_lossy(&fail_out.stderr);
    assert!(stderr.contains("step limit") || stderr.contains("--const-steps"), "{}", stderr);

    let ok_out = Command::new(exe)
        .args(["check", "--const-steps", "10000"])
        .arg(&tmp)
        .output()
        .expect("spawn ddl");
    let _ = std::fs::remove_file(&tmp);
    assert!(
        ok_out.status.success(),
        "expected success with --const-steps 10000, stderr:\n{}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
}

#[test]
fn ctfe_errors_cycles_div_zero_oob_slice_runtime_pow_and_tier_a() {
    // 1. Mutual const cycle.
    let e_const = compile_err("const A = B\nconst B = A\nfun f (o: out u8)\n  o = 8'd0\n");
    assert!(e_const.contains("cycle"), "{}", e_const);

    // 2. Recursive fun cycle in const.
    let e_rec = compile_err(concat!(
        "fun rec (x: u8) -> u8\n",
        "  return rec(x)\n",
        "const K = rec(8'd1)\n",
        "fun f (o: out u8)\n",
        "  o = K\n",
    ));
    assert!(e_rec.contains("cycle") || e_rec.contains("calls itself"), "{}", e_rec);

    // 3. Cyclic type alias.
    let e_alias = compile_err("type A = B\ntype B = A\nfun f (x: A, o: out u8)\n  o = 8'd0\n");
    assert!(e_alias.contains("cycle"), "{}", e_alias);

    // 4. Div by zero inside CTFE fun.
    let e_div = compile_err(concat!(
        "fun boom (x: u8) -> u8\n",
        "  return 8'd10 / x\n",
        "const K = boom(8'd0)\n",
        "fun f (o: out u8)\n",
        "  o = K\n",
    ));
    assert!(e_div.contains("zero"), "{}", e_div);

    // 5. OOB dynamic @slice inside CTFE fun.
    let e_slice = compile_err(concat!(
        "fun bad_slice (base: u4) -> u4\n",
        "  let v: u8 = 8'hAB\n",
        "  return @slice(v, base, 4)\n",
        "const K = bad_slice(4'd6)\n",
        "fun f (o: out u4)\n",
        "  o = K\n",
    ));
    assert!(e_slice.contains("out of bounds") || e_slice.contains("runs past"), "{}", e_slice);

    // 6. Runtime `**` is rejected cleanly.
    let e_pow = compile_err("fun f (a: u8, b: u8, o: out u8)\n  o = a ** b\n");
    assert!(e_pow.contains("constant"), "{}", e_pow);

    // 7. Tier A eager checking catches type error in uncalled concrete `impl` method.
    let e_tier_a = compile_err(concat!(
        "struct S\n",
        "  x: u8\n",
        "impl S\n",
        "  fun unused_bad (self) -> u8\n",
        "    return 16'd1\n",
        "fun main (s: S, o: out u8)\n",
        "  o = s.x\n",
    ));
    assert!(e_tier_a.contains("`u8`") && e_tier_a.contains("`u16`"), "{}", e_tier_a);
}

#[test]
fn regression_three_latent_reset_bugs_are_fixed() {
    // Latent bug 1: `var x: u1 = @try_send(o, 8'd0)` must produce a clean
    // diagnostic without panicking on `pipe.sent`/`pipe.fired`.
    let err1 = compile_err(concat!(
        "process p (src: buffer in u8, o: buffer out u8)\n",
        "  var x: u1 = @try_send(o, 8'd0)\n",
        "  loop\n",
        "    let (v, ok) = @try_rcv(src)\n",
        "    let _s = @try_send(o, if ok & x then v else 8'd0)\n",
    ));
    assert!(err1.contains("must be a constant"), "{}", err1);

    // Latent bug 2: `@assert(1'b0, ...)` inside a reset `fun` fails at compile
    // time (instead of silently leaking a runtime `$error`).
    let err2 = compile_err(concat!(
        "fun bad_init () -> u8\n",
        "  @assert(1'b0, \"reset_assert_fired\")\n",
        "  return 8'd1\n",
        "process p (src: buffer in u8, o: buffer out u8)\n",
        "  var r: u8 = bad_init()\n",
        "  loop\n",
        "    let (v, ok) = @try_rcv(src)\n",
        "    let _s = @try_send(o, if ok then v else r)\n",
    ));
    assert!(err2.contains("reset_assert_fired"), "{}", err2);

    // Latent bug 3: bad `state` field reset points at the exact `state` field line, not EOF.
    let src3 = concat!(
        "state Holder\n",
        "  ok_field: u8 = 8'd0\n",
        "  bad_field: u8 = 16'd1\n",
        "\n",
        "process p (src: buffer in u8, o: buffer out u8)\n",
        "  var h: Holder\n",
        "  loop\n",
        "    let (v, ok) = @try_rcv(src)\n",
        "    let _s = @try_send(o, if ok then v else h.ok_field)\n",
    );
    let map = SourceMap::new("t.ddl", src3);
    let diags = check(&map, &EmitOptions::default()).expect_err("expected state reset error");
    let rendered = map.render_all(&diags);
    assert!(
        rendered.contains("t.ddl:3:"),
        "state field reset error must point to line 3 (bad_field), not EOF:\n{}",
        rendered
    );
}
