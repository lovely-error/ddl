// Parser tests for multi-line delimited constructs, trailing commas,
// keyword-prefix statements, extra whitespace in types/qualifiers, and
// header/statement-line diagnostics.

use ddl::diag::SourceMap;
use ddl::driver::{check, compile_to_verilog, parse_source};
use ddl::fmt::{Outcome, format_source};
use ddl::verilog::EmitOptions;

fn compile_ok(src: &str) -> String {
    let map = SourceMap::new("t.ddl", src);
    compile_to_verilog(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("expected compile success, got:\n{}", map.render_all(&d)))
}

fn check_ok(src: &str) {
    let map = SourceMap::new("t.ddl", src);
    check(&map, &EmitOptions::default())
        .unwrap_or_else(|d| panic!("expected check success, got:\n{}", map.render_all(&d)));
}

fn first_error(src: &str) -> (u32, String) {
    let map = SourceMap::new("t.ddl", src);
    let diags = match compile_to_verilog(&map, &EmitOptions::default()) {
        Ok(v) => panic!("expected failure, got:\n{}", v),
        Err(d) => d,
    };
    let text = map.render_all(&diags);
    let line = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("--> t.ddl:"))
        .and_then(|rest| rest.split(':').next().map(str::to_string))
        .unwrap_or_else(|| panic!("no location in:\n{}", text))
        .parse()
        .expect("a line number");
    (line, text)
}

// ---- Group 1: multi-line & trailing-comma delimited syntax ----------------

#[test]
fn multiline_param_lists_with_closing_paren_on_newline_and_trailing_commas() {
    let src = concat!(
        "extern ext_mod (\n",
        "  a: buffer in u8,\n",
        "  b: buffer out u8,\n",
        ")\n",
        "fun add_pair (\n",
        "  x: u8, -- first\n",
        "  y: u8, -- second\n",
        "  -- trailing comment\n",
        ") -> u8\n",
        "  return x + y\n",
        "sequence stage (\n",
        "  src: buffer in u8,\n",
        "  dst: buffer out u8\n",
        ")\n",
        "  let v = @rcv(src)\n",
        "  |||\n",
        "  @send(dst, add_pair(v, 8'd1))\n",
        "process worker (\n",
        "  src: buffer in u8,\n",
        "  dst: buffer out u8,\n",
        "  bias: u8 = 8'd2,\n",
        ")\n",
        "  loop\n",
        "    let v = @rcv(src)\n",
        "    @send(dst, v + bias)\n",
        "graph top (\n",
        "  inp: buffer in u8,\n",
        "  outp: buffer out u8,\n",
        ")\n",
        "  let mid: buffer u8\n",
        "  stage(\n",
        "    inp,\n",
        "    mid,\n",
        "  )\n",
        "  worker(\n",
        "    mid,\n",
        "    outp\n",
        "  )\n",
    );
    check_ok(src);
}

#[test]
fn multiline_impl_method_headers_and_self_receivers() {
    let src = concat!(
        "state Acc\n",
        "  val: u8 = 8'd0\n",
        "impl Acc\n",
        "  fun peek (\n",
        "    self,\n",
        "  ) -> u8\n",
        "    return self.val\n",
        "  proc bump (\n",
        "    inout self,\n",
        "    delta: u8,\n",
        "  ) -> u8\n",
        "    self.val = self.val + delta\n",
        "    return self.val\n",
        "process p (src: buffer in u8, dst: buffer out u8)\n",
        "  var acc: Acc\n",
        "  loop\n",
        "    let v = @rcv(src)\n",
        "    let next = acc.bump(\n",
        "      v,\n",
        "    )\n",
        "    @send(dst, next + acc.peek(\n",
        "    ))\n",
    );
    compile_ok(src);
}

