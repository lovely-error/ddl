mod common;

use common::Circuit;
use ddl::diag::{Severity, SourceMap};
use ddl::driver::{Emit, check, compile, compile_to_verilog};
use ddl::fmt::{Outcome, format_source};
use ddl::verilog::EmitOptions;

fn compile_err(src: &str) -> String {
    let map = SourceMap::new("generics.ddl", src);
    let diags = check(&map, &EmitOptions::default()).expect_err("expected compilation error");
    assert!(diags.iter().any(|d| d.severity == Severity::Error));
    map.render_all(&diags)
}

#[test]
fn generic_option_and_result_multiple_instantiations_and_nested() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

enum Result<`T, `E>
    Ok(`T)
    Err(`E)

fun unwrap_u8 (o: Option<u8>, fallback: u8) -> u8
    match o
        .Some v => return v
        .None => return fallback

fun unwrap_nested (o: Option<Option<u8>>) -> u8
    match o
        .Some inner =>
            match inner
                .Some v => return v
                .None => return 8'd200
        .None => return 8'd255

fun try_make (flag: u1, v: u8) -> u8
    let opt: Option<u8> = if flag then Option::<u8>::Some(v) else Option::<u8>::None
    return unwrap_u8(opt, 8'd42)

fun test_nested (kind: u2, v: u8) -> u8
    let inner: Option<u8> = if kind == 2'd2 then .Some(v) else .None
    let outer: Option<Option<u8>> = if kind == 2'd0 then .None else .Some(inner)
    return unwrap_nested(outer)

fun test_result (ok: u1, v: u16, e: u8) -> u16
    let r: Result<u16, u8> = if ok then .Ok(v) else .Err(e)
    match r
        .Ok x => return x
        .Err err => return @zext(err, 16) + 16'd1000
";
    let mut c1 = Circuit::new(src, "try_make");
    c1.set("flag", 1);
    c1.set("v", 77);
    assert_eq!(c1.out("result"), 77);
    c1.set("flag", 0);
    assert_eq!(c1.out("result"), 42);

    let mut c2 = Circuit::new(src, "test_nested");
    c2.set("kind", 0);
    c2.set("v", 13);
    assert_eq!(c2.out("result"), 255);
    c2.set("kind", 1);
    assert_eq!(c2.out("result"), 200);
    c2.set("kind", 2);
    assert_eq!(c2.out("result"), 13);

    let mut c3 = Circuit::new(src, "test_result");
    c3.set("ok", 1);
    c3.set("v", 555);
    c3.set("e", 7);
    assert_eq!(c3.out("result"), 555);
    c3.set("ok", 0);
    assert_eq!(c3.out("result"), 1007);
}

#[test]
fn canonical_type_equivalence_across_computed_widths_and_aliases() {
    let src = "\
const HALF = 4
type Byte = u8

enum Option<`T>
    None
    Some(`T)

fun consume (x: Option<u<HALF + HALF>>) -> u8
    match x
        .Some v => return v
        .None => return 8'd0

fun produce (flag: u1, v: Byte) -> u8
    let a: Option<Byte> = if flag then .Some(v) else .None
    return consume(a)
";
    let mut c = Circuit::new(src, "produce");
    c.set("flag", 1);
    c.set("v", 99);
    assert_eq!(c.out("result"), 99);
    c.set("flag", 0);
    assert_eq!(c.out("result"), 0);
}

