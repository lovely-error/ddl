// Tests for the strict enum-domain invariant and the `@try_cast(Enum, raw)`
// primitive: end-to-end behavioural simulation and negative diagnostics.

mod common;

use common::Circuit;
use common::salt::{Consumer, Producer};
use ddl::diag::SourceMap;
use ddl::driver::{check, compile_to_verilog};
use ddl::verilog::EmitOptions;

fn compile_ok(src: &str) -> String {
    let map = SourceMap::new("t.ddl", src);
    compile_to_verilog(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("expected compile success, got:\n{}", map.render_all(&d)))
}

fn compile_err(src: &str) -> String {
    let map = SourceMap::new("t.ddl", src);
    match compile_to_verilog(&map, &EmitOptions::default()) {
        Ok(v) => panic!("expected compile failure, got:\n{}", v),
        Err(d) => map.render_all(&d),
    }
}

fn check_ok(src: &str) {
    let map = SourceMap::new("t.ddl", src);
    check(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("expected check success, got:\n{}", map.render_all(&d)));
}

// ---- end-to-end behavioural simulation ------------------------------------

#[test]
fn try_cast_validates_sparse_enum_and_enables_exhaustive_match() {
    let src = concat!(
        "enum CsrAddr: u12\n",
        "  MSTATUS = 12'h300\n",
        "  MISA    = 12'h301\n",
        "  MTVEC   = 12'h305\n",
        "  MEPC    = 12'h341\n",
        "fun decode_csr (raw: u12, val: out u8, ok: out u1)\n",
        "  let (csr, valid) = @try_cast(\n",
        "    CsrAddr,\n",
        "    raw,\n",
        "  )\n",
        "  ok = valid\n",
        "  if valid then\n",
        "    match csr\n",
        "      .MSTATUS =>\n",
        "        val = 8'h11\n",
        "      .MISA =>\n",
        "        val = 8'h22\n",
        "      .MTVEC =>\n",
        "        val = 8'h33\n",
        "      .MEPC =>\n",
        "        val = 8'h44\n",
        "  else\n",
        "    val = 8'hFF\n",
    );

    let v = compile_ok(src);
    assert!(v.contains("case (raw)"), "valid check uses Verilog case:\n{}", v);

    let mut c = Circuit::new(src, "decode_csr");
    for (input, want_ok, want_val) in [
        (0x300, 1, 0x11),
        (0x301, 1, 0x22),
        (0x305, 1, 0x33),
        (0x341, 1, 0x44),
        (0x000, 0, 0xFF),
        (0x302, 0, 0xFF),
        (0xFFF, 0, 0xFF),
    ] {
        c.set("raw", input);
        assert_eq!(c.out("ok"), want_ok, "raw={:#x}", input);
        assert_eq!(c.out("val"), want_val, "raw={:#x}", input);
    }
}

#[test]
fn try_cast_on_full_population_enum_folds_valid_to_one() {
    let src = concat!(
        "enum Flag: u1\n",
        "  NO  = 1'b0\n",
        "  YES = 1'b1\n",
        "fun f (raw: u1, out_v: out u8, ok: out u1)\n",
        "  let (fl, valid) = @try_cast(Flag, raw)\n",
        "  ok = valid\n",
        "  match fl\n",
        "    .NO =>\n",
        "      out_v = 8'd10\n",
        "    .YES =>\n",
        "      out_v = 8'd20\n",
    );
    let v = compile_ok(src);
    assert!(v.contains("assign ok = 1'b1;"), "valid folds to constant 1:\n{}", v);

    let mut c = Circuit::new(src, "f");
    c.set("raw", 0);
    assert_eq!(c.out("ok"), 1);
    assert_eq!(c.out("out_v"), 10);
    c.set("raw", 1);
    assert_eq!(c.out("ok"), 1);
    assert_eq!(c.out("out_v"), 20);
}

#[test]
fn try_cast_works_in_sequence_and_stateful_process_fsm() {
    let src = concat!(
        "enum Op: u4\n",
        "  INC = 4'h1\n",
        "  DBL = 4'h5\n",
        "  INV = 4'hA\n",
        "process worker (cmd: buffer in u4, data: buffer in u8, outp: buffer out u8)\n",
        "  loop\n",
        "    let raw_op = @rcv(cmd)\n",
        "    let (op, ok) = @try_cast(Op, raw_op)\n",
        "    if ok then\n",
        "      let x = @rcv(data)\n",
        "      match op\n",
        "        .INC =>\n",
        "          @send(outp, x + 8'd1)\n",
        "        .DBL =>\n",
        "          @send(outp, x + x)\n",
        "        .INV =>\n",
        "          @send(outp, ~x)\n",
        "    else\n",
        "      @send(outp, 8'hEE)\n",
    );

    let mut c = Circuit::new(src, "worker");
    let mut cmds = Producer::new("cmd", 4, [0x1, 0x3, 0x5, 0xA, 0xF]);
    let mut datas = Producer::new("data", 8, [10, 7, 0x0F]);
    let mut outp = Consumer::new("outp", 8);
    let mut got = Vec::new();
    for _ in 0..100 {
        cmds.offer(&mut c, true);
        datas.offer(&mut c, true);
        if let Some(v) = outp.take(&mut c, true) {
            got.push(v);
        }
        c.tick();
    }
    assert_eq!(got, vec![11, 0xEE, 14, 0xF0, 0xEE]);
}

