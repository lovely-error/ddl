// Compilation driver: source text in, diagnostics or declarations out.
//
// This exists so that every stage has one place to report from. Before it,
// `parse_top_level` returned a bare `*const u8` and the only caller rendered
// it as `panic!("{}", *err as char)` -- the entire user-facing parse error was
// one character.

use std::collections::{BTreeSet, HashSet};

use crate::diag::{Diag, DiagSink, Severity, SourceMap, Span};
use crate::hir::{
    FunId, HirCallArg, HirExpr, HirExprKind, HirFun, HirLvalue, HirLvalueStep, HirProgram, HirStmt,
};
use crate::ir::{lower_function, lower_process};
use crate::lex::{find_tab, parse_top_level, TopLevelDecl};
use crate::sema::SemaDb;
use crate::sema_kinds::RawProgram;
use crate::verilog::{EmitOptions, emit_banner, emit_modules};

/// One file's declarations and their source-map context for diagnostics.
/// Identifier and string text is owned by the AST. Extracting declarations
/// from this wrapper is safe even after the source map has been dropped;
/// source-location metadata is meaningful only with its original map.
pub struct Parsed<'a> {
    pub decls: Vec<TopLevelDecl>,
    _buffer: std::marker::PhantomData<&'a SourceMap>,
}

/// Parses one source file.
///
/// Parsing borrows the source while scanning. Returned identifier and string
/// spans own their text, while retaining source locations for diagnostics.
pub fn parse_source<'a>(map: &'a SourceMap) -> Result<Parsed<'a>, Vec<Diag>> {
    let base = map.base_ptr();
    let end = map.end_ptr();

    // Checked before parsing rather than during. The parser counts only spaces
    // for indentation, so a tab does not fail -- it silently changes which
    // block a statement belongs to, which is far worse than an error.
    if let Some(tab) = find_tab(base, end) {
        let span = map.span_at_ptr(tab);
        return Err(vec![Diag::error(span, "tab character in source")
            .with_note("DDL blocks are delimited by indentation, which counts spaces only")]);
    }

    match unsafe { parse_top_level(base, map.len()) } {
        Ok(decls) => Ok(Parsed { decls, _buffer: std::marker::PhantomData }),
        Err(err) => {
            // Depth exhaustion is not a syntax error at the token it stopped
            // on: the source is nested past what the parser will follow, and
            // saying `unexpected \`(\`` about the ninety-seventh one sends the
            // reader looking at a parenthesis that is no different from the
            // ninety-sixth.
            if crate::lex::nesting_overflowed() {
                let span = map.span_at_ptr(err.at);
                return Err(vec![
                    Diag::error(span, "this nests deeper than the parser will follow")
                        .with_note(format!(
                            "the limit is {} levels of brackets or indented blocks; past that the parser runs out of stack, which is a crash rather than a diagnostic",
                            crate::lex::NESTING_LIMIT
                        )),
                ]);
            }
            // A parser that knew what was wrong said so. Only used when it
            // sits at or past where the parse gave up, so a diagnosis left
            // behind by a speculative parse some other parser then succeeded
            // at is never what gets reported.
            if let Some(d) = crate::lex::taken_diagnosis()
                && d.at as usize >= err.at as usize
            {
                let diag = Diag::error(map.span_at_ptr(d.at), d.message);
                return Err(vec![match d.note {
                    Some(note) => diag.with_note(note),
                    None => diag,
                }]);
            }

            let span = map.span_at_ptr(err.at);
            let offset = map.offset_of(err.at);
            let word: String = if offset >= map.len() {
                String::new()
            } else {
                map.text()[offset as usize..]
                    .chars()
                    .take_while(|c| !c.is_whitespace())
                    .take(24)
                    .collect()
            };

            // Inside a declaration the keyword is not the problem -- the line
            // is -- so the message names the line and the note says what a
            // body of that kind holds. Reporting `unexpected \`fun\`` at the
            // declaration, which is what this did, blames the one line that
            // parsed.
            let (msg, note) = match err.inside {
                Some(kind) => (
                    if word.is_empty() {
                        format!("this does not belong in {} body", a_kind(kind))
                    } else {
                        format!("`{}` does not belong in {} body", word, a_kind(kind))
                    },
                    body_hint(kind).to_string(),
                ),
                None => (
                    if offset >= map.len() {
                        "unexpected end of input".to_string()
                    } else if word.is_empty() {
                        "unexpected input here".to_string()
                    } else {
                        format!("unexpected `{}`", word)
                    },
                    "expected a top-level `process`, `sequence`, `graph`, `fun`, `struct`, `state`, `enum`, `impl`, `extern`, `const`, `type` or `@static_assert` declaration".to_string(),
                ),
            };
            Err(vec![Diag::error(span, msg).with_note(note)])
        }
    }
}

/// `a \`graph\``, `an \`enum\`` -- the article that reads correctly.
fn a_kind(kind: &str) -> String {
    let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!("{} `{}`", article, kind)
}

