//! Syntactic backtick generic parameter kind inference (`Type` vs. `Const`)
//! and `impl` block header/scope validation.
//!
//! Runs eagerly on every parsed template declaration at the start of `SemaDb`
//! construction so undeclared, unused, or kind-conflicting generic parameters
//! are diagnosed even on uninstantiated templates.

use std::collections::{HashMap, HashSet};

use crate::diag::DiagSink;
use crate::lex::AlphanumSpan;
use crate::parse::{
    ConstDecl, EnumDecl, ExternDecl, FunctionDecl, GraphDecl, GraphStmt, ImplDecl, ImplItem,
    PrecGenericArg, PrecResExpr, PrecResInnerStmt, PrecSeqInnerStmt, PrecTypeExpr, ProcessDecl,
    SequenceDecl, StateDecl, StaticAssert, StructDecl, TypeAliasDecl, anumspan_to_str,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamKind {
    Type,
    Const,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetKind {
    Struct,
    Enum,
    State,
}

impl TargetKind {
    pub fn label(self) -> &'static str {
        match self {
            TargetKind::Struct => "struct",
            TargetKind::Enum => "enum",
            TargetKind::State => "state",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedImpl {
    pub impl_ix: usize,
    pub target_kind: TargetKind,
    pub target_ix: usize,
    pub target_name: String,
    pub target_args: Vec<PrecGenericArg>,
    pub has_free_params: bool,
    pub impl_param_kinds: HashMap<String, ParamKind>,
    /// Method-local generic parameter kinds per `ImplDecl.items` index.
    pub method_param_kinds: Vec<Vec<(String, ParamKind)>>,
}

#[derive(Debug, Default)]
pub struct KindTable {
    /// Generic parameter `(name, kind)` list keyed by template declaration name.
    pub by_name: HashMap<String, Vec<(String, ParamKind)>>,
    pub validated_impls: Vec<ValidatedImpl>,
}

/// Raw parsed program passed into `SemaDb`.
#[derive(Debug, Clone, Default)]
pub struct RawProgram {
    pub consts: Vec<ConstDecl>,
    pub type_aliases: Vec<TypeAliasDecl>,
    pub static_asserts: Vec<StaticAssert>,
    pub enums: Vec<EnumDecl>,
    pub structs: Vec<StructDecl>,
    pub states: Vec<StateDecl>,
    pub funcs: Vec<FunctionDecl>,
    pub procs: Vec<ProcessDecl>,
    pub seqs: Vec<SequenceDecl>,
    pub graphs: Vec<GraphDecl>,
    pub externs: Vec<ExternDecl>,
    pub impls: Vec<ImplDecl>,
}

impl RawProgram {
    pub fn from_decls(
        map: &crate::diag::SourceMap,
        decls: &[crate::lex::TopLevelDecl],
        sink: &mut DiagSink,
    ) -> Self {
        use crate::lex::TopLevelDecl;
        use crate::parse::{
            resolve_precedence_for_const, resolve_precedence_for_enum,
            resolve_precedence_for_extern, resolve_precedence_for_function,
            resolve_precedence_for_graph, resolve_precedence_for_impl,
            resolve_precedence_for_process, resolve_precedence_for_sequence,
            resolve_precedence_for_state, resolve_precedence_for_static_assert,
            resolve_precedence_for_struct, resolve_precedence_for_type_alias,
        };
        let base = map.base_ptr();
        let mut prog = RawProgram::default();
        for decl in decls {
            match decl {
                TopLevelDecl::ConstDecl(c) => match unsafe { resolve_precedence_for_const(base, c) } {
                    Ok(r) => prog.consts.push(r),
                    Err(_) => sink.err_at(&c.name, "could not resolve this const"),
                },
                TopLevelDecl::TypeAliasDecl(t) => match unsafe { resolve_precedence_for_type_alias(base, t) } {
                    Ok(r) => prog.type_aliases.push(r),
                    Err(_) => sink.err_at(&t.name, "could not resolve this type alias"),
                },
                TopLevelDecl::StaticAssert(sa) => match unsafe { resolve_precedence_for_static_assert(base, sa) } {
                    Ok(r) => prog.static_asserts.push(r),
                    Err(_) => sink.err_at(&sa.anchor, "could not resolve this `@static_assert`"),
                },
                TopLevelDecl::FunctionStmt(f) => match unsafe { resolve_precedence_for_function(base, f) } {
                    Ok(r) => prog.funcs.push(r),
                    Err(_) => sink.err_at(&f.name, "could not resolve this function"),
                },
                TopLevelDecl::EnumDecl(e) => match unsafe { resolve_precedence_for_enum(base, e) } {
                    Ok(r) => prog.enums.push(r),
                    Err(_) => sink.err_at(&e.name, "could not resolve this enum"),
                },
                TopLevelDecl::ExternDecl(e) => match unsafe { resolve_precedence_for_extern(base, e) } {
                    Ok(r) => prog.externs.push(r),
                    Err(_) => sink.err_at(&e.name, "could not resolve this extern"),
                },
                TopLevelDecl::StructDecl(st) => match unsafe { resolve_precedence_for_struct(base, st) } {
                    Ok(r) => prog.structs.push(r),
                    Err(_) => sink.err_at(&st.name, "could not resolve this struct"),
                },
                TopLevelDecl::StateDecl(st) => match unsafe { resolve_precedence_for_state(base, st) } {
                    Ok(r) => prog.states.push(r),
                    Err(_) => sink.err_at(&st.name, "could not resolve this state"),
                },
                TopLevelDecl::ProcessStmt(p) => match unsafe { resolve_precedence_for_process(base, p) } {
                    Ok(r) => prog.procs.push(r),
                    Err(_) => sink.err_at(&p.name, "could not resolve this process"),
                },
                TopLevelDecl::SequenceDecl(sq) => match unsafe { resolve_precedence_for_sequence(base, sq) } {
                    Ok(r) => prog.seqs.push(r),
                    Err(_) => sink.err_at(&sq.name, "could not resolve this sequence"),
                },
                TopLevelDecl::GraphDecl(g) => match unsafe { resolve_precedence_for_graph(base, g) } {
                    Ok(r) => prog.graphs.push(r),
                    Err(_) => sink.err_at(&g.name, "could not resolve this graph"),
                },
                TopLevelDecl::ImplDecl(im) => match unsafe { resolve_precedence_for_impl(base, im) } {
                    Ok(r) => prog.impls.push(r),
                    Err(_) => sink.err_at(&im.keyword, "could not resolve this impl block"),
                },
            }
        }
        prog
    }
}

pub fn is_generic_param_name(name: &str) -> bool {
    name.starts_with('`')
}

pub fn check_all_kinds(prog: &RawProgram, sink: &mut DiagSink) -> KindTable {
    let mut table = KindTable::default();
    infer_template_kinds(prog, &mut table, sink);
    check_stray_backticks_on_concrete(prog, sink);
    validate_impl_blocks(prog, &mut table, sink);
    table
}

// ---- Template kind inference ---------------------------------------------

#[derive(Default, Clone, Copy)]
struct Seen {
    as_type: bool,
    as_const: bool,
}

fn infer_template_kinds(prog: &RawProgram, table: &mut KindTable, sink: &mut DiagSink) {
    let mut declared: HashMap<String, Vec<(String, AlphanumSpan)>> = HashMap::new();
    let mut register_decl = |name: &AlphanumSpan, params: &[AlphanumSpan]| {
        if params.is_empty() {
            return;
        }
        let tname = anumspan_to_str(name).to_string();
        let mut list = Vec::with_capacity(params.len());
        let mut dup = HashSet::new();
        for p in params {
            let pname = anumspan_to_str(p).to_string();
            if !dup.insert(pname.clone()) {
                sink.err_at(
                    p,
                    format!(
                        "generic parameter `{}` is declared more than once on `{}`",
                        pname, tname
                    ),
                );
            }
            list.push((pname, p.clone()));
        }
        declared.insert(tname, list);
    };

    for e in &prog.enums {
        register_decl(&e.name, &e.generic_params);
    }
    for s in &prog.structs {
        register_decl(&s.name, &s.generic_params);
    }
    for st in &prog.states {
        register_decl(&st.name, &st.generic_params);
    }
    for ta in &prog.type_aliases {
        register_decl(&ta.name, &ta.generic_params);
    }
    for f in &prog.funcs {
        register_decl(&f.name, &f.generic_params);
    }
    for p in &prog.procs {
        register_decl(&p.name, &p.generic_params);
    }
    for sq in &prog.seqs {
        register_decl(&sq.name, &sq.generic_params);
    }
    for g in &prog.graphs {
        register_decl(&g.name, &g.generic_params);
    }

    let mut seen: HashMap<(String, String), Seen> = HashMap::new();
    let mut edges: Vec<(String, AlphanumSpan, String, usize)> = Vec::new();

    {
        let mut record = |owner: &str, span: &AlphanumSpan, is_type: bool| {
            let pname = anumspan_to_str(span);
            if !is_generic_param_name(pname) {
                return;
            }
            let known = declared
                .get(owner)
                .is_some_and(|ps| ps.iter().any(|(n, _)| n == pname));
            if !known {
                sink.err_at(
                    span,
                    format!("generic parameter `{}` is not declared on `{}`", pname, owner),
                );
                return;
            }
            let entry = seen.entry((owner.to_string(), pname.to_string())).or_default();
            if is_type {
                entry.as_type = true;
            } else {
                entry.as_const = true;
            }
        };

        for e in &prog.enums {
            if e.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&e.name);
            if let Some(t) = &e.tag_type {
                walk_ty(owner, t, &mut record, &mut edges);
            }
            for v in &e.variants {
                if let Some(t) = v.payload() {
                    walk_ty(owner, t, &mut record, &mut edges);
                }
                if let Some(ex) = v.discriminant() {
                    walk_expr(owner, ex, &mut record, &mut edges);
                }
            }
        }
        for s in &prog.structs {
            if s.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&s.name);
            for f in &s.fields {
                walk_ty(owner, &f.field_type, &mut record, &mut edges);
            }
            for sa in &s.static_asserts {
                walk_expr(owner, &sa.cond, &mut record, &mut edges);
            }
        }
        for st in &prog.states {
            if st.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&st.name);
            for f in &st.fields {
                walk_ty(owner, &f.field_type, &mut record, &mut edges);
                if let Some(init) = &f.init {
                    walk_expr(owner, init, &mut record, &mut edges);
                }
            }
            for sa in &st.static_asserts {
                walk_expr(owner, &sa.cond, &mut record, &mut edges);
            }
        }
        for ta in &prog.type_aliases {
            if ta.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&ta.name);
            walk_ty(owner, &ta.target, &mut record, &mut edges);
        }
        for f in &prog.funcs {
            if f.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&f.name);
            for a in &f.args.entries {
                walk_ty(owner, &a.type_expr, &mut record, &mut edges);
                if let Some(d) = &a.default {
                    walk_expr(owner, d, &mut record, &mut edges);
                }
            }
            if let Some(rt) = &f.return_type {
                walk_ty(owner, rt, &mut record, &mut edges);
            }
            for st in &f.body {
                walk_stmt(owner, st, &mut record, &mut edges);
            }
        }
        for p in &prog.procs {
            if p.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&p.name);
            for a in &p.args.entries {
                walk_ty(owner, &a.type_expr, &mut record, &mut edges);
                if let Some(d) = &a.default {
                    walk_expr(owner, d, &mut record, &mut edges);
                }
            }
            for st in &p.body {
                walk_stmt(owner, st, &mut record, &mut edges);
            }
        }
        for sq in &prog.seqs {
            if sq.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&sq.name);
            for a in &sq.args.entries {
                walk_ty(owner, &a.type_expr, &mut record, &mut edges);
                if let Some(d) = &a.default {
                    walk_expr(owner, d, &mut record, &mut edges);
                }
            }
            for item in &sq.body {
                if let PrecSeqInnerStmt::Stmt(st) = item {
                    walk_stmt(owner, st, &mut record, &mut edges);
                }
            }
        }
        for g in &prog.graphs {
            if g.generic_params.is_empty() {
                continue;
            }
            let owner = anumspan_to_str(&g.name);
            for a in &g.args.entries {
                walk_ty(owner, &a.type_expr, &mut record, &mut edges);
                if let Some(d) = &a.default {
                    walk_expr(owner, d, &mut record, &mut edges);
                }
            }
            for gs in &g.body {
                match gs {
                    GraphStmt::Pipe(gp) => walk_ty(owner, &gp.ty, &mut record, &mut edges),
                    GraphStmt::Instance(gi) => {
                        let callee = anumspan_to_str(&gi.module).to_string();
                        for (ix, a) in gi.generic_args.iter().enumerate() {
                            match a {
                                PrecGenericArg::Ident(sp)
                                    if is_generic_param_name(anumspan_to_str(sp)) =>
                                {
                                    edges.push((
                                        owner.to_string(),
                                        sp.clone(),
                                        callee.clone(),
                                        ix,
                                    ));
                                }
                                _ => walk_garg(owner, a, &mut record, &mut edges),
                            }
                        }
                    }
                }
            }
        }
    }

    // Validate undeclared backticks on edges, then propagate to fixed point.
    for (owner, sp, _, _) in &edges {
        let pname = anumspan_to_str(sp);
        let known = declared
            .get(owner)
            .is_some_and(|ps| ps.iter().any(|(n, _)| n == pname));
        if !known {
            sink.err_at(
                sp,
                format!("generic parameter `{}` is not declared on `{}`", pname, owner),
            );
        }
    }

    loop {
        let mut changed = false;
        for (owner, sp, callee, arg_ix) in &edges {
            let pname = anumspan_to_str(sp);
            let Some(callee_params) = declared.get(callee) else {
                continue;
            };
            let Some((callee_pname, _)) = callee_params.get(*arg_ix) else {
                continue;
            };
            let callee_seen = seen
                .get(&(callee.clone(), callee_pname.clone()))
                .copied()
                .unwrap_or_default();
            if !callee_seen.as_type && !callee_seen.as_const {
                continue;
            }
            let entry = seen
                .entry((owner.clone(), pname.to_string()))
                .or_default();
            if callee_seen.as_type && !entry.as_type {
                entry.as_type = true;
                changed = true;
            }
            if callee_seen.as_const && !entry.as_const {
                entry.as_const = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for (owner, params) in &declared {
        let mut kinds = Vec::with_capacity(params.len());
        for (pname, pspan) in params {
            let s = seen
                .get(&(owner.clone(), pname.clone()))
                .copied()
                .unwrap_or_default();
            match (s.as_type, s.as_const) {
                (true, false) => kinds.push((pname.clone(), ParamKind::Type)),
                (false, true) => kinds.push((pname.clone(), ParamKind::Const)),
                (true, true) => {
                    sink.err_at(
                        pspan,
                        format!(
                            "generic parameter `{}` on `{}` is used as both a type and a constant",
                            pname, owner
                        ),
                    );
                    kinds.push((pname.clone(), ParamKind::Type));
                }
                (false, false) => {
                    sink.err_at(
                        pspan,
                        format!(
                            "generic parameter `{}` on `{}` is never used (its kind cannot be inferred)",
                            pname, owner
                        ),
                    );
                    kinds.push((pname.clone(), ParamKind::Type));
                }
            }
        }
        table.by_name.insert(owner.clone(), kinds);
    }
}

fn walk_ty(
    owner: &str,
    ty: &PrecTypeExpr,
    rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
    edges: &mut Vec<(String, AlphanumSpan, String, usize)>,
) {
    match ty {
        PrecTypeExpr::Ident(s) => rec(owner, s, true),
        PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
            walk_ty(owner, e, rec, edges);
            walk_expr(owner, l, rec, edges);
        }
        PrecTypeExpr::IntWidth { width, .. } => walk_expr(owner, width, rec, edges),
        PrecTypeExpr::Generic { name, args } => {
            let callee = anumspan_to_str(name).to_string();
            for (ix, a) in args.iter().enumerate() {
                match a {
                    PrecGenericArg::Ident(sp) if is_generic_param_name(anumspan_to_str(sp)) => {
                        edges.push((owner.to_string(), sp.clone(), callee.clone(), ix));
                    }
                    _ => walk_garg(owner, a, rec, edges),
                }
            }
        }
    }
}

fn walk_garg(
    owner: &str,
    arg: &PrecGenericArg,
    rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
    edges: &mut Vec<(String, AlphanumSpan, String, usize)>,
) {
    match arg {
        PrecGenericArg::Type(t) => walk_ty(owner, t, rec, edges),
        PrecGenericArg::Const(e) => walk_expr(owner, e, rec, edges),
        PrecGenericArg::Ident(_) => {}
    }
}

fn walk_expr(
    owner: &str,
    expr: &PrecResExpr,
    rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
    edges: &mut Vec<(String, AlphanumSpan, String, usize)>,
) {
    match expr {
        PrecResExpr::Ref(s) => rec(owner, s, false),
        PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
            walk_expr(owner, base, rec, edges);
        }
        PrecResExpr::Turbofish { base, args } => {
            walk_expr(owner, base, rec, edges);
            let callee = match &**base {
                PrecResExpr::Ref(n) => Some(anumspan_to_str(n).to_string()),
                _ => None,
            };
            for (ix, a) in args.iter().enumerate() {
                match (a, &callee) {
                    (PrecGenericArg::Ident(sp), Some(c))
                        if is_generic_param_name(anumspan_to_str(sp)) =>
                    {
                        edges.push((owner.to_string(), sp.clone(), c.clone(), ix));
                    }
                    _ => walk_garg(owner, a, rec, edges),
                }
            }
        }
        PrecResExpr::Call { base, args } => {
            walk_expr(owner, base, rec, edges);
            for a in args {
                walk_expr(owner, a, rec, edges);
            }
        }
        PrecResExpr::SubscriptAccess(s) => {
            walk_expr(owner, &s.base, rec, edges);
            walk_expr(owner, &s.index, rec, edges);
        }
        PrecResExpr::Splice(ps) => {
            for p in ps {
                walk_expr(owner, p, rec, edges);
            }
        }
        PrecResExpr::Span(sp) => {
            walk_expr(owner, &sp.left, rec, edges);
            walk_expr(owner, &sp.right, rec, edges);
        }
        PrecResExpr::StmtBlock(b) => {
            for s in &b.components {
                walk_stmt(owner, s, rec, edges);
            }
        }
        PrecResExpr::WidthOf(ty) => walk_ty(owner, ty, rec, edges),
        PrecResExpr::TryCast { ty, arg } => {
            walk_ty(owner, ty, rec, edges);
            walk_expr(owner, arg, rec, edges);
        }
        PrecResExpr::Literal(_) | PrecResExpr::Builtin(_) | PrecResExpr::DotVariant(_) => {}
    }
}

