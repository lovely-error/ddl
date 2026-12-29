// Phase 1: `-> T` return values, early `return`, scoped & qualified enum
// variants, `const` / `type` aliases, computed scalar widths `u<expr>`/`i<expr>`,
// and compile-time intrinsics (`@clog2`, `@bits`, `@width`, `@is_pow2`,
// `@static_assert`).

mod common;

use common::Circuit;
use ddl::diag::SourceMap;
use ddl::driver::compile_to_verilog;
use ddl::verilog::EmitOptions;

fn compile(src: &str) -> String {
    let map = SourceMap::new("t.ddl", src);
    match compile_to_verilog(&map, &EmitOptions::default()) {
        Ok(v) => v,
        Err(diags) => panic!("compile failed:\n{}", map.render_all(&diags)),
    }
}

fn compile_err(src: &str) -> String {
    let map = SourceMap::new("t.ddl", src);
    match compile_to_verilog(&map, &EmitOptions::default()) {
        Ok(v) => panic!("expected failure, got:\n{}", v),
        Err(diags) => map.render_all(&diags),
    }
}

// ---- `-> T` return values and early `return` -----------------------------

#[test]
fn arrow_return_type_lowers_to_result_port_and_inlines() {
    let src = concat!(
        "fun add1 (x: u8) -> u8\n",
        "  return x + 8'd1\n",
        "\n",
        "fun add2 (x: u8) -> u8\n",
        "  return add1(add1(x))\n",
    );
    let v = compile(src);
    assert!(v.contains("output [7:0] result"), "{}", v);

    let mut c = Circuit::new(src, "add2");
    for x in [0u128, 1, 10, 254, 255] {
        c.set("x", x);
        assert_eq!(c.out("result"), (x + 2) & 0xFF);
    }
}

#[test]
fn early_return_guards_subsequent_statements_and_inout_mutations() {
    let src = concat!(
        "fun clamp_and_bump (x: inout u8, limit: u8) -> u1\n",
        "  if x >= limit then\n",
        "    return 1'b0\n",
        "  x = x + 8'd1\n",
        "  return 1'b1\n",
        "\n",
        "fun test_it (init: u8, limit: u8, out_x: out u8, out_ok: out u1)\n",
        "  var acc: u8 = init\n",
        "  let ok = clamp_and_bump(acc, limit)\n",
        "  out_x = acc\n",
        "  out_ok = ok\n",
    );
    let mut c = Circuit::new(src, "test_it");

    c.set("init", 5);
    c.set("limit", 10);
    assert_eq!(c.out("out_ok"), 1);
    assert_eq!(c.out("out_x"), 6);

    // At the limit, the early return MUST skip `x = x + 1`.
    c.set("init", 10);
    c.set("limit", 10);
    assert_eq!(c.out("out_ok"), 0);
    assert_eq!(c.out("out_x"), 10);
}

#[test]
fn early_return_inside_unrolled_for_loop_picks_first_match() {
    let src = concat!(
        "fun find_first (arr: [u8; 4], key: u8) -> u3\n",
        "  for i in 0..4\n",
        "    if arr[i] == key then\n",
        "      return i\n",
        "  return 3'd7\n",
    );
    let mut c = Circuit::new(src, "find_first");
    // Packed array [slot3, slot2, slot1, slot0] = [0xAA, 0x22, 0x22, 0x11]
    let packed = (0xAAu128 << 24) | (0x22u128 << 16) | (0x22u128 << 8) | 0x11u128;
    c.set("arr", packed);

    c.set("key", 0x11);
    assert_eq!(c.out("result"), 0);
    // Duplicate 0x22 at indices 1 and 2: first match (1) must win.
    c.set("key", 0x22);
    assert_eq!(c.out("result"), 1);
    c.set("key", 0xAA);
    assert_eq!(c.out("result"), 3);
    c.set("key", 0xFF);
    assert_eq!(c.out("result"), 7);
}