/// What each kind of declaration holds, for the note under a body error.
fn body_hint(kind: &str) -> &'static str {
    match kind {
        "graph" => "a graph body declares a pipe with `let <name>: buffer <T>`, or instantiates one with `Name(a, b)`",
        "enum" => "an enum body names one variant per line, with either `(<payload type>)` or `= <discriminant>` after the name, and never both",
        "struct" => "a struct body names one field per line, as `<name>: <type>`",
        "state" => "a state body names one storage field per line, as `<name>: <type> [= <reset>]`",
        "impl" => "an impl body holds associated `const`, `fun`, or `proc` methods",
        "sequence" => "a sequence body holds statements and `|||` stage cuts",
        _ => "a body holds one statement per line, indented past the declaration",
    }
}

/// Source in, Verilog-2005 out.
///
/// The whole vertical slice: parse, resolve precedence, type and lower each
/// combinational `fun`, emit. Declarations that are not functions are skipped
/// with a diagnostic rather than silently ignored -- `process` and `sequence`
/// need a state machine and a pipeline scheduler respectively.
/// How far to run, and what to print.
///
/// The two early exits are for reading, not for feeding to another tool: they
/// answer "did the parser see what I wrote" and "what did the compiler decide"
/// without having to infer either from the Verilog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emit {
    /// Declarations after precedence resolution.
    Ast,
    /// Lowered modules, before the backend folds anything.
    Ir,
    /// The generated Verilog-2005.
    Verilog,
    /// Graphviz of the `graph` declarations: what is connected to what.
    Dot,
    /// Everything the other modes check, and nothing they produce.
    ///
    /// `ddl check` used to run the whole of `Emit::Verilog`, which made it ask
    /// which module the file was FOR -- a question about producing an artifact,
    /// not about whether the source is correct. A file with several roots
    /// therefore failed to CHECK until an export was chosen, and the
    /// `--bare-export` the message suggested was parsed and then dropped on
    /// the floor, so taking the advice changed nothing.
    Check,
}

/// Result of a successful compilation, carrying any non-fatal warnings.
#[derive(Debug, Clone)]
pub struct CompileOutput {
    pub output: String,
    pub warnings: Vec<Diag>,
}

pub fn compile_to_verilog(map: &SourceMap, opts: &EmitOptions) -> Result<String, Vec<Diag>> {
    compile(map, opts, Emit::Verilog)
}

/// Checks a program without choosing an export or rendering anything.
///
/// Every declaration is parsed, resolved and lowered, so this reports what a
/// build would report about the source itself -- and nothing about which of
/// several roots the output should present, which is a question only a build
/// has to answer.
pub fn check(map: &SourceMap, opts: &EmitOptions) -> Result<(), Vec<Diag>> {
    check_with_warnings(map, opts).map(|_| ())
}

/// Like [`check`], returning any non-fatal warnings emitted during checking.
pub fn check_with_warnings(map: &SourceMap, opts: &EmitOptions) -> Result<Vec<Diag>, Vec<Diag>> {
    compile_with_warnings(map, opts, Emit::Check).map(|out| out.warnings)
}

/// The stack the compiler runs on.
///
/// Recursive descent puts source nesting on the stack, and a debug build
/// spends about eight times as much of it per level as a release build does --
/// so the depth a program compiles at would otherwise depend on which binary
/// compiled it. Fifty levels of parentheses was enough to kill the debug
/// binary, which is not a diagnostic but a dead process.
///
/// A thread with a known stack makes the limit a property of the language
/// rather than of the build profile. `lex::NESTING_LIMIT` is then a rule
/// somebody chose, and it is enforced identically everywhere.
const COMPILER_STACK: usize = 64 * 1024 * 1024;

/// Lowers one declaration, and refuses to lose it quietly.
///
/// A lowering that returns `None` is claiming it already explained itself. When
/// it has not, the declaration disappears from the output while the build still
/// reports success -- `ddl build` writing a Verilog file that is missing one of
/// the functions it was given, exit code 0. A range whose ends would not fold
/// did exactly that. The reason belongs at the mistake, so this does not try to
/// produce one; it makes the silence itself an error, so no future `None` on
/// this path can cost a declaration.
fn lowered<T>(
    sink: &mut DiagSink,
    what: &str,
    name: &str,
    span: Span,
    lower: impl FnOnce(&mut DiagSink) -> Option<T>,
) -> Option<T> {
    let before = sink.error_count();
    let lowered = lower(sink);
    if lowered.is_none() && sink.error_count() == before {
        sink.push(
            Diag::error(
                span,
                format!(
                    "internal error: {} `{}` failed to compile without reporting why; this is a bug in the compiler",
                    what,
                    name
                ),
            )
            .as_internal(),
        );
    }
    lowered
}

pub fn compile(map: &SourceMap, opts: &EmitOptions, emit: Emit) -> Result<String, Vec<Diag>> {
    compile_with_warnings(map, opts, emit).map(|out| out.output)
}

/// Like [`compile`], also returning any non-fatal warnings emitted on success.
pub fn compile_with_warnings(
    map: &SourceMap,
    opts: &EmitOptions,
    emit: Emit,
) -> Result<CompileOutput, Vec<Diag>> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(COMPILER_STACK)
            .name("ddl-compile".to_string())
            .spawn_scoped(scope, || compile_on_this_stack(map, opts, emit))
            .expect("a thread for the compiler")
            .join()
            .unwrap_or_else(|_| {
                Err(vec![Diag::internal_error(
                    "the compiler panicked; this is a bug in the compiler",
                )])
            })
    })
}