fn walk_stmt(
    owner: &str,
    stmt: &PrecResInnerStmt,
    rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
    edges: &mut Vec<(String, AlphanumSpan, String, usize)>,
) {
    match stmt {
        PrecResInnerStmt::VarDecl(d) => {
            if let Some(t) = &d.ty_expr {
                walk_ty(owner, t, rec, edges);
            }
            if let Some(v) = &d.assign_val {
                walk_expr(owner, v, rec, edges);
            }
        }
        PrecResInnerStmt::ConstDecl(c) => walk_expr(owner, &c.value, rec, edges),
        PrecResInnerStmt::AssignStmt(a) => {
            walk_expr(owner, &a.lvalue, rec, edges);
            walk_expr(owner, &a.rvalue, rec, edges);
        }
        PrecResInnerStmt::CallStmt(c) => {
            walk_expr(owner, &c.base, rec, edges);
            for a in &c.args {
                walk_expr(owner, a, rec, edges);
            }
        }
        PrecResInnerStmt::IfThenElse(i) => {
            walk_expr(owner, &i.condition, rec, edges);
            walk_expr(owner, &i.then_case, rec, edges);
            if let Some(e) = &i.else_case {
                walk_expr(owner, e, rec, edges);
            }
        }
        PrecResInnerStmt::MatchStmt(m) => {
            for s in &m.scrutinees {
                walk_expr(owner, s, rec, edges);
            }
            for arm in &m.cases {
                walk_expr(owner, &arm.rhs, rec, edges);
            }
        }
        PrecResInnerStmt::Loop(l) => walk_expr(owner, &l.repeat_expr, rec, edges),
        PrecResInnerStmt::ForLoop(f) => {
            walk_expr(owner, &f.target, rec, edges);
            walk_expr(owner, &f.body, rec, edges);
        }
        PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
            walk_expr(owner, e, rec, edges);
        }
        PrecResInnerStmt::Break | PrecResInnerStmt::ReturnStmt(None) => {}
    }
}

