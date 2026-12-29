// Stateful container (`state`) flattening and hygienic `fun`/`proc` method
// inlining.
//
// Runs immediately after monomorphization (`mono.rs`) and before symbol table
// construction (`symbols.rs`) and scope/FSM/pipeline lowering (`ir_scope.rs`,
// `ir_fsm.rs`, `ir_pipe.rs`).
//
// Every `var s: SomeState` declared at the top of a `process` or `sequence` is
// recursively flattened into prefixed local registers and memories (`s__field`,
// `s__sub__field`, ...), and every `s.method(args...)` call is hygienically
// inlined directly into the caller's AST. Downstream passes therefore see only
// ordinary registers, `lutram`/`bram` memories, and standard control flow.

use std::collections::{HashMap, HashSet};

use crate::diag::{Diag, DiagSink};
use crate::lex::{
    AlphanumSpan, AssignStmtKind, BindingPattern, SelfReceiver, VarBindingKind,
};
use crate::mono::{ConcreteStateMethod, ProgramAst};
use crate::parse::{
    AssignStmt, BuiltinOp, CallStmt, ConstDecl, ForLoopStmt, ITEStmt, Literal, LoopStmt, MatchArm,
    MatchStmt, PrecResExpr, PrecResInnerStmt, PrecSeqInnerStmt, PrecTypeExpr, ProcessDecl,
    SequenceDecl, Span as AstSpan, StateDecl, StmtBlock, SubscriptAccess, VarDeclStmt,
    anumspan_to_str,
};
use crate::ty::MemKind;

const MAX_INLINE_DEPTH: usize = 32;

pub fn flatten_states(program: ProgramAst, sink: &mut DiagSink) -> ProgramAst {
    if program.states.is_empty() {
        return program;
    }
    let mut f = Flattener::new(program, sink);
    f.run();
    f.finish()
}

#[derive(Clone)]
struct StateVarInfo {
    flat_prefix: String,
    state_name: String,
    readonly: bool,
}

enum InlineDest {
    Void,
    VarDecl(VarDeclStmt),
    Assign(PrecResExpr),
    Temp(AlphanumSpan, PrecTypeExpr),
}

struct Flattener<'a, 'b> {
    sink: &'a mut DiagSink<'b>,
    program: ProgramAst,
    states: HashMap<String, StateDecl>,
    aliases: HashMap<String, PrecTypeExpr>,
    methods: HashMap<(String, String), ConcreteStateMethod>,
    next_inline_id: usize,
    inline_depth: usize,
}

impl<'a, 'b> Flattener<'a, 'b> {
    fn new(program: ProgramAst, sink: &'a mut DiagSink<'b>) -> Self {
        let mut states = HashMap::new();
        for st in &program.states {
            states.insert(anumspan_to_str(&st.name).to_string(), st.clone());
        }
        let mut aliases = HashMap::new();
        for ta in &program.type_aliases {
            aliases.insert(anumspan_to_str(&ta.name).to_string(), ta.target.clone());
        }
        let mut methods = HashMap::new();
        for sm in &program.state_methods {
            methods.insert((sm.state_name.clone(), sm.method_name.clone()), sm.clone());
        }
        Self {
            sink,
            program,
            states,
            aliases,
            methods,
            next_inline_id: 0,
            inline_depth: 0,
        }
    }

    fn finish(mut self) -> ProgramAst {
        self.program.states.clear();
        self.program.state_methods.clear();
        self.program
    }

    fn chase_alias(&self, ty: &PrecTypeExpr) -> PrecTypeExpr {
        let mut cur = ty.clone();
        let mut seen = HashSet::new();
        while let PrecTypeExpr::Ident(span) = &cur {
            let n = anumspan_to_str(span).to_string();
            if !seen.insert(n.clone()) {
                break;
            }
            if let Some(next) = self.aliases.get(&n) {
                cur = next.clone();
            } else {
                break;
            }
        }
        cur
    }

    fn as_state_type(&self, ty: &PrecTypeExpr) -> Option<String> {
        let chased = self.chase_alias(ty);
        if let PrecTypeExpr::Ident(span) = chased {
            let n = anumspan_to_str(&span);
            if self.states.contains_key(n) {
                return Some(n.to_string());
            }
        }
        None
    }

    fn run(&mut self) {
        // 1. Verify no `state` variables are declared inside `fun` bodies.
        let funcs = self.program.funcs.clone();
        for f in &funcs {
            self.check_no_state_in_stmts(&f.body, "a combinational `fun`");
        }

        // 2. Flatten processes.
        let mut procs = std::mem::take(&mut self.program.procs);
        for p in &mut procs {
            self.flatten_process(p);
        }
        self.program.procs = procs;

        // 3. Flatten sequences.
        let mut seqs = std::mem::take(&mut self.program.seqs);
        for s in &mut seqs {
            self.flatten_sequence(s);
        }
        self.program.seqs = seqs;
    }

    fn check_no_state_in_stmts(&mut self, stmts: &[PrecResInnerStmt], where_ctx: &str) {
        for st in stmts {
            match st {
                PrecResInnerStmt::VarDecl(d) => {
                    if let Some(t) = &d.ty_expr
                        && let Some(st_name) = self.as_state_type(t)
                    {
                        self.sink.push(
                            Diag::error(
                                self.sink.span_of(&d.head_name()),
                                format!(
                                    "`{}` has `state` type `{}`, which cannot be declared inside {}",
                                    anumspan_to_str(&d.head_name()),
                                    st_name,
                                    where_ctx
                                ),
                            )
                            .with_note(
                                "declare `state` variables with `var` at the top of a `process` or `sequence`",
                            ),
                        );
                    }
                }
                PrecResInnerStmt::IfThenElse(i) => {
                    self.check_no_state_in_expr(&i.then_case, where_ctx);
                    if let Some(e) = &i.else_case {
                        self.check_no_state_in_expr(e, where_ctx);
                    }
                }
                PrecResInnerStmt::MatchStmt(m) => {
                    for arm in &m.cases {
                        self.check_no_state_in_expr(&arm.rhs, where_ctx);
                    }
                }
                PrecResInnerStmt::Loop(l) => self.check_no_state_in_expr(&l.repeat_expr, where_ctx),
                PrecResInnerStmt::ForLoop(fl) => self.check_no_state_in_expr(&fl.body, where_ctx),
                _ => {}
            }
        }
    }

    fn check_no_state_in_expr(&mut self, e: &PrecResExpr, where_ctx: &str) {
        if let PrecResExpr::StmtBlock(b) = e {
            self.check_no_state_in_stmts(&b.components, where_ctx);
        }
    }