/// Lowers every hardware declaration in `map` to IR `Module`s without export
/// pruning or Verilog emission. Used by behavioral test harnesses.
pub fn lower_to_modules(
    map: &SourceMap,
    opts: &EmitOptions,
) -> Result<Vec<crate::ir::Module>, Vec<Diag>> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(COMPILER_STACK)
            .name("ddl-lower".to_string())
            .spawn_scoped(scope, || lower_to_modules_on_this_stack(map, opts))
            .expect("a thread for the compiler")
            .join()
            .unwrap_or_else(|_| {
                Err(vec![Diag::internal_error(
                    "the compiler panicked; this is a bug in the compiler",
                )])
            })
    })
}

fn expr_has_pow(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::Pow { .. } => true,
        HirExprKind::Bin { lhs, rhs, .. } | HirExprKind::Cmp { lhs, rhs, .. } => {
            expr_has_pow(lhs) || expr_has_pow(rhs)
        }
        HirExprKind::Un { arg, .. }
        | HirExprKind::Slice { arg, .. }
        | HirExprKind::Field { base: arg, .. }
        | HirExprKind::Repeat { arg, .. }
        | HirExprKind::ZExt { arg, .. }
        | HirExprKind::SExt { arg, .. }
        | HirExprKind::Trunc { arg, .. }
        | HirExprKind::Cast { arg }
        | HirExprKind::Popcount { mask: arg } => expr_has_pow(arg),
        HirExprKind::DynSlice { arg, base, .. } => expr_has_pow(arg) || expr_has_pow(base),
        HirExprKind::ArrayIndex { base, index, .. } => expr_has_pow(base) || expr_has_pow(index),
        HirExprKind::OneHotMux { mask, array } => expr_has_pow(mask) || expr_has_pow(array),
        HirExprKind::Concat(ps) => ps.iter().any(expr_has_pow),
        HirExprKind::Select { cond, then_val, else_val } => {
            expr_has_pow(cond) || expr_has_pow(then_val) || expr_has_pow(else_val)
        }
        HirExprKind::Call { args, .. } | HirExprKind::StateCall { args, .. } => {
            args.iter().any(expr_has_pow)
        }
        HirExprKind::TrySend { value, .. } => expr_has_pow(value),
        HirExprKind::MemRead { index, .. } => expr_has_pow(index),
        HirExprKind::Const(_)
        | HirExprKind::Uninit
        | HirExprKind::Local(_)
        | HirExprKind::Reg(_)
        | HirExprKind::StateField { .. }
        | HirExprKind::DropPipe { .. } => false,
    }
}

fn lvalue_has_pow(lv: &HirLvalue) -> bool {
    lv.steps.iter().any(|st| match st {
        HirLvalueStep::DynIndex { index, .. } => expr_has_pow(index),
        HirLvalueStep::Field { .. } | HirLvalueStep::ConstIndex { .. } => false,
    })
}

fn call_arg_has_pow(arg: &HirCallArg) -> bool {
    match arg {
        HirCallArg::In(e) => expr_has_pow(e),
        HirCallArg::InOut { read, target } => expr_has_pow(read) || lvalue_has_pow(target),
    }
}

fn stmts_have_pow(stmts: &[HirStmt]) -> bool {
    stmts.iter().any(|s| match s {
        HirStmt::Bind { init, .. } => expr_has_pow(init),
        HirStmt::BlockingSend { value, .. } => expr_has_pow(value),
        HirStmt::PriorityEnc { mask, .. } => expr_has_pow(mask),
        HirStmt::TryCast { arg, .. } => expr_has_pow(arg),
        HirStmt::CallMulti { args, assign_dest, .. } => {
            args.iter().any(call_arg_has_pow)
                || assign_dest.as_ref().is_some_and(lvalue_has_pow)
        }
        HirStmt::StateCallStmt { args, .. } => args.iter().any(call_arg_has_pow),
        HirStmt::Assign { lvalue, rvalue, .. } => lvalue_has_pow(lvalue) || expr_has_pow(rvalue),
        HirStmt::EffectExpr { expr, .. } => expr_has_pow(expr),
        HirStmt::Return { value, .. } => value.as_ref().is_some_and(expr_has_pow),
        HirStmt::If { cond, then_body, else_body, .. } => {
            expr_has_pow(cond) || stmts_have_pow(then_body) || stmts_have_pow(else_body)
        }
        HirStmt::Match { scrutinee, arms, .. } => {
            expr_has_pow(scrutinee) || arms.iter().any(|a| stmts_have_pow(&a.body))
        }
        HirStmt::For { body, .. } | HirStmt::Loop { body, .. } => stmts_have_pow(body),
        HirStmt::Assert { cond, .. } => expr_has_pow(cond),
        HirStmt::BlockingRecv { .. }
        | HirStmt::TryRecv { .. }
        | HirStmt::Peek { .. }
        | HirStmt::Break { .. } => false,
    })
}

fn fun_has_pow(f: &HirFun) -> bool {
    stmts_have_pow(&f.body)
}