// ---- Stray backtick checks on concrete (non-generic) declarations --------

fn check_stray_backticks_on_concrete(prog: &RawProgram, sink: &mut DiagSink) {
    let mut stray = Vec::new();
    for c in &prog.consts {
        collect_backticks_expr(&c.value, &mut stray);
    }
    for ta in &prog.type_aliases {
        if ta.generic_params.is_empty() {
            collect_backticks_ty(&ta.target, &mut stray);
        }
    }
    for sa in &prog.static_asserts {
        collect_backticks_expr(&sa.cond, &mut stray);
    }
    for e in &prog.enums {
        if e.generic_params.is_empty() {
            if let Some(t) = &e.tag_type {
                collect_backticks_ty(t, &mut stray);
            }
            for v in &e.variants {
                if let Some(t) = v.payload() {
                    collect_backticks_ty(t, &mut stray);
                }
                if let Some(ex) = v.discriminant() {
                    collect_backticks_expr(ex, &mut stray);
                }
            }
        }
    }
    for s in &prog.structs {
        if s.generic_params.is_empty() {
            for f in &s.fields {
                collect_backticks_ty(&f.field_type, &mut stray);
            }
            for sa in &s.static_asserts {
                collect_backticks_expr(&sa.cond, &mut stray);
            }
        }
    }
    for st in &prog.states {
        if st.generic_params.is_empty() {
            for f in &st.fields {
                collect_backticks_ty(&f.field_type, &mut stray);
                if let Some(init) = &f.init {
                    collect_backticks_expr(init, &mut stray);
                }
            }
            for sa in &st.static_asserts {
                collect_backticks_expr(&sa.cond, &mut stray);
            }
        }
    }
    for ext in &prog.externs {
        for a in &ext.args.entries {
            collect_backticks_ty(&a.type_expr, &mut stray);
            if let Some(d) = &a.default {
                collect_backticks_expr(d, &mut stray);
            }
        }
    }
    for f in &prog.funcs {
        if f.generic_params.is_empty() {
            for a in &f.args.entries {
                collect_backticks_ty(&a.type_expr, &mut stray);
                if let Some(d) = &a.default {
                    collect_backticks_expr(d, &mut stray);
                }
            }
            if let Some(rt) = &f.return_type {
                collect_backticks_ty(rt, &mut stray);
            }
            for st in &f.body {
                collect_backticks_stmt(st, &mut stray);
            }
        }
    }
    for p in &prog.procs {
        if p.generic_params.is_empty() {
            for a in &p.args.entries {
                collect_backticks_ty(&a.type_expr, &mut stray);
                if let Some(d) = &a.default {
                    collect_backticks_expr(d, &mut stray);
                }
            }
            for st in &p.body {
                collect_backticks_stmt(st, &mut stray);
            }
        }
    }
    for sq in &prog.seqs {
        if sq.generic_params.is_empty() {
            for a in &sq.args.entries {
                collect_backticks_ty(&a.type_expr, &mut stray);
                if let Some(d) = &a.default {
                    collect_backticks_expr(d, &mut stray);
                }
            }
            for item in &sq.body {
                if let PrecSeqInnerStmt::Stmt(st) = item {
                    collect_backticks_stmt(st, &mut stray);
                }
            }
        }
    }
    for g in &prog.graphs {
        if g.generic_params.is_empty() {
            for a in &g.args.entries {
                collect_backticks_ty(&a.type_expr, &mut stray);
                if let Some(d) = &a.default {
                    collect_backticks_expr(d, &mut stray);
                }
            }
            for gs in &g.body {
                match gs {
                    GraphStmt::Pipe(gp) => collect_backticks_ty(&gp.ty, &mut stray),
                    GraphStmt::Instance(gi) => {
                        for a in &gi.generic_args {
                            collect_backticks_garg(a, &mut stray);
                        }
                    }
                }
            }
        }
    }
    for sp in stray {
        sink.err_at(
            &sp,
            format!(
                "generic parameter `{}` is not declared in this scope",
                anumspan_to_str(&sp)
            ),
        );
    }
}

