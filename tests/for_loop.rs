// `for i in 0..n`, which unrolls.
//
// There is no counter in the hardware unless something asks for one, and a
// `for` with a static trip count is not asking. It is a way to write the same
// wiring n times without writing it n times, so what comes out has to be
// exactly what the hand-written repetition would have been -- constant bit
// selects, constant addresses, no residue of the loop at all.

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

#[test]
fn a_range_unrolls_into_one_copy_per_iteration() {
    let v = compile(concat!(
        "fun popcount8 (v: u8, n: out u4)\n",
        "  var acc: u4 = @zeroed()\n",
        "  for i in 0..8\n",
        "    acc = acc + @zext(v[i], 4)\n",
        "  n = acc\n",
    ));
    for bit in 0..8 {
        assert!(v.contains(&format!("v[{}]", bit)), "bit {} missing:\n{}", bit, v);
    }
    // Eight adds, and no trace of a loop variable.
    assert_eq!(v.matches(" + ").count(), 8, "{}", v);
    assert!(!v.contains("wire i_"), "{}", v);
}

#[test]
fn the_index_is_a_constant_bit_select_not_a_part_select() {
    // `v[i]` where `i` is the induction variable folds to `v[3]`. A
    // part-select with a constant base would be correct and is exactly the
    // construct this backend exists to keep away from GowinSynthesis.
    let v = compile(concat!(
        "fun pick (v: u8, o: out u1)\n",
        "  var acc: u1 = @zeroed()\n",
        "  for i in 3..4\n",
        "    acc = v[i]\n",
        "  o = acc\n",
    ));
    assert!(v.contains("v[3]"), "{}", v);
    assert!(!v.contains("+: 1"), "{}", v);
}

#[test]
fn the_loop_variable_takes_the_width_of_what_it_meets() {
    // Typed as narrowly as its value allows, like an unsized literal, so
    // `acc + i` adopts `acc`'s width rather than demanding a cast per use.
    let v = compile(concat!(
        "fun total (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..4\n",
        "    acc = acc + i\n",
        "  o = acc\n",
    ));
    assert!(v.contains("8'd1"), "{}", v);
    assert!(v.contains("8'd3"), "{}", v);
}

#[test]
fn a_constant_parameter_can_be_the_bound() {
    // A process's plain parameter is folded at elaboration, so it is already a
    // constant by the time a body is lowered. Refusing it would make every
    // parameterised design write its sizes twice.
    let v = compile(concat!(
        "process p (n: u8 = 4, src: buffer in u8, dst: buffer out u8)\n",
        "  loop\n",
        "    let (v, ok) = @try_rcv(src)\n",
        "    var acc: u8 = @zeroed()\n",
        "    for i in 0..n\n",
        "      acc = acc + @zext(v[i], 8)\n",
        "    @try_send(dst, acc)\n",
    ));
    assert!(v.contains("src_item[3]"), "{}", v);
    assert!(!v.contains("src_item[4]"), "{}", v);
}

#[test]
fn naming_an_array_walks_its_indices() {
    // desc.md:97. The binding is the INDEX rather than a copy of the element:
    // a memory element is reached by subscript, and handing back a copy would
    // hide that every read is a port.
    let v = compile(concat!(
        "process p (src: buffer in u8, dst: buffer out u8)\n",
        "  var mem: #[impl(lutram)] [u8; 4] = @zeroed()\n",
        "  loop\n",
        "    let (x, ok) = @try_rcv(src)\n",
        "    var acc: u8 = @zeroed()\n",
        "    for i in mem\n",
        "      acc = acc + mem[i]\n",
        "    @try_send(dst, acc)\n",
    ));
    for addr in 0..4 {
        assert!(v.contains(&format!("mem[2'd{}]", addr)), "addr {}:\n{}", addr, v);
    }
}