fn collect_calls_in_expr(e: &HirExpr, out: &mut BTreeSet<FunId>) {
    match &e.kind {
        HirExprKind::Call { fun, args } => {
            out.insert(*fun);
            for a in args {
                collect_calls_in_expr(a, out);
            }
        }
        HirExprKind::Bin { lhs, rhs, .. }
        | HirExprKind::Pow { lhs, rhs }
        | HirExprKind::Cmp { lhs, rhs, .. } => {
            collect_calls_in_expr(lhs, out);
            collect_calls_in_expr(rhs, out);
        }
        HirExprKind::Un { arg, .. }
        | HirExprKind::Slice { arg, .. }
        | HirExprKind::Field { base: arg, .. }
        | HirExprKind::Repeat { arg, .. }
        | HirExprKind::ZExt { arg, .. }
        | HirExprKind::SExt { arg, .. }
        | HirExprKind::Trunc { arg, .. }
        | HirExprKind::Cast { arg }
        | HirExprKind::Popcount { mask: arg } => collect_calls_in_expr(arg, out),
        HirExprKind::DynSlice { arg, base, .. } => {
            collect_calls_in_expr(arg, out);
            collect_calls_in_expr(base, out);
        }
        HirExprKind::ArrayIndex { base, index, .. } => {
            collect_calls_in_expr(base, out);
            collect_calls_in_expr(index, out);
        }
        HirExprKind::OneHotMux { mask, array } => {
            collect_calls_in_expr(mask, out);
            collect_calls_in_expr(array, out);
        }
        HirExprKind::Concat(ps) => {
            for p in ps {
                collect_calls_in_expr(p, out);
            }
        }
        HirExprKind::Select { cond, then_val, else_val } => {
            collect_calls_in_expr(cond, out);
            collect_calls_in_expr(then_val, out);
            collect_calls_in_expr(else_val, out);
        }
        HirExprKind::StateCall { args, .. } => {
            for a in args {
                collect_calls_in_expr(a, out);
            }
        }
        HirExprKind::TrySend { value, .. } => collect_calls_in_expr(value, out),
        HirExprKind::MemRead { index, .. } => collect_calls_in_expr(index, out),
        HirExprKind::Const(_)
        | HirExprKind::Uninit
        | HirExprKind::Local(_)
        | HirExprKind::Reg(_)
        | HirExprKind::StateField { .. }
        | HirExprKind::DropPipe { .. } => {}
    }
}

fn collect_calls_in_lvalue(lv: &HirLvalue, out: &mut BTreeSet<FunId>) {
    for st in &lv.steps {
        if let HirLvalueStep::DynIndex { index, .. } = st {
            collect_calls_in_expr(index, out);
        }
    }
}

fn collect_calls_in_arg(arg: &HirCallArg, out: &mut BTreeSet<FunId>) {
    match arg {
        HirCallArg::In(e) => collect_calls_in_expr(e, out),
        HirCallArg::InOut { read, target } => {
            collect_calls_in_expr(read, out);
            collect_calls_in_lvalue(target, out);
        }
    }
}

fn collect_calls_in_stmts(stmts: &[HirStmt], out: &mut BTreeSet<FunId>) {
    for s in stmts {
        match s {
            HirStmt::Bind { init, .. } => collect_calls_in_expr(init, out),
            HirStmt::BlockingSend { value, .. } => collect_calls_in_expr(value, out),
            HirStmt::PriorityEnc { mask, .. } => collect_calls_in_expr(mask, out),
            HirStmt::TryCast { arg, .. } => collect_calls_in_expr(arg, out),
            HirStmt::CallMulti { fun, args, assign_dest, .. } => {
                out.insert(*fun);
                for a in args {
                    collect_calls_in_arg(a, out);
                }
                if let Some(d) = assign_dest {
                    collect_calls_in_lvalue(d, out);
                }
            }
            HirStmt::StateCallStmt { args, .. } => {
                for a in args {
                    collect_calls_in_arg(a, out);
                }
            }
            HirStmt::Assign { lvalue, rvalue, .. } => {
                collect_calls_in_lvalue(lvalue, out);
                collect_calls_in_expr(rvalue, out);
            }
            HirStmt::EffectExpr { expr, .. } => collect_calls_in_expr(expr, out),
            HirStmt::Return { value, .. } => {
                if let Some(v) = value {
                    collect_calls_in_expr(v, out);
                }
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                collect_calls_in_expr(cond, out);
                collect_calls_in_stmts(then_body, out);
                collect_calls_in_stmts(else_body, out);
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                collect_calls_in_expr(scrutinee, out);
                for a in arms {
                    collect_calls_in_stmts(&a.body, out);
                }
            }
            HirStmt::For { body, .. } | HirStmt::Loop { body, .. } => {
                collect_calls_in_stmts(body, out);
            }
            HirStmt::Assert { cond, .. } => collect_calls_in_expr(cond, out),
            HirStmt::BlockingRecv { .. }
            | HirStmt::TryRecv { .. }
            | HirStmt::Peek { .. }
            | HirStmt::Break { .. } => {}
        }
    }
}