pub fn collect_backticks_ty(ty: &PrecTypeExpr, out: &mut Vec<AlphanumSpan>) {
    match ty {
        PrecTypeExpr::Ident(s) => {
            if is_generic_param_name(anumspan_to_str(s)) {
                out.push(s.clone());
            }
        }
        PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
            collect_backticks_ty(e, out);
            collect_backticks_expr(l, out);
        }
        PrecTypeExpr::IntWidth { width, .. } => collect_backticks_expr(width, out),
        PrecTypeExpr::Generic { args, .. } => {
            for a in args {
                collect_backticks_garg(a, out);
            }
        }
    }
}

pub fn collect_backticks_garg(arg: &PrecGenericArg, out: &mut Vec<AlphanumSpan>) {
    match arg {
        PrecGenericArg::Type(t) => collect_backticks_ty(t, out),
        PrecGenericArg::Const(e) => collect_backticks_expr(e, out),
        PrecGenericArg::Ident(s) => {
            if is_generic_param_name(anumspan_to_str(s)) {
                out.push(s.clone());
            }
        }
    }
}

fn collect_backticks_expr(expr: &PrecResExpr, out: &mut Vec<AlphanumSpan>) {
    match expr {
        PrecResExpr::Ref(s) => {
            if is_generic_param_name(anumspan_to_str(s)) {
                out.push(s.clone());
            }
        }
        PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
            collect_backticks_expr(base, out);
        }
        PrecResExpr::Turbofish { base, args } => {
            collect_backticks_expr(base, out);
            for a in args {
                collect_backticks_garg(a, out);
            }
        }
        PrecResExpr::Call { base, args } => {
            collect_backticks_expr(base, out);
            for a in args {
                collect_backticks_expr(a, out);
            }
        }
        PrecResExpr::SubscriptAccess(s) => {
            collect_backticks_expr(&s.base, out);
            collect_backticks_expr(&s.index, out);
        }
        PrecResExpr::Splice(ps) => {
            for p in ps {
                collect_backticks_expr(p, out);
            }
        }
        PrecResExpr::Span(sp) => {
            collect_backticks_expr(&sp.left, out);
            collect_backticks_expr(&sp.right, out);
        }
        PrecResExpr::StmtBlock(b) => {
            for s in &b.components {
                collect_backticks_stmt(s, out);
            }
        }
        PrecResExpr::WidthOf(t) => collect_backticks_ty(t, out),
        PrecResExpr::TryCast { ty, arg } => {
            collect_backticks_ty(ty, out);
            collect_backticks_expr(arg, out);
        }
        PrecResExpr::Literal(_) | PrecResExpr::Builtin(_) | PrecResExpr::DotVariant(_) => {}
    }
}