#[test]
fn an_address_that_folded_to_a_constant_is_written_as_one() {
    // `mem[{{1{1'b0}}, 1'b1}]` is what a zero-extension of a one-bit constant
    // produces, and it is correct. It is also unreadable, and the reader of a
    // generated file has no source to check it against.
    let v = compile(concat!(
        "process p (src: buffer in u8, dst: buffer out u8)\n",
        "  var mem: #[impl(lutram)] [u8; 4] = @zeroed()\n",
        "  loop\n",
        "    let (x, ok) = @try_rcv(src)\n",
        "    @try_send(dst, mem[1])\n",
    ));
    assert!(v.contains("mem[2'd1]"), "{}", v);
    assert!(!v.contains("1'b1}"), "{}", v);
}

#[test]
fn an_empty_range_emits_nothing() {
    let v = compile(concat!(
        "fun f (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 4..4\n",
        "    acc = acc + 8'd1\n",
        "  o = acc\n",
    ));
    assert!(v.contains("assign o = 8'd0;"), "{}", v);
}

#[test]
fn loops_nest() {
    let v = compile(concat!(
        "fun f (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..2\n",
        "    for j in 0..3\n",
        "      acc = acc + 8'd1\n",
        "  o = acc\n",
    ));
    assert_eq!(v.matches("8'd1").count(), 6, "{}", v);
}

#[test]
fn the_binding_does_not_leak_past_the_loop() {
    let text = compile_err(concat!(
        "fun f (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..2\n",
        "    acc = acc + 8'd1\n",
        "  o = i\n",
    ));
    assert!(text.contains("`i`"), "{}", text);
}

#[test]
fn an_outer_name_is_shadowed_and_then_restored() {
    let v = compile(concat!(
        "fun f (o: out u8)\n",
        "  let i: u8 = 8'd100\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..2\n",
        "    acc = acc + i\n",
        "  o = acc + i\n",
    ));
    // The loop saw 0 and 1; the tail sees 100 again, rendered in hex as the
    // backend renders anything wider than a small decimal.
    assert!(v.contains("8'h64"), "{}", v);
}

#[test]
fn a_bound_that_is_not_constant_says_why_it_has_to_be() {
    let text = compile_err(concat!(
        "fun f (v: u8, o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..v\n",
        "    acc = acc + 8'd1\n",
        "  o = acc\n",
    ));
    assert!(text.contains("not known at compile time"), "{}", text);
    assert!(text.contains("unrolled"), "{}", text);
}

#[test]
fn a_backwards_range_is_an_error_rather_than_an_empty_loop() {
    let text = compile_err(concat!(
        "fun f (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 8..0\n",
        "    acc = acc + 8'd1\n",
        "  o = acc\n",
    ));
    assert!(text.contains("runs backwards"), "{}", text);
}

#[test]
fn an_absurd_trip_count_is_refused_before_it_is_built() {
    // Otherwise the compiler builds the logic first and the bug report is "it
    // stopped responding".
    let text = compile_err(concat!(
        "fun f (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..99999\n",
        "    acc = acc + 8'd1\n",
        "  o = acc\n",
    ));
    assert!(text.contains("would unroll 99999 times"), "{}", text);
}

#[test]
fn iterating_something_that_is_neither_says_both_forms() {
    let text = compile_err(concat!(
        "fun f (v: u8, o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in v\n",
        "    acc = acc + 8'd1\n",
        "  o = acc\n",
    ));
    assert!(text.contains("iterates a range or an array"), "{}", text);
    assert!(text.contains("for i in 0..n"), "{}", text);
}