#[test]
fn missing_return_on_a_branch_is_refused() {
    let err = compile_err(concat!(
        "fun bad (c: u1) -> u8\n",
        "  if c then\n",
        "    return 8'd1\n",
    ));
    assert!(err.contains("does not return a value on every path"), "{}", err);
}

#[test]
fn combining_arrow_return_and_out_param_is_refused() {
    let err = compile_err(concat!(
        "fun bad (x: u8, o: out u8) -> u8\n",
        "  o = x\n",
        "  return x\n",
    ));
    assert!(err.contains("both a `->` return type and an `out` parameter"), "{}", err);
}

#[test]
fn discarding_arrow_return_requires_explicit_let_underscore() {
    let err = compile_err(concat!(
        "fun bump (x: inout u8) -> u1\n",
        "  x = x + 8'd1\n",
        "  return 1'b1\n",
        "fun caller (a: u8) -> u8\n",
        "  var v: u8 = a\n",
        "  bump(v)\n",
        "  return v\n",
    ));
    assert!(err.contains("returns a value, so its result needs binding"), "{}", err);

    // Explicit `let _ = bump(v)` is accepted and preserves the `inout` mutation.
    let src = concat!(
        "fun bump (x: inout u8) -> u1\n",
        "  x = x + 8'd1\n",
        "  return 1'b1\n",
        "fun caller (a: u8) -> u8\n",
        "  var v: u8 = a\n",
        "  let _ = bump(v)\n",
        "  return v\n",
    );
    let mut c = Circuit::new(src, "caller");
    c.set("a", 41);
    assert_eq!(c.out("result"), 42);
}

#[test]
fn inout_call_inside_expression_is_refused() {
    let err = compile_err(concat!(
        "fun bump (x: inout u8) -> u8\n",
        "  x = x + 8'd1\n",
        "  return x\n",
        "fun caller (a: u8) -> u8\n",
        "  var v: u8 = a\n",
        "  return bump(v) + 8'd1\n",
    ));
    assert!(err.contains("must be called as a statement"), "{}", err);
}

// ---- Scoped & qualified enum variants ------------------------------------

#[test]
fn two_enums_can_share_variant_names_and_use_qualified_or_dot_syntax() {
    let src = concat!(
        "enum OptU8\n",
        "  None\n",
        "  Some(u8)\n",
        "\n",
        "enum OptU16\n",
        "  None\n",
        "  Some(u16)\n",
        "\n",
        "fun widen_opt (x: OptU8) -> OptU16\n",
        "  match x\n",
        "    .None =>\n",
        "      return .None\n",
        "    .Some v =>\n",
        "      return .Some(@zext(v, 16))\n",
        "\n",
        "fun demo (take: u1, v: u8) -> OptU16\n",
        "  let a: OptU8 = if take then OptU8::Some(v) else .None\n",
        "  return widen_opt(a)\n",
    );
    let v = compile(src);
    assert!(v.contains("output [16:0] result"), "{}", v);

    let mut c = Circuit::new(src, "demo");
    c.set("take", 0);
    c.set("v", 0xAB);
    assert_eq!(c.out("result"), 0); // tag=0 (None), payload=0

    c.set("take", 1);
    c.set("v", 0xAB);
    assert_eq!(c.out("result"), (1u128 << 16) | 0xAB); // tag=1 (Some), payload=0x00AB
}

#[test]
fn dot_variant_works_in_process_send_and_comparisons() {
    let src = concat!(
        "enum OptU8\n",
        "  None\n",
        "  Some(u8)\n",
        "enum Mode: u2\n",
        "  Idle\n",
        "  Busy\n",
        "\n",
        "process p (src: buffer in u8, dst: buffer out OptU8)\n",
        "  var mode: Mode = .Idle\n",
        "  loop\n",
        "    let x = @rcv(src)\n",
        "    if mode == .Idle then\n",
        "      mode = .Busy\n",
        "      @send(dst, .Some(x))\n",
        "    else\n",
        "      mode = .Idle\n",
        "      @send(dst, .None)\n",
    );
    let v = compile(src);
    assert!(v.contains("dst_data"), "{}", v);
}