fn collect_backticks_stmt(stmt: &PrecResInnerStmt, out: &mut Vec<AlphanumSpan>) {
    match stmt {
        PrecResInnerStmt::VarDecl(d) => {
            if let Some(t) = &d.ty_expr {
                collect_backticks_ty(t, out);
            }
            if let Some(v) = &d.assign_val {
                collect_backticks_expr(v, out);
            }
        }
        PrecResInnerStmt::ConstDecl(c) => collect_backticks_expr(&c.value, out),
        PrecResInnerStmt::AssignStmt(a) => {
            collect_backticks_expr(&a.lvalue, out);
            collect_backticks_expr(&a.rvalue, out);
        }
        PrecResInnerStmt::CallStmt(c) => {
            collect_backticks_expr(&c.base, out);
            for a in &c.args {
                collect_backticks_expr(a, out);
            }
        }
        PrecResInnerStmt::IfThenElse(i) => {
            collect_backticks_expr(&i.condition, out);
            collect_backticks_expr(&i.then_case, out);
            if let Some(e) = &i.else_case {
                collect_backticks_expr(e, out);
            }
        }
        PrecResInnerStmt::MatchStmt(m) => {
            for s in &m.scrutinees {
                collect_backticks_expr(s, out);
            }
            for arm in &m.cases {
                collect_backticks_expr(&arm.rhs, out);
            }
        }
        PrecResInnerStmt::Loop(l) => collect_backticks_expr(&l.repeat_expr, out),
        PrecResInnerStmt::ForLoop(f) => {
            collect_backticks_expr(&f.target, out);
            collect_backticks_expr(&f.body, out);
        }
        PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
            collect_backticks_expr(e, out);
        }
        PrecResInnerStmt::Break | PrecResInnerStmt::ReturnStmt(None) => {}
    }
}