#[test]
fn loop_index_plus_one_does_not_wrap_and_folds_to_constant_slices() {
    // Regression: `i` was bound as `u1` for `i = 1`, `u2` for `i = 3`, etc.,
    // so `i + 1` wrapped `1'd1 + 1'd1 == 1'd0` and `2'd3 + 2'd1 == 2'd0`,
    // silently reading `a[0]` and emitting a dynamic mux chain.
    let src = concat!(
        "fun shift_left (inp: [u8; 8], o: out [u8; 8])\n",
        "  var a: [u8; 8] = inp\n",
        "  for i in 0..7\n",
        "    a[i] = a[i + 1]\n",
        "  a[7] = 8'hFF\n",
        "  o = a\n",
    );
    let v = compile(src);
    assert!(!v.contains("+:"), "constant `i + 1` should not emit a dynamic part-select:\n{}", v);

    // Pack 8 distinct bytes: elem k = 0x10 + k.
    let mut packed: u128 = 0;
    for k in 0..8u128 {
        packed |= (0x10 + k) << (k * 8);
    }
    let mut c = Circuit::new(src, "shift_left");
    c.set("inp", packed);
    let out = c.out("o");
    for k in 0..7u128 {
        let got = (out >> (k * 8)) & 0xFF;
        assert_eq!(got, 0x10 + k + 1, "element {} wrong (got {:#x})", k, got);
    }
    assert_eq!((out >> (7 * 8)) & 0xFF, 0xFF);
}

#[test]
fn loop_index_arithmetic_folds_for_bit_selects_and_slices() {
    let src = concat!(
        "fun pick_odd_and_bytes (v: u32, odd: out u4, sum: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  var o_bits: u4 = @zeroed()\n",
        "  for i in 0..4\n",
        "    acc = acc + @slice(v, i * 8, 8)\n",
        "    o_bits = o_bits | (@zext(v[2 * i + 1], 4) << i)\n",
        "  odd = o_bits\n",
        "  sum = acc\n",
    );
    let v = compile(src);
    assert!(!v.contains("+:"), "folded `i * 8` and `2 * i + 1` should emit constant slices:\n{}", v);
    for bit in [1, 3, 5, 7] {
        assert!(v.contains(&format!("v[{}]", bit)), "missing v[{}]:\n{}", bit, v);
    }
    for (hi, lo) in [(7, 0), (15, 8), (23, 16), (31, 24)] {
        assert!(v.contains(&format!("v[{}:{}]", hi, lo)), "missing v[{}:{}]:\n{}", hi, lo, v);
    }

    let mut c = Circuit::new(src, "pick_odd_and_bytes");
    // Bytes: 0x0A, 0x14, 0x1E, 0x28 -> sum = 0x64 (100).
    // Low byte 0x0A = 0b0000_1010 -> bits 1,3 are 1, bits 5,7 are 0 -> odd = 0b0011 = 3.
    c.set("v", 0x28_1E_14_0A);
    assert_eq!(c.out("sum"), 0x64);
    assert_eq!(c.out("odd"), 0b0011);
}

#[test]
fn loop_index_bitmask_shift_and_pow_do_not_wrap() {
    let src = concat!(
        "fun masks (o_shl: out u8, o_pow: out u8)\n",
        "  var m1: u8 = @zeroed()\n",
        "  var m2: u8 = @zeroed()\n",
        "  for i in 0..8\n",
        "    m1 = m1 | (1 << i)\n",
        "    m2 = m2 + (2 ** i)\n",
        "  o_shl = m1\n",
        "  o_pow = m2\n",
    );
    let c = Circuit::new(src, "masks");
    assert_eq!(c.out("o_shl"), 0xFF);
    assert_eq!(c.out("o_pow"), 0xFF);
}

#[test]
fn nested_triangular_loop_bounds_fold_from_outer_index() {
    let src = concat!(
        "fun tri (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..4\n",
        "    for j in (i + 1)..4\n",
        "      acc = acc + (i + j)\n",
        "  o = acc\n",
    );
    // Pairs (i, j): (0,1)=1, (0,2)=2, (0,3)=3, (1,2)=3, (1,3)=4, (2,3)=5 -> total = 18.
    let c = Circuit::new(src, "tri");
    assert_eq!(c.out("o"), 18);
}