#[test]
fn try_cast_supports_discards_mutability_generics_and_cast_out_to_bits() {
    let src = concat!(
        "enum Code: u4\n",
        "  A = 4'h2\n",
        "  B = 4'h9\n",
        "fun is_valid<`E, `W> (raw: u<`W>) -> u1\n",
        "  let (_, ok) = @try_cast(`E, raw)\n",
        "  return ok\n",
        "fun roundtrip (raw: u4, out_raw: out u4, ok: out u1)\n",
        "  var (c, valid) = @try_cast(Code, raw)\n",
        "  if !valid then\n",
        "    c = .A\n",
        "  let raw_back: u4 = @cast(c)\n",
        "  out_raw = raw_back\n",
        "  ok = is_valid::<Code, 4>(raw)\n",
    );
    let mut c = Circuit::new(src, "roundtrip");
    c.set("raw", 0x9);
    assert_eq!(c.out("ok"), 1);
    assert_eq!(c.out("out_raw"), 0x9);

    c.set("raw", 0x3);
    assert_eq!(c.out("ok"), 0);
    assert_eq!(c.out("out_raw"), 0x2);
}

#[test]
fn struct_and_tagged_enum_const_constructors_work_as_register_resets() {
    let src = concat!(
        "enum Kind: u2\n",
        "  K_A = 2'd1\n",
        "  K_B = 2'd2\n",
        "struct Packet\n",
        "  kind: Kind\n",
        "  val: u8\n",
        "enum Maybe\n",
        "  None\n",
        "  Some(u8)\n",
        "process p (src: buffer in u8, o: buffer out Packet)\n",
        "  var pkt: Packet = Packet(Kind::K_A, 8'h55)\n",
        "  var m: Maybe = Maybe::Some(8'hAA)\n",
        "  loop\n",
        "    let x = @rcv(src)\n",
        "    pkt.val = x\n",
        "    m = .None\n",
        "    @send(o, pkt)\n",
    );
    check_ok(src);
}

// ---- hard-error enforcement of the strict enum-domain invariant -----------

#[test]
fn cast_into_enum_or_aggregate_containing_enum_is_hard_error() {
    let err = compile_err(concat!(
        "enum Mode: u2\n",
        "  M0 = 2'd0\n",
        "  M1 = 2'd1\n",
        "fun f (x: u2, o: out Mode)\n",
        "  o = @cast(x)\n",
    ));
    assert!(err.contains("cannot `@cast` into enum `Mode`"), "{}", err);
    assert!(err.contains("@try_cast(Mode, ...)"), "{}", err);

    let err_dense = compile_err(concat!(
        "enum Bit: u1\n",
        "  ZERO = 1'b0\n",
        "  ONE  = 1'b1\n",
        "fun f (x: u1, o: out Bit)\n",
        "  o = @cast(x)\n",
    ));
    assert!(err_dense.contains("cannot `@cast` into enum `Bit`"), "{}", err_dense);

    let err_struct = compile_err(concat!(
        "enum Mode: u2\n",
        "  M0 = 2'd0\n",
        "  M1 = 2'd1\n",
        "struct Wrap\n",
        "  m: Mode\n",
        "  x: u6\n",
        "fun f (raw: u8, o: out Wrap)\n",
        "  o = @cast(raw)\n",
    ));
    assert!(
        err_struct.contains("cannot `@cast` into `Wrap` because it contains enum `Mode`"),
        "{}",
        err_struct
    );

    let err_array = compile_err(concat!(
        "enum Mode: u2\n",
        "  M0 = 2'd0\n",
        "  M1 = 2'd1\n",
        "fun f (raw: u4, o: out [Mode; 2])\n",
        "  o = @cast(raw)\n",
    ));
    assert!(
        err_array.contains("cannot `@cast` into `[Mode; 2]` because it contains enum `Mode`"),
        "{}",
        err_array
    );
}