#[test]
fn multiline_calls_concats_nested_and_top_level_const() {
    // Top-level column-0 closing `}` inside `{ ... }` parses cleanly even at
    // parent_depth == 0.
    let top_concat = SourceMap::new(
        "t.ddl",
        concat!(
            "const MAGIC = {\n",
            "  4'hA,\n",
            "  4'h5,\n",
            "}\n",
        ),
    );
    let parsed = parse_source(&top_concat).expect("top-level multiline concat should parse");
    assert_eq!(parsed.decls.len(), 1);

    let src = concat!(
        "const SHIFT = @clog2(\n",
        "  16,\n",
        ")\n",
        "fun mix (a: u8, b: u8) -> u8\n",
        "  return a ^ b\n",
        "fun zero () -> u8\n",
        "  return 8'd0\n",
        "fun f (a: u8, b: u8, c: u8, o: out u8)\n",
        "  let nested = mix(\n",
        "    mix(\n",
        "      a,\n",
        "      b,\n",
        "    ),\n",
        "    {\n",
        "      c[7..4],\n",
        "      4'h5,\n",
        "    },\n",
        "  )\n",
        "  let z = zero(\n",
        "  )\n",
        "  o = nested + z + @zext(SHIFT, 8)\n",
    );
    compile_ok(src);
}

#[test]
fn missing_comma_in_call_or_concat_is_rejected() {
    let (line, text) = first_error(concat!(
        "fun add (a: u8, b: u8) -> u8\n",
        "  return a + b\n",
        "fun f (a: u8, b: u8, o: out u8)\n",
        "  o = add(a b)\n",
    ));
    assert_eq!(line, 4, "{}", text);
    assert!(text.contains("expected `,` or `)`"), "{}", text);

    let (line, text) = first_error(concat!(
        "fun f (a: u4, b: u4, o: out u8)\n",
        "  o = {a b}\n",
    ));
    assert_eq!(line, 2, "{}", text);
    assert!(text.contains("expected `,` or `}`"), "{}", text);
}

#[test]
fn spaces_and_newlines_inside_parens_and_subscripts() {
    let src = concat!(
        "struct Pair\n",
        "  lo: u4\n",
        "  hi: u4\n",
        "fun f (a: u8, b: u8, p: Pair, arr: [u8; 4], idx: u2, o: out u8)\n",
        "  let spaced = ( a + b )\n",
        "  let wrapped = (\n",
        "    ( a ^ b )\n",
        "    + (\n",
        "      if a == b then\n",
        "        8'd1\n",
        "      else\n",
        "        8'd2\n",
        "    )\n",
        "  )\n",
        "  let chained = (\n",
        "    p\n",
        "      .hi\n",
        "  )\n",
        "  let elem = arr[ idx ]\n",
        "  let elem2 = arr[\n",
        "    idx\n",
        "    + 2'd1\n",
        "  ]\n",
        "  let slice = a[ 7 .. 4 ]\n",
        "  o = spaced + wrapped + elem + elem2 + {chained, slice}\n",
    );
    compile_ok(src);
}

#[test]
fn multiline_generics_types_static_assert_tuple_binding_and_enum_payload() {
    let src = concat!(
        "const W = 4\n",
        "@static_assert(\n",
        "  W == 4,\n",
        "  \"W must be four\",\n",
        ")\n",
        "struct Boxed<\n",
        "  `T,\n",
        "  `N,\n",
        ">\n",
        "  items: [\n",
        "    `T;\n",
        "    `N\n",
        "    + 0\n",
        "  ]\n",
        "enum Maybe<\n",
        "  `T,\n",
        ">\n",
        "  None\n",
        "  Some(\n",
        "    `T\n",
        "  )\n",
        "type Word = u<\n",
        "  W\n",
        "  + 4\n",
        ">\n",
        "fun id<`T> (x: `T) -> `T\n",
        "  return x\n",
        "process p (src: buffer in Word, dst: buffer out Word)\n",
        "  const BW = @width(\n",
        "    Word\n",
        "  )\n",
        "  @static_assert(BW == 8,)\n",
        "  var b: Boxed<\n",
        "    Word,\n",
        "    2,\n",
        "  > = @zeroed()\n",
        "  loop\n",
        "    let (\n",
        "      v,\n",
        "      ok,\n",
        "    ) = @try_rcv(src)\n",
        "    if ok then\n",
        "      b.items[ 0 ] = id::<\n",
        "        Word,\n",
        "      >(v)\n",
        "      @send(dst, b.items[0])\n",
    );
    compile_ok(src);
}

