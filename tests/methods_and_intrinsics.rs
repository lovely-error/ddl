mod common;

use common::Circuit;
use ddl::diag::{Severity, SourceMap};
use ddl::driver::{check, compile_to_verilog};
use ddl::fmt::{Outcome, format_source};
use ddl::verilog::EmitOptions;

fn compile_err(src: &str) -> String {
    let map = SourceMap::new("methods.ddl", src);
    let diags = check(&map, &EmitOptions::default()).expect_err("expected compilation error");
    assert!(diags.iter().any(|d| d.severity == Severity::Error));
    map.render_all(&diags)
}

#[test]
fn option_impl_methods_chaining_and_concrete_specialization() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

impl Option<`T>
    fun is_some (self) -> u1
        match self
            .Some _ => return 1'b1
            .None => return 1'b0

    fun is_none (self) -> u1
        return !self.is_some()

    fun unwrap_or (self, fallback: `T) -> `T
        match self
            .Some v => return v
            .None => return fallback

    fun tag_code (self) -> u8
        return if self.is_some() then 8'd1 else 8'd0

-- Concrete specialization overrides `tag_code` specifically for `Option<u16>`.
impl Option<u16>
    fun tag_code (self) -> u8
        return if self.is_some() then 8'd99 else 8'd50

fun test_opt8 (flag: u1, v: u8) -> u8
    let o: Option<u8> = if flag then .Some(v) else .None
    let a = o.unwrap_or(8'd7)
    let b = o.tag_code()
    let c: u8 = if o.is_none() then 8'd10 else 8'd0
    return a + b + c

fun test_opt16 (flag: u1, v: u16) -> u8
    let o: Option<u16> = if flag then .Some(v) else .None
    return o.tag_code()
";
    let mut c8 = Circuit::new(src, "test_opt8");
    c8.set("flag", 1);
    c8.set("v", 20);
    assert_eq!(c8.out("result"), 21); // 20 + 1 + 0
    c8.set("flag", 0);
    assert_eq!(c8.out("result"), 17); // 7 + 0 + 10

    let mut c16 = Circuit::new(src, "test_opt16");
    c16.set("flag", 1);
    c16.set("v", 1234);
    assert_eq!(c16.out("result"), 99);
    c16.set("flag", 0);
    assert_eq!(c16.out("result"), 50);
}

#[test]
fn bitset_impl_inout_self_assoc_fn_assoc_const_and_lvalue_receivers() {
    let src = "\
enum Option<`T>
    None
    Some(`T)

struct BitSet<`N>
    @static_assert(`N >= 1 && `N <= 64, \"BitSet size must be 1..=64\")
    bits: u<`N>

impl BitSet<`N>
    const WIDTH = `N

    fun empty () -> BitSet<`N>
        return BitSet::<`N>(@zeroed())

    fun set (inout self, i: u<@bits(`N - 1)>)
        self.bits = self.bits | (@zext(1'b1, `N) << i)

    fun clear (inout self, i: u<@bits(`N - 1)>)
        self.bits = self.bits & ~(@zext(1'b1, `N) << i)

    fun test (self, i: u<@bits(`N - 1)>) -> u1
        return @trunc(self.bits >> i, 1)

    fun try_set (inout self, i: u<@bits(`N - 1)>) -> u1
        let already = self.test(i)
        self.set(i)
        return !already

    fun count (self) -> u<@bits(`N)>
        return @popcount(self.bits)

    fun first_set (self) -> Option<u<@bits(`N - 1)>>
        let (idx, found) = @first_one(self.bits)
        if found then
            return .Some(idx)
        return .None

struct Holder
    bs: BitSet<8>

fun test_bitset (i: u3, j: u3) -> u16
    var b = BitSet::<8>::empty()
    b.set(i)
    let ok1 = b.try_set(j)
    let _ = b.try_set(j)
    let cnt = b.count()
    var first: u3 = 3'd0
    match b.first_set()
        .Some idx => first = idx
        .None => first = 3'd0
    var h = Holder(BitSet::<8>::empty())
    h.bs.set(i)
    var arr: [BitSet<8>; 2] = @zeroed()
    arr[1].set(j)
    let w: u8 = BitSet::<8>::WIDTH
    return @zext(cnt, 16) + (@zext(first, 16) << 4) + (@zext(ok1, 16) << 8) + (@zext(h.bs.test(i), 16) << 9) + (@zext(arr[1].test(j), 16) << 10) + (@zext(w, 16) << 11)
";
    let mut c = Circuit::new(src, "test_bitset");
    // i = 5, j = 2 -> bits = {2, 5}, cnt = 2, first = 2, ok1 = 1, h.bs.test(5)=1, arr[1].test(2)=1, w=8
    c.set("i", 5);
    c.set("j", 2);
    let expected = 2u128 | (2 << 4) | (1 << 8) | (1 << 9) | (1 << 10) | (8 << 11);
    assert_eq!(c.out("result"), expected);

    // i = 3, j = 3 -> bits = {3}, cnt = 1, first = 3, ok1 = 0
    c.set("i", 3);
    c.set("j", 3);
    let expected2 = 1u128 | (3 << 4) | (1 << 9) | (1 << 10) | (8 << 11);
    assert_eq!(c.out("result"), expected2);
}

#[test]
fn method_diagnostics_discard_and_immutable_inout_self() {
    // Discarding non-void method return value without `let _ =` must be refused.
    let discard_src = "\
struct Counter
    n: u8

impl Counter
    fun bump (inout self) -> u8
        self.n = self.n + 8'd1
        return self.n

fun f (x: u8) -> u8
    var c = Counter(x)
    c.bump()
    return c.n
";
    let err1 = compile_err(discard_src);
    assert!(
        err1.contains("let _") || err1.contains("return") || err1.contains("bind"),
        "expected discard refusal, got:\n{}",
        err1
    );

    // Calling an `inout self` method on a `let` binding must be refused.
    let immut_src = "\
struct Counter
    n: u8

impl Counter
    fun inc (inout self)
        self.n = self.n + 8'd1

fun f (x: u8) -> u8
    let c = Counter(x)
    c.inc()
    return c.n
";
    let err2 = compile_err(immut_src);
    assert!(
        err2.contains("let") || err2.contains("var") || err2.contains("assigned"),
        "expected immutable receiver refusal, got:\n{}",
        err2
    );

    // Calling an associated function (no `self`) via `.` must be refused.
    let assoc_dot_src = "\
struct Counter
    n: u8

impl Counter
    fun zero () -> Counter
        return Counter(8'd0)

fun f (x: u8) -> u8
    let c = Counter(x)
    let z = c.zero()
    return z.n
";
    let err3 = compile_err(assoc_dot_src);
    assert!(
        err3.contains("associated function") || err3.contains("no `self`"),
        "expected associated-fn dot refusal, got:\n{}",
        err3
    );
}

#[test]
fn first_one_and_last_one_match_reference_across_widths_and_array_masks() {
    for &w in &[1u32, 3, 4, 7, 8, 16, 32, 64] {
        let idx_w = if w <= 1 { 1 } else { 32 - (w - 1).leading_zeros() };
        let src = format!(
            "\
fun enc_uint (m: u{w}) -> u{out_w}
    let (f_idx, f_ok) = @first_one(m)
    let (l_idx, l_ok) = @last_one(m)
    return @zext(f_idx, {out_w}) | (@zext(f_ok, {out_w}) << {idx_w}) | (@zext(l_idx, {out_w}) << {s2}) | (@zext(l_ok, {out_w}) << {s3})

fun enc_arr (m: [u1; {w}]) -> u{out_w}
    let (f_idx, f_ok) = @first_one(m)
    let (l_idx, l_ok) = @last_one(m)
    return @zext(f_idx, {out_w}) | (@zext(f_ok, {out_w}) << {idx_w}) | (@zext(l_idx, {out_w}) << {s2}) | (@zext(l_ok, {out_w}) << {s3})
",
            w = w,
            idx_w = idx_w,
            s2 = idx_w + 1,
            s3 = 2 * idx_w + 1,
            out_w = 2 * idx_w + 2,
        );
        let mut cu = Circuit::new(&src, "enc_uint");
        let mut ca = Circuit::new(&src, "enc_arr");

        let mut samples: Vec<u128> = vec![0];
        if w <= 8 {
            for v in 0..(1u128 << w) {
                samples.push(v);
            }
        } else {
            for bit in 0..w {
                samples.push(1u128 << bit);
                samples.push((1u128 << bit) | (1u128 << (w - 1)));
                samples.push((1u128 << bit) | 1u128);
            }
            let all = if w == 64 { u64::MAX as u128 } else { (1u128 << w) - 1 };
            samples.push(all);
            samples.push(0xA5A5_5A5A_1234_5678u128 & all);
        }

        for m in samples {
            let (exp_f_idx, exp_f_ok, exp_l_idx, exp_l_ok) = if m == 0 {
                (0u128, 0u128, 0u128, 0u128)
            } else {
                let f = m.trailing_zeros() as u128;
                let l = (127 - m.leading_zeros()) as u128;
                (f, 1, l, 1)
            };
            let expected = exp_f_idx
                | (exp_f_ok << idx_w)
                | (exp_l_idx << (idx_w + 1))
                | (exp_l_ok << (2 * idx_w + 1));

            cu.set("m", m);
            assert_eq!(cu.out("result"), expected, "u{w} mask={m:#x}");
            ca.set("m", m);
            assert_eq!(ca.out("result"), expected, "[u1; {w}] mask={m:#x}");
        }
    }
}

#[test]
fn onehot_mux_works_for_scalars_structs_and_enums_and_rejects_mismatches() {
    let src = "\
struct Entry
    tag: u8
    val: u16

fun mux_u16 (mask: u5, arr: [u16; 5]) -> u16
    return @onehot_mux(mask, arr)

fun mux_struct (mask: [u1; 4], arr: [Entry; 4]) -> u16
    let e = @onehot_mux(mask, arr)
    return @zext(e.tag, 16) + e.val
";
    let mut c1 = Circuit::new(src, "mux_u16");
    let vals = [0x1111u128, 0x2222, 0x3333, 0x4444, 0x5555];
    let packed: u128 = vals
        .iter()
        .enumerate()
        .fold(0u128, |acc, (i, &v)| acc | (v << (i * 16)));
    c1.set("arr", packed);
    c1.set("mask", 0);
    assert_eq!(c1.out("result"), 0);
    for (i, &v) in vals.iter().enumerate() {
        c1.set("mask", 1u128 << i);
        assert_eq!(c1.out("result"), v);
    }

    let src_struct = "\
struct Entry
    tag: u8
    val: u16

fun mux_struct (mask: [u1; 4], t0: u8, v0: u16, t1: u8, v1: u16, t2: u8, v2: u16, t3: u8, v3: u16) -> u16
    var arr: [Entry; 4] = @zeroed()
    arr[0] = Entry(t0, v0)
    arr[1] = Entry(t1, v1)
    arr[2] = Entry(t2, v2)
    arr[3] = Entry(t3, v3)
    let e = @onehot_mux(mask, arr)
    return @zext(e.tag, 16) + e.val
";
    let mut cs = Circuit::new(src_struct, "mux_struct");
    cs.set("t0", 1); cs.set("v0", 10);
    cs.set("t1", 2); cs.set("v1", 20);
    cs.set("t2", 3); cs.set("v2", 30);
    cs.set("t3", 4); cs.set("v3", 40);
    for i in 0..4u32 {
        cs.set("mask", 1u128 << i);
        assert_eq!(cs.out("result"), ((i + 1) + (i + 1) * 10) as u128);
    }

    // Mismatched mask width must be refused.
    let bad = "\
fun f (m: u3, arr: [u8; 4]) -> u8
    return @onehot_mux(m, arr)
";
    let err = compile_err(bad);
    assert!(err.contains("does not match"), "got:\n{}", err);
}

#[test]
fn popcount_matches_reference_across_widths_and_array_masks() {
    for &w in &[1u32, 3, 4, 7, 8, 16, 32, 64] {
        let out_w = 128 - (w as u128).leading_zeros();
        let src = format!(
            "\
fun pop_u (m: u{w}) -> u{out_w}
    return @popcount(m)

fun pop_a (m: [u1; {w}]) -> u{out_w}
    return @popcount(m)
",
            w = w,
            out_w = out_w,
        );
        let mut cu = Circuit::new(&src, "pop_u");
        let mut ca = Circuit::new(&src, "pop_a");
        let all = if w == 64 { u64::MAX as u128 } else { (1u128 << w) - 1 };
        let samples: Vec<u128> = if w <= 8 {
            (0..=(all)).collect()
        } else {
            vec![
                0,
                1,
                all,
                1u128 << (w - 1),
                0x5555_5555_5555_5555u128 & all,
                0xAAAA_AAAA_AAAA_AAAAu128 & all,
                0xF0F0_0F0F_1357_9BDFu128 & all,
            ]
        };
        for m in samples {
            let exp = m.count_ones() as u128;
            cu.set("m", m);
            assert_eq!(cu.out("result"), exp, "u{w} m={m:#x}");
            ca.set("m", m);
            assert_eq!(ca.out("result"), exp, "[u1; {w}] m={m:#x}");
        }
    }
}

#[test]
fn generated_verilog_is_portable_and_passes_formatter() {
    let src = "\
struct BitSet<`N>
    bits: u<`N>

impl BitSet<`N>
    fun set (inout self, i: u<@bits(`N - 1)>)
        self.bits = self.bits | (@zext(1'b1, `N) << i)

    fun count (self) -> u<@bits(`N)>
        return @popcount(self.bits)

fun demo (mask: u16, vals: [u8; 16], idx: u4) -> u8
    var bs = BitSet::<16>(mask)
    bs.set(idx)
    let (first, found) = @first_one(bs.bits)
    let sel = @onehot_mux(bs.bits, vals)
    let cnt = bs.count()
    return if found then sel + @zext(first, 8) + @zext(cnt, 8) else 8'd0
";
    let map = SourceMap::new("portable.ddl", src);
    let verilog = compile_to_verilog(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("compile failed:\n{}", map.render_all(&d)));
    let code_lines: String = verilog
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!code_lines.contains("$clog2"), "must never emit $clog2:\n{}", verilog);
    assert!(!code_lines.contains("'("), "must never emit SV width casts:\n{}", verilog);
    assert!(!code_lines.contains("function "), "must never emit Verilog functions:\n{}", verilog);

    // Verify generated Verilog passes Verilator -Wall when Verilator is available.
    if let Some(verilator) = std::env::var_os("VERILATOR") {
        let tmp = std::env::temp_dir().join("ddl_phase3_demo.v");
        std::fs::write(&tmp, &verilog).unwrap();
        let out = std::process::Command::new(&verilator)
            .args(["--lint-only", "-Wall", "examples/lint.vlt"])
            .arg(&tmp)
            .output()
            .expect("invoke verilator");
        let _ = std::fs::remove_file(&tmp);
        assert!(
            out.status.success(),
            "verilator -Wall failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Formatting preserves `impl` blocks and methods.
    let messy = format!("{}   \n", src);
    match format_source(&messy) {
        Outcome::Changed(out) => {
            assert!(out.contains("impl BitSet<`N>"));
            assert!(out.contains("@popcount"));
        }
        other => panic!("expected Changed, got {:?}", other),
    }
}