// ---- `impl` block header & method-local param validation -----------------

fn validate_impl_blocks(prog: &RawProgram, table: &mut KindTable, sink: &mut DiagSink) {
    let mut struct_ix: HashMap<String, usize> = HashMap::new();
    for (i, s) in prog.structs.iter().enumerate() {
        struct_ix.insert(anumspan_to_str(&s.name).to_string(), i);
    }
    let mut enum_ix: HashMap<String, usize> = HashMap::new();
    for (i, e) in prog.enums.iter().enumerate() {
        enum_ix.insert(anumspan_to_str(&e.name).to_string(), i);
    }
    let mut state_ix: HashMap<String, usize> = HashMap::new();
    for (i, st) in prog.states.iter().enumerate() {
        state_ix.insert(anumspan_to_str(&st.name).to_string(), i);
    }

    for (impl_ix, decl) in prog.impls.iter().enumerate() {
        let (target_span, target_args) = match &decl.target {
            PrecTypeExpr::Ident(name) => (name.clone(), Vec::new()),
            PrecTypeExpr::Generic { name, args } => (name.clone(), args.clone()),
            _ => {
                sink.err_at(
                    &decl.keyword,
                    "an `impl` block must target a named `struct`, `enum`, or `state` type",
                );
                continue;
            }
        };
        let target_name = anumspan_to_str(&target_span).to_string();
        let (target_kind, tidx, expected_arity) = if let Some(&i) = struct_ix.get(&target_name) {
            (TargetKind::Struct, i, prog.structs[i].generic_params.len())
        } else if let Some(&i) = enum_ix.get(&target_name) {
            (TargetKind::Enum, i, prog.enums[i].generic_params.len())
        } else if let Some(&i) = state_ix.get(&target_name) {
            (TargetKind::State, i, prog.states[i].generic_params.len())
        } else {
            sink.err_at(
                &target_span,
                format!(
                    "`{}` is not a declared `struct`, `enum`, or `state`",
                    target_name
                ),
            );
            continue;
        };

        if target_args.len() != expected_arity {
            sink.err_at(
                &target_span,
                format!(
                    "`impl {}` supplies {} generic argument(s), but `{}` declares {}",
                    target_name,
                    target_args.len(),
                    target_name,
                    expected_arity
                ),
            );
            continue;
        }

        let target_kinds = table.by_name.get(&target_name).cloned().unwrap_or_default();
        let mut seen_params: HashSet<String> = HashSet::new();
        let mut impl_param_kinds: HashMap<String, ParamKind> = HashMap::new();
        for (ix, arg) in target_args.iter().enumerate() {
            if let PrecGenericArg::Ident(sp) = arg
                && is_generic_param_name(anumspan_to_str(sp))
            {
                let pname = anumspan_to_str(sp).to_string();
                seen_params.insert(pname.clone());
                if let Some(&(_, k)) = target_kinds.get(ix) {
                    if let Some(&prev) = impl_param_kinds.get(&pname)
                        && prev != k
                    {
                        sink.err_at(
                            sp,
                            format!(
                                "generic parameter `{}` is bound as both a type and a constant in `impl {}`",
                                pname, target_name
                            ),
                        );
                    } else {
                        impl_param_kinds.insert(pname, k);
                    }
                }
            } else {
                let mut nested = Vec::new();
                collect_backticks_garg(arg, &mut nested);
                if let Some(sp) = nested.first() {
                    sink.err_at(
                        sp,
                        "generic parameter in an `impl` target must be a direct argument like `impl Type<`T>`",
                    );
                }
            }
        }

        let mut method_param_kinds = Vec::with_capacity(decl.items.len());
        for item in &decl.items {
            match item {
                ImplItem::Const(c) => {
                    check_expr_backticks_scoped(
                        &c.value,
                        &seen_params,
                        &impl_param_kinds,
                        &target_name,
                        sink,
                    );
                    method_param_kinds.push(Vec::new());
                }
                ImplItem::Fun { decl: f, .. } | ImplItem::Proc { decl: f, .. } => {
                    if matches!(item, ImplItem::Proc { .. }) && target_kind != TargetKind::State {
                        sink.err_at(
                            &f.name,
                            format!(
                                "`proc` method `{}` is only allowed in an `impl` for a `state` container",
                                anumspan_to_str(&f.name)
                            ),
                        );
                    }
                    let mut allowed = seen_params.clone();
                    for p in &f.generic_params {
                        allowed.insert(anumspan_to_str(p).to_string());
                    }
                    for a in &f.args.entries {
                        check_ty_backticks_scoped(
                            &a.type_expr,
                            &allowed,
                            &impl_param_kinds,
                            &target_name,
                            sink,
                        );
                        if let Some(d) = &a.default {
                            check_expr_backticks_scoped(
                                d,
                                &allowed,
                                &impl_param_kinds,
                                &target_name,
                                sink,
                            );
                        }
                    }
                    if let Some(rt) = &f.return_type {
                        check_ty_backticks_scoped(
                            rt,
                            &allowed,
                            &impl_param_kinds,
                            &target_name,
                            sink,
                        );
                    }
                    for st in &f.body {
                        check_stmt_backticks_scoped(
                            st,
                            &allowed,
                            &impl_param_kinds,
                            &target_name,
                            sink,
                        );
                    }
                    method_param_kinds.push(infer_method_local_kinds(f, &table.by_name));
                }
            }
        }

        let has_free_params = !seen_params.is_empty();
        table.validated_impls.push(ValidatedImpl {
            impl_ix,
            target_kind,
            target_ix: tidx,
            target_name,
            target_args,
            has_free_params,
            impl_param_kinds,
            method_param_kinds,
        });
    }
}