/// Computes the set of `FunId`s reachable via runtime calls from processes,
/// sequences, or non-CTFE-only functions.
fn runtime_called_funs(prog: &HirProgram, explicit: &HashSet<&str>) -> BTreeSet<FunId> {
    let mut called = BTreeSet::new();
    for p in &prog.procs {
        collect_calls_in_stmts(&p.body, &mut called);
    }
    for s in &prog.seqs {
        for stage in &s.stages {
            collect_calls_in_stmts(stage, &mut called);
        }
    }
    for f in &prog.funcs {
        let is_ctfe_only_pow =
            prog.const_calls.contains(&f.id) && fun_has_pow(f) && !explicit.contains(f.name.as_str());
        if !is_ctfe_only_pow {
            collect_calls_in_stmts(&f.body, &mut called);
        }
    }
    // Transitive closure across functions.
    let mut work: Vec<FunId> = called.iter().copied().collect();
    while let Some(fid) = work.pop() {
        let mut next = BTreeSet::new();
        collect_calls_in_stmts(&prog.funcs[fid.0 as usize].body, &mut next);
        for callee in next {
            if called.insert(callee) {
                work.push(callee);
            }
        }
    }
    called
}

fn build_hir_program(
    map: &SourceMap,
    opts: &EmitOptions,
    parsed: &Parsed,
) -> Result<HirProgram, Vec<Diag>> {
    let mut sink = DiagSink::new(map);
    let raw = RawProgram::from_decls(map, &parsed.decls, &mut sink);
    if sink.has_errors() {
        return Err(sink.into_diags());
    }
    let mut db = SemaDb::new(map, raw, opts.max_const_steps);
    let Some(hir_prog) = db.check_all() else {
        return Err(db.sink.into_diags());
    };
    if db.sink.has_errors() {
        return Err(db.sink.into_diags());
    }
    let mut sink = db.sink;
    let flat = crate::hir_state::flatten_program(hir_prog, &mut sink);
    if sink.has_errors() {
        return Err(sink.into_diags());
    }
    Ok(flat)
}

fn lower_to_modules_on_this_stack(
    map: &SourceMap,
    opts: &EmitOptions,
) -> Result<Vec<crate::ir::Module>, Vec<Diag>> {
    let parsed = parse_source(map)?;
    let prog = build_hir_program(map, opts, &parsed)?;
    let mut sink = DiagSink::new(map);

    let explicit: HashSet<&str> = opts
        .export
        .export
        .iter()
        .chain(opts.export.bare.iter())
        .map(String::as_str)
        .collect();
    let rt_calls = runtime_called_funs(&prog, &explicit);

    let mut modules = Vec::new();
    for func in &prog.funcs {
        if prog.const_calls.contains(&func.id)
            && fun_has_pow(func)
            && !rt_calls.contains(&func.id)
            && !explicit.contains(func.name.as_str())
        {
            continue;
        }
        if let Some(m) = lowered(&mut sink, "fun", &func.name, func.span, |sink| {
            lower_function(map, &prog.funcs, func, sink)
        }) {
            modules.push(m);
        }
    }
    for seq in &prog.seqs {
        if let Some(m) = lowered(&mut sink, "sequence", &seq.name, seq.span, |sink| {
            crate::ir_pipe::lower_sequence(map, &prog.funcs, seq, sink)
        }) {
            modules.push(m);
        }
    }
    for proc in &prog.procs {
        if let Some(m) = lowered(&mut sink, "process", &proc.name, proc.span, |sink| {
            lower_process(map, &prog.funcs, proc, sink)
        }) {
            modules.push(m);
        }
    }
    if sink.has_errors() {
        return Err(sink.into_diags());
    }
    Ok(modules)
}