#[test]
fn generic_struct_with_const_params_and_static_assert() {
    let src = "\
struct Pair<`A, `B>
    first: `A
    second: `B

struct FixedBits<`N>
    @static_assert(`N >= 1 && `N <= 32, \"N must be 1..=32\")
    bits: u<`N>

fun make_pair (a: u8, b: u16) -> u16
    let p: Pair<u8, u16> = Pair::<u8, u16>(a, b)
    let fb: FixedBits<8> = FixedBits::<8>(p.first)
    return @zext(fb.bits, 16) + p.second
";
    let mut c = Circuit::new(src, "make_pair");
    c.set("a", 12);
    c.set("b", 300);
    assert_eq!(c.out("result"), 312);

    // Triggering the @static_assert must report the custom message.
    let bad = "\
struct FixedBits<`N>
    @static_assert(`N >= 1 && `N <= 32, \"N must be 1..=32\")
    bits: u<`N>

fun f (x: FixedBits<64>) -> u64
    return x.bits
";
    let err = compile_err(bad);
    assert!(err.contains("N must be 1..=32"), "got:\n{}", err);
}

#[test]
fn generic_type_alias_expands_transparently() {
    let src = "\
type VecN<`T, `N> = [`T; `N]
type MaybeByte = Option<u8>

enum Option<`T>
    None
    Some(`T)

fun sum4 (xs: VecN<u8, 4>) -> u8
    var acc: u8 = 8'd0
    for i in 0..4
        acc = acc + xs[i]
    return acc

fun maybe_first (flag: u1, xs: VecN<u8, 4>) -> u8
    let m: MaybeByte = if flag then .Some(xs[0]) else .None
    match m
        .Some v => return v + sum4(xs)
        .None => return sum4(xs)
";
    let mut c = Circuit::new(src, "maybe_first");
    // [1, 2, 3, 4] packed little-endian: element 0 in low 8 bits.
    let packed = 1u128 | (2u128 << 8) | (3u128 << 16) | (4u128 << 24);
    c.set("xs", packed);
    c.set("flag", 0);
    assert_eq!(c.out("result"), 10);
    c.set("flag", 1);
    assert_eq!(c.out("result"), 11);
}

#[test]
fn generic_fun_with_inferred_args_turbofish_and_unrolled_for_loop() {
    let src = "\
struct Pair<`A, `B>
    a: `A
    b: `B

fun identity<`T> (x: `T) -> `T
    return x

fun sum_array<`W, `N> (xs: [u<`W>; `N]) -> u<`W>
    var acc: u<`W> = @zeroed()
    for i in 0..`N
        acc = acc + xs[i]
    return acc

fun add_const<`W, `K> (x: u<`W>) -> u<`W>
    return x + `K

fun test_all (xs: [u8; 4], y: u16) -> u16
    let id_y = identity(y)
    let p = Pair::<u8, u16>(sum_array(xs), add_const::<16, 10>(id_y))
    let p2 = identity(p)
    return @zext(p2.a, 16) + p2.b
";
    let mut c = Circuit::new(src, "test_all");
    let packed = 5u128 | (6u128 << 8) | (7u128 << 16) | (8u128 << 24);
    c.set("xs", packed);
    c.set("y", 100);
    // sum_array([5,6,7,8]) = 26; add_const::<16, 10>(100) = 110; total = 136
    assert_eq!(c.out("result"), 136);
}

#[test]
fn generic_process_sequence_and_graph_instantiation_and_dot() {
    let src = "\
process Scale<`W, `SHIFT> (in_p: buffer in u<`W>, out_p: buffer out u<`W>)
    loop
        let x = @rcv(in_p)
        @send(out_p, x << `SHIFT)

sequence AddConst<`W, `K> (in_p: buffer in u<`W>, out_p: buffer out u<`W>)
    let x = @rcv(in_p)
    |||
    @send(out_p, x + `K)

graph StagePair<`W, `SHIFT, `K> (a: buffer in u<`W>, c: buffer out u<`W>)
    let mid: buffer u<`W>
    Scale<`W, `SHIFT>(a, mid)
    AddConst<`W, `K>(mid, c)

graph Top (inp: buffer in u16, outp: buffer out u16)
    let m: buffer u16
    StagePair<16, 1, 3>(inp, m)
    StagePair<16, 2, 1>(m, outp)
";
    let map = SourceMap::new("generic_graph.ddl", src);
    // Uninstantiated generic templates must NOT trigger multi-root ambiguity:
    // Top is the sole concrete root.
    let verilog = compile_to_verilog(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("compile failed:\n{}", map.render_all(&d)));
    assert!(verilog.contains("module Top"), "missing Top module:\n{}", verilog);
    assert!(verilog.contains("Scale"), "missing specialized Scale");
    assert!(verilog.contains("AddConst"), "missing specialized AddConst");

    // DOT output must also work cleanly on monomorphized graphs.
    let dot = compile(&map, &EmitOptions::default(), Emit::Dot)
        .unwrap_or_else(|d| panic!("dot failed:\n{}", map.render_all(&d)));
    assert!(dot.contains("digraph"), "expected DOT output:\n{}", dot);
}

#[test]
fn kind_inference_rejects_conflicting_type_and_const_use() {
    let src = "\
struct Bad<`P>
    a: `P
    b: [u8; `P]

fun f (x: Bad<u8>) -> u8
    return 8'd0
";
    let err = compile_err(src);
    assert!(
        err.contains("both a type and a constant") || err.contains("type") && err.contains("constant"),
        "expected kind conflict error, got:\n{}",
        err
    );
}

#[test]
fn kind_inference_rejects_unused_generic_param() {
    let src = "\
struct Unused<`T, `U>
    val: `T

fun f (x: Unused<u8, u16>) -> u8
    return x.val
";
    let err = compile_err(src);
    assert!(
        err.contains("never used") || err.contains("unused"),
        "expected unused generic param error, got:\n{}",
        err
    );
}

#[test]
fn stray_undeclared_backtick_param_is_refused() {
    let src = "\
fun bad (x: `T) -> u8
    return 8'd0
";
    let err = compile_err(src);
    assert!(
        err.contains("not declared") || err.contains("generic parameter"),
        "expected undeclared generic parameter error, got:\n{}",
        err
    );
}

#[test]
fn missing_or_wrong_arity_generic_args_are_refused() {
    let missing = "\
enum Option<`T>
    None
    Some(`T)

fun f (x: Option) -> u8
    return 8'd0
";
    let err1 = compile_err(missing);
    assert!(
        err1.contains("generic") || err1.contains("argument"),
        "expected missing generic args error, got:\n{}",
        err1
    );

    let arity = "\
enum Option<`T>
    None
    Some(`T)

fun f (x: Option<u8, u16>) -> u8
    return 8'd0
";
    let err2 = compile_err(arity);
    assert!(
        err2.contains("expects 1") || err2.contains("generic"),
        "expected arity error, got:\n{}",
        err2
    );
}

#[test]
fn infinite_generic_recursion_hits_depth_guard() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

struct Loop<`T>
    next: Loop<Option<`T>>

fun f (x: Loop<u8>) -> u8
    return 8'd0
";
    let err = compile_err(src);
    assert!(
        err.contains("depth") || err.contains("recursive") || err.contains("recursion"),
        "expected depth/recursion error, got:\n{}",
        err
    );
}

#[test]
fn formatter_preserves_backtick_generics_and_turbofish() {
    let src = "\
enum Option<`T>
    None
    Some(`T)   

fun f (x: u8) -> Option<u8>
    return Option::<u8>::Some(x)
";
    match format_source(src) {
        Outcome::Changed(out) => {
            assert!(out.contains("enum Option<`T>"));
            assert!(out.contains("Option::<u8>::Some(x)"));
        }
        other => panic!("expected Changed, got {:?}", other),
    }
}