fn infer_method_local_kinds(
    f: &FunctionDecl,
    global_kinds: &HashMap<String, Vec<(String, ParamKind)>>,
) -> Vec<(String, ParamKind)> {
    if f.generic_params.is_empty() {
        return Vec::new();
    }
    let locals: HashSet<String> = f
        .generic_params
        .iter()
        .map(|p| anumspan_to_str(p).to_string())
        .collect();
    let mut seen: HashMap<String, Seen> = HashMap::new();
    let mut edges: Vec<(String, AlphanumSpan, String, usize)> = Vec::new();
    {
        let mut rec = |_owner: &str, sp: &AlphanumSpan, is_type: bool| {
            let n = anumspan_to_str(sp);
            if !locals.contains(n) {
                return;
            }
            let e = seen.entry(n.to_string()).or_default();
            if is_type {
                e.as_type = true;
            } else {
                e.as_const = true;
            }
        };
        for a in &f.args.entries {
            walk_ty("", &a.type_expr, &mut rec, &mut edges);
            if let Some(d) = &a.default {
                walk_expr("", d, &mut rec, &mut edges);
            }
        }
        if let Some(rt) = &f.return_type {
            walk_ty("", rt, &mut rec, &mut edges);
        }
        for st in &f.body {
            walk_stmt("", st, &mut rec, &mut edges);
        }
    }
    for (_, sp, callee, ix) in &edges {
        let n = anumspan_to_str(sp);
        if !locals.contains(n) {
            continue;
        }
        if let Some(ks) = global_kinds.get(callee)
            && let Some((_, k)) = ks.get(*ix)
        {
            let e = seen.entry(n.to_string()).or_default();
            match k {
                ParamKind::Type => e.as_type = true,
                ParamKind::Const => e.as_const = true,
            }
        }
    }
    f.generic_params
        .iter()
        .map(|p| {
            let n = anumspan_to_str(p).to_string();
            let s = seen.get(&n).copied().unwrap_or_default();
            let k = if s.as_const && !s.as_type {
                ParamKind::Const
            } else {
                ParamKind::Type
            };
            (n, k)
        })
        .collect()
}