fn compile_on_this_stack(
    map: &SourceMap,
    opts: &EmitOptions,
    emit: Emit,
) -> Result<CompileOutput, Vec<Diag>> {
    let parsed = parse_source(map)?;
    let mut sink = DiagSink::new(map);
    let raw = RawProgram::from_decls(map, &parsed.decls, &mut sink);
    if sink.has_errors() {
        return Err(sink.into_diags());
    }

    if emit == Emit::Ast {
        let mut out = String::new();
        for c in &raw.consts {
            out.push_str(&format!("{:#?}\n", c));
        }
        for t in &raw.type_aliases {
            out.push_str(&format!("{:#?}\n", t));
        }
        for sa in &raw.static_asserts {
            out.push_str(&format!("{:#?}\n", sa));
        }
        for e in &raw.enums {
            out.push_str(&format!("{:#?}\n", e));
        }
        for s in &raw.structs {
            out.push_str(&format!("{:#?}\n", s));
        }
        for st in &raw.states {
            out.push_str(&format!("{:#?}\n", st));
        }
        for f in &raw.funcs {
            out.push_str(&format!("{:#?}\n", f));
        }
        for s in &raw.seqs {
            out.push_str(&format!("{:#?}\n", s));
        }
        for p in &raw.procs {
            out.push_str(&format!("{:#?}\n", p));
        }
        for g in &raw.graphs {
            out.push_str(&format!("{:#?}\n", g));
        }
        for im in &raw.impls {
            out.push_str(&format!("{:#?}\n", im));
        }
        return Ok(CompileOutput { output: out, warnings: sink.into_diags() });
    }

    // Pass 2: demand-driven monomorphization, typechecking, and CTFE.
    let mut db = SemaDb::new(map, raw, opts.max_const_steps);
    let Some(hir_prog) = db.check_all() else {
        return Err(db.sink.into_diags());
    };
    if db.sink.has_errors() {
        return Err(db.sink.into_diags());
    }
    let mut sink = db.sink;

    // Pass 2.5: flatten `state` containers into registers/memories and
    // hygienically inline `fun`/`proc` methods on `state` variables.
    let prog = crate::hir_state::flatten_program(hir_prog, &mut sink);
    if sink.has_errors() {
        return Err(sink.into_diags());
    }

    // Pass 3: lower Typed HIR to hardware IR and emit.
    let explicit: HashSet<&str> = opts
        .export
        .export
        .iter()
        .chain(opts.export.bare.iter())
        .map(String::as_str)
        .collect();
    let rt_calls = runtime_called_funs(&prog, &explicit);

    let dumping_ir = emit == Emit::Ir;
    let drawing = emit == Emit::Dot;
    let mut out = if dumping_ir || drawing { String::new() } else { emit_banner(opts) };
    let mut emitted = 0usize;
    let mut drawn: Vec<crate::ir::Module> = Vec::new();
    let mut adapts: Vec<crate::ir_adapt::AdaptUse> = Vec::new();
    let mut cdcs: Vec<crate::ir_cdc_lib::CdcUse> = Vec::new();
    let mut render = |out: &mut String, module: &crate::ir::Module| {
        if drawing || !dumping_ir {
            drawn.push(module.clone());
            return;
        }
        out.push('\n');
        out.push_str(&crate::ir::render_module(module));
    };

    for func in &prog.funcs {
        if prog.const_calls.contains(&func.id)
            && fun_has_pow(func)
            && !rt_calls.contains(&func.id)
            && !explicit.contains(func.name.as_str())
        {
            continue;
        }
        if let Some(module) = lowered(&mut sink, "fun", &func.name, func.span, |sink| {
            lower_function(map, &prog.funcs, func, sink)
        }) {
            render(&mut out, &module);
            emitted += 1;
        }
    }
    for seq in &prog.seqs {
        if let Some(module) = lowered(&mut sink, "sequence", &seq.name, seq.span, |sink| {
            crate::ir_pipe::lower_sequence(map, &prog.funcs, seq, sink)
        }) {
            render(&mut out, &module);
            emitted += 1;
        }
    }
    for proc in &prog.procs {
        if let Some(module) = lowered(&mut sink, "process", &proc.name, proc.span, |sink| {
            lower_process(map, &prog.funcs, proc, sink)
        }) {
            render(&mut out, &module);
            emitted += 1;
        }
    }

    let mut sigs: std::collections::BTreeMap<String, crate::ir_graph::BlockSig> =
        std::collections::BTreeMap::new();
    for ext in &prog.externs {
        sigs.insert(ext.name.clone(), crate::ir_graph::signature_of_extern(ext));
    }
    for seq in &prog.seqs {
        sigs.insert(seq.name.clone(), crate::ir_graph::signature_of_seq(seq));
    }
    for proc in &prog.procs {
        sigs.insert(proc.name.clone(), crate::ir_graph::signature_of_proc(proc));
    }
    for graph in &prog.graphs {
        sigs.insert(graph.name.clone(), crate::ir_graph::signature_of_graph(graph));
    }

    if !prog.graphs.is_empty() {
        crate::ir_graph::check_graph_cycles(&prog.graphs, &mut sink);
        if sink.has_errors() {
            return Err(sink.into_diags());
        }
        let heads: std::collections::BTreeMap<String, crate::ir_pipe::HeadInputs> = prog
            .seqs
            .iter()
            .map(|seq| (seq.name.clone(), crate::ir_pipe::head_inputs_of(seq)))
            .collect();
        crate::ir_graph::check_pipe_deadlock(&sigs, &heads, &prog.graphs, &mut sink);
        if sink.has_errors() {
            return Err(sink.into_diags());
        }
        let mut combs: Vec<crate::ir_graph::CombUse> = Vec::new();
        let mut lowered_graphs = Vec::new();
        for graph in &prog.graphs {
            if let Some(module) = crate::ir_graph::lower_graph(
                &sigs,
                graph,
                &mut combs,
                &mut adapts,
                &opts.export,
                &mut cdcs,
                &mut sink,
            ) {
                lowered_graphs.push(module);
            }
        }
        for use_ in &adapts {
            if let Some(module) = crate::ir_adapt::build(map, use_.kind, &use_.ty, &mut sink) {
                render(&mut out, &module);
                emitted += 1;
            }
        }
        for use_ in &combs {
            if let Some(module) =
                crate::ir_comb::build(map, use_.kind, use_.fan, &use_.ty, &mut sink)
            {
                render(&mut out, &module);
                emitted += 1;
            }
        }
        for module in &lowered_graphs {
            render(&mut out, module);
            emitted += 1;
        }
    }

    if sink.has_errors() {
        return Err(sink.into_diags());
    }
    if drawing {
        return Ok(CompileOutput { output: crate::dot::render(&drawn), warnings: sink.into_diags() });
    }
    if emit == Emit::Check {
        return if sink.has_errors() {
            Err(sink.into_diags())
        } else {
            Ok(CompileOutput { output: String::new(), warnings: sink.into_diags() })
        };
    }
    if emitted == 0 {
        return Err(vec![Diag::error_no_span(
            "nothing to emit: no `fun`, `process`, `sequence` or `graph` declarations found",
        )]);
    }
    if !dumping_ir {
        // Root-file concrete top-level declarations are export candidates.
        // Concrete `impl` methods (`!f.is_root_decl`) are checked eagerly in
        // Tier A without ever becoming export roots.
        let mut candidates: BTreeSet<String> = BTreeSet::new();
        let mut const_helper_candidates: BTreeSet<String> = BTreeSet::new();
        for f in &prog.funcs {
            if f.is_root_decl && map.is_root_at(f.span.lo) {
                if prog.const_calls.contains(&f.id) && !rt_calls.contains(&f.id) {
                    const_helper_candidates.insert(f.name.clone());
                } else {
                    candidates.insert(f.name.clone());
                }
            }
        }
        for s in &prog.seqs {
            if map.is_root_at(s.span.lo) {
                candidates.insert(s.name.clone());
            }
        }
        for p in &prog.procs {
            if map.is_root_at(p.span.lo) {
                candidates.insert(p.name.clone());
            }
        }
        for g in &prog.graphs {
            if map.is_root_at(g.span.lo) {
                candidates.insert(g.name.clone());
            }
        }
        // Only fall back to CTFE-only helper funs if no other root candidate exists.
        if candidates.is_empty() {
            candidates = const_helper_candidates;
        }

        let exports = crate::ir_export::resolve(&drawn, &candidates, &opts.export)
            .map_err(|d| vec![d])?;

        crate::ir_export::validate_crossings(&opts.export, &exports, &sigs)
            .map_err(|d| vec![d])?;

        let keep = crate::ir_export::closure(&drawn, &exports.keep);
        drawn.retain(|m| keep.contains(&m.name));

        let wrappers_at = drawn.len();
        drawn = crate::ir_export::apply(
            drawn, &exports.wrap, &sigs, &mut adapts, &opts.export, &mut cdcs,
        );

        let have: BTreeSet<String> = drawn.iter().map(|m| m.name.clone()).collect();
        let referenced: BTreeSet<&str> = drawn
            .iter()
            .flat_map(|m| m.instances.iter().map(|i| i.module.as_str()))
            .collect();
        let mut fresh = Vec::new();
        for use_ in &adapts {
            let name = crate::ir_adapt::module_name(use_.kind, &use_.ty);
            if have.contains(&name) || !referenced.contains(name.as_str()) {
                continue;
            }
            if let Some(module) = crate::ir_adapt::build(map, use_.kind, &use_.ty, &mut sink) {
                fresh.push(module);
            }
        }
        if sink.has_errors() {
            return Err(sink.into_diags());
        }
        drawn.splice(wrappers_at..wrappers_at, fresh);

        let verilog =
            emit_modules(&drawn, opts).map_err(|message| vec![Diag::error_no_span(message)])?;
        out.push('\n');
        out.push_str(&verilog);

        if !cdcs.is_empty() {
            out.push('\n');
            out.push_str(crate::ir_cdc_lib::CDC_FIFO_V);
            out.push('\n');
            out.push_str(crate::ir_cdc_lib::RST_CROSS_V);
            for use_ in &cdcs {
                out.push('\n');
                out.push_str(&crate::ir_cdc_lib::shell(use_.kind, use_.width, use_.depth));
            }
        }
    }
    Ok(CompileOutput { output: out, warnings: sink.into_diags() })
}