#[test]
fn zeroed_on_enum_or_aggregate_containing_enum_is_hard_error() {
    let err_direct = compile_err(concat!(
        "enum Mode: u2\n",
        "  M0 = 2'd0\n",
        "  M1 = 2'd1\n",
        "fun f (o: out Mode)\n",
        "  o = @zeroed()\n",
    ));
    assert!(err_direct.contains("cannot construct enum `Mode` with `@zeroed()`"), "{}", err_direct);

    let err_struct = compile_err(concat!(
        "enum Mode: u2\n",
        "  M0 = 2'd0\n",
        "  M1 = 2'd1\n",
        "struct Wrap\n",
        "  m: Mode\n",
        "  x: u6\n",
        "fun f (o: out Wrap)\n",
        "  var w: Wrap = @zeroed()\n",
        "  o = w\n",
    ));
    assert!(
        err_struct.contains("cannot construct `Wrap` with `@zeroed()` because it contains enum `Mode`"),
        "{}",
        err_struct
    );

    let err_cmp = compile_err(concat!(
        "enum Mode: u2\n",
        "  M0 = 2'd0\n",
        "  M1 = 2'd1\n",
        "fun f (m: Mode, o: out u1)\n",
        "  o = m == @zeroed()\n",
    ));
    assert!(err_cmp.contains("cannot construct enum `Mode` with `@zeroed()`"), "{}", err_cmp);

    let err_state = compile_err(concat!(
        "enum Mode: u2\n",
        "  M0 = 2'd0\n",
        "  M1 = 2'd1\n",
        "state Holder\n",
        "  m: Mode\n",
        "process p (src: buffer in u1, o: buffer out Mode)\n",
        "  var h: Holder\n",
        "  loop\n",
        "    let _ = @rcv(src)\n",
        "    @send(o, h.m)\n",
    ));
    assert!(err_state.contains("cannot construct enum `Mode` with `@zeroed()`"), "{}", err_state);
}

#[test]
fn signed_and_non_uint_enum_tag_types_are_rejected() {
    let err = compile_err(concat!(
        "enum Bad: i2\n",
        "  A = 0\n",
        "  B = 1\n",
        "fun f (x: Bad, o: out u1)\n",
        "  o = x == Bad::A\n",
    ));
    assert!(err.contains("enum `Bad` tag type must be unsigned (`uN`), found `i2`"), "{}", err);
}

#[test]
fn try_cast_rejects_bad_targets_widths_signedness_and_bindings() {
    // Tagged union (payload enum)
    let err_tagged = compile_err(concat!(
        "enum Opt\n",
        "  None\n",
        "  Some(u8)\n",
        "fun f (raw: u9, o: out u1)\n",
        "  let (_, ok) = @try_cast(Opt, raw)\n",
        "  o = ok\n",
    ));
    assert!(err_tagged.contains("cannot `@try_cast` into tagged enum `Opt`"), "{}", err_tagged);

    // Non-enum target
    let err_non_enum = compile_err(concat!(
        "fun f (raw: u8, o: out u1)\n",
        "  let (_, ok) = @try_cast(u8, raw)\n",
        "  o = ok\n",
    ));
    assert!(err_non_enum.contains("`@try_cast` targets an enum type, found `u8`"), "{}", err_non_enum);

    // Width mismatch
    let err_width = compile_err(concat!(
        "enum Code: u4\n",
        "  A = 4'h1\n",
        "  B = 4'h2\n",
        "fun f (raw: u8, o: out u1)\n",
        "  let (_, ok) = @try_cast(Code, raw)\n",
        "  o = ok\n",
    ));
    assert!(err_width.contains("`@try_cast` cannot change width"), "{}", err_width);

    // Signed input
    let err_signed = compile_err(concat!(
        "enum Code: u4\n",
        "  A = 4'h1\n",
        "  B = 4'h2\n",
        "fun f (raw: i4, o: out u1)\n",
        "  let (_, ok) = @try_cast(Code, raw)\n",
        "  o = ok\n",
    ));
    assert!(err_signed.contains("expects an unsigned integer (`u4`), found `i4`"), "{}", err_signed);

    // Wrong binding count / expression position / tuple type annotation
    let err_one = compile_err(concat!(
        "enum Code: u4\n",
        "  A = 4'h1\n",
        "fun f (raw: u4, o: out u1)\n",
        "  let x = @try_cast(Code, raw)\n",
        "  o = 1'b0\n",
    ));
    assert!(err_one.contains("produces 2 values `(value, valid)` but 1 name(s) were bound"), "{}", err_one);

    let err_annot = compile_err(concat!(
        "enum Code: u4\n",
        "  A = 4'h1\n",
        "fun f (raw: u4, o: out u1)\n",
        "  let (c, ok): Code = @try_cast(Code, raw)\n",
        "  o = ok\n",
    ));
    assert!(err_annot.contains("a tuple binding cannot carry a type annotation"), "{}", err_annot);
}