    fn flatten_state_fields(
        &mut self,
        prefix: &str,
        state_name: &str,
        anchor: &AlphanumSpan,
        in_sequence: bool,
        visiting: &mut Vec<String>,
        out: &mut Vec<PrecResInnerStmt>,
    ) {
        if visiting.iter().any(|v| v == state_name) {
            self.sink.err_at(
                anchor,
                format!("cyclic `state` nesting involving `{}`", state_name),
            );
            return;
        }
        let Some(st_decl) = self.states.get(state_name).cloned() else {
            return;
        };
        visiting.push(state_name.to_string());
        for field in &st_decl.fields {
            let fname = anumspan_to_str(&field.name);
            let flat_name = format!("{}__{}", prefix, fname);
            if let Some(sub_state) = self.as_state_type(&field.field_type) {
                if field.init.is_some() {
                    self.sink.err_at(
                        &field.name,
                        format!(
                            "nested `state` field `{}` cannot have an `=` initializer",
                            fname
                        ),
                    );
                }
                self.flatten_state_fields(
                    &flat_name,
                    &sub_state,
                    &field.name,
                    in_sequence,
                    visiting,
                    out,
                );
            } else {
                let is_mem = matches!(
                    self.chase_alias(&field.field_type),
                    PrecTypeExpr::MemArray { .. }
                );
                let init = match &field.init {
                    Some(e) => Some(e.clone()),
                    None if is_mem => None,
                    // Non-memory register fields without an explicit reset value
                    // default to `@zeroed()` so `lower_process` / `ir_pipe`
                    // always get a deterministic reset state.
                    None => Some(PrecResExpr::Call {
                        base: Box::new(PrecResExpr::Builtin(BuiltinOp::Zeroed)),
                        args: Vec::new(),
                    }),
                };
                out.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                    is_mutable: true,
                    is_persistent: in_sequence && !is_mem,
                    binding: VarBindingKind::PlainName(AlphanumSpan::new(flat_name.as_str())),
                    ty_expr: Some(field.field_type.clone()),
                    assign_val: init,
                }));
            }
        }
        visiting.pop();
    }

    fn flatten_process(&mut self, p: &mut ProcessDecl) {
        let mut state_vars: HashMap<String, StateVarInfo> = HashMap::new();
        let mut out_body: Vec<PrecResInnerStmt> = Vec::new();
        let mut idx = 0usize;

        while idx < p.body.len() {
            let PrecResInnerStmt::VarDecl(d) = &p.body[idx] else {
                break;
            };
            if let Some(t) = &d.ty_expr
                && let Some(st_name) = self.as_state_type(t)
            {
                if !d.is_mutable {
                    self.sink.err_at(
                        &d.head_name(),
                        format!(
                            "`state` container `{}` must be declared `var`, not `let`",
                            anumspan_to_str(&d.head_name())
                        ),
                    );
                } else if d.names().len() != 1 {
                    self.sink.err_at(
                        &d.head_name(),
                        "a `state` container must bind a single variable name",
                    );
                } else if d.assign_val.is_some() {
                    self.sink.err_at(
                        &d.head_name(),
                        format!(
                            "`state` container `{}` is initialized by its field reset expressions and takes no `=` initializer",
                            anumspan_to_str(&d.head_name())
                        ),
                    );
                } else {
                    let vname = anumspan_to_str(&d.head_name()).to_string();
                    let mut visiting = Vec::new();
                    self.flatten_state_fields(
                        &vname,
                        &st_name,
                        &d.head_name(),
                        false,
                        &mut visiting,
                        &mut out_body,
                    );
                    state_vars.insert(
                        vname.clone(),
                        StateVarInfo {
                            flat_prefix: vname,
                            state_name: st_name,
                            readonly: false,
                        },
                    );
                }
                idx += 1;
                continue;
            }
            if d.is_mutable && d.ty_expr.is_some() {
                out_body.push(p.body[idx].clone());
                idx += 1;
                continue;
            }
            break;
        }

        let rest = p.body[idx..].to_vec();
        self.check_no_state_in_stmts(&rest, "a nested block (must be a leading `var` at top of `process`)");
        if state_vars.is_empty() {
            return;
        }
        let mut ctx = LowerCtx {
            state_vars,
            in_sequence: false,
            in_comb_fun: false,
            readonly_self_err_method: None,
            rename_stack: Vec::new(),
        };
        let mut lowered_rest = self.lower_stmts(&rest, &mut ctx);
        out_body.append(&mut lowered_rest);
        p.body = out_body;
    }

    fn flatten_sequence(&mut self, s: &mut SequenceDecl) {
        let mut state_vars: HashMap<String, StateVarInfo> = HashMap::new();
        let mut out_body: Vec<PrecSeqInnerStmt> = Vec::new();
        let mut idx = 0usize;

        while idx < s.body.len() {
            let PrecSeqInnerStmt::Stmt(PrecResInnerStmt::VarDecl(d)) = &s.body[idx] else {
                break;
            };
            if let Some(t) = &d.ty_expr
                && let Some(st_name) = self.as_state_type(t)
            {
                if !d.is_mutable {
                    self.sink.err_at(
                        &d.head_name(),
                        format!(
                            "`state` container `{}` must be declared `var`, not `let`",
                            anumspan_to_str(&d.head_name())
                        ),
                    );
                } else if d.names().len() != 1 {
                    self.sink.err_at(
                        &d.head_name(),
                        "a `state` container must bind a single variable name",
                    );
                } else if d.assign_val.is_some() {
                    self.sink.err_at(
                        &d.head_name(),
                        format!(
                            "`state` container `{}` is initialized by its field reset expressions and takes no `=` initializer",
                            anumspan_to_str(&d.head_name())
                        ),
                    );
                } else {
                    let vname = anumspan_to_str(&d.head_name()).to_string();
                    let mut visiting = Vec::new();
                    let mut flat_decls = Vec::new();
                    self.flatten_state_fields(
                        &vname,
                        &st_name,
                        &d.head_name(),
                        true,
                        &mut visiting,
                        &mut flat_decls,
                    );
                    for fd in flat_decls {
                        out_body.push(PrecSeqInnerStmt::Stmt(fd));
                    }
                    state_vars.insert(
                        vname.clone(),
                        StateVarInfo {
                            flat_prefix: vname,
                            state_name: st_name,
                            readonly: false,
                        },
                    );
                }
                idx += 1;
                continue;
            }
            if d.is_mutable
                && d.ty_expr.as_ref().is_some_and(|t| {
                    matches!(self.chase_alias(t), PrecTypeExpr::MemArray { .. })
                })
            {
                out_body.push(s.body[idx].clone());
                idx += 1;
                continue;
            }
            break;
        }

        // Check no `state` var appears later in the sequence.
        for item in &s.body[idx..] {
            if let PrecSeqInnerStmt::Stmt(st) = item {
                self.check_no_state_in_stmts(
                    std::slice::from_ref(st),
                    "a later statement (must be a leading `var` at top of `sequence`)",
                );
            }
        }
        if state_vars.is_empty() {
            return;
        }

        let mut ctx = LowerCtx {
            state_vars,
            in_sequence: true,
            in_comb_fun: false,
            readonly_self_err_method: None,
            rename_stack: Vec::new(),
        };
        let mut stage_buf: Vec<PrecResInnerStmt> = Vec::new();
        for item in &s.body[idx..] {
            match item {
                PrecSeqInnerStmt::SegmentSeparator => {
                    for st in self.lower_stmts(&stage_buf, &mut ctx) {
                        out_body.push(PrecSeqInnerStmt::Stmt(st));
                    }
                    stage_buf.clear();
                    out_body.push(PrecSeqInnerStmt::SegmentSeparator);
                }
                PrecSeqInnerStmt::Stmt(st) => stage_buf.push(st.clone()),
            }
        }
        for st in self.lower_stmts(&stage_buf, &mut ctx) {
            out_body.push(PrecSeqInnerStmt::Stmt(st));
        }
        s.body = out_body;
    }

    // ---- Receiver & field resolution -------------------------------------

    fn resolve_state_receiver(
        &self,
        expr: &PrecResExpr,
        ctx: &LowerCtx,
    ) -> Option<StateVarInfo> {
        match expr {
            PrecResExpr::Ref(n) => {
                let name = anumspan_to_str(n);
                ctx.state_vars.get(name).cloned()
            }
            PrecResExpr::FieldAccess { base, field_name } => {
                let parent = self.resolve_state_receiver(base, ctx)?;
                let st_decl = self.states.get(&parent.state_name)?;
                let fname = anumspan_to_str(field_name);
                let field = st_decl
                    .fields
                    .iter()
                    .find(|f| anumspan_to_str(&f.name) == fname)?;
                let sub_st = self.as_state_type(&field.field_type)?;
                Some(StateVarInfo {
                    flat_prefix: format!("{}__{}", parent.flat_prefix, fname),
                    state_name: sub_st,
                    readonly: parent.readonly,
                })
            }
            _ => None,
        }
    }

    fn resolve_state_leaf_field(
        &self,
        expr: &PrecResExpr,
        ctx: &LowerCtx,
    ) -> Option<(String, String, bool)> {
        let PrecResExpr::FieldAccess { base, field_name } = expr else {
            return None;
        };
        let parent = self.resolve_state_receiver(base, ctx)?;
        let st_decl = self.states.get(&parent.state_name)?;
        let fname = anumspan_to_str(field_name);
        let field = st_decl
            .fields
            .iter()
            .find(|f| anumspan_to_str(&f.name) == fname)?;
        if self.as_state_type(&field.field_type).is_some() {
            return None;
        }
        Some((
            format!("{}__{}", parent.flat_prefix, fname),
            fname.to_string(),
            parent.readonly,
        ))
    }

    fn lvalue_touches_readonly_state(&self, lvalue: &PrecResExpr, ctx: &LowerCtx) -> Option<String> {
        match lvalue {
            PrecResExpr::FieldAccess { .. } => {
                if let Some((_, fname, ro)) = self.resolve_state_leaf_field(lvalue, ctx)
                    && ro
                {
                    return Some(fname);
                }
                if let PrecResExpr::FieldAccess { base, .. } = lvalue {
                    return self.lvalue_touches_readonly_state(base, ctx);
                }
                None
            }
            PrecResExpr::SubscriptAccess(sub) => self.lvalue_touches_readonly_state(&sub.base, ctx),
            _ => None,
        }
    }

    fn is_bram_field(&self, state_name: &str, field_name: &str) -> bool {
        let Some(st_decl) = self.states.get(state_name) else {
            return false;
        };
        let Some(field) = st_decl
            .fields
            .iter()
            .find(|f| anumspan_to_str(&f.name) == field_name)
        else {
            return false;
        };
        matches!(
            self.chase_alias(&field.field_type),
            PrecTypeExpr::MemArray { kind: MemKind::BlockRam, .. }
        )
    }

    // ---- Statement & expression lowering ---------------------------------

    fn lower_stmts(&mut self, stmts: &[PrecResInnerStmt], ctx: &mut LowerCtx) -> Vec<PrecResInnerStmt> {
        let mut out = Vec::new();
        for stmt in stmts {
            self.lower_stmt(stmt, ctx, &mut out);
        }
        out
    }

    fn lower_stmt(
        &mut self,
        stmt: &PrecResInnerStmt,
        ctx: &mut LowerCtx,
        out: &mut Vec<PrecResInnerStmt>,
    ) {
        match stmt {
            PrecResInnerStmt::CallStmt(c) => {
                if let PrecResExpr::FieldAccess { base: recv, field_name } = &c.base
                    && let Some(info) = self.resolve_state_receiver(recv, ctx)
                {
                    let mut pre = Vec::new();
                    let args: Vec<PrecResExpr> = c
                        .args
                        .iter()
                        .map(|a| self.lower_expr(a, ctx, &mut pre))
                        .collect();
                    out.append(&mut pre);
                    self.inline_state_call(
                        &info,
                        field_name,
                        &args,
                        InlineDest::Void,
                        ctx,
                        out,
                    );
                    return;
                }
                let mut pre = Vec::new();
                let new_base = self.lower_expr(&c.base, ctx, &mut pre);
                let new_args = c
                    .args
                    .iter()
                    .map(|a| self.lower_expr(a, ctx, &mut pre))
                    .collect();
                out.append(&mut pre);
                out.push(PrecResInnerStmt::CallStmt(CallStmt {
                    base: new_base,
                    args: new_args,
                }));
            }

            PrecResInnerStmt::VarDecl(d) => {
                if d.names().len() == 1
                    && let Some(PrecResExpr::Call { base, args }) = &d.assign_val
                    && let PrecResExpr::FieldAccess { base: recv, field_name } = &**base
                    && let Some(info) = self.resolve_state_receiver(recv, ctx)
                {
                    let mut pre = Vec::new();
                    let lowered_args: Vec<PrecResExpr> = args
                        .iter()
                        .map(|a| self.lower_expr(a, ctx, &mut pre))
                        .collect();
                    out.append(&mut pre);
                    let mut renamed_decl = d.clone();
                    renamed_decl.binding = ctx.rename_binding(&d.binding);
                    self.inline_state_call(
                        &info,
                        field_name,
                        &lowered_args,
                        InlineDest::VarDecl(renamed_decl),
                        ctx,
                        out,
                    );
                    return;
                }
                let mut pre = Vec::new();
                let new_init = d
                    .assign_val
                    .as_ref()
                    .map(|e| self.lower_expr(e, ctx, &mut pre));
                let new_binding = ctx.rename_binding(&d.binding);
                out.append(&mut pre);
                out.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                    is_mutable: d.is_mutable,
                    is_persistent: d.is_persistent,
                    binding: new_binding,
                    ty_expr: d.ty_expr.clone(),
                    assign_val: new_init,
                }));
            }

            PrecResInnerStmt::ConstDecl(c) => {
                let mut pre = Vec::new();
                let new_val = self.lower_expr(&c.value, ctx, &mut pre);
                let new_name = ctx.rename_single_name(&c.name);
                out.append(&mut pre);
                out.push(PrecResInnerStmt::ConstDecl(ConstDecl {
                    name: new_name,
                    value: new_val,
                }));
            }

            PrecResInnerStmt::AssignStmt(a) => {
                if let Some(fname) = self.lvalue_touches_readonly_state(&a.lvalue, ctx) {
                    let m = ctx
                        .readonly_self_err_method
                        .as_deref()
                        .unwrap_or("this method");
                    self.sink.push(
                        Diag::error(
                            crate::ir::expr_anchor(&a.lvalue)
                                .map(|sp| self.sink.span_of(&sp))
                                .unwrap_or_else(crate::driver::nowhere),
                            format!(
                                "cannot mutate `self.{}` inside read-only method `{}`",
                                fname, m
                            ),
                        )
                        .with_note("declare the method with `inout self` to mutate state fields"),
                    );
                }
                if a.kind == AssignStmtKind::PlainAssign
                    && let PrecResExpr::Call { base, args } = &a.rvalue
                    && let PrecResExpr::FieldAccess { base: recv, field_name } = &**base
                    && let Some(info) = self.resolve_state_receiver(recv, ctx)
                {
                    let mut pre = Vec::new();
                    let new_lvalue = self.lower_lvalue(&a.lvalue, ctx, &mut pre);
                    let lowered_args: Vec<PrecResExpr> = args
                        .iter()
                        .map(|arg| self.lower_expr(arg, ctx, &mut pre))
                        .collect();
                    out.append(&mut pre);
                    self.inline_state_call(
                        &info,
                        field_name,
                        &lowered_args,
                        InlineDest::Assign(new_lvalue),
                        ctx,
                        out,
                    );
                    return;
                }
                let mut pre = Vec::new();
                let new_lvalue = self.lower_lvalue(&a.lvalue, ctx, &mut pre);
                let new_rvalue = self.lower_expr(&a.rvalue, ctx, &mut pre);
                out.append(&mut pre);
                out.push(PrecResInnerStmt::AssignStmt(AssignStmt {
                    lvalue: new_lvalue,
                    rvalue: new_rvalue,
                    kind: a.kind,
                }));
            }

            PrecResInnerStmt::IfThenElse(ite) => {
                let mut pre = Vec::new();
                let cond = self.lower_expr(&ite.condition, ctx, &mut pre);
                out.append(&mut pre);
                let then_case = self.lower_branch(&ite.then_case, ctx);
                let else_case = ite.else_case.as_ref().map(|e| self.lower_branch(e, ctx));
                out.push(PrecResInnerStmt::IfThenElse(ITEStmt {
                    condition: cond,
                    then_case,
                    else_case,
                }));
            }

            PrecResInnerStmt::MatchStmt(m) => {
                let mut pre = Vec::new();
                let scrutinees: Vec<PrecResExpr> = m
                    .scrutinees
                    .iter()
                    .map(|s| self.lower_expr(s, ctx, &mut pre))
                    .collect();
                out.append(&mut pre);
                let mut cases = Vec::with_capacity(m.cases.len());
                for arm in &m.cases {
                    ctx.push_scope();
                    let patterns: Vec<BindingPattern> = arm
                        .binding_patterns
                        .iter()
                        .map(|p| ctx.rename_pattern(p))
                        .collect();
                    let rhs = self.lower_branch(&arm.rhs, ctx);
                    ctx.pop_scope();
                    cases.push(MatchArm {
                        binding_patterns: patterns,
                        rhs,
                    });
                }
                out.push(PrecResInnerStmt::MatchStmt(MatchStmt { scrutinees, cases }));
            }

            PrecResInnerStmt::Loop(l) => {
                let body = self.lower_branch(&l.repeat_expr, ctx);
                out.push(PrecResInnerStmt::Loop(LoopStmt { repeat_expr: body }));
            }

            PrecResInnerStmt::ForLoop(fl) => {
                let mut pre = Vec::new();
                let target = self.lower_expr(&fl.target, ctx, &mut pre);
                out.append(&mut pre);
                ctx.push_scope();
                let binding = ctx.rename_single_name(&fl.binding);
                let body = self.lower_branch(&fl.body, ctx);
                ctx.pop_scope();
                out.push(PrecResInnerStmt::ForLoop(Box::new(ForLoopStmt {
                    binding,
                    target,
                    body,
                })));
            }

            PrecResInnerStmt::TailVal(e) => {
                let mut pre = Vec::new();
                let new_e = self.lower_expr(e, ctx, &mut pre);
                out.append(&mut pre);
                out.push(PrecResInnerStmt::TailVal(new_e));
            }

            PrecResInnerStmt::ReturnStmt(opt) => {
                let mut pre = Vec::new();
                let new_e = opt.as_ref().map(|e| self.lower_expr(e, ctx, &mut pre));
                out.append(&mut pre);
                out.push(PrecResInnerStmt::ReturnStmt(new_e));
            }

            PrecResInnerStmt::Break => out.push(PrecResInnerStmt::Break),
        }
    }

    fn lower_branch(&mut self, expr: &PrecResExpr, ctx: &mut LowerCtx) -> PrecResExpr {
        ctx.push_scope();
        let res = match expr {
            PrecResExpr::StmtBlock(b) => {
                let stmts = self.lower_stmts(&b.components, ctx);
                PrecResExpr::StmtBlock(StmtBlock { components: stmts })
            }
            other => {
                let mut pre = Vec::new();
                let new_e = self.lower_expr(other, ctx, &mut pre);
                if pre.is_empty() {
                    new_e
                } else {
                    pre.push(PrecResInnerStmt::TailVal(new_e));
                    PrecResExpr::StmtBlock(StmtBlock { components: pre })
                }
            }
        };
        ctx.pop_scope();
        res
    }

    fn lower_lvalue(
        &mut self,
        expr: &PrecResExpr,
        ctx: &mut LowerCtx,
        pre: &mut Vec<PrecResInnerStmt>,
    ) -> PrecResExpr {
        if let Some((flat_name, _, _)) = self.resolve_state_leaf_field(expr, ctx) {
            return PrecResExpr::Ref(AlphanumSpan::new(flat_name.as_str()));
        }
        match expr {
            PrecResExpr::FieldAccess { base, field_name } => PrecResExpr::FieldAccess {
                base: Box::new(self.lower_lvalue(base, ctx, pre)),
                field_name: field_name.clone(),
            },
            PrecResExpr::SubscriptAccess(sub) => {
                PrecResExpr::SubscriptAccess(Box::new(SubscriptAccess {
                    base: self.lower_lvalue(&sub.base, ctx, pre),
                    index: self.lower_expr(&sub.index, ctx, pre),
                }))
            }
            PrecResExpr::Ref(n) => PrecResExpr::Ref(ctx.lookup_ref(n)),
            other => self.lower_expr(other, ctx, pre),
        }
    }

    fn lower_expr(
        &mut self,
        expr: &PrecResExpr,
        ctx: &mut LowerCtx,
        pre: &mut Vec<PrecResInnerStmt>,
    ) -> PrecResExpr {
        // 1. State leaf field access (`s.valid`, `self.head`, `self.sub.len`).
        if let Some((flat_name, _, _)) = self.resolve_state_leaf_field(expr, ctx) {
            return PrecResExpr::Ref(AlphanumSpan::new(flat_name.as_str()));
        }

        // 2. Bare reference to a `state` variable or nested `state` field (copying state as value).
        if let Some(info) = self.resolve_state_receiver(expr, ctx) {
            let sp = crate::ir::expr_anchor(expr)
                .map(|a| self.sink.span_of(&a))
                .unwrap_or_else(crate::driver::nowhere);
            self.sink.push(
                Diag::error(
                    sp,
                    format!(
                        "`{}` is a `state` container (`{}`) and cannot be copied or passed as a value",
                        info.flat_prefix.replace("__", "."),
                        info.state_name
                    ),
                )
                .with_note("call a method on it (`s.op(..)`) instead of copying it"),
            );
            return expr.clone();
        }

        match expr {
            PrecResExpr::Ref(n) => PrecResExpr::Ref(ctx.lookup_ref(n)),

            PrecResExpr::Call { base, args } => {
                // Expression-position state method call (e.g. `if !q.is_full()`, `@send(p, map.get(k))`).
                if let PrecResExpr::FieldAccess { base: recv, field_name } = &**base
                    && let Some(info) = self.resolve_state_receiver(recv, ctx)
                {
                    let mname = anumspan_to_str(field_name);
                    let lowered_args: Vec<PrecResExpr> =
                        args.iter().map(|a| self.lower_expr(a, ctx, pre)).collect();
                    let Some(method) = self
                        .methods
                        .get(&(info.state_name.clone(), mname.to_string()))
                        .cloned()
                    else {
                        self.sink.err_at(
                            field_name,
                            format!("no method `{}` found on `{}`", mname, info.state_name),
                        );
                        return expr.clone();
                    };
                    if method.is_proc {
                        self.sink.push(
                            Diag::error(
                                self.sink.span_of(field_name),
                                format!(
                                    "multi-cycle `proc` method `{}` must be called as a statement on its own line",
                                    mname
                                ),
                            )
                            .with_note(format!(
                                "bind its result first: `let v = {}.{}(..)`",
                                info.flat_prefix.replace("__", "."),
                                mname
                            )),
                        );
                        return expr.clone();
                    }
                    if matches!(method.receiver, Some(SelfReceiver::Inout(_))) {
                        self.sink.push(
                            Diag::error(
                                self.sink.span_of(field_name),
                                format!(
                                    "mutating method `{}` (`inout self`) must be called as a statement, not inside an expression",
                                    mname
                                ),
                            )
                            .with_note("move the call onto its own line (`let v = ...` or `s.op(...)`)"),
                        );
                        return expr.clone();
                    }
                    let Some(ret_ty) = method.decl.return_type.clone() else {
                        self.sink.err_at(
                            field_name,
                            format!("method `{}` returns no value", mname),
                        );
                        return expr.clone();
                    };
                    let tmp_id = self.next_inline_id;
                    self.next_inline_id += 1;
                    let tmp_span = AlphanumSpan::new(format!("__st_expr_{}", tmp_id));
                    self.inline_state_call(
                        &info,
                        field_name,
                        &lowered_args,
                        InlineDest::Temp(tmp_span.clone(), ret_ty),
                        ctx,
                        pre,
                    );
                    return PrecResExpr::Ref(tmp_span);
                }

                // Regular call (including value methods already lowered by `mono.rs`).
                let new_base = self.lower_expr(base, ctx, pre);
                let new_args = args
                    .iter()
                    .map(|a| self.lower_expr(a, ctx, pre))
                    .collect();
                PrecResExpr::Call {
                    base: Box::new(new_base),
                    args: new_args,
                }
            }

            PrecResExpr::FieldAccess { base, field_name } => PrecResExpr::FieldAccess {
                base: Box::new(self.lower_expr(base, ctx, pre)),
                field_name: field_name.clone(),
            },
            PrecResExpr::Path { base, member } => PrecResExpr::Path {
                base: Box::new(self.lower_expr(base, ctx, pre)),
                member: member.clone(),
            },
            PrecResExpr::SubscriptAccess(sub) => {
                PrecResExpr::SubscriptAccess(Box::new(SubscriptAccess {
                    base: self.lower_expr(&sub.base, ctx, pre),
                    index: self.lower_expr(&sub.index, ctx, pre),
                }))
            }
            PrecResExpr::Splice(parts) => PrecResExpr::Splice(
                parts
                    .iter()
                    .map(|p| self.lower_expr(p, ctx, pre))
                    .collect(),
            ),
            PrecResExpr::Span(sp) => PrecResExpr::Span(Box::new(AstSpan {
                left: self.lower_expr(&sp.left, ctx, pre),
                right: self.lower_expr(&sp.right, ctx, pre),
            })),
            PrecResExpr::StmtBlock(b) => {
                ctx.push_scope();
                let comps = self.lower_stmts(&b.components, ctx);
                ctx.pop_scope();
                PrecResExpr::StmtBlock(StmtBlock { components: comps })
            }
            PrecResExpr::TryCast { ty, arg } => PrecResExpr::TryCast {
                ty: ty.clone(),
                arg: Box::new(self.lower_expr(arg, ctx, pre)),
            },
            PrecResExpr::Literal(_)
            | PrecResExpr::Builtin(_)
            | PrecResExpr::DotVariant(_)
            | PrecResExpr::WidthOf(_)
            | PrecResExpr::Turbofish { .. } => expr.clone(),
        }
    }

    // ---- Hygienic state method inlining ----------------------------------

    fn inline_state_call(
        &mut self,
        info: &StateVarInfo,
        method_span: &AlphanumSpan,
        args: &[PrecResExpr],
        dest: InlineDest,
        caller_ctx: &LowerCtx,
        out: &mut Vec<PrecResInnerStmt>,
    ) {
        let mname = anumspan_to_str(method_span);
        let Some(method) = self
            .methods
            .get(&(info.state_name.clone(), mname.to_string()))
            .cloned()
        else {
            self.sink.err_at(
                method_span,
                format!("no method `{}` found on `{}`", mname, info.state_name),
            );
            return;
        };

        // 1. Timing rules (`proc` vs `fun`).
        if method.is_proc {
            if caller_ctx.in_sequence {
                self.sink.push(
                    Diag::error(
                        self.sink.span_of(method_span),
                        format!(
                            "multi-cycle `proc` method `{}` cannot be called inside a `sequence`",
                            mname
                        ),
                    )
                    .with_note(
                        "a `sequence` advances one item per cycle across explicit `|||` cuts; use pipeline-split `fun` methods across `|||`, or move this container into a `process`",
                    ),
                );
                return;
            }
            if caller_ctx.in_comb_fun {
                self.sink.push(
                    Diag::error(
                        self.sink.span_of(method_span),
                        format!(
                            "combinational `fun` method cannot call multi-cycle `proc` method `{}`",
                            mname
                        ),
                    )
                    .with_note("declare the calling method `proc` as well"),
                );
                return;
            }
        } else {
            // Combinational `fun` method on a `state`: refuse `loop`/`break`
            // and refuse non-tail `bram` reads.
            if let Some(bad_span) = find_loop_or_break(&method.decl.body) {
                self.sink.push(
                    Diag::error(
                        self.sink.span_of(&bad_span),
                        format!(
                            "combinational `fun` method `{}` on `state` cannot contain `loop` or `break`",
                            mname
                        ),
                    )
                    .with_note("declare it as `proc` for multi-cycle loops"),
                );
                return;
            }
            if let Some(bram_field) = self.find_illegal_bram_read_in_fun(
                &info.state_name,
                &method.decl.body,
            ) {
                self.sink.push(
                    Diag::error(
                        self.sink.span_of(method_span),
                        format!(
                            "combinational `fun` method `{}` reads `bram` field `{}` which costs a cycle",
                            mname, bram_field
                        ),
                    )
                    .with_note(format!(
                        "declare `{}` as `proc` (for use in a `process`), or return `self.{}[idx]` directly as its final `return` so a `sequence` can place `|||` after it",
                        mname, bram_field
                    )),
                );
                return;
            }
        }

        // 2. Mutability rule (`self` vs `inout self`).
        let method_is_inout = matches!(method.receiver, Some(SelfReceiver::Inout(_)));
        if method_is_inout && info.readonly {
            self.sink.push(
                Diag::error(
                    self.sink.span_of(method_span),
                    format!(
                        "cannot call mutating method `{}` (`inout self`) through read-only `self`",
                        mname
                    ),
                )
                .with_note("declare the enclosing method with `inout self`"),
            );
            return;
        }

        // 3. Return-value discipline (refuse silent discard; require value when binding).
        match (&dest, &method.decl.return_type) {
            (InlineDest::Void, Some(rt)) => {
                self.sink.push(
                    Diag::error(
                        self.sink.span_of(method_span),
                        format!(
                            "method `{}` returns a value (`{:?}`), which must be bound",
                            mname, rt
                        ),
                    )
                    .with_note("bind the result (`let ok = ...`) or explicitly discard it (`let _ = ...`)"),
                );
                return;
            }
            (InlineDest::VarDecl(_) | InlineDest::Assign(_) | InlineDest::Temp(_, _), None) => {
                self.sink.err_at(
                    method_span,
                    format!("method `{}` does not return a value", mname),
                );
                return;
            }
            _ => {}
        }

        // 4. Arity & recursion guard.
        if args.len() != method.decl.args.entries.len() {
            self.sink.err_at(
                method_span,
                format!(
                    "method `{}` expects {} argument(s), found {}",
                    mname,
                    method.decl.args.entries.len(),
                    args.len()
                ),
            );
            return;
        }
        if self.inline_depth >= MAX_INLINE_DEPTH {
            self.sink.err_at(
                method_span,
                format!(
                    "state method inlining depth limit ({}) exceeded on `{}` (recursive state methods are not supported in hardware)",
                    MAX_INLINE_DEPTH, mname
                ),
            );
            return;
        }

        // 5. Allocate hygiene prefix and bind parameters.
        let id = self.next_inline_id;
        self.next_inline_id += 1;
        let prefix = format!("__s{}_", id);

        let mut inner_state_vars = HashMap::new();
        inner_state_vars.insert(
            "self".to_string(),
            StateVarInfo {
                flat_prefix: info.flat_prefix.clone(),
                state_name: info.state_name.clone(),
                readonly: !method_is_inout,
            },
        );
        let mut inner_ctx = LowerCtx {
            state_vars: inner_state_vars,
            in_sequence: caller_ctx.in_sequence,
            in_comb_fun: !method.is_proc,
            readonly_self_err_method: if !method_is_inout {
                Some(mname.to_string())
            } else {
                None
            },
            rename_stack: vec![HashMap::new()],
        };
        inner_ctx.set_prefix(prefix.clone());

        let mut param_inits: Vec<PrecResInnerStmt> = Vec::new();
        for (entry, arg_expr) in method.decl.args.entries.iter().zip(args.iter()) {
            let pname = anumspan_to_str(&entry.arg_name).to_string();
            let renamed = inner_ctx.bind_name(&pname);
            param_inits.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                is_mutable: matches!(entry.qualifier, crate::lex::ArgTypeQualifier::Inout),
                is_persistent: false,
                binding: VarBindingKind::PlainName(AlphanumSpan::new(renamed.as_str())),
                ty_expr: Some(entry.type_expr.clone()),
                assign_val: Some(arg_expr.clone()),
            }));
        }

        self.inline_depth += 1;
        let lowered_body = self.lower_stmts(&method.decl.body, &mut inner_ctx);
        self.inline_depth -= 1;

        out.extend(param_inits);

        // 6. Emit inlined body + return handling.
        let ret_ty = method.decl.return_type.clone();
        let total_returns = count_returns(&lowered_body);

        // Fast path A: void method with no `return` statements.
        if ret_ty.is_none() && total_returns == 0 {
            out.extend(lowered_body);
            return;
        }

        // Fast path B: single tail `return expr` as the very last statement.
        // Crucially, this preserves `let raw = cache__slots[idx]` directly
        // before `|||` in a `sequence` without introducing a temporary!
        if total_returns == 1
            && let Some(PrecResInnerStmt::ReturnStmt(Some(tail_expr))) = lowered_body.last()
        {
            out.extend(lowered_body[..lowered_body.len() - 1].iter().cloned());
            emit_dest_binding(dest, tail_expr.clone(), ret_ty, out);
            return;
        }

        // General path with early returns.
        if method.is_proc {
            let ret_var = ret_ty.as_ref().map(|rt| {
                let rname = format!("{}ret", prefix);
                out.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                    is_mutable: true,
                    is_persistent: false,
                    binding: VarBindingKind::PlainName(AlphanumSpan::new(rname.as_str())),
                    ty_expr: Some(rt.clone()),
                    assign_val: Some(PrecResExpr::Call {
                        base: Box::new(PrecResExpr::Builtin(BuiltinOp::UninitReturn)),
                        args: Vec::new(),
                    }),
                }));
                rname
            });
            let needs_flag = has_return_inside_loop(&lowered_body);
            let flag_var = if needs_flag {
                let fname = format!("{}returned", prefix);
                out.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                    is_mutable: true,
                    is_persistent: false,
                    binding: VarBindingKind::PlainName(AlphanumSpan::new(fname.as_str())),
                    ty_expr: Some(PrecTypeExpr::Ident(AlphanumSpan::new("u1"))),
                    assign_val: Some(bool_lit(0)),
                }));
                Some(fname)
            } else {
                None
            };
            let mut loop_body = lower_proc_returns(
                &lowered_body,
                ret_var.as_deref(),
                flag_var.as_deref(),
                false,
            );
            loop_body.push(PrecResInnerStmt::Break);
            out.push(PrecResInnerStmt::Loop(LoopStmt {
                repeat_expr: PrecResExpr::StmtBlock(StmtBlock { components: loop_body }),
            }));
            if let Some(rname) = ret_var {
                emit_dest_binding(
                    dest,
                    PrecResExpr::Ref(AlphanumSpan::new(rname.as_str())),
                    ret_ty,
                    out,
                );
            }
        } else {
            // Combinational `fun` method with early returns: guard subsequent
            // statements with `__sN_done` (zero `loop`/`break`, safe in both
            // `process` and `sequence` and unrolled `for` loops!).
            let done_var = format!("{}done", prefix);
            out.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                is_mutable: true,
                is_persistent: false,
                binding: VarBindingKind::PlainName(AlphanumSpan::new(done_var.as_str())),
                ty_expr: Some(PrecTypeExpr::Ident(AlphanumSpan::new("u1"))),
                assign_val: Some(bool_lit(0)),
            }));
            let ret_var = ret_ty.as_ref().map(|rt| {
                let rname = format!("{}ret", prefix);
                out.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                    is_mutable: true,
                    is_persistent: false,
                    binding: VarBindingKind::PlainName(AlphanumSpan::new(rname.as_str())),
                    ty_expr: Some(rt.clone()),
                    assign_val: Some(PrecResExpr::Call {
                        base: Box::new(PrecResExpr::Builtin(BuiltinOp::UninitReturn)),
                        args: Vec::new(),
                    }),
                }));
                rname
            });
            let guarded = lower_fun_returns(&lowered_body, ret_var.as_deref(), &done_var);
            out.extend(guarded);
            if let Some(rname) = ret_var {
                emit_dest_binding(
                    dest,
                    PrecResExpr::Ref(AlphanumSpan::new(rname.as_str())),
                    ret_ty,
                    out,
                );
            }
        }
    }

    /// Checks whether a combinational `fun` method on a `state` reads a `bram`
    /// field in a way that requires a cycle (anything other than a single tail
    /// `return self.<bram>[addr]` with no earlier returns).
    fn find_illegal_bram_read_in_fun(
        &self,
        state_name: &str,
        body: &[PrecResInnerStmt],
    ) -> Option<String> {
        let single_tail_bram = count_returns(body) == 1
            && matches!(body.last(), Some(PrecResInnerStmt::ReturnStmt(Some(PrecResExpr::SubscriptAccess(sub))))
                if matches!(&sub.base, PrecResExpr::FieldAccess { base, field_name }
                    if matches!(&**base, PrecResExpr::Ref(r) if anumspan_to_str(r) == "self")
                        && self.is_bram_field(state_name, anumspan_to_str(field_name))));

        let check_slice = if single_tail_bram {
            // Still check that the index expression inside the tail return does
            // not itself read a BRAM, and that no earlier statement reads a BRAM.
            if let Some(PrecResInnerStmt::ReturnStmt(Some(PrecResExpr::SubscriptAccess(sub)))) =
                body.last()
                && let Some(bad) = self.find_bram_read_in_expr(state_name, &sub.index)
            {
                return Some(bad);
            }
            &body[..body.len() - 1]
        } else {
            body
        };
        self.find_bram_read_in_stmts(state_name, check_slice)
    }

    fn find_bram_read_in_stmts(
        &self,
        state_name: &str,
        stmts: &[PrecResInnerStmt],
    ) -> Option<String> {
        for s in stmts {
            match s {
                PrecResInnerStmt::VarDecl(d) => {
                    if let Some(e) = &d.assign_val
                        && let Some(f) = self.find_bram_read_in_expr(state_name, e)
                    {
                        return Some(f);
                    }
                }
                PrecResInnerStmt::AssignStmt(a) => {
                    // Writing to `self.mem[idx] = val` is a WRITE port (0-cycle
                    // combinational issue), NOT a read! Only check the index and rvalue.
                    if let PrecResExpr::SubscriptAccess(sub) = &a.lvalue {
                        if let Some(f) = self.find_bram_read_in_expr(state_name, &sub.index) {
                            return Some(f);
                        }
                    } else if let Some(f) = self.find_bram_read_in_expr(state_name, &a.lvalue) {
                        return Some(f);
                    }
                    if let Some(f) = self.find_bram_read_in_expr(state_name, &a.rvalue) {
                        return Some(f);
                    }
                }
                PrecResInnerStmt::CallStmt(c) => {
                    for a in &c.args {
                        if let Some(f) = self.find_bram_read_in_expr(state_name, a) {
                            return Some(f);
                        }
                    }
                }
                PrecResInnerStmt::IfThenElse(i) => {
                    if let Some(f) = self.find_bram_read_in_expr(state_name, &i.condition) {
                        return Some(f);
                    }
                    if let Some(f) = self.find_bram_read_in_expr(state_name, &i.then_case) {
                        return Some(f);
                    }
                    if let Some(e) = &i.else_case
                        && let Some(f) = self.find_bram_read_in_expr(state_name, e)
                    {
                        return Some(f);
                    }
                }
                PrecResInnerStmt::MatchStmt(m) => {
                    for sc in &m.scrutinees {
                        if let Some(f) = self.find_bram_read_in_expr(state_name, sc) {
                            return Some(f);
                        }
                    }
                    for arm in &m.cases {
                        if let Some(f) = self.find_bram_read_in_expr(state_name, &arm.rhs) {
                            return Some(f);
                        }
                    }
                }
                PrecResInnerStmt::ForLoop(fl) => {
                    if let Some(f) = self.find_bram_read_in_expr(state_name, &fl.body) {
                        return Some(f);
                    }
                }
                PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
                    if let Some(f) = self.find_bram_read_in_expr(state_name, e) {
                        return Some(f);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn find_bram_read_in_expr(&self, state_name: &str, expr: &PrecResExpr) -> Option<String> {
        match expr {
            PrecResExpr::SubscriptAccess(sub) => {
                if let PrecResExpr::FieldAccess { base, field_name } = &sub.base
                    && matches!(&**base, PrecResExpr::Ref(r) if anumspan_to_str(r) == "self")
                    && self.is_bram_field(state_name, anumspan_to_str(field_name))
                {
                    return Some(anumspan_to_str(field_name).to_string());
                }
                self.find_bram_read_in_expr(state_name, &sub.base)
                    .or_else(|| self.find_bram_read_in_expr(state_name, &sub.index))
            }
            PrecResExpr::FieldAccess { base, .. }
            | PrecResExpr::Path { base, .. }
            | PrecResExpr::TryCast { arg: base, .. } => self.find_bram_read_in_expr(state_name, base),
            PrecResExpr::Call { base, args } => self
                .find_bram_read_in_expr(state_name, base)
                .or_else(|| {
                    args.iter()
                        .find_map(|a| self.find_bram_read_in_expr(state_name, a))
                }),
            PrecResExpr::Splice(ps) => ps
                .iter()
                .find_map(|p| self.find_bram_read_in_expr(state_name, p)),
            PrecResExpr::Span(sp) => self
                .find_bram_read_in_expr(state_name, &sp.left)
                .or_else(|| self.find_bram_read_in_expr(state_name, &sp.right)),
            PrecResExpr::StmtBlock(b) => self.find_bram_read_in_stmts(state_name, &b.components),
            _ => None,
        }
    }
}

struct LowerCtx {
    state_vars: HashMap<String, StateVarInfo>,
    in_sequence: bool,
    in_comb_fun: bool,
    readonly_self_err_method: Option<String>,
    /// Empty at top level of a `process`/`sequence` (no renaming of caller
    /// variables); non-empty inside an inlined state method (alpha-renames all
    /// method params and locals to `__s{id}_{name}`).
    rename_stack: Vec<HashMap<String, String>>,
}

impl LowerCtx {
    fn set_prefix(&mut self, prefix: String) {
        if let Some(top) = self.rename_stack.first_mut() {
            top.insert("@prefix".to_string(), prefix);
        }
    }

    fn prefix(&self) -> Option<&str> {
        self.rename_stack
            .first()
            .and_then(|m| m.get("@prefix"))
            .map(|s| s.as_str())
    }

    fn push_scope(&mut self) {
        if !self.rename_stack.is_empty() {
            self.rename_stack.push(HashMap::new());
        }
    }

    fn pop_scope(&mut self) {
        if self.rename_stack.len() > 1 {
            self.rename_stack.pop();
        }
    }

    fn bind_name(&mut self, orig: &str) -> String {
        if orig == "_" {
            return "_".to_string();
        }
        let Some(pfx) = self.prefix().map(|s| s.to_string()) else {
            return orig.to_string();
        };
        let mut candidate = format!("{}{}", pfx, orig);
        let mut suffix = 2usize;
        while self
            .rename_stack
            .iter()
            .any(|scope| scope.values().any(|v| v == &candidate))
        {
            candidate = format!("{}{}_{}", pfx, orig, suffix);
            suffix += 1;
        }
        if let Some(scope) = self.rename_stack.last_mut() {
            scope.insert(orig.to_string(), candidate.clone());
        }
        candidate
    }

    fn rename_single_name(&mut self, span: &AlphanumSpan) -> AlphanumSpan {
        if self.rename_stack.is_empty() {
            return span.clone();
        }
        let orig = anumspan_to_str(span);
        if orig == "_" {
            return span.clone();
        }
        AlphanumSpan::new(self.bind_name(orig))
    }

    fn rename_binding(&mut self, binding: &VarBindingKind) -> VarBindingKind {
        if self.rename_stack.is_empty() {
            return binding.clone();
        }
        match binding {
            VarBindingKind::PlainName(n) => VarBindingKind::PlainName(self.rename_single_name(n)),
            VarBindingKind::TuplePattern(ns) => VarBindingKind::TuplePattern(
                ns.iter().map(|n| self.rename_single_name(n)).collect(),
            ),
        }
    }

    fn rename_pattern(&mut self, pat: &BindingPattern) -> BindingPattern {
        if self.rename_stack.is_empty() {
            return pat.clone();
        }
        match pat {
            BindingPattern::Alphanum(n) => BindingPattern::Alphanum(self.rename_single_name(n)),
            BindingPattern::EnumCase { base, subbinding } => BindingPattern::EnumCase {
                base: base.clone(),
                subbinding: subbinding.as_ref().map(|n| self.rename_single_name(n)),
            },
            BindingPattern::AnyOf(ps) => {
                BindingPattern::AnyOf(ps.iter().map(|p| self.rename_pattern(p)).collect())
            }
        }
    }

    fn lookup_ref(&self, span: &AlphanumSpan) -> AlphanumSpan {
        let orig = anumspan_to_str(span);
        for scope in self.rename_stack.iter().rev() {
            if let Some(renamed) = scope.get(orig) {
                return AlphanumSpan::new(renamed.as_str());
            }
        }
        span.clone()
    }
}

fn bool_lit(v: u128) -> PrecResExpr {
    PrecResExpr::Literal(Literal::IntLiteral {
        value: v,
        width: Some(1),
        overflow: false,
    })
}

fn emit_dest_binding(
    dest: InlineDest,
    val_expr: PrecResExpr,
    ret_ty: Option<PrecTypeExpr>,
    out: &mut Vec<PrecResInnerStmt>,
) {
    match dest {
        InlineDest::Void => {}
        InlineDest::VarDecl(mut d) => {
            if d.ty_expr.is_none() {
                d.ty_expr = ret_ty;
            }
            d.assign_val = Some(val_expr);
            out.push(PrecResInnerStmt::VarDecl(d));
        }
        InlineDest::Assign(lvalue) => {
            out.push(PrecResInnerStmt::AssignStmt(AssignStmt {
                lvalue,
                rvalue: val_expr,
                kind: AssignStmtKind::PlainAssign,
            }));
        }
        InlineDest::Temp(name, ty) => {
            out.push(PrecResInnerStmt::VarDecl(VarDeclStmt {
                is_mutable: false,
                is_persistent: false,
                binding: VarBindingKind::PlainName(name),
                ty_expr: Some(ty),
                assign_val: Some(val_expr),
            }));
        }
    }
}

fn find_loop_or_break(stmts: &[PrecResInnerStmt]) -> Option<AlphanumSpan> {
    fn in_expr(e: &PrecResExpr) -> Option<AlphanumSpan> {
        if let PrecResExpr::StmtBlock(b) = e {
            return find_loop_or_break(&b.components);
        }
        None
    }
    for s in stmts {
        match s {
            PrecResInnerStmt::Loop(l) => {
                return crate::ir::expr_anchor(&l.repeat_expr)
                    .or_else(|| Some(AlphanumSpan::new("loop")));
            }
            PrecResInnerStmt::Break => return Some(AlphanumSpan::new("break")),
            PrecResInnerStmt::IfThenElse(i) => {
                if let Some(a) = in_expr(&i.then_case) {
                    return Some(a);
                }
                if let Some(e) = &i.else_case
                    && let Some(a) = in_expr(e)
                {
                    return Some(a);
                }
            }
            PrecResInnerStmt::MatchStmt(m) => {
                for arm in &m.cases {
                    if let Some(a) = in_expr(&arm.rhs) {
                        return Some(a);
                    }
                }
            }
            PrecResInnerStmt::ForLoop(fl) => {
                if let Some(a) = in_expr(&fl.body) {
                    return Some(a);
                }
            }
            _ => {}
        }
    }
    None
}

fn count_returns(stmts: &[PrecResInnerStmt]) -> usize {
    fn in_expr(e: &PrecResExpr) -> usize {
        if let PrecResExpr::StmtBlock(b) = e {
            count_returns(&b.components)
        } else {
            0
        }
    }
    let mut n = 0;
    for s in stmts {
        match s {
            PrecResInnerStmt::ReturnStmt(_) => n += 1,
            PrecResInnerStmt::IfThenElse(i) => {
                n += in_expr(&i.then_case);
                if let Some(e) = &i.else_case {
                    n += in_expr(e);
                }
            }
            PrecResInnerStmt::MatchStmt(m) => {
                for arm in &m.cases {
                    n += in_expr(&arm.rhs);
                }
            }
            PrecResInnerStmt::Loop(l) => n += in_expr(&l.repeat_expr),
            PrecResInnerStmt::ForLoop(fl) => n += in_expr(&fl.body),
            _ => {}
        }
    }
    n
}

fn has_return_inside_loop(stmts: &[PrecResInnerStmt]) -> bool {
    fn in_expr(e: &PrecResExpr, in_loop: bool) -> bool {
        if let PrecResExpr::StmtBlock(b) = e {
            walk(&b.components, in_loop)
        } else {
            false
        }
    }
    fn walk(stmts: &[PrecResInnerStmt], in_loop: bool) -> bool {
        for s in stmts {
            match s {
                PrecResInnerStmt::ReturnStmt(_) if in_loop => return true,
                PrecResInnerStmt::Loop(l) => {
                    if in_expr(&l.repeat_expr, true) {
                        return true;
                    }
                }
                PrecResInnerStmt::IfThenElse(i) => {
                    if in_expr(&i.then_case, in_loop)
                        || i.else_case.as_ref().is_some_and(|e| in_expr(e, in_loop))
                    {
                        return true;
                    }
                }
                PrecResInnerStmt::MatchStmt(m) => {
                    if m.cases.iter().any(|arm| in_expr(&arm.rhs, in_loop)) {
                        return true;
                    }
                }
                PrecResInnerStmt::ForLoop(fl) if in_expr(&fl.body, in_loop) => {
                    return true;
                }
                _ => {}
            }
        }
        false
    }
    walk(stmts, false)
}

/// Transforms a combinational `fun` method body with early returns into
/// `__done`-guarded statements (no `loop`/`break`).
fn lower_fun_returns(
    stmts: &[PrecResInnerStmt],
    ret_var: Option<&str>,
    done_var: &str,
) -> Vec<PrecResInnerStmt> {
    fn not_done(done_var: &str) -> PrecResExpr {
        PrecResExpr::Call {
            base: Box::new(PrecResExpr::Builtin(BuiltinOp::LogNot)),
            args: vec![PrecResExpr::Ref(AlphanumSpan::new(done_var))],
        }
    }
    fn lower_arm(
        expr: &PrecResExpr,
        ret_var: Option<&str>,
        done_var: &str,
    ) -> PrecResExpr {
        match expr {
            PrecResExpr::StmtBlock(b) => PrecResExpr::StmtBlock(StmtBlock {
                components: lower_fun_returns(&b.components, ret_var, done_var),
            }),
            other => other.clone(),
        }
    }

    let mut out: Vec<PrecResInnerStmt> = Vec::new();
    for (idx, stmt) in stmts.iter().enumerate() {
        let mut this_may_return = false;
        match stmt {
            PrecResInnerStmt::ReturnStmt(opt) => {
                if let (Some(rvar), Some(e)) = (ret_var, opt) {
                    out.push(PrecResInnerStmt::AssignStmt(AssignStmt {
                        lvalue: PrecResExpr::Ref(AlphanumSpan::new(rvar)),
                        rvalue: e.clone(),
                        kind: AssignStmtKind::PlainAssign,
                    }));
                }
                out.push(PrecResInnerStmt::AssignStmt(AssignStmt {
                    lvalue: PrecResExpr::Ref(AlphanumSpan::new(done_var)),
                    rvalue: bool_lit(1),
                    kind: AssignStmtKind::PlainAssign,
                }));
                // Subsequent statements in this exact block are dead after unconditional return.
                break;
            }
            PrecResInnerStmt::IfThenElse(i) => {
                this_may_return = count_returns(std::slice::from_ref(stmt)) > 0;
                out.push(PrecResInnerStmt::IfThenElse(ITEStmt {
                    condition: i.condition.clone(),
                    then_case: lower_arm(&i.then_case, ret_var, done_var),
                    else_case: i.else_case.as_ref().map(|e| lower_arm(e, ret_var, done_var)),
                }));
            }
            PrecResInnerStmt::MatchStmt(m) => {
                this_may_return = count_returns(std::slice::from_ref(stmt)) > 0;
                out.push(PrecResInnerStmt::MatchStmt(MatchStmt {
                    scrutinees: m.scrutinees.clone(),
                    cases: m
                        .cases
                        .iter()
                        .map(|arm| MatchArm {
                            binding_patterns: arm.binding_patterns.clone(),
                            rhs: lower_arm(&arm.rhs, ret_var, done_var),
                        })
                        .collect(),
                }));
            }
            PrecResInnerStmt::ForLoop(fl) => {
                let body_returns = count_returns(std::slice::from_ref(stmt)) > 0;
                this_may_return = body_returns;
                let inner = lower_arm(&fl.body, ret_var, done_var);
                let guarded_body = if body_returns {
                    PrecResExpr::StmtBlock(StmtBlock {
                        components: vec![PrecResInnerStmt::IfThenElse(ITEStmt {
                            condition: not_done(done_var),
                            then_case: inner,
                            else_case: None,
                        })],
                    })
                } else {
                    inner
                };
                out.push(PrecResInnerStmt::ForLoop(Box::new(ForLoopStmt {
                    binding: fl.binding.clone(),
                    target: fl.target.clone(),
                    body: guarded_body,
                })));
            }
            other => out.push(other.clone()),
        }

        if this_may_return && idx + 1 < stmts.len() {
            let rest = lower_fun_returns(&stmts[idx + 1..], ret_var, done_var);
            if !rest.is_empty() {
                out.push(PrecResInnerStmt::IfThenElse(ITEStmt {
                    condition: not_done(done_var),
                    then_case: PrecResExpr::StmtBlock(StmtBlock { components: rest }),
                    else_case: None,
                }));
            }
            break;
        }
    }
    out
}

/// Transforms a multi-cycle `proc` method body so `return [expr]` exits an
/// enclosing one-shot `loop` via `break` (with an optional `__returned` flag
/// when returning from inside an inner `loop`).
fn lower_proc_returns(
    stmts: &[PrecResInnerStmt],
    ret_var: Option<&str>,
    flag_var: Option<&str>,
    in_inner_loop: bool,
) -> Vec<PrecResInnerStmt> {
    fn lower_arm(
        expr: &PrecResExpr,
        ret_var: Option<&str>,
        flag_var: Option<&str>,
        in_inner_loop: bool,
    ) -> PrecResExpr {
        match expr {
            PrecResExpr::StmtBlock(b) => PrecResExpr::StmtBlock(StmtBlock {
                components: lower_proc_returns(&b.components, ret_var, flag_var, in_inner_loop),
            }),
            other => other.clone(),
        }
    }

    let mut out = Vec::new();
    for stmt in stmts {
        match stmt {
            PrecResInnerStmt::ReturnStmt(opt) => {
                if let (Some(rvar), Some(e)) = (ret_var, opt) {
                    out.push(PrecResInnerStmt::AssignStmt(AssignStmt {
                        lvalue: PrecResExpr::Ref(AlphanumSpan::new(rvar)),
                        rvalue: e.clone(),
                        kind: AssignStmtKind::PlainAssign,
                    }));
                }
                if in_inner_loop
                    && let Some(fvar) = flag_var
                {
                    out.push(PrecResInnerStmt::AssignStmt(AssignStmt {
                        lvalue: PrecResExpr::Ref(AlphanumSpan::new(fvar)),
                        rvalue: bool_lit(1),
                        kind: AssignStmtKind::PlainAssign,
                    }));
                }
                out.push(PrecResInnerStmt::Break);
            }
            PrecResInnerStmt::IfThenElse(i) => {
                out.push(PrecResInnerStmt::IfThenElse(ITEStmt {
                    condition: i.condition.clone(),
                    then_case: lower_arm(&i.then_case, ret_var, flag_var, in_inner_loop),
                    else_case: i
                        .else_case
                        .as_ref()
                        .map(|e| lower_arm(e, ret_var, flag_var, in_inner_loop)),
                }));
            }
            PrecResInnerStmt::MatchStmt(m) => {
                out.push(PrecResInnerStmt::MatchStmt(MatchStmt {
                    scrutinees: m.scrutinees.clone(),
                    cases: m
                        .cases
                        .iter()
                        .map(|arm| MatchArm {
                            binding_patterns: arm.binding_patterns.clone(),
                            rhs: lower_arm(&arm.rhs, ret_var, flag_var, in_inner_loop),
                        })
                        .collect(),
                }));
            }
            PrecResInnerStmt::Loop(l) => {
                let inner_has_ret = count_returns(std::slice::from_ref(stmt)) > 0;
                out.push(PrecResInnerStmt::Loop(LoopStmt {
                    repeat_expr: lower_arm(&l.repeat_expr, ret_var, flag_var, true),
                }));
                if inner_has_ret
                    && let Some(fvar) = flag_var
                {
                    out.push(PrecResInnerStmt::IfThenElse(ITEStmt {
                        condition: PrecResExpr::Ref(AlphanumSpan::new(fvar)),
                        then_case: PrecResExpr::StmtBlock(StmtBlock {
                            components: vec![PrecResInnerStmt::Break],
                        }),
                        else_case: None,
                    }));
                }
            }
            PrecResInnerStmt::ForLoop(fl) => {
                out.push(PrecResInnerStmt::ForLoop(Box::new(ForLoopStmt {
                    binding: fl.binding.clone(),
                    target: fl.target.clone(),
                    body: lower_arm(&fl.body, ret_var, flag_var, in_inner_loop),
                })));
            }
            other => out.push(other.clone()),
        }
    }
    out
}