fn check_ty_backticks_scoped(
    ty: &PrecTypeExpr,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match ty {
        PrecTypeExpr::Ident(sp) => {
            let n = anumspan_to_str(sp);
            if is_generic_param_name(n) {
                if !allowed.contains(n) {
                    sink.err_at(
                        sp,
                        format!("generic parameter `{}` is not declared in `impl {}`", n, owner),
                    );
                } else if kinds.get(n) == Some(&ParamKind::Const) {
                    sink.err_at(
                        sp,
                        format!(
                            "constant generic parameter `{}` cannot be used as a type in `impl {}`",
                            n, owner
                        ),
                    );
                }
            }
        }
        PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
            check_ty_backticks_scoped(e, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(l, allowed, kinds, owner, sink);
        }
        PrecTypeExpr::IntWidth { width, .. } => {
            check_expr_backticks_scoped(width, allowed, kinds, owner, sink);
        }
        PrecTypeExpr::Generic { args, .. } => {
            for a in args {
                check_garg_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
    }
}

fn check_garg_backticks_scoped(
    arg: &PrecGenericArg,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match arg {
        PrecGenericArg::Type(t) => check_ty_backticks_scoped(t, allowed, kinds, owner, sink),
        PrecGenericArg::Const(e) => check_expr_backticks_scoped(e, allowed, kinds, owner, sink),
        PrecGenericArg::Ident(sp) => {
            let n = anumspan_to_str(sp);
            if is_generic_param_name(n) && !allowed.contains(n) {
                sink.err_at(
                    sp,
                    format!("generic parameter `{}` is not declared in `impl {}`", n, owner),
                );
            }
        }
    }
}

fn check_expr_backticks_scoped(
    expr: &PrecResExpr,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match expr {
        PrecResExpr::Ref(sp) => {
            let n = anumspan_to_str(sp);
            if is_generic_param_name(n) {
                if !allowed.contains(n) {
                    sink.err_at(
                        sp,
                        format!("generic parameter `{}` is not declared in `impl {}`", n, owner),
                    );
                } else if kinds.get(n) == Some(&ParamKind::Type) {
                    sink.err_at(
                        sp,
                        format!(
                            "type generic parameter `{}` cannot be used as a value in `impl {}`",
                            n, owner
                        ),
                    );
                }
            }
        }
        PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
            check_expr_backticks_scoped(base, allowed, kinds, owner, sink);
        }
        PrecResExpr::Turbofish { base, args } => {
            check_expr_backticks_scoped(base, allowed, kinds, owner, sink);
            for a in args {
                check_garg_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::Call { base, args } => {
            check_expr_backticks_scoped(base, allowed, kinds, owner, sink);
            for a in args {
                check_expr_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::SubscriptAccess(s) => {
            check_expr_backticks_scoped(&s.base, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&s.index, allowed, kinds, owner, sink);
        }
        PrecResExpr::Splice(ps) => {
            for p in ps {
                check_expr_backticks_scoped(p, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::Span(sp) => {
            check_expr_backticks_scoped(&sp.left, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&sp.right, allowed, kinds, owner, sink);
        }
        PrecResExpr::StmtBlock(b) => {
            for s in &b.components {
                check_stmt_backticks_scoped(s, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::WidthOf(t) => check_ty_backticks_scoped(t, allowed, kinds, owner, sink),
        PrecResExpr::TryCast { ty, arg } => {
            check_ty_backticks_scoped(ty, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(arg, allowed, kinds, owner, sink);
        }
        PrecResExpr::Literal(_) | PrecResExpr::Builtin(_) | PrecResExpr::DotVariant(_) => {}
    }
}

fn check_stmt_backticks_scoped(
    stmt: &PrecResInnerStmt,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match stmt {
        PrecResInnerStmt::VarDecl(d) => {
            if let Some(t) = &d.ty_expr {
                check_ty_backticks_scoped(t, allowed, kinds, owner, sink);
            }
            if let Some(v) = &d.assign_val {
                check_expr_backticks_scoped(v, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::ConstDecl(c) => {
            check_expr_backticks_scoped(&c.value, allowed, kinds, owner, sink);
        }
        PrecResInnerStmt::AssignStmt(a) => {
            check_expr_backticks_scoped(&a.lvalue, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&a.rvalue, allowed, kinds, owner, sink);
        }
        PrecResInnerStmt::CallStmt(c) => {
            check_expr_backticks_scoped(&c.base, allowed, kinds, owner, sink);
            for a in &c.args {
                check_expr_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::IfThenElse(i) => {
            check_expr_backticks_scoped(&i.condition, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&i.then_case, allowed, kinds, owner, sink);
            if let Some(e) = &i.else_case {
                check_expr_backticks_scoped(e, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::MatchStmt(m) => {
            for s in &m.scrutinees {
                check_expr_backticks_scoped(s, allowed, kinds, owner, sink);
            }
            for arm in &m.cases {
                check_expr_backticks_scoped(&arm.rhs, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::Loop(l) => {
            check_expr_backticks_scoped(&l.repeat_expr, allowed, kinds, owner, sink);
        }
        PrecResInnerStmt::ForLoop(f) => {
            check_expr_backticks_scoped(&f.target, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&f.body, allowed, kinds, owner, sink);
        }
        PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
            check_expr_backticks_scoped(e, allowed, kinds, owner, sink);
        }
        PrecResInnerStmt::Break | PrecResInnerStmt::ReturnStmt(None) => {}
    }
}