#[test]
fn fmt_accepts_multiline_closing_parens_and_trailing_commas() {
    let src = concat!(
        "fun f (\n",
        "  a: u8,\n",
        "  o: out u8,\n",
        ")\n",
        "  o = a\n",
    );
    assert_eq!(format_source(src), Outcome::Unchanged);
}

// ---- Group 2: keyword-prefix statements & extra-space types/qualifiers ----

#[test]
fn identifiers_starting_with_keywords_parse_as_statements() {
    let src = concat!(
        "fun f (c: u1, a: u8, o: out u8)\n",
        "  var if_valid: u8 = 8'd0\n",
        "  var for_idx: u8 = 8'd0\n",
        "  var loop_cnt: u8 = 8'd0\n",
        "  var matched: u8 = 8'd0\n",
        "  var else_val: u8 = 8'd0\n",
        "  var return_val: u8 = 8'd0\n",
        "  var break_flag: u8 = 8'd0\n",
        "  if_valid = a\n",
        "  for_idx = a + 8'd1\n",
        "  loop_cnt += 8'd2\n",
        "  matched = a ^ 8'd3\n",
        "  if c then\n",
        "    else_val = a\n",
        "  else_val = else_val + 8'd1\n",
        "  return_val = if_valid + for_idx + loop_cnt\n",
        "  break_flag = matched + else_val\n",
        "  o = return_val + break_flag\n",
    );
    compile_ok(src);
}

#[test]
fn for_loop_requires_delimiter_after_in() {
    let (line, text) = first_error(concat!(
        "fun f (o: out u8)\n",
        "  var acc: u8 = 8'd0\n",
        "  for i in0..4\n",
        "    acc += 8'd1\n",
        "  o = acc\n",
    ));
    assert_eq!(line, 3, "{}", text);
}

#[test]
fn extra_spaces_in_qualifiers_and_types_are_accepted() {
    let src = concat!(
        "type buffer_t = u8\n",
        "type wire_t = u8\n",
        "type out_t = u8\n",
        "type inout_t = u8\n",
        "fun f (a: buffer_t, b: wire_t, c: out_t, d: inout_t, o: out  [u8; 2])\n",
        "  var tmp: [u8; 2] = @zeroed()\n",
        "  tmp[0] = a + b\n",
        "  tmp[1] = c + d\n",
        "  o = tmp\n",
        "process p (\n",
        "  src: buffer  in  [u8; 2],\n",
        "  dst: buffer  out  [u8; 2],\n",
        ")\n",
        "  var mem: #[impl( lutram )] [u8; 4] = @zeroed()\n",
        "  loop\n",
        "    let v = @rcv(src)\n",
        "    mem[0] = v[0]\n",
        "    @send(dst, v)\n",
    );
    check_ok(src);
}

// ---- Group 3: header & statement-line diagnostics -------------------------

#[test]
fn multiline_header_missing_comma_blames_the_param_line() {
    let (line, text) = first_error(concat!(
        "process p (\n",
        "  a: buffer in u8\n",
        "  b: buffer out u8\n",
        ")\n",
        "  loop\n",
        "    let v = @rcv(a)\n",
        "    @send(b, v)\n",
    ));
    assert_eq!(line, 3, "{}", text);
    assert!(text.contains("expected `,` or `)` after parameter"), "{}", text);
    assert!(!text.contains("unexpected `process`"), "{}", text);
}

#[test]
fn missing_colon_in_param_names_the_parameter() {
    let (line, text) = first_error(concat!(
        "process p (\n",
        "  a: buffer in u8,\n",
        "  b buffer out u8\n",
        ")\n",
        "  loop\n",
        "    let v = @rcv(a)\n",
        "    @send(b, v)\n",
    ));
    assert_eq!(line, 3, "{}", text);
    assert!(text.contains("expected `:` after parameter `b`"), "{}", text);
}