#[test]
fn negative_folded_indices_and_bounds_are_refused() {
    // Array read at `i - 1` when `i = 0` must be refused, not wrapped to `a[1]`.
    let e_read = compile_err(concat!(
        "fun f (a: [u8; 4], o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..4\n",
        "    acc = acc + a[i - 1]\n",
        "  o = acc\n",
    ));
    assert!(e_read.contains("must be unsigned"), "{}", e_read);

    // Array write at `i - 1` when `i = 0`.
    let e_write = compile_err(concat!(
        "fun f (inp: [u8; 4], o: out [u8; 4])\n",
        "  var a: [u8; 4] = inp\n",
        "  for i in 0..4\n",
        "    a[i - 1] = 8'd0\n",
        "  o = a\n",
    ));
    assert!(e_write.contains("must be unsigned"), "{}", e_write);

    // Bit select at `i - 1` when `i = 0`.
    let e_bit = compile_err(concat!(
        "fun f (v: u8, o: out u1)\n",
        "  var acc: u1 = 1'b0\n",
        "  for i in 0..4\n",
        "    acc = acc | v[i - 1]\n",
        "  o = acc\n",
    ));
    assert!(e_bit.contains("must be unsigned"), "{}", e_bit);

    // Negative constant bound via `let` (`k` is `i1` holding `-1`) must be refused,
    // not silently read as `a[1]` through the `Op::Const` fast path.
    let e_neg = compile_err("fun f (a: [u8; 4], o: out u8)\n  let k = -1\n  o = a[k]\n");
    assert!(e_neg.contains("must be unsigned"), "{}", e_neg);

    // Negative nested loop bound `(i - 1)..4` at `i = 0`.
    let e_bound = compile_err(concat!(
        "fun f (o: out u8)\n",
        "  var acc: u8 = @zeroed()\n",
        "  for i in 0..2\n",
        "    for j in (i - 1)..2\n",
        "      acc = acc + 8'd1\n",
        "  o = acc\n",
    ));
    assert!(e_bound.contains("cannot be negative"), "{}", e_bound);
}

#[test]
fn unsized_binary_constants_fold_while_sized_hardware_ops_still_wrap() {
    let src = concat!(
        "fun f (o_add: out u8, o_neg: out i8, o_div: out i8, o_mod: out i8, o_shr: out i8, o_and: out u8, o_xor: out i8, o_wrap: out u4)\n",
        "  o_add = 1 + 1\n",
        "  o_neg = (-4) + (-3)\n",
        "  o_div = (-7) / 2\n",
        "  o_mod = (-7) % 2\n",
        "  o_shr = (-5) >> 1\n",
        "  o_and = (-1) & 3\n",
        "  o_xor = (-1) ^ 3\n",
        "  o_wrap = 4'd15 + 4'd1\n",
    );
    let c = Circuit::new(src, "f");
    assert_eq!(c.out("o_add"), 2);
    assert_eq!(common::signed(c.out("o_neg"), 8), -7);
    assert_eq!(common::signed(c.out("o_div"), 8), -3);
    assert_eq!(common::signed(c.out("o_mod"), 8), -1);
    assert_eq!(common::signed(c.out("o_shr"), 8), -3);
    assert_eq!(c.out("o_and"), 3);
    assert_eq!(common::signed(c.out("o_xor"), 8), -4);
    assert_eq!(c.out("o_wrap"), 0);

    assert!(compile_err("fun f (o: out u8)\n  o = 1 / 0\n").contains("divides by zero"));
    assert!(compile_err("fun f (o: out u8)\n  o = 1 << 128\n").contains("overflows 128 bits"));
    assert!(compile_err("fun f (o: out u8)\n  o = 1 << -1\n").contains("cannot be negative"));
    assert!(compile_err("fun f (o: out u8)\n  o = 2 ** -1\n").contains("cannot be negative"));
    // Logical operators still enforce `u1` rather than folding arbitrary ints.
    assert!(compile_err("fun f (o: out u1)\n  o = 2 && 3\n").contains("u1"));
}