/// Renders diagnostics and reports whether any of them were fatal.
pub fn report(map: &SourceMap, diags: &[Diag]) -> bool {
    if !diags.is_empty() {
        eprintln!("{}", map.render_all(diags));
    }
    diags.iter().any(|d| d.severity == Severity::Error)
}

/// A span covering nothing, for diagnostics that have no better location yet.
pub fn nowhere() -> Span {
    Span::at(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parse_error_reports_a_real_location() {
        let src = concat!(
            "process Good (a: buffer in u1)\n",
            "  return\n",
            "\n",
            "gibberish Bad\n",
        );
        let map = SourceMap::new("t.ddl", src);
        let diags = parse_source(&map).err().expect("should fail to parse");
        let text = map.render_all(&diags);

        assert!(text.contains("t.ddl:4:1"), "{}", text);
        assert!(text.contains("unexpected `gibberish`"), "{}", text);
        assert!(text.contains("gibberish Bad"), "{}", text);
    }

    #[test]
    fn tabs_are_rejected_with_an_explanation() {
        let src = "process Name (a: buffer in u1)\n\treturn\n";
        let map = SourceMap::new("t.ddl", src);
        let diags = parse_source(&map).err().expect("tabs should be rejected");
        let text = map.render_all(&diags);

        assert!(text.contains("tab character in source"), "{}", text);
        assert!(text.contains("t.ddl:2:1"), "{}", text);
        assert!(text.contains("spaces only"), "{}", text);
    }

    #[test]
    fn a_clean_source_parses() {
        let src = concat!(
            "-- a comment, which desc.md uses everywhere\n",
            "process Name (a: buffer in u1)\n",
            "  let x = a\n",
            "  return\n",
        );
        let map = SourceMap::new("t.ddl", src);
        let parsed = parse_source(&map).expect("should parse");
        assert_eq!(parsed.decls.len(), 1);
    }
}

#[cfg(test)]
mod emit_tests {
    use super::*;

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
    fn a_trivial_function_becomes_a_module() {
        let v = compile(concat!(
            "fun adder (a: u8, b: u8, sum: out u8)\n",
            "  sum = a + b\n",
        ));
        assert!(v.contains("module adder ("), "{}", v);
        assert!(v.contains("input  [7:0] a,"), "{}", v);
        assert!(v.contains("output [7:0] sum"), "{}", v);
        assert!(v.contains("a + b"), "{}", v);
        assert!(v.contains("assign sum ="), "{}", v);
        assert!(v.contains("endmodule"), "{}", v);
    }

    #[test]
    fn the_banner_says_how_to_regenerate() {
        let v = compile("fun f (a: u1, o: out u1)\n  o = a\n");
        assert!(v.contains("GENERATED FILE -- DO NOT EDIT BY HAND"), "{}", v);
        assert!(v.contains("Regenerate with:"), "{}", v);
    }

    // The three constructs GowinSynthesis dies on with an empty log. None of
    // them can come out of this backend, and these assertions are what keeps
    // that true.
    #[test]
    fn never_emits_clog2_or_width_casts_or_calls() {
        let v = compile(concat!(
            "fun widths (a: u8, b: u32, o: out u32, p: out i40)\n",
            "  o = @zext(a, 32) + b\n",
            "  p = @sext(@signed(b), 40)\n",
        ));
        // The banner names all three constructs, so check the code only.
        let code: String = v
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");

        assert!(!code.contains("$clog2"), "{}", v);
        // A width cast is `N'(expr)`; a sized literal `N'd5` is fine.
        assert!(!code.contains("'("), "{}", v);
        // No functions at all, so none can appear in a continuous assign.
        assert!(!code.contains("function"), "{}", v);
        // Extension is a concatenation, as k2g_cdc_fifo.sv:91 writes by hand.
        assert!(v.contains("{{24{1'b0}}"), "{}", v);
    }

    #[test]
    fn signedness_lives_on_the_declaration() {
        let v = compile(concat!(
            "fun sh (v: u32, amt: u5, o: out i32)\n",
            "  o = @signed(v) >> amt\n",
        ));
        assert!(v.contains("wire signed [31:0]"), "{}", v);
        // Arithmetic shift, chosen by the left operand's signedness.
        assert!(v.contains(">>>"), "{}", v);
    }

    #[test]
    fn unsigned_shift_stays_logical() {
        let v = compile(concat!(
            "fun sh (v: u32, amt: u5, o: out u32)\n",
            "  o = v >> amt\n",
        ));
        assert!(v.contains(">>"), "{}", v);
        assert!(!v.contains(">>>"), "{}", v);
    }

    #[test]
    fn if_else_becomes_a_mux() {
        let v = compile(concat!(
            "fun pick (c: u1, a: u8, b: u8, o: out u8)\n",
            "  if c then\n",
            "    o = a\n",
            "  else\n",
            "    o = b\n",
        ));
        assert!(v.contains(" ? ") && v.contains(" : "), "{}", v);
    }

    #[test]
    fn mixed_widths_are_rejected_with_the_cast_to_write() {
        let text = compile_err(concat!(
            "fun bad (a: u32, b: u5, o: out u32)\n",
            "  o = a + b\n",
        ));
        assert!(text.contains("width mismatch"), "{}", text);
        assert!(text.contains("@zext(x, 32)"), "{}", text);
    }

    #[test]
    fn an_unassigned_output_is_an_error() {
        let text = compile_err("fun bad (a: u8, o: out u8)\n  let x = a\n");
        assert!(text.contains("`o` is never assigned"), "{}", text);
    }

    #[test]
    fn assigning_on_only_one_branch_is_an_error() {
        // Combinational logic has no memory, so this would be a latch.
        let text = compile_err(concat!(
            "fun bad (c: u1, a: u8, o: out u8)\n",
            "  if c then\n",
            "    o = a\n",
        ));
        assert!(text.contains("only one branch"), "{}", text);
    }

    #[test]
    fn unsized_literals_adopt_the_other_operand_width() {
        let v = compile(concat!(
            "fun inc (a: u32, o: out u32)\n",
            "  o = a - 1\n",
        ));
        assert!(v.contains("32'd1"), "{}", v);
    }

    #[test]
    fn a_literal_that_does_not_fit_is_rejected() {
        let text = compile_err("fun bad (a: u8, o: out u8)\n  o = a + 300\n");
        assert!(text.contains("width mismatch") || text.contains("does not fit"), "{}", text);
    }

    #[test]
    fn multiplication_widens_to_the_full_product() {
        let v = compile(concat!(
            "fun mul (a: u16, b: u16, o: out u32)\n",
            "  o = a * b\n",
        ));
        assert!(v.contains("output [31:0] o"), "{}", v);
        // Both operands are widened to the product width first, so no bits are
        // lost -- Verilog would otherwise truncate to the operand width.
        assert_eq!(v.matches("{{16{1'b0}}").count(), 2, "{}", v);
        assert!(v.contains(" * "), "{}", v);
    }

    #[test]
    fn bit_slices_and_concat() {
        let v = compile(concat!(
            "fun bits (a: u32, o: out u8, p: out u32)\n",
            "  o = a[15..8]\n",
            "  p = {a[15..0], a[31..16]}\n",
        ));
        assert!(v.contains("[15:8]"), "{}", v);
        assert!(v.contains("{"), "{}", v);
    }

    #[test]
    fn a_computed_index_becomes_a_part_select() {
        let v = compile(concat!(
            "fun pick (a: u32, i: u5, o: out u1)\n",
            "  o = a[i]\n",
        ));
        assert!(v.contains("+: 1"), "{}", v);
    }
}