#[test]
fn ambiguous_unqualified_variant_without_context_is_diagnosed() {
    let err = compile_err(concat!(
        "enum A\n",
        "  None\n",
        "  Val(u8)\n",
        "enum B\n",
        "  None\n",
        "  Val(u16)\n",
        "fun f () -> u8\n",
        "  let x = None\n",
        "  return 8'd0\n",
    ));
    assert!(err.contains("more than one enum"), "{}", err);
    assert!(err.contains("qualify it as"), "{}", err);
}

#[test]
fn duplicate_variant_in_same_enum_is_still_refused() {
    let err = compile_err(concat!(
        "enum E\n",
        "  A\n",
        "  A\n",
        "fun f () -> u1\n",
        "  return 1'b0\n",
    ));
    assert!(err.contains("declared more than once in `E`"), "{}", err);
}

// ---- `const`, `type` aliases, `u<expr>`, and compile-time intrinsics -----

#[test]
fn const_type_aliases_computed_widths_and_compile_time_intrinsics() {
    let src = concat!(
        "const DEPTH = 16\n",
        "const IDX_W = @clog2(DEPTH)\n",
        "const CNT_W = @bits(DEPTH)\n",
        "const WORD_W = @width(pair_t)\n",
        "@static_assert(@is_pow2(DEPTH), \"DEPTH must be a power of two\")\n",
        "@static_assert(IDX_W == 4)\n",
        "@static_assert(CNT_W == 5)\n",
        "@static_assert(WORD_W == 24)\n",
        "\n",
        "type idx_t = u<IDX_W>\n",
        "type cnt_t = u<@clog2(DEPTH) + 1>\n",
        "type signed_w = i<@width([u8; 2])>\n",
        "\n",
        "struct pair_t\n",
        "  @static_assert(DEPTH >= 2, \"need at least 2 slots\")\n",
        "  hi: u8\n",
        "  lo: u16\n",
        "\n",
        "fun make_idx (x: idx_t, s: signed_w) -> cnt_t\n",
        "  const ONE = 1\n",
        "  @static_assert(@width(idx_t) == 4)\n",
        "  let _ = s\n",
        "  return @zext(x, @clog2(DEPTH) + 1) + ONE\n",
    );
    let v = compile(src);
    assert!(v.contains("input  [3:0]"), "{}", v);
    assert!(v.contains("input  signed [15:0] s,"), "{}", v);
    assert!(v.contains("output [4:0]"), "{}", v);
    assert!(v.contains("result"), "{}", v);

    let mut c = Circuit::new(src, "make_idx");
    c.set("x", 15);
    c.set("s", 0);
    assert_eq!(c.out("result"), 16);
}

#[test]
fn static_assert_failure_reports_custom_message() {
    let err = compile_err(concat!(
        "const N = 6\n",
        "@static_assert(@is_pow2(N), \"capacity N must be a power of two\")\n",
        "fun f () -> u1\n",
        "  return 1'b0\n",
    ));
    assert!(err.contains("capacity N must be a power of two"), "{}", err);
}

#[test]
fn clog2_zero_and_zero_computed_width_are_refused() {
    let err1 = compile_err(concat!(
        "const W = @clog2(0)\n",
        "fun f () -> u1\n",
        "  return 1'b0\n",
    ));
    assert!(err1.contains("@clog2(0)"), "{}", err1);

    let err2 = compile_err(concat!(
        "fun f (x: u<@clog2(1)>) -> u1\n",
        "  return 1'b0\n",
    ));
    assert!(err2.contains("invalid width"), "{}", err2);
}

#[test]
fn formatter_preserves_phase1_constructs() {
    let src = concat!(
        "const N = 8\n",
        "type idx_t = u<@clog2(N)>\n",
        "@static_assert(@is_pow2(N), \"pow2\")\n",
        "enum Opt\n",
        "  None\n",
        "  Some(idx_t)\n",
        "fun f (x: idx_t) -> Opt\n",
        "  return .Some(x)\n",
    );
    assert_eq!(ddl::fmt::format_source(src), ddl::fmt::Outcome::Unchanged);
}