#[test]
fn bad_buffer_or_wire_qualifier_explains_itself() {
    let (line, text) = first_error(concat!(
        "process p (a: buffer sideways u8)\n",
        "  return\n",
    ));
    assert_eq!(line, 1, "{}", text);
    assert!(text.contains("`buffer` must be followed by `in` or `out`"), "{}", text);

    let (line, text) = first_error("extern e (a: wire sideways u8)\n");
    assert_eq!(line, 1, "{}", text);
    assert!(text.contains("`wire` must be followed by `in` or `out`"), "{}", text);
}

#[test]
fn missing_indented_body_is_diagnosed_clearly() {
    let (line, text) = first_error(concat!(
        "process p (a: buffer in u8)\n",
        "fun f (x: u8, o: out u8)\n",
        "  o = x\n",
    ));
    assert_eq!(line, 2, "{}", text);
    assert!(text.contains("`process` `p` needs an indented body"), "{}", text);
}

#[test]
fn trailing_token_on_header_or_statement_line_points_at_the_token() {
    let (line, text) = first_error(concat!(
        "process p (a: buffer in u8) extra\n",
        "  return\n",
    ));
    assert_eq!(line, 1, "{}", text);
    assert!(text.contains("unexpected token after `process` header"), "{}", text);

    let (line, text) = first_error(concat!(
        "process p (a: buffer in u8, b: buffer out u8)\n",
        "  loop\n",
        "    let x = @rcv(a) )\n",
        "    @send(b, x)\n",
    ));
    assert_eq!(line, 3, "{}", text);
    assert!(text.contains("unexpected trailing tokens on statement line"), "{}", text);

    let (line, text) = first_error(concat!(
        "fun f (a: u8, o: out u8)\n",
        "  let x = a )\n",
        "  o = x\n",
    ));
    assert_eq!(line, 2, "{}", text);
    assert!(text.contains("`)` does not belong in a `fun` body"), "{}", text);
}

#[test]
fn impl_method_header_error_blames_param_not_impl_body() {
    let (line, text) = first_error(concat!(
        "state Counter\n",
        "  n: u8 = 8'd0\n",
        "impl Counter\n",
        "  fun add (self, x u8) -> u8\n",
        "    return self.n + x\n",
    ));
    assert_eq!(line, 4, "{}", text);
    assert!(text.contains("expected `:` after parameter `x`"), "{}", text);
}

#[test]
fn missing_return_type_const_eq_and_type_eq_are_diagnosed() {
    let (line, text) = first_error(concat!(
        "fun f (a: u8) ->\n",
        "  return a\n",
    ));
    assert_eq!(line, 1, "{}", text);
    assert!(text.contains("expected a return type after `->`"), "{}", text);

    let (line, text) = first_error("const N 4\n");
    assert_eq!(line, 1, "{}", text);
    assert!(text.contains("expected `=` after constant `N`"), "{}", text);

    let (line, text) = first_error("type Word u8\n");
    assert_eq!(line, 1, "{}", text);
    assert!(text.contains("expected `=` after type alias `Word`"), "{}", text);
}

#[test]
fn unclosed_paren_and_subscript_produce_pinpoint_diagnostics() {
    let (line, text) = first_error(concat!(
        "fun f (a: u8, o: out u8)\n",
        "  let x = (a + 8'd1\n",
        "  o = x\n",
    ));
    assert_eq!(line, 3, "{}", text);
    assert!(text.contains("expected `)` to close parenthesized expression"), "{}", text);

    let (line, text) = first_error(concat!(
        "fun f (a: [u8; 4], o: out u8)\n",
        "  let x = a[0\n",
        "  o = x\n",
    ));
    assert_eq!(line, 3, "{}", text);
    assert!(text.contains("expected `]` to close subscript"), "{}", text);
}
