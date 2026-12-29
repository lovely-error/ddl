//! Standalone typechecker producing Typed HIR (`HirProgram` items).
//!
//! Owns lexical scope resolution (`LocalId` allocation, subsuming `ir_scope.rs`),
//! local `const` evaluation, `for`-loop unrolling, strict enum & literal width
//! rules, `match` exhaustiveness checking, and reset/constant-parameter
//! evaluation via `SemaDb` + `const_eval`.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::bitval::{BitVal, ConstVal};
use crate::diag::{Diag, SourceMap, Span};
use crate::hir::{
    FunId, HirCallArg, HirExpr, HirExprKind, HirFun, HirGraph, HirGraphInstance, HirGraphPipe,
    HirLocal, HirLvalue, HirLvalueBase, HirLvalueStep, HirMatchArm, HirMem, HirMemRef, HirPipe,
    HirProcess, HirReg, HirSequence, HirStateCallDest, HirStateFieldKind, HirStateMethod,
    HirStateRef, HirStateRoot, HirStateVar, HirStmt, LocalId, MemId, ParamDir, PipeId, RegId,
    StateId, StateMethodId, StateVarId,
};
use crate::lex::{AlphanumSpan, ArgTypeQualifier, AssignStmtKind, BindingPattern, PipeWord};
use crate::parse::{
    AssignStmt, BuiltinOp, CallStmt, FunctionDecl, GraphDecl, GraphStmt, Literal, MatchStmt,
    PrecResExpr, PrecResInnerStmt, PrecSeqInnerStmt, PrecTypeExpr, ProcessDecl, SequenceDecl,
    VarDeclStmt, anumspan_to_str,
};
use crate::sema::{GenericEnv, ImplTargetKey, MonoType, SemaDb, StateMethodKey};
use crate::sema_kinds::TargetKind;
use crate::ty::{MemKind, Ty, bits_for};
use crate::typeck_expr;

pub(crate) const MAX_FOR_TRIP: u128 = 4096;

#[derive(Debug, Clone)]
pub(crate) enum BodyMode {
    ConstExpr,
    Fun { return_ty: Option<Ty> },
    StateMethod { is_proc: bool, return_ty: Option<Ty> },
    Process,
    Sequence,
}

#[derive(Debug, Clone)]
pub(crate) enum ScopeBinding {
    Local(LocalId),
    Const(ConstVal),
    ConstParam(Ty, BitVal),
    Reg(RegId),
    Mem(MemId),
    StateVar(StateVarId),
    SelfState(StateId, bool),
}

pub(crate) struct TypeckCtx<'a, 'b> {
    pub(crate) db: &'a mut SemaDb<'b>,
    pub(crate) genv: GenericEnv,
    pub(crate) mode: BodyMode,
    pub(crate) locals: Vec<HirLocal>,
    pub(crate) used_rtl_names: HashSet<String>,
    pub(crate) next_rtl_id: usize,
    pub(crate) scopes: Vec<HashMap<String, ScopeBinding>>,
    pub(crate) pipes: Vec<HirPipe>,
    pub(crate) regs: Vec<HirReg>,
    pub(crate) mems: Vec<HirMem>,
    pub(crate) state_vars: Vec<HirStateVar>,
    pub(crate) const_params: Vec<(String, Ty, BitVal)>,
    pub(crate) anchors: Vec<Span>,
    pub(crate) inside_loop: bool,
    /// Names of any locals ever declared in any lexical scope (used to produce
    /// helpful `"not in scope here"` messages when referenced from a sibling scope).
    pub(crate) ever_declared_locals: HashSet<String>,
}

impl<'a, 'b> TypeckCtx<'a, 'b> {
    pub(crate) fn new(db: &'a mut SemaDb<'b>, genv: GenericEnv, mode: BodyMode) -> Self {
        Self {
            db,
            genv,
            mode,
            locals: Vec::new(),
            used_rtl_names: HashSet::new(),
            next_rtl_id: 0,
            scopes: vec![HashMap::new()],
            pipes: Vec::new(),
            regs: Vec::new(),
            mems: Vec::new(),
            state_vars: Vec::new(),
            const_params: Vec::new(),
            anchors: Vec::new(),
            inside_loop: false,
            ever_declared_locals: HashSet::new(),
        }
    }

    pub(crate) fn here(&self) -> Span {
        self.anchors
            .last()
            .copied()
            .unwrap_or(Span::new(0, 0))
    }

    pub(crate) fn push_anchor(&mut self, sp: Span) -> usize {
        self.anchors.push(sp);
        self.anchors.len() - 1
    }

    pub(crate) fn pop_anchor(&mut self, depth: usize) {
        self.anchors.truncate(depth);
    }

    pub(crate) fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub(crate) fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    pub(crate) fn lookup_scope(&self, name: &str) -> Option<&ScopeBinding> {
        for sc in self.scopes.iter().rev() {
            if let Some(b) = sc.get(name) {
                return Some(b);
            }
        }
        None
    }

    pub(crate) fn insert_scope(&mut self, name: String, binding: ScopeBinding) {
        if let Some(sc) = self.scopes.last_mut() {
            sc.insert(name, binding);
        }
    }

    pub(crate) fn alloc_local(
        &mut self,
        name: String,
        ty: Ty,
        is_mutable: bool,
        is_output: bool,
        span: Span,
    ) -> LocalId {
        self.ever_declared_locals.insert(name.clone());
        let rtl_name = if self.used_rtl_names.insert(name.clone()) {
            name.clone()
        } else {
            let n = format!("@local{}_{}", self.next_rtl_id, name);
            self.next_rtl_id += 1;
            n
        };
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(HirLocal {
            id,
            name: name.clone(),
            rtl_name,
            ty,
            is_mutable,
            is_output,
            span,
        });
        id
    }

    pub(crate) fn bind_local(
        &mut self,
        name: String,
        ty: Ty,
        is_mutable: bool,
        is_output: bool,
        span: Span,
    ) -> LocalId {
        let id = self.alloc_local(name.clone(), ty, is_mutable, is_output, span);
        self.insert_scope(name, ScopeBinding::Local(id));
        id
    }

    pub(crate) fn local_consts_snapshot(&self) -> HashMap<String, ConstVal> {
        let mut out = HashMap::new();
        for sc in &self.scopes {
            for (name, b) in sc {
                match b {
                    ScopeBinding::Const(cv) => {
                        out.insert(name.clone(), cv.clone());
                    }
                    ScopeBinding::ConstParam(ty, bits) => {
                        out.insert(name.clone(), ConstVal::typed(ty.clone(), bits.clone()));
                    }
                    _ => {
                        out.remove(name);
                    }
                }
            }
        }
        out
    }

    pub(crate) fn is_const_mode(&self) -> bool {
        matches!(self.mode, BodyMode::ConstExpr)
    }

    pub(crate) fn is_sequence(&self) -> bool {
        matches!(self.mode, BodyMode::Sequence)
    }

    pub(crate) fn decl_kind_label(&self) -> &'static str {
        match self.mode {
            BodyMode::Sequence => "sequence",
            BodyMode::Process => "process",
            BodyMode::Fun { .. } => "fun",
            BodyMode::StateMethod { .. } => "state method",
            BodyMode::ConstExpr => "constant expression",
        }
    }

    pub(crate) fn pipe_index(&self, name: &str) -> Option<PipeId> {
        self.pipes
            .iter()
            .position(|p| p.name == name)
            .map(|i| PipeId(i as u32))
    }

    pub(crate) fn resolve_state_ref(&self, expr: &PrecResExpr) -> Option<HirStateRef> {
        match expr {
            PrecResExpr::Ref(sp) => {
                let name = anumspan_to_str(sp);
                match self.lookup_scope(name)? {
                    ScopeBinding::StateVar(sv) => {
                        let sid = self.state_vars[sv.0 as usize].state_id;
                        Some(HirStateRef {
                            root: HirStateRoot::Var(*sv),
                            sub_path: Vec::new(),
                            state_id: sid,
                            readonly: false,
                        })
                    }
                    ScopeBinding::SelfState(sid, self_mut) => Some(HirStateRef {
                        root: HirStateRoot::SelfParam,
                        sub_path: Vec::new(),
                        state_id: *sid,
                        readonly: !*self_mut,
                    }),
                    _ => None,
                }
            }
            PrecResExpr::FieldAccess { base, field_name } => {
                let mut parent = self.resolve_state_ref(base)?;
                let fname = anumspan_to_str(field_name);
                let sdef = self.db.state_def(parent.state_id);
                let (fix, field) = sdef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == fname)?;
                let HirStateFieldKind::SubState(sub_id) = field.kind else {
                    return None;
                };
                parent.sub_path.push(fix);
                parent.state_id = sub_id;
                Some(parent)
            }
            _ => None,
        }
    }

    pub(crate) fn resolve_mem_ref(&self, expr: &PrecResExpr) -> Option<(HirMemRef, Ty, u32, MemKind, u32)> {
        match expr {
            PrecResExpr::Ref(sp) => {
                let name = anumspan_to_str(sp);
                if let Some(ScopeBinding::Mem(mid)) = self.lookup_scope(name) {
                    let m = &self.mems[mid.0 as usize];
                    return Some((HirMemRef::Direct(*mid), m.elem.clone(), m.len, m.kind, m.addr_width));
                }
                None
            }
            PrecResExpr::FieldAccess { base, field_name } => {
                let recv = self.resolve_state_ref(base)?;
                let fname = anumspan_to_str(field_name);
                let sdef = self.db.state_def(recv.state_id);
                let (fix, field) = sdef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == fname)?;
                if let HirStateFieldKind::Mem { elem, len, kind, addr_width, .. } = &field.kind {
                    return Some((
                        HirMemRef::StateField { receiver: recv, field_ix: fix },
                        elem.clone(),
                        *len,
                        *kind,
                        *addr_width,
                    ));
                }
                None
            }
            _ => None,
        }
    }
}

// ---- Public Entrypoints Called by `SemaDb` -------------------------------

pub fn check_const_expr(
    db: &mut SemaDb,
    expr: &PrecResExpr,
    want: Option<&Ty>,
    genv: &GenericEnv,
    lconsts: &HashMap<String, ConstVal>,
    fallback_span: Span,
) -> Option<HirExpr> {
    let mut ctx = TypeckCtx::new(db, genv.clone(), BodyMode::ConstExpr);
    ctx.push_anchor(fallback_span);
    for (k, v) in lconsts {
        ctx.insert_scope(k.clone(), ScopeBinding::Const(v.clone()));
    }
    typeck_expr::check_expr_expecting(&mut ctx, expr, want)
}

pub fn check_fun(
    db: &mut SemaDb,
    decl: &FunctionDecl,
    self_param: Option<(Ty, bool)>,
    fun_id: FunId,
    mangled_name: String,
    is_root_decl: bool,
    genv: &GenericEnv,
) -> Option<HirFun> {
    let dspan = db.span_of(&decl.name);
    let mut params = Vec::new();
    let mut has_out = false;
    let mut return_ty = None;

    // Resolve signature types first.
    let mut param_specs = Vec::new();
    if let Some((sty, is_mut)) = self_param {
        let dir = if is_mut { ParamDir::InOut } else { ParamDir::In };
        param_specs.push(("self".to_string(), dir, sty, dspan));
    }
    let empty_lc = HashMap::new();
    for entry in &decl.args.entries {
        let pname = anumspan_to_str(&entry.arg_name).to_string();
        let pspan = db.span_of(&entry.arg_name);
        let dir = match entry.qualifier {
            ArgTypeQualifier::In => ParamDir::In,
            ArgTypeQualifier::Out => {
                has_out = true;
                ParamDir::Out
            }
            ArgTypeQualifier::Inout => ParamDir::InOut,
            _ => {
                db.err_span(pspan, "pipe parameters need a `process` or `sequence`, not a `fun`");
                return None;
            }
        };
        let ty = db.resolve_value_ty(&entry.type_expr, genv, &empty_lc, pspan, false)?;
        param_specs.push((pname, dir, ty, pspan));
    }
    if let Some(rt) = &decl.return_type {
        if has_out {
            db.err_span(
                dspan,
                "a `fun` cannot have both a `->` return type and an `out` parameter",
            );
            return None;
        }
        return_ty = Some(db.resolve_value_ty(rt, genv, &empty_lc, dspan, false)?);
    }

    let mut ctx = TypeckCtx::new(db, genv.clone(), BodyMode::Fun { return_ty: return_ty.clone() });
    ctx.push_anchor(dspan);
    for (pname, dir, ty, pspan) in param_specs {
        let is_mut = dir == ParamDir::InOut;
        let is_out = dir.produces_a_value();
        let lid = ctx.bind_local(pname, ty, is_mut, is_out, pspan);
        params.push((lid, dir));
    }

    let mut body = Vec::new();
    check_stmts(&mut ctx, &decl.body, &mut body)?;

    if return_ty.is_some() && !stmts_definitely_return(&body) {
        ctx.db.push_diag(
            Diag::error(
                dspan,
                format!("`{}` does not return a value on every path", mangled_name),
            )
            .with_note("ensure every branch ends with `return <expr>`"),
        );
        return None;
    }

    Some(HirFun {
        id: fun_id,
        name: mangled_name,
        params,
        return_ty,
        locals: ctx.locals,
        body,
        is_root_decl,
        span: dspan,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn check_state_method(
    db: &mut SemaDb,
    state_id: StateId,
    is_proc: bool,
    self_mut: bool,
    decl: &FunctionDecl,
    method_id: StateMethodId,
    mangled_name: String,
    genv: &GenericEnv,
) -> Option<HirStateMethod> {
    let dspan = db.span_of(&decl.name);
    let empty_lc = HashMap::new();
    let mut param_specs = Vec::new();
    for entry in &decl.args.entries {
        let pname = anumspan_to_str(&entry.arg_name).to_string();
        let pspan = db.span_of(&entry.arg_name);
        let dir = match entry.qualifier {
            ArgTypeQualifier::In => ParamDir::In,
            ArgTypeQualifier::Out => ParamDir::Out,
            ArgTypeQualifier::Inout => ParamDir::InOut,
            _ => {
                db.err_span(pspan, "pipe parameters are not allowed on `state` methods");
                return None;
            }
        };
        let ty = db.resolve_value_ty(&entry.type_expr, genv, &empty_lc, pspan, false)?;
        param_specs.push((pname, dir, ty, pspan));
    }
    let return_ty = match &decl.return_type {
        Some(rt) => Some(db.resolve_value_ty(rt, genv, &empty_lc, dspan, false)?),
        None => None,
    };

    let mut ctx = TypeckCtx::new(
        db,
        genv.clone(),
        BodyMode::StateMethod { is_proc, return_ty: return_ty.clone() },
    );
    ctx.push_anchor(dspan);
    ctx.insert_scope("self".to_string(), ScopeBinding::SelfState(state_id, self_mut));
    let mut params = Vec::new();
    for (pname, dir, ty, pspan) in param_specs {
        let is_mut = dir == ParamDir::InOut;
        let is_out = dir.produces_a_value();
        let lid = ctx.bind_local(pname, ty, is_mut, is_out, pspan);
        params.push((lid, dir));
    }

    let mut body = Vec::new();
    check_stmts(&mut ctx, &decl.body, &mut body)?;

    if return_ty.is_some() && !stmts_definitely_return(&body) {
        ctx.db.push_diag(
            Diag::error(
                dspan,
                format!("`{}` does not return a value on every path", mangled_name),
            )
            .with_note("ensure every branch ends with `return <expr>`"),
        );
        return None;
    }

    Some(HirStateMethod {
        id: method_id,
        state_id,
        name: mangled_name,
        is_proc,
        self_mut,
        params,
        return_ty,
        locals: ctx.locals,
        body,
        span: dspan,
    })
}

pub fn check_process(
    db: &mut SemaDb,
    decl: &ProcessDecl,
    mangled_name: String,
    genv: &GenericEnv,
) -> Option<HirProcess> {
    let dspan = db.span_of(&decl.name);
    let prev_capture = db.begin_const_call_capture();
    let res = check_process_inner(db, decl, mangled_name, genv, dspan);
    let const_calls = db.end_const_call_capture(prev_capture);
    res.map(|mut p| {
        p.const_calls = const_calls;
        p
    })
}

fn check_process_inner(
    db: &mut SemaDb,
    decl: &ProcessDecl,
    mangled_name: String,
    genv: &GenericEnv,
    dspan: Span,
) -> Option<HirProcess> {
    let mut ctx = TypeckCtx::new(db, genv.clone(), BodyMode::Process);
    ctx.push_anchor(dspan);
    ctx.used_rtl_names.insert("clk".to_string());
    ctx.used_rtl_names.insert("rst_n".to_string());

    // 1. Parameters (pipes and constant parameters).
    for entry in &decl.args.entries {
        let name = anumspan_to_str(&entry.arg_name).to_string();
        let pspan = ctx.db.span_of(&entry.arg_name);
        if name == "clk" || name == "rst_n" {
            ctx.db.err_span(
                pspan,
                format!("`{}` is implicit on a process and cannot be declared as a parameter", name),
            );
            return None;
        }
        ctx.used_rtl_names.insert(name.clone());
        match entry.qualifier {
            ArgTypeQualifier::BufferIn | ArgTypeQualifier::BufferOut => {
                let is_input = matches!(entry.qualifier, ArgTypeQualifier::BufferIn);
                let lconsts = ctx.local_consts_snapshot();
                let ty = ctx.db.resolve_value_ty(&entry.type_expr, &ctx.genv, &lconsts, pspan, false)?;
                ctx.pipes.push(HirPipe { name, ty, is_input, span: pspan });
            }
            ArgTypeQualifier::In => {
                let lconsts = ctx.local_consts_snapshot();
                let ty = ctx.db.resolve_value_ty(&entry.type_expr, &ctx.genv, &lconsts, pspan, true)?;
                if ty.is_memory() {
                    ctx.db.push_diag(
                        Diag::error(pspan, format!("`{}` is a memory, which cannot be a parameter", name))
                            .with_note("declare it inside the process with `var`"),
                    );
                    return None;
                }
                let Some(default_e) = &entry.default else {
                    ctx.db.push_diag(
                        Diag::error(pspan, format!("`{}` has no value", name))
                            .with_note("a plain parameter is a compile-time constant and needs `= <value>`; data arrives through a `buffer in` pipe"),
                    );
                    return None;
                };
                let cv = ctx.db.eval_const_expr(default_e, Some(&ty), &ctx.genv, &lconsts, pspan)?;
                let bits = ctx.db.const_val_to_typed_bits(&cv, &ty, pspan)?;
                ctx.const_params.push((name.clone(), ty.clone(), bits.clone()));
                ctx.insert_scope(name, ScopeBinding::ConstParam(ty, bits));
            }
            ArgTypeQualifier::WireIn | ArgTypeQualifier::WireOut => {
                ctx.db.push_diag(
                    Diag::error(pspan, format!("`{}` is a `wire`, which this declaration cannot take", name))
                        .with_note("only an `extern` or a `graph` can have a `wire` port"),
                );
                return None;
            }
            ArgTypeQualifier::Out | ArgTypeQualifier::Inout => {
                ctx.db.push_diag(
                    Diag::error(pspan, format!("a process has no plain outputs; `{}` cannot be `out`/`inout`", name))
                        .with_note("a `process` uses `buffer in`/`buffer out` pipes; `out`/`inout` belongs on a `fun`"),
                );
                return None;
            }
        }
    }

    // 2. Leading `var` declarations: registers, memories, and `state` containers.
    let mut body_start = 0usize;
    while body_start < decl.body.len() {
        let PrecResInnerStmt::VarDecl(vd) = &decl.body[body_start] else {
            break;
        };
        if !vd.is_mutable {
            // Check if it's a `let s: SomeState` mistake.
            if let Some(te) = &vd.ty_expr {
                let lconsts = ctx.local_consts_snapshot();
                if let Some(MonoType::State(six, _)) = ctx.db.resolve_mono_type(te, &ctx.genv, &lconsts) {
                    let sname = anumspan_to_str(&ctx.db.prog.states[six].name);
                    ctx.db.err_at(
                        &vd.head_name(),
                        format!(
                            "`state` container `{}` (type `{}`) must be declared `var`, not `let`",
                            anumspan_to_str(&vd.head_name()),
                            sname
                        ),
                    );
                    return None;
                }
            }
            break;
        }
        let vname = anumspan_to_str(&vd.head_name()).to_string();
        let vspan = ctx.db.span_of(&vd.head_name());
        let Some(ty_expr) = &vd.ty_expr else {
            ctx.db.err_span(vspan, "a register needs a declared type");
            return None;
        };
        let lconsts = ctx.local_consts_snapshot();
        let mt = ctx.db.resolve_mono_type(ty_expr, &ctx.genv, &lconsts)?;
        ctx.used_rtl_names.insert(vname.clone());

        match mt {
            MonoType::State(six, sargs) => {
                if vd.names().len() != 1 {
                    ctx.db.err_span(vspan, "a `state` container must bind a single variable name");
                    return None;
                }
                if vd.assign_val.is_some() {
                    ctx.db.err_span(
                        vspan,
                        format!(
                            "`state` container `{}` is initialized by its field reset expressions and takes no `=` initializer",
                            vname
                        ),
                    );
                    return None;
                }
                let sid = ctx.db.query_state_def(six, &sargs, vspan)?;
                let sv_id = StateVarId(ctx.state_vars.len() as u32);
                ctx.state_vars.push(HirStateVar { name: vname.clone(), state_id: sid, span: vspan });
                ctx.insert_scope(vname, ScopeBinding::StateVar(sv_id));
            }
            MonoType::Mem(elem_mt, len, kind) => {
                let elem = ctx.db.mono_to_value_ty(&elem_mt, vspan, false)?;
                if kind == MemKind::BankedRam {
                    ctx.db.push_diag(
                        Diag::error(vspan, "`#[impl(bkram)]` is not supported yet")
                            .with_note("banking needs a conflict model; `lutram` and `bram` are available"),
                    );
                    return None;
                }
                let reset = match &vd.assign_val {
                    None => None,
                    Some(e) => {
                        let cv = eval_reset_expr(&mut ctx, e, &elem, vspan, true)?;
                        Some(cv)
                    }
                };
                if kind == MemKind::BlockRam && reset.is_some() {
                    ctx.db.push_diag(
                        Diag::error(vspan, format!("`{}` is a block RAM, which cannot be reset", vname))
                            .with_note("leave the initialiser off; a block RAM powers up from the bitstream, and resetting one costs a flip-flop per bit"),
                    );
                    return None;
                }
                let addr_width = bits_for((len - 1) as u128);
                let mid = MemId(ctx.mems.len() as u32);
                ctx.mems.push(HirMem {
                    name: vname.clone(),
                    elem,
                    len,
                    kind,
                    addr_width,
                    reset,
                    span: vspan,
                });
                ctx.insert_scope(vname, ScopeBinding::Mem(mid));
            }
            other => {
                let ty = ctx.db.mono_to_value_ty(&other, vspan, false)?;
                let Some(init_e) = &vd.assign_val else {
                    ctx.db.err_span(vspan, "a register needs a reset value");
                    return None;
                };
                let reset = eval_reset_expr(&mut ctx, init_e, &ty, vspan, false)?;
                let rid = RegId(ctx.regs.len() as u32);
                ctx.regs.push(HirReg {
                    name: vname.clone(),
                    ty,
                    reset,
                    is_persistent: false,
                    span: vspan,
                });
                ctx.insert_scope(vname, ScopeBinding::Reg(rid));
            }
        }
        body_start += 1;
    }

    if ctx.pipes.is_empty() {
        ctx.db.push_diag(
            Diag::error(dspan, "a process needs at least one pipe or `port`")
                .with_note("a process with no channels and no ports computes nothing anything else can see; a plain parameter is folded at compile time and is not one"),
        );
        return None;
    }

    // 3. Unwrap top-level `loop { ... }` if present.
    let rest = &decl.body[body_start..];
    let (repeats, raw_body) = match rest {
        [PrecResInnerStmt::Loop(l)] => match &l.repeat_expr {
            PrecResExpr::StmtBlock(b) => (true, b.components.as_slice()),
            _ => {
                ctx.db.err_span(dspan, "a `loop` in a process needs an indented body");
                return None;
            }
        },
        _ => (false, rest),
    };

    let mut body = Vec::new();
    ctx.inside_loop = repeats;
    check_stmts(&mut ctx, raw_body, &mut body)?;

    Some(HirProcess {
        name: mangled_name,
        params: ctx.const_params,
        pipes: ctx.pipes,
        regs: ctx.regs,
        mems: ctx.mems,
        state_vars: ctx.state_vars,
        locals: ctx.locals,
        body,
        repeats,
        const_calls: BTreeSet::new(),
        span: dspan,
    })
}

pub fn check_sequence(
    db: &mut SemaDb,
    decl: &SequenceDecl,
    mangled_name: String,
    genv: &GenericEnv,
) -> Option<HirSequence> {
    let dspan = db.span_of(&decl.name);
    let prev_capture = db.begin_const_call_capture();
    let res = check_sequence_inner(db, decl, mangled_name, genv, dspan);
    let const_calls = db.end_const_call_capture(prev_capture);
    res.map(|mut s| {
        s.const_calls = const_calls;
        s
    })
}

fn check_sequence_inner(
    db: &mut SemaDb,
    decl: &SequenceDecl,
    mangled_name: String,
    genv: &GenericEnv,
    dspan: Span,
) -> Option<HirSequence> {
    let mut ctx = TypeckCtx::new(db, genv.clone(), BodyMode::Sequence);
    ctx.push_anchor(dspan);
    ctx.used_rtl_names.insert("clk".to_string());
    ctx.used_rtl_names.insert("rst_n".to_string());

    // 1. Parameters (pipes and constant parameters).
    for entry in &decl.args.entries {
        let name = anumspan_to_str(&entry.arg_name).to_string();
        let pspan = ctx.db.span_of(&entry.arg_name);
        if name == "clk" || name == "rst_n" {
            ctx.db.err_span(
                pspan,
                format!("`{}` is implicit on a sequence and cannot be declared as a parameter", name),
            );
            return None;
        }
        ctx.used_rtl_names.insert(name.clone());
        match entry.qualifier {
            ArgTypeQualifier::BufferIn | ArgTypeQualifier::BufferOut => {
                let is_input = matches!(entry.qualifier, ArgTypeQualifier::BufferIn);
                let lconsts = ctx.local_consts_snapshot();
                let ty = ctx.db.resolve_value_ty(&entry.type_expr, &ctx.genv, &lconsts, pspan, false)?;
                ctx.pipes.push(HirPipe { name, ty, is_input, span: pspan });
            }
            ArgTypeQualifier::In => {
                let lconsts = ctx.local_consts_snapshot();
                let ty = ctx.db.resolve_value_ty(&entry.type_expr, &ctx.genv, &lconsts, pspan, true)?;
                if ty.is_memory() {
                    ctx.db.push_diag(
                        Diag::error(pspan, format!("`{}` is a memory, which cannot be a parameter", name))
                            .with_note("declare it inside the sequence with `var`"),
                    );
                    return None;
                }
                let Some(default_e) = &entry.default else {
                    ctx.db.push_diag(
                        Diag::error(pspan, format!("`{}` has no value", name))
                            .with_note("a plain parameter is a compile-time constant and needs `= <value>`; data arrives through a `buffer in` pipe"),
                    );
                    return None;
                };
                let cv = ctx.db.eval_const_expr(default_e, Some(&ty), &ctx.genv, &lconsts, pspan)?;
                let bits = ctx.db.const_val_to_typed_bits(&cv, &ty, pspan)?;
                ctx.const_params.push((name.clone(), ty.clone(), bits.clone()));
                ctx.insert_scope(name, ScopeBinding::ConstParam(ty, bits));
            }
            ArgTypeQualifier::WireIn | ArgTypeQualifier::WireOut => {
                ctx.db.push_diag(
                    Diag::error(pspan, format!("`{}` is a `wire`, which this declaration cannot take", name))
                        .with_note("only an `extern` or a `graph` can have a `wire` port"),
                );
                return None;
            }
            _ => {
                ctx.db.err_span(pspan, format!("`{}` must be a `buffer in`, `buffer out`, or constant parameter", name));
                return None;
            }
        }
    }

    // 2. Split into raw stages on `|||`.
    let mut raw_stages: Vec<Vec<&PrecResInnerStmt>> = vec![Vec::new()];
    for item in &decl.body {
        match item {
            PrecSeqInnerStmt::SegmentSeparator => raw_stages.push(Vec::new()),
            PrecSeqInnerStmt::Stmt(st) => raw_stages.last_mut().unwrap().push(st),
        }
    }

    // 3. Consume leading `state` vars and `lutram`/`bram` memories from stage 0.
    let mut taken = 0usize;
    while taken < raw_stages[0].len() {
        let PrecResInnerStmt::VarDecl(vd) = raw_stages[0][taken] else {
            break;
        };
        if !vd.is_mutable {
            if let Some(te) = &vd.ty_expr {
                let lconsts = ctx.local_consts_snapshot();
                if let Some(MonoType::State(six, _)) = ctx.db.resolve_mono_type(te, &ctx.genv, &lconsts) {
                    let sname = anumspan_to_str(&ctx.db.prog.states[six].name);
                    ctx.db.err_at(
                        &vd.head_name(),
                        format!(
                            "`state` container `{}` (type `{}`) must be declared `var`, not `let`",
                            anumspan_to_str(&vd.head_name()),
                            sname
                        ),
                    );
                    return None;
                }
            }
            break;
        }
        let Some(ty_expr) = &vd.ty_expr else {
            break;
        };
        let vname = anumspan_to_str(&vd.head_name()).to_string();
        let vspan = ctx.db.span_of(&vd.head_name());
        let lconsts = ctx.local_consts_snapshot();
        let mt = ctx.db.resolve_mono_type(ty_expr, &ctx.genv, &lconsts)?;
        match mt {
            MonoType::State(six, sargs) => {
                if vd.names().len() != 1 {
                    ctx.db.err_span(vspan, "a `state` container must bind a single variable name");
                    return None;
                }
                if vd.assign_val.is_some() {
                    ctx.db.err_span(
                        vspan,
                        format!(
                            "`state` container `{}` is initialized by its field reset expressions and takes no `=` initializer",
                            vname
                        ),
                    );
                    return None;
                }
                let sid = ctx.db.query_state_def(six, &sargs, vspan)?;
                ctx.used_rtl_names.insert(vname.clone());
                let sv_id = StateVarId(ctx.state_vars.len() as u32);
                ctx.state_vars.push(HirStateVar { name: vname.clone(), state_id: sid, span: vspan });
                ctx.insert_scope(vname, ScopeBinding::StateVar(sv_id));
                taken += 1;
            }
            MonoType::Mem(elem_mt, len, kind) => {
                let elem = ctx.db.mono_to_value_ty(&elem_mt, vspan, false)?;
                if kind == MemKind::BankedRam {
                    ctx.db.push_diag(
                        Diag::error(vspan, "`#[impl(bkram)]` is not supported yet")
                            .with_note("banking needs a conflict model; `lutram` and `bram` are available"),
                    );
                    return None;
                }
                let reset = match &vd.assign_val {
                    None => None,
                    Some(e) => Some(eval_reset_expr(&mut ctx, e, &elem, vspan, true)?),
                };
                if kind == MemKind::BlockRam && reset.is_some() {
                    ctx.db.push_diag(
                        Diag::error(vspan, format!("`{}` is a block RAM, which cannot be reset", vname))
                            .with_note("leave the initialiser off; a block RAM powers up from the bitstream, and resetting one costs a flip-flop per bit"),
                    );
                    return None;
                }
                let addr_width = bits_for((len - 1) as u128);
                ctx.used_rtl_names.insert(vname.clone());
                let mid = MemId(ctx.mems.len() as u32);
                ctx.mems.push(HirMem {
                    name: vname.clone(),
                    elem,
                    len,
                    kind,
                    addr_width,
                    reset,
                    span: vspan,
                });
                ctx.insert_scope(vname, ScopeBinding::Mem(mid));
                taken += 1;
            }
            _ => break,
        }
    }
    raw_stages[0].drain(0..taken);

    // 4. Typecheck each stage sequentially (bindings flow across `|||`).
    let mut stages = Vec::with_capacity(raw_stages.len());
    for stage in raw_stages {
        let mut out = Vec::new();
        for stmt in stage {
            check_stmt(&mut ctx, stmt, &mut out)?;
        }
        stages.push(out);
    }

    Some(HirSequence {
        name: mangled_name,
        params: ctx.const_params,
        pipes: ctx.pipes,
        regs: ctx.regs,
        mems: ctx.mems,
        state_vars: ctx.state_vars,
        locals: ctx.locals,
        stages,
        const_calls: BTreeSet::new(),
        span: dspan,
    })
}

pub fn check_graph(
    db: &mut SemaDb,
    decl: &GraphDecl,
    mangled_name: String,
    genv: &GenericEnv,
) -> Option<HirGraph> {
    let dspan = db.span_of(&decl.name);
    let ports = db.compute_graph_ports(&decl.args, genv, "graph")?;
    let lconsts = HashMap::new();
    let mut pipes = Vec::new();
    let mut instances = Vec::new();

    for gs in &decl.body {
        match gs {
            GraphStmt::Pipe(gp) => {
                let pspan = db.span_of(&gp.name);
                if gp.pipe_word == PipeWord::Missing {
                    db.push_diag(
                        Diag::error(
                            pspan,
                            format!(
                                "pipe `{}` does not say what kind of pipe it is",
                                anumspan_to_str(&gp.name)
                            ),
                        )
                        .with_note("write `let <name>: buffer <T>`"),
                    );
                    return None;
                }
                let ty = db.resolve_value_ty(&gp.ty, genv, &lconsts, pspan, false)?;
                pipes.push(HirGraphPipe {
                    name: anumspan_to_str(&gp.name).to_string(),
                    ty,
                    span: pspan,
                });
            }
            GraphStmt::Instance(gi) => {
                let ispan = db.span_of(&gi.module);
                let raw_mod = anumspan_to_str(&gi.module).to_string();
                let resolved_mod =
                    db.resolve_graph_instance(&raw_mod, &gi.generic_args, genv, &lconsts, ispan)?;
                let args: Vec<(String, Span)> = gi
                    .args
                    .iter()
                    .map(|a| (anumspan_to_str(a).to_string(), db.span_of(a)))
                    .collect();
                instances.push(HirGraphInstance {
                    module: resolved_mod,
                    args,
                    span: ispan,
                });
            }
        }
    }

    Some(HirGraph { name: mangled_name, ports, pipes, instances, span: dspan })
}

// ---- Reset Expression Evaluation Helper ----------------------------------

fn eval_reset_expr(
    ctx: &mut TypeckCtx,
    expr: &PrecResExpr,
    want_ty: &Ty,
    at: Span,
    is_mem: bool,
) -> Option<BitVal> {
    let lconsts = ctx.local_consts_snapshot();
    // Pre-check if expression directly references a runtime signal (`clk`, `rst_n`,
    // an earlier register, or a pipe) to emit the crisp expected message.
    if mentions_runtime_in_reset(ctx, expr) {
        if is_mem {
            ctx.db.push_diag(
                Diag::error(at, "a memory resets every element to the same constant")
                    .with_note("write a constant reset value (such as `@zeroed()` or an enum variant), or leave the initialiser off for a memory that powers up undefined"),
            );
        } else {
            ctx.db.err_span(at, "a register's reset value must be a constant");
        }
        return None;
    }
    let cv = ctx.db.eval_const_expr(expr, Some(want_ty), &ctx.genv, &lconsts, at)?;
    ctx.db.const_val_to_typed_bits(&cv, want_ty, at)
}

fn mentions_runtime_in_reset(ctx: &TypeckCtx, expr: &PrecResExpr) -> bool {
    match expr {
        PrecResExpr::Ref(sp) => {
            let n = anumspan_to_str(sp);
            n == "clk"
                || n == "rst_n"
                || matches!(
                    ctx.lookup_scope(n),
                    Some(ScopeBinding::Reg(_) | ScopeBinding::Mem(_) | ScopeBinding::StateVar(_))
                )
        }
        PrecResExpr::Call { base, args } => {
            if matches!(
                &**base,
                PrecResExpr::Builtin(
                    BuiltinOp::TrySend
                        | BuiltinOp::TryRecieve
                        | BuiltinOp::Peek
                        | BuiltinOp::Drop
                )
            ) {
                return true;
            }
            mentions_runtime_in_reset(ctx, base)
                || args.iter().any(|a| mentions_runtime_in_reset(ctx, a))
        }
        PrecResExpr::FieldAccess { base, .. }
        | PrecResExpr::Path { base, .. }
        | PrecResExpr::Turbofish { base, .. } => mentions_runtime_in_reset(ctx, base),
        PrecResExpr::SubscriptAccess(s) => {
            mentions_runtime_in_reset(ctx, &s.base) || mentions_runtime_in_reset(ctx, &s.index)
        }
        PrecResExpr::Splice(ps) => ps.iter().any(|p| mentions_runtime_in_reset(ctx, p)),
        PrecResExpr::Span(sp) => {
            mentions_runtime_in_reset(ctx, &sp.left) || mentions_runtime_in_reset(ctx, &sp.right)
        }
        PrecResExpr::TryCast { arg, .. } => mentions_runtime_in_reset(ctx, arg),
        _ => false,
    }
}

// ---- Statement Typechecking ----------------------------------------------

pub(crate) fn check_stmts(
    ctx: &mut TypeckCtx,
    stmts: &[PrecResInnerStmt],
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let mut all_ok = true;
    for stmt in stmts {
        if check_stmt(ctx, stmt, out).is_none() {
            all_ok = false;
        }
    }
    if all_ok { Some(()) } else { None }
}

pub(crate) fn check_branch(
    ctx: &mut TypeckCtx,
    arm: &PrecResExpr,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    ctx.push_scope();
    let res = match arm {
        PrecResExpr::StmtBlock(b) => check_stmts(ctx, &b.components, out),
        other => {
            ctx.db.err_span(
                ctx.here(),
                format!("expected assignments in this branch, found {:?}", other),
            );
            None
        }
    };
    ctx.pop_scope();
    res
}

fn check_stmt(
    ctx: &mut TypeckCtx,
    stmt: &PrecResInnerStmt,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let sp = stmt_span(ctx.db.map, stmt).unwrap_or_else(|| ctx.here());
    let anchor = ctx.push_anchor(sp);
    let res = check_stmt_inner(ctx, stmt, sp, out);
    ctx.pop_anchor(anchor);
    res
}

fn check_stmt_inner(
    ctx: &mut TypeckCtx,
    stmt: &PrecResInnerStmt,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    match stmt {
        PrecResInnerStmt::VarDecl(decl) => check_var_decl(ctx, decl, span, out),

        PrecResInnerStmt::ConstDecl(c) => {
            let cname = anumspan_to_str(&c.name).to_string();
            let cspan = ctx.db.span_of(&c.name);
            let lconsts = ctx.local_consts_snapshot();
            let cv = ctx.db.eval_const_expr(&c.value, None, &ctx.genv, &lconsts, cspan)?;
            ctx.insert_scope(cname, ScopeBinding::Const(cv));
            Some(())
        }

        PrecResInnerStmt::AssignStmt(assign) => check_assign_stmt(ctx, assign, span, out),

        PrecResInnerStmt::CallStmt(call) => check_call_stmt(ctx, call, span, out),

        PrecResInnerStmt::IfThenElse(ite) => {
            if expr_contains_blocking_op(&ite.condition) {
                ctx.db.push_diag(
                    Diag::error(
                        expr_span(ctx.db.map, &ite.condition),
                        "an `if` condition cannot contain a blocking `@rcv` or `@send`",
                    )
                    .with_note("bind it first -- `let v = @rcv(p)` on its own line -- then test the name here"),
                );
                return None;
            }
            let cond = typeck_expr::check_expr(ctx, &ite.condition)?;
            if cond.ty != Ty::BOOL {
                ctx.db.push_diag(
                    Diag::error(
                        cond.span,
                        format!("an `if` condition is `u1`, found `{}`", cond.ty.display()),
                    )
                    .with_note("compare it against something, or slice a single bit out"),
                );
                return None;
            }
            let mut then_body = Vec::new();
            let then_ok = check_branch(ctx, &ite.then_case, &mut then_body).is_some();
            let mut else_body = Vec::new();
            let else_ok = if let Some(el) = &ite.else_case {
                check_branch(ctx, el, &mut else_body).is_some()
            } else {
                true
            };
            if !then_ok || !else_ok {
                return None;
            }
            out.push(HirStmt::If { cond, then_body, else_body, span });
            Some(())
        }

        PrecResInnerStmt::MatchStmt(m) => check_match_stmt(ctx, m, span, out),

        PrecResInnerStmt::ForLoop(fl) => check_for_loop(ctx, fl, span, out),

        PrecResInnerStmt::Loop(l) => {
            match ctx.mode {
                BodyMode::Process
                | BodyMode::StateMethod { is_proc: true, .. } => {}
                BodyMode::Fun { .. }
                | BodyMode::StateMethod { is_proc: false, .. }
                | BodyMode::Sequence => {
                    ctx.db.push_diag(
                        Diag::error(
                            span,
                            "a `loop` needs a `process` that blocks, so its repetition has a cycle to spend",
                        )
                        .with_note("a `fun` and a `sequence` settle once; put a `loop` in a `process`"),
                    );
                    return None;
                }
                BodyMode::ConstExpr => {
                    ctx.db.err_span(span, "`loop` is not allowed in a constant expression");
                    return None;
                }
            }
            let body_stmts = match &l.repeat_expr {
                PrecResExpr::StmtBlock(b) => &b.components,
                _ => {
                    ctx.db.err_span(span, "a `loop` needs an indented body");
                    return None;
                }
            };
            let prev_in_loop = ctx.inside_loop;
            ctx.inside_loop = true;
            ctx.push_scope();
            let mut body = Vec::new();
            let res = check_stmts(ctx, body_stmts, &mut body);
            ctx.pop_scope();
            ctx.inside_loop = prev_in_loop;
            res?;
            out.push(HirStmt::Loop { body, span });
            Some(())
        }

        PrecResInnerStmt::Break => {
            match ctx.mode {
                BodyMode::Process | BodyMode::StateMethod { is_proc: true, .. } => {
                    out.push(HirStmt::Break { span });
                    Some(())
                }
                _ => {
                    ctx.db.push_diag(
                        Diag::error(span, "there is nothing here to `break` out of")
                            .with_note("`break` stops a `loop` inside a `process` or `state` `proc`"),
                    );
                    None
                }
            }
        }

        PrecResInnerStmt::ReturnStmt(expr) => {
            let ret_ty = match &ctx.mode {
                BodyMode::Fun { return_ty } | BodyMode::StateMethod { return_ty, .. } => {
                    return_ty.clone()
                }
                _ => {
                    if expr.is_some() {
                        ctx.db.err_span(
                            span,
                            "`return <expr>` is only valid inside a `fun` with a `->` return type",
                        );
                        return None;
                    }
                    return Some(());
                }
            };
            match (ret_ty, expr) {
                (Some(want_ty), Some(e)) => {
                    if let PrecResExpr::Call { base, args } = e {
                        if let Some((recv, mspan, m_gargs)) = split_method_call(ctx, base)
                            && let Some(sref) = ctx.resolve_state_ref(recv)
                        {
                            let tmp_name = format!("@ret_call_{}", ctx.locals.len());
                            check_state_call_stmt(
                                ctx,
                                sref,
                                mspan,
                                m_gargs,
                                args,
                                StateCallBindTarget::VarDecl {
                                    name: tmp_name.clone(),
                                    declared_ty: Some(want_ty.clone()),
                                    is_mutable: false,
                                    span,
                                },
                                span,
                                out,
                            )?;
                            let Some(ScopeBinding::Local(tmp_lid)) =
                                ctx.lookup_scope(&tmp_name).cloned()
                            else {
                                unreachable!("just bound synthetic return local");
                            };
                            out.push(HirStmt::Return {
                                value: Some(HirExpr::new(
                                    want_ty,
                                    span,
                                    HirExprKind::Local(tmp_lid),
                                )),
                                span,
                            });
                            return Some(());
                        }
                        let tmp_name = format!("@ret_call_{}", ctx.locals.len());
                        if try_check_single_inout_call_decl(
                            ctx,
                            &tmp_name,
                            Some(&want_ty),
                            false,
                            span,
                            base,
                            args,
                            span,
                            out,
                        )?
                        .is_some()
                        {
                            let Some(ScopeBinding::Local(tmp_lid)) =
                                ctx.lookup_scope(&tmp_name).cloned()
                            else {
                                unreachable!("just bound synthetic return local");
                            };
                            out.push(HirStmt::Return {
                                value: Some(HirExpr::new(
                                    want_ty,
                                    span,
                                    HirExprKind::Local(tmp_lid),
                                )),
                                span,
                            });
                            return Some(());
                        }
                    }
                    let val = typeck_expr::check_expr_expecting(ctx, e, Some(&want_ty))?;
                    let val = typeck_expr::expect_ty(ctx, val, &want_ty, span, "`return` value")?;
                    out.push(HirStmt::Return { value: Some(val), span });
                    Some(())
                }
                (Some(want_ty), None) => {
                    ctx.db.err_span(
                        span,
                        format!("expected a `{}` value after `return`", want_ty.display()),
                    );
                    None
                }
                (None, Some(_)) => {
                    ctx.db.push_diag(
                        Diag::error(span, "this function has no `->` return type, so `return` cannot take a value")
                            .with_note("add `-> <Type>` to the signature, or assign an `out` parameter"),
                    );
                    None
                }
                (None, None) => {
                    out.push(HirStmt::Return { value: None, span });
                    Some(())
                }
            }
        }

        PrecResInnerStmt::TailVal(_) => {
            ctx.db.err_span(span, "this statement has no effect in combinational logic");
            None
        }
    }
}

fn check_var_decl(
    ctx: &mut TypeckCtx,
    decl: &VarDeclStmt,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    // Reject late `state` container declarations inside nested blocks/bodies.
    if let Some(te) = &decl.ty_expr {
        let lconsts = ctx.local_consts_snapshot();
        if let Some(MonoType::State(six, _)) = ctx.db.resolve_mono_type(te, &ctx.genv, &lconsts) {
            let sname = anumspan_to_str(&ctx.db.prog.states[six].name);
            ctx.db.push_diag(
                Diag::error(
                    span,
                    format!(
                        "`{}` has `state` type `{}`, which cannot be declared here",
                        anumspan_to_str(&decl.head_name()),
                        sname
                    ),
                )
                .with_note("declare `state` variables with `var` at the top of a `process` or `sequence`"),
            );
            return None;
        }
    }

    // 1. `@try_cast(EnumType, raw)` tuple binding.
    if let Some(PrecResExpr::TryCast { ty, arg }) = &decl.assign_val {
        return check_try_cast_decl(ctx, decl, ty, arg, span, out);
    }

    // 2. `@first_one` / `@last_one` tuple binding.
    if let Some(PrecResExpr::Call { base, args }) = &decl.assign_val
        && let PrecResExpr::Builtin(b @ (BuiltinOp::FirstOne | BuiltinOp::LastOne)) = &**base
    {
        return check_priority_enc_decl(ctx, decl, *b == BuiltinOp::LastOne, args, span, out);
    }

    // 3. `@try_rcv(p)` / `@peek(p)` tuple binding.
    if let Some(PrecResExpr::Call { base, args }) = &decl.assign_val
        && let PrecResExpr::Builtin(b @ (BuiltinOp::TryRecieve | BuiltinOp::Peek)) = &**base
    {
        return check_try_rcv_or_peek_decl(ctx, decl, *b == BuiltinOp::TryRecieve, args, span, out);
    }

    // 4. Blocking `@rcv(p)` single binding.
    if let Some(PrecResExpr::Call { base, args }) = &decl.assign_val
        && matches!(&**base, PrecResExpr::Builtin(BuiltinOp::BlockingRecieve))
    {
        return check_blocking_recv_decl(ctx, decl, args, span, out);
    }

    // 5. Tuple binding from multi-`out` `fun` call (or bad tuple binding).
    if decl.names().len() > 1 {
        let Some(init) = &decl.assign_val else {
            ctx.db.err_at(&decl.head_name(), "a tuple binding needs an initialiser");
            return None;
        };
        if let PrecResExpr::Call { base, args } = init {
            return check_multi_out_call_decl(ctx, decl, base, args, span, out);
        }
        ctx.db.err_at(
            &decl.head_name(),
            "only `@try_rcv(p)` and `@peek(p)` produce a pair (along with `@first_one`, `@last_one`, `@try_cast`, and multi-output functions)",
        );
        return None;
    }

    // Single-name `let` / `var` binding.
    let vname = anumspan_to_str(&decl.head_name()).to_string();
    let vspan = ctx.db.span_of(&decl.head_name());
    let lconsts = ctx.local_consts_snapshot();
    let declared_ty = match &decl.ty_expr {
        Some(te) => Some(ctx.db.resolve_value_ty(te, &ctx.genv, &lconsts, vspan, false)?),
        None => None,
    };

    let Some(init_e) = &decl.assign_val else {
        ctx.db.err_span(vspan, format!("`{}` needs an initialiser", vname));
        return None;
    };

    // Check `state` method call on RHS (`let x = s.method(...)` — allows `proc` & `inout self`!).
    if let PrecResExpr::Call { base, args } = init_e
        && let Some((recv, mspan, m_gargs)) = split_method_call(ctx, base)
        && let Some(sref) = ctx.resolve_state_ref(recv)
    {
        return check_state_call_stmt(
            ctx,
            sref,
            mspan,
            m_gargs,
            args,
            StateCallBindTarget::VarDecl {
                name: vname,
                declared_ty,
                is_mutable: decl.is_mutable,
                span: vspan,
            },
            span,
            out,
        );
    }

    // Check `fun` / value-method call with `inout` arguments on RHS (`let x = f(a, mut_b)`).
    if let PrecResExpr::Call { base, args } = init_e
        && try_check_single_inout_call_decl(
            ctx,
            &vname,
            declared_ty.as_ref(),
            decl.is_mutable,
            vspan,
            base,
            args,
            span,
            out,
        )?
        .is_some()
    {
        return Some(());
    }

    // Ordinary expression initializer.
    let mut val = typeck_expr::check_expr_expecting(ctx, init_e, declared_ty.as_ref())?;
    if let Some(want) = &declared_ty {
        val = typeck_expr::expect_ty(ctx, val, want, vspan, &format!("`{}`", vname))?;
    }
    let ty = val.ty.clone();
    if vname == "_" {
        // Still evaluate side-effecting expressions (`@try_send` / `@drop`).
        if matches!(val.kind, HirExprKind::TrySend { .. } | HirExprKind::DropPipe { .. }) {
            out.push(HirStmt::EffectExpr { expr: val, span });
        }
    } else {
        let lid = ctx.bind_local(vname, ty, decl.is_mutable, false, vspan);
        out.push(HirStmt::Bind { local: lid, init: val, span });
    }
    Some(())
}

fn check_try_cast_decl(
    ctx: &mut TypeckCtx,
    decl: &VarDeclStmt,
    ty_expr: &PrecTypeExpr,
    arg_expr: &PrecResExpr,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let hspan = ctx.db.span_of(&decl.head_name());
    if decl.names().len() != 2 {
        ctx.db.push_diag(
            Diag::error(
                hspan,
                format!(
                    "`@try_cast` produces 2 values `(value, valid)` but {} name(s) were bound",
                    decl.names().len()
                ),
            )
            .with_note("write `let (val, valid) = @try_cast(EnumType, raw)`"),
        );
        return None;
    }
    if decl.ty_expr.is_some() {
        ctx.db.push_diag(
            Diag::error(hspan, "a tuple binding cannot carry a type annotation")
                .with_note("the target enum type is already the first argument of `@try_cast(EnumType, raw)`"),
        );
        return None;
    }
    let lconsts = ctx.local_consts_snapshot();
    let target_ty = ctx.db.resolve_value_ty(ty_expr, &ctx.genv, &lconsts, hspan, false)?;
    let enum_name = match &target_ty {
        Ty::Enum { name, .. } => name.clone(),
        other => {
            ctx.db.push_diag(
                Diag::error(hspan, format!("`@try_cast` targets an enum type, found `{}`", other.display()))
                    .with_note("pass a numeric/unit enum as the first argument of `@try_cast(EnumType, raw)`"),
            );
            return None;
        }
    };
    let def = ctx.db.lookup_enum_def_by_mangled(&enum_name, hspan)?;
    if def.is_tagged_union() {
        ctx.db.push_diag(
            Diag::error(
                hspan,
                format!("cannot `@try_cast` into tagged enum `{}` because it carries payloads", enum_name),
            )
            .with_note("`@try_cast` only validates unit/numeric enums without variant payloads"),
        );
        return None;
    }

    let arg = typeck_expr::check_expr(ctx, arg_expr)?;
    let have_w = match arg.ty {
        Ty::UInt(w) => w,
        Ty::SInt(w) => {
            ctx.db.push_diag(
                Diag::error(
                    hspan,
                    format!(
                        "`@try_cast` expects an unsigned integer (`u{}`), found `{}`",
                        def.tag_width,
                        Ty::SInt(w).display()
                    ),
                )
                .with_note("convert the input with `@unsigned(...)` first"),
            );
            return None;
        }
        ref other => {
            ctx.db.push_diag(
                Diag::error(
                    hspan,
                    format!(
                        "`@try_cast` expects an unsigned integer (`u{}`), found `{}`",
                        def.tag_width,
                        other.display()
                    ),
                )
                .with_note("convert the input to raw unsigned bits first"),
            );
            return None;
        }
    };
    if have_w != def.tag_width {
        ctx.db.push_diag(
            Diag::error(
                hspan,
                format!(
                    "`@try_cast` cannot change width: `{}` is {} bits, `{}` is {}",
                    arg.ty.display(),
                    have_w,
                    enum_name,
                    def.tag_width
                ),
            )
            .with_note("use `@zext` or `@trunc` to match the enum's tag width"),
        );
        return None;
    }

    let all_covered =
        def.tag_width < 127 && (def.variants.len() as u128) == (1u128 << def.tag_width);
    let valid_discriminants: Vec<u128> = def.variants.iter().map(|(_, d)| *d).collect();

    let n0 = anumspan_to_str(&decl.names()[0]).to_string();
    let n1 = anumspan_to_str(&decl.names()[1]).to_string();
    let s0 = ctx.db.span_of(&decl.names()[0]);
    let s1 = ctx.db.span_of(&decl.names()[1]);
    let val = if n0 == "_" {
        None
    } else {
        Some(ctx.bind_local(n0, target_ty.clone(), decl.is_mutable, false, s0))
    };
    let valid = if n1 == "_" {
        None
    } else {
        Some(ctx.bind_local(n1, Ty::BOOL, decl.is_mutable, false, s1))
    };
    out.push(HirStmt::TryCast {
        enum_ty: target_ty,
        all_covered,
        valid_discriminants,
        arg,
        val,
        valid,
        span,
    });
    Some(())
}

fn check_priority_enc_decl(
    ctx: &mut TypeckCtx,
    decl: &VarDeclStmt,
    is_last: bool,
    args: &[PrecResExpr],
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let op_name = if is_last { "@last_one" } else { "@first_one" };
    let hspan = ctx.db.span_of(&decl.head_name());
    if decl.names().len() != 2 {
        ctx.db.err_span(
            hspan,
            format!(
                "`{}` produces 2 values `(index, found)` but {} name(s) were bound",
                op_name,
                decl.names().len()
            ),
        );
        return None;
    }
    if args.len() != 1 {
        ctx.db.err_span(
            hspan,
            format!("`{}` takes 1 argument (a bitmask `u<W>` or `[u1; W]`)", op_name),
        );
        return None;
    }
    let mask = typeck_expr::check_expr(ctx, &args[0])?;
    let width = match &mask.ty {
        Ty::UInt(w) => *w,
        Ty::Array(elem, len) if **elem == Ty::UInt(1) => *len,
        other => {
            ctx.db.err_span(
                hspan,
                format!(
                    "`{}` expects a bitmask `u<W>` or `[u1; W]`, found `{}`",
                    op_name,
                    other.display()
                ),
            );
            return None;
        }
    };
    let idx_w = if width <= 1 {
        1
    } else {
        (width - 1).ilog2() + 1
    };
    let n0 = anumspan_to_str(&decl.names()[0]).to_string();
    let n1 = anumspan_to_str(&decl.names()[1]).to_string();
    let s0 = ctx.db.span_of(&decl.names()[0]);
    let s1 = ctx.db.span_of(&decl.names()[1]);
    let idx = if n0 == "_" {
        None
    } else {
        Some(ctx.bind_local(n0, Ty::UInt(idx_w), decl.is_mutable, false, s0))
    };
    let found = if n1 == "_" {
        None
    } else {
        Some(ctx.bind_local(n1, Ty::BOOL, decl.is_mutable, false, s1))
    };
    out.push(HirStmt::PriorityEnc { is_last, mask, idx, found, span });
    Some(())
}

fn check_try_rcv_or_peek_decl(
    ctx: &mut TypeckCtx,
    decl: &VarDeclStmt,
    is_try_rcv: bool,
    args: &[PrecResExpr],
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let what = if is_try_rcv { "@try_rcv" } else { "@peek" };
    let hspan = ctx.db.span_of(&decl.head_name());
    if decl.names().len() != 2 {
        ctx.db.err_span(hspan, "a tuple binding takes exactly two names here");
        return None;
    }
    if args.len() != 1 {
        ctx.db.err_span(hspan, format!("`{}` takes one pipe name", what));
        return None;
    }
    let PrecResExpr::Ref(p_span) = &args[0] else {
        ctx.db.err_span(hspan, format!("`{}` needs a pipe name", what));
        return None;
    };
    let pname = anumspan_to_str(p_span);
    let Some(pid) = ctx.pipe_index(pname) else {
        ctx.db.err_span(
            hspan,
            format!("`{}` is not a pipe of this {}", pname, ctx.decl_kind_label()),
        );
        return None;
    };
    let pipe = &ctx.pipes[pid.0 as usize];
    if !pipe.is_input {
        let verb = if is_try_rcv { "received from" } else { "peeked at" };
        ctx.db.err_span(
            hspan,
            format!("`{}` is an `out` pipe; it cannot be {}", pname, verb),
        );
        return None;
    }
    let pty = pipe.ty.clone();
    let n0 = anumspan_to_str(&decl.names()[0]).to_string();
    let n1 = anumspan_to_str(&decl.names()[1]).to_string();
    let s0 = ctx.db.span_of(&decl.names()[0]);
    let s1 = ctx.db.span_of(&decl.names()[1]);
    let val = if n0 == "_" {
        None
    } else {
        Some(ctx.bind_local(n0, pty, decl.is_mutable, false, s0))
    };
    let ok = if n1 == "_" {
        None
    } else {
        Some(ctx.bind_local(n1, Ty::BOOL, decl.is_mutable, false, s1))
    };
    if is_try_rcv {
        out.push(HirStmt::TryRecv { val, ok, pipe: pid, span });
    } else {
        out.push(HirStmt::Peek { val, ok, pipe: pid, span });
    }
    Some(())
}

fn check_blocking_recv_decl(
    ctx: &mut TypeckCtx,
    decl: &VarDeclStmt,
    args: &[PrecResExpr],
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let hspan = ctx.db.span_of(&decl.head_name());
    if decl.names().len() != 1 {
        ctx.db.err_span(hspan, "`@rcv` binds a single name");
        return None;
    }
    if args.len() != 1 {
        ctx.db.err_span(hspan, "`@rcv` takes one pipe name");
        return None;
    }
    let PrecResExpr::Ref(p_span) = &args[0] else {
        ctx.db.err_span(hspan, "`@rcv` needs a pipe name");
        return None;
    };
    let pname = anumspan_to_str(p_span);
    let Some(pid) = ctx.pipe_index(pname) else {
        ctx.db.err_span(
            hspan,
            format!("`{}` is not a pipe of this {}", pname, ctx.decl_kind_label()),
        );
        return None;
    };
    let pipe = &ctx.pipes[pid.0 as usize];
    if !pipe.is_input {
        ctx.db.err_span(
            hspan,
            format!("`{}` is an `out` pipe; it cannot be received from (it can only be sent to)", pname),
        );
        return None;
    }
    let pty = pipe.ty.clone();
    if let Some(te) = &decl.ty_expr {
        let lconsts = ctx.local_consts_snapshot();
        let want = ctx.db.resolve_value_ty(te, &ctx.genv, &lconsts, hspan, false)?;
        if want != pty {
            ctx.db.push_diag(
                Diag::error(
                    hspan,
                    format!(
                        "`{}` is declared `{}` but the pipe carries `{}`",
                        anumspan_to_str(&decl.head_name()),
                        want.display(),
                        pty.display()
                    ),
                )
                .with_note(crate::ir::cast_hint_pub(&pty, &want)),
            );
            return None;
        }
    }
    let vname = anumspan_to_str(&decl.head_name()).to_string();
    let local = if vname == "_" {
        None
    } else {
        Some(ctx.bind_local(vname, pty, decl.is_mutable, false, hspan))
    };
    out.push(HirStmt::BlockingRecv { local, pipe: pid, span });
    Some(())
}

// ---- Assignment, Lvalues & Calls -----------------------------------------

fn check_assign_stmt(
    ctx: &mut TypeckCtx,
    assign: &AssignStmt,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    // Plain assignment whose RHS is a `state` method call (`lv = s.method(...)`).
    if assign.kind == AssignStmtKind::PlainAssign
        && let PrecResExpr::Call { base, args } = &assign.rvalue
        && let Some((recv, mspan, m_gargs)) = split_method_call(ctx, base)
        && let Some(sref) = ctx.resolve_state_ref(recv)
    {
        let lv = check_lvalue(ctx, &assign.lvalue, false)?;
        return check_state_call_stmt(
            ctx,
            sref,
            mspan,
            m_gargs,
            args,
            StateCallBindTarget::Assign(lv),
            span,
            out,
        );
    }

    // Plain assignment whose RHS is a `fun`/method call with `inout` args (`lv = f(a, mut_b)`).
    if assign.kind == AssignStmtKind::PlainAssign
        && let PrecResExpr::Call { base, args } = &assign.rvalue
    {
        let lv = check_lvalue(ctx, &assign.lvalue, false)?;
        if try_check_assign_inout_call(ctx, lv.clone(), base, args, span, out)? {
            return Some(());
        }
        // Not an `inout` call — typecheck RHS normally against `lv.ty`.
        let rval = typeck_expr::check_expr_expecting(ctx, &assign.rvalue, Some(&lv.ty))?;
        let rval = typeck_expr::expect_assign_ty(ctx, rval, &lv.ty, lv.span)?;
        out.push(HirStmt::Assign { lvalue: lv, rvalue: rval, span });
        return Some(());
    }

    // Memory compound assignment check.
    let is_compound = assign.kind != AssignStmtKind::PlainAssign;
    let lv = check_lvalue(ctx, &assign.lvalue, is_compound)?;

    let desugared;
    let rhs_expr = if !is_compound {
        &assign.rvalue
    } else {
        match compound_op(assign.kind) {
            Some(op) => {
                desugared = PrecResExpr::Call {
                    base: Box::new(PrecResExpr::Builtin(op)),
                    args: vec![assign.lvalue.clone(), assign.rvalue.clone()],
                };
                &desugared
            }
            None => {
                ctx.db.err_span(
                    lv.span,
                    format!("`{}` is not supported yet", compound_spelling(assign.kind)),
                );
                return None;
            }
        }
    };

    let rval = typeck_expr::check_expr_expecting(ctx, rhs_expr, Some(&lv.ty))?;
    let rval = typeck_expr::expect_assign_ty(ctx, rval, &lv.ty, lv.span)?;
    out.push(HirStmt::Assign { lvalue: lv, rvalue: rval, span });
    Some(())
}

pub(crate) fn check_lvalue(
    ctx: &mut TypeckCtx,
    expr: &PrecResExpr,
    is_compound: bool,
) -> Option<HirLvalue> {
    // Decompose into `(root_expr, steps)` outermost-first.
    let mut raw_steps: Vec<RawStep> = Vec::new();
    let mut cur = expr;
    let (base, base_ty, base_span) = loop {
        // Check if `cur` is a memory (`m` or `self.mem` / `s.sub.mem`).
        if let Some((mref, elem, len, kind, _addr_w)) = ctx.resolve_mem_ref(cur) {
            if is_compound {
                ctx.db.err_span(
                    expr_span(ctx.db.map, cur),
                    "compound assignment to a memory is not supported yet",
                );
                return None;
            }
            if let HirMemRef::StateField { ref receiver, .. } = mref
                && receiver.readonly
            {
                ctx.db.err_span(
                    expr_span(ctx.db.map, cur),
                    "cannot write to a `state` memory through read-only `self`; declare `inout self`",
                );
                return None;
            }
            break (
                HirLvalueBase::Mem(mref),
                Ty::Mem { elem: Box::new(elem), len, kind },
                expr_span(ctx.db.map, cur),
            );
        }
        // Check if `cur` is a `state` leaf register field (`self.f` / `s.sub.f`).
        if let PrecResExpr::FieldAccess { base: b, field_name } = cur
            && let Some(recv) = ctx.resolve_state_ref(b)
        {
            let fname = anumspan_to_str(field_name);
            let fspan = ctx.db.span_of(field_name);
            let sdef = ctx.db.state_def(recv.state_id);
            let Some((fix, field)) = sdef.fields.iter().enumerate().find(|(_, f)| f.name == fname)
            else {
                ctx.db.err_span(fspan, format!("`state {}` has no field `{}`", sdef.name, fname));
                return None;
            };
            if recv.readonly {
                ctx.db.err_span(
                    fspan,
                    format!("cannot mutate `self.{}` in a read-only `self` method; declare `inout self`", fname),
                );
                return None;
            }
            match &field.kind {
                HirStateFieldKind::Reg { ty, .. } => {
                    break (
                        HirLvalueBase::StateField { receiver: recv, field_ix: fix },
                        ty.clone(),
                        fspan,
                    );
                }
                HirStateFieldKind::SubState(_) => {
                    ctx.db.err_span(fspan, format!("nested `state` field `{}` cannot be assigned as a whole", fname));
                    return None;
                }
                HirStateFieldKind::Mem { .. } => unreachable!("handled by resolve_mem_ref above"),
            }
        }
        match cur {
            PrecResExpr::FieldAccess { base: b, field_name } => {
                raw_steps.push(RawStep::Field(field_name.clone()));
                cur = b;
            }
            PrecResExpr::SubscriptAccess(sub) => {
                raw_steps.push(RawStep::Index(&sub.index));
                cur = &sub.base;
            }
            PrecResExpr::Ref(sp) => {
                let name = anumspan_to_str(sp);
                let span = ctx.db.span_of(sp);
                match ctx.lookup_scope(name).cloned() {
                    Some(ScopeBinding::Local(lid)) => {
                        let loc = &ctx.locals[lid.0 as usize];
                        if !(loc.is_mutable || loc.is_output) {
                            ctx.db.push_diag(
                                Diag::error(span, format!("`{}` is a `let` binding and cannot be assigned", name))
                                    .with_note("declare it `var` if it has to change"),
                            );
                            return None;
                        }
                        break (HirLvalueBase::Local(lid), loc.ty.clone(), span);
                    }
                    Some(ScopeBinding::Reg(rid)) => {
                        let ty = ctx.regs[rid.0 as usize].ty.clone();
                        break (HirLvalueBase::Reg(rid), ty, span);
                    }
                    Some(ScopeBinding::ConstParam(..)) => {
                        ctx.db.push_diag(
                            Diag::error(span, format!("`{}` is a constant parameter and cannot be assigned", name))
                                .with_note("a plain parameter is folded at compile time; per-cycle data arrives through a `buffer in` pipe"),
                        );
                        return None;
                    }
                    Some(ScopeBinding::Const(_)) => {
                        ctx.db.err_span(span, format!("`{}` is a `const` and cannot be assigned", name));
                        return None;
                    }
                    Some(ScopeBinding::StateVar(_)) | Some(ScopeBinding::SelfState(..)) => {
                        ctx.db.err_span(span, format!("`{}` is a `state` container and cannot be assigned as a whole", name));
                        return None;
                    }
                    Some(ScopeBinding::Mem(_)) => unreachable!("handled by resolve_mem_ref"),
                    None => {
                        if ctx.ever_declared_locals.contains(name) {
                            ctx.db.err_span(span, format!("`{}` is not in scope here", name));
                        } else {
                            ctx.db.err_span(span, format!("`{}` is not declared", name));
                        }
                        return None;
                    }
                }
            }
            _ => {
                ctx.db.err_span(ctx.here(), "only a name or a field of one can be assigned");
                return None;
            }
        }
    };
    raw_steps.reverse();

    let mut cur_ty = base_ty.clone();
    let mut steps = Vec::with_capacity(raw_steps.len());

    // Special rules for memory base: first step MUST be an element index, and
    // any further sub-element steps are only allowed on `lutram` (async read).
    let mut start_ix = 0usize;
    if let Ty::Mem { elem, len, kind } = &cur_ty {
        let Some(RawStep::Index(row_expr)) = raw_steps.first() else {
            ctx.db.push_diag(
                Diag::error(base_span, "storage is written one element at a time")
                    .with_note("name the element -- `mem[i] = v`"),
            );
            return None;
        };
        if raw_steps.len() > 1 && !kind.reads_async() {
            let mname = match &base {
                HirLvalueBase::Mem(HirMemRef::Direct(mid)) => ctx.mems[mid.0 as usize].name.clone(),
                HirLvalueBase::Mem(HirMemRef::StateField { receiver, field_ix }) => {
                    ctx.db.state_def(receiver.state_id).fields[*field_ix].name.clone()
                }
                _ => "mem".to_string(),
            };
            ctx.db.push_diag(
                Diag::error(
                    base_span,
                    format!(
                        "writing part of an element of `{}` needs a read of it, and a `bram` read takes a cycle",
                        mname
                    ),
                )
                .with_note(format!(
                    "bind the element first (`var row = {}[i]`), assign its parts, and write `{}[i] = row` back",
                    mname, mname
                )),
            );
            return None;
        }
        let idx_expr = typeck_expr::check_expr(ctx, row_expr)?;
        if idx_expr.ty.is_signed() {
            ctx.db.push_diag(
                Diag::error(idx_expr.span, format!("an index must be unsigned, found `{}`", idx_expr.ty.display()))
                    .with_note("convert with `@unsigned(x)`"),
            );
            return None;
        }
        let addr_w = bits_for((*len - 1) as u128);
        let idx_expr = typeck_expr::fit_mem_addr_expr(ctx, idx_expr, addr_w, base_span)?;
        let elem_ty = (**elem).clone();
        steps.push(HirLvalueStep::DynIndex { index: idx_expr, elem_ty: elem_ty.clone(), len: *len });
        cur_ty = elem_ty;
        start_ix = 1;
    }

    for (rel_ix, step) in raw_steps[start_ix..].iter().enumerate() {
        let is_last = start_ix + rel_ix + 1 == raw_steps.len();
        match step {
            RawStep::Field(fspan_ast) => {
                let fname = anumspan_to_str(fspan_ast);
                let fspan = ctx.db.span_of(fspan_ast);
                let Ty::Struct { name: sname, .. } = &cur_ty else {
                    ctx.db.err_span(fspan, format!("`{}` has no fields", cur_ty.display()));
                    return None;
                };
                let sdef = ctx.db.lookup_struct_def_by_mangled(sname, fspan)?;
                let Some((hi, lo)) = sdef.field_range(fname) else {
                    let known: Vec<&str> = sdef.fields.iter().map(|(n, _)| n.as_str()).collect();
                    ctx.db.push_diag(
                        Diag::error(fspan, format!("`{}` has no field `{}`", sname, fname))
                            .with_note(format!("fields are: {}", known.join(", "))),
                    );
                    return None;
                };
                let fty = sdef.field_ty(fname).unwrap().clone();
                steps.push(HirLvalueStep::Field { hi, lo, ty: fty.clone() });
                cur_ty = fty;
            }
            RawStep::Index(idx_ast) => {
                let Ty::Array(elem_box, len) = cur_ty.clone() else {
                    ctx.db.err_span(
                        ctx.here(),
                        format!("`{}` is not an array and cannot be indexed on the left of an assignment", cur_ty.display()),
                    );
                    return None;
                };
                let elem_ty = *elem_box;
                if let Some(k) = typeck_expr::try_eval_pure_index(ctx, idx_ast)? {
                    if k >= len as u128 {
                        ctx.db.push_diag(
                            Diag::error(
                                ctx.here(),
                                format!("element {} is out of bounds for `{}`", k, cur_ty.display()),
                            )
                            .with_note(format!("it has {} element(s), indexed from 0", len)),
                        );
                        return None;
                    }
                    steps.push(HirLvalueStep::ConstIndex { index: k as u32, elem_ty: elem_ty.clone() });
                } else {
                    let idx_expr = typeck_expr::check_expr(ctx, idx_ast)?;
                    if idx_expr.ty.is_signed() {
                        ctx.db.push_diag(
                            Diag::error(idx_expr.span, format!("an index must be unsigned, found `{}`", idx_expr.ty.display()))
                                .with_note("convert with `@unsigned(x)`"),
                        );
                        return None;
                    }
                    if !is_last {
                        ctx.db.push_diag(
                            Diag::error(ctx.here(), "a computed index must be the last step of an assignment target")
                                .with_note("bind the element first -- `let e = a[i]` -- then assign its parts and write `a[i] = e` back"),
                        );
                        return None;
                    }
                    steps.push(HirLvalueStep::DynIndex {
                        index: idx_expr,
                        elem_ty: elem_ty.clone(),
                        len,
                    });
                }
                cur_ty = elem_ty;
            }
        }
    }

    Some(HirLvalue { base, base_ty, steps, ty: cur_ty, span: base_span })
}

enum RawStep<'a> {
    Field(AlphanumSpan),
    Index(&'a PrecResExpr),
}

// ---- CallStmt & Method Calls ---------------------------------------------

fn check_call_stmt(
    ctx: &mut TypeckCtx,
    call: &CallStmt,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    match &call.base {
        PrecResExpr::Builtin(BuiltinOp::BlockingSend) => {
            if call.args.len() != 2 {
                ctx.db.err_span(span, "`@send` takes a pipe and a value");
                return None;
            }
            let PrecResExpr::Ref(p_span) = &call.args[0] else {
                ctx.db.err_span(span, "`@send` needs a pipe name");
                return None;
            };
            let pname = anumspan_to_str(p_span);
            let Some(pid) = ctx.pipe_index(pname) else {
                ctx.db.err_span(
                    span,
                    format!("`{}` is not a pipe of this {}", pname, ctx.decl_kind_label()),
                );
                return None;
            };
            if ctx.pipes[pid.0 as usize].is_input {
                ctx.db.err_span(span, format!("`{}` is an `in` pipe; it cannot be sent to", pname));
                return None;
            }
            let want = ctx.pipes[pid.0 as usize].ty.clone();
            let val = typeck_expr::check_expr_expecting(ctx, &call.args[1], Some(&want))?;
            let val = typeck_expr::expect_pipe_send_ty(ctx, val, &want, span, pname)?;
            out.push(HirStmt::BlockingSend { pipe: pid, value: val, span });
            return Some(());
        }
        PrecResExpr::Builtin(BuiltinOp::TrySend | BuiltinOp::Drop) => {
            let expr = typeck_expr::check_builtin_expr(ctx, match &call.base {
                PrecResExpr::Builtin(b) => *b,
                _ => unreachable!(),
            }, &call.args, None)?;
            out.push(HirStmt::EffectExpr { expr, span });
            return Some(());
        }
        PrecResExpr::Builtin(BuiltinOp::StaticAssert) => {
            if call.args.is_empty() || call.args.len() > 2 {
                ctx.db.err_span(span, "`@static_assert` takes a condition and an optional message");
                return None;
            }
            let msg = if call.args.len() == 2 {
                match &call.args[1] {
                    PrecResExpr::Literal(Literal::StrLiteral(s)) => s
                        .pieces
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => {
                        ctx.db.err_span(span, "the second argument to `@static_assert` must be a string literal");
                        return None;
                    }
                }
            } else {
                "static assertion failed".to_string()
            };
            let lconsts = ctx.local_consts_snapshot();
            let cond = ctx.db.eval_const_u128(&call.args[0], &ctx.genv, &lconsts, span)?;
            if cond == 0 {
                ctx.db.err_span(span, msg);
                return None;
            }
            return Some(());
        }
        PrecResExpr::Builtin(b @ (BuiltinOp::Assert | BuiltinOp::Fatal)) => {
            let is_fatal = *b == BuiltinOp::Fatal;
            let name = if is_fatal { "@fatal" } else { "@assert" };
            if call.args.is_empty() || call.args.len() > 2 {
                ctx.db.err_span(span, format!("`{}` takes a condition and an optional message", name));
                return None;
            }
            let cond = typeck_expr::check_expr(ctx, &call.args[0])?;
            if cond.ty != Ty::BOOL {
                ctx.db.err_span(
                    cond.span,
                    format!("`{}` needs a `u1` condition, found `{}`", name, cond.ty.display()),
                );
                return None;
            }
            let message = if call.args.len() == 2 {
                match &call.args[1] {
                    PrecResExpr::Literal(Literal::StrLiteral(s)) => s
                        .pieces
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => {
                        ctx.db.err_span(span, format!("the second argument to `{}` must be a string literal", name));
                        return None;
                    }
                }
            } else if is_fatal {
                "@fatal failed".to_string()
            } else {
                "@assert failed".to_string()
            };
            out.push(HirStmt::Assert { cond, message, is_fatal, span });
            return Some(());
        }
        _ => {}
    }

    // State method statement call (`s.method(...)` or `s.method::<...>(...)`).
    if let Some((recv, mspan, m_gargs)) = split_method_call(ctx, &call.base)
        && let Some(sref) = ctx.resolve_state_ref(recv)
    {
        return check_state_call_stmt(
            ctx,
            sref,
            mspan,
            m_gargs,
            &call.args,
            StateCallBindTarget::Void,
            span,
            out,
        );
    }

    // Value `impl` method statement call (`v.set(i)` — `inout self`, void return!).
    if let Some((recv, mspan, m_gargs)) = split_method_call(ctx, &call.base) {
        let (fun_id, sig, call_args) =
            typeck_expr::resolve_value_method_call(ctx, recv, mspan, m_gargs, &call.args, None, true)?;
        if sig.return_ty.is_some() {
            ctx.db.push_diag(
                Diag::error(
                    span,
                    format!("`{}` returns a value, so its result needs binding", anumspan_to_str(mspan)),
                )
                .with_note("bind it with `let _ = ...` if you want to discard it"),
            );
            return None;
        }
        out.push(HirStmt::CallMulti {
            fun: fun_id,
            args: call_args,
            dests: Vec::new(),
            assign_dest: None,
            span,
        });
        return Some(());
    }

    // Free / associated `fun` call with `inout` effect (`f(a, mut_b)`).
    if let Some((fun_id, sig, call_args)) =
        typeck_expr::resolve_free_or_assoc_call(ctx, &call.base, &call.args, None, true)?
    {
        if sig.return_ty.is_some() {
            ctx.db.push_diag(
                Diag::error(span, format!("`{}` returns a value, so its result needs binding", sig.name))
                    .with_note("bind it with `let _ = ...` if you want to discard it"),
            );
            return None;
        }
        if sig.params.iter().any(|(_, d, _)| *d == ParamDir::Out) {
            ctx.db.push_diag(
                Diag::error(span, format!("`{}` has outputs whose results need binding", sig.name))
                    .with_note("bind them with `let x = ...` or `let (a, b) = ...`"),
            );
            return None;
        }
        if sig.inouts().next().is_none() {
            ctx.db.err_span(span, format!("`{}` produces nothing and has no `inout` parameters", sig.name));
            return None;
        }
        out.push(HirStmt::CallMulti {
            fun: fun_id,
            args: call_args,
            dests: Vec::new(),
            assign_dest: None,
            span,
        });
        return Some(());
    }

    ctx.db.err_span(span, "this statement has no effect in combinational logic");
    None
}

enum StateCallBindTarget {
    Void,
    VarDecl {
        name: String,
        declared_ty: Option<Ty>,
        is_mutable: bool,
        span: Span,
    },
    Assign(HirLvalue),
}

#[allow(clippy::too_many_arguments)]
fn check_state_call_stmt(
    ctx: &mut TypeckCtx,
    sref: HirStateRef,
    mspan: &AlphanumSpan,
    m_gargs: &[crate::parse::PrecGenericArg],
    args: &[PrecResExpr],
    target: StateCallBindTarget,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let mname = anumspan_to_str(mspan);
    let msp = ctx.db.span_of(mspan);
    let (state_ix, state_args) = ctx.db.state_origin_of(sref.state_id);
    let impl_target: ImplTargetKey = (TargetKind::State, state_ix, state_args);
    let Some((impl_ix, item_ix)) = ctx.db.find_impl_method(&impl_target, mname, msp) else {
        let sname = ctx.db.state_def(sref.state_id).name.clone();
        ctx.db.err_span(msp, format!("`state {}` has no method `{}`", sname, mname));
        return None;
    };

    let expected_ret = match &target {
        StateCallBindTarget::VarDecl { declared_ty, .. } => declared_ty.as_ref(),
        StateCallBindTarget::Assign(lv) => Some(&lv.ty),
        StateCallBindTarget::Void => None,
    };

    let method_args = typeck_expr::resolve_or_infer_method_generics(
        ctx,
        impl_ix,
        item_ix,
        m_gargs,
        args,
        expected_ret,
        msp,
    )?;

    let sm_key = StateMethodKey {
        state_id: sref.state_id,
        impl_ix,
        item_ix,
        method_args,
    };
    let sig = ctx.db.query_state_method_sig(sm_key.clone(), msp)?;

    if sig.is_proc {
        if ctx.is_sequence() {
            ctx.db.err_span(
                msp,
                format!("`proc` method `{}` cannot be called inside a `sequence`", mname),
            );
            return None;
        }
        if matches!(ctx.mode, BodyMode::StateMethod { is_proc: false, .. } | BodyMode::Fun { .. }) {
            ctx.db.err_span(
                msp,
                format!("`proc` method `{}` cannot be called inside a combinational `fun`", mname),
            );
            return None;
        }
    }
    if sig.self_mut && sref.readonly {
        ctx.db.err_span(
            msp,
            format!(
                "cannot call `inout self` method `{}` on read-only `self`; declare `inout self`",
                mname
            ),
        );
        return None;
    }

    let hir_args = typeck_expr::check_call_args(ctx, &sig.params, args, &sig.name, msp)?;

    let dest = match target {
        StateCallBindTarget::Void => {
            if sig.return_ty.is_some() {
                ctx.db.push_diag(
                    Diag::error(msp, format!("method `{}` returns a value that is not used", mname))
                        .with_note("bind it with `let _ = ...` if you want to discard it"),
                );
                return None;
            }
            HirStateCallDest::Void
        }
        StateCallBindTarget::VarDecl { name, declared_ty, is_mutable, span: vspan } => {
            let Some(ret_ty) = &sig.return_ty else {
                ctx.db.err_span(msp, format!("method `{}` has no return value", mname));
                return None;
            };
            if let Some(want) = &declared_ty
                && want != ret_ty
            {
                ctx.db.push_diag(
                    Diag::error(
                        vspan,
                        format!(
                            "`{}` is declared `{}` but `{}` returns `{}`",
                            name,
                            want.display(),
                            mname,
                            ret_ty.display()
                        ),
                    )
                    .with_note(crate::ir::cast_hint_pub(ret_ty, want)),
                );
                return None;
            }
            let local = if name == "_" {
                None
            } else {
                Some(ctx.bind_local(name, ret_ty.clone(), is_mutable, false, vspan))
            };
            HirStateCallDest::Bind(local)
        }
        StateCallBindTarget::Assign(lv) => {
            let Some(ret_ty) = &sig.return_ty else {
                ctx.db.err_span(msp, format!("method `{}` has no return value", mname));
                return None;
            };
            if ret_ty != &lv.ty {
                ctx.db.push_diag(
                    Diag::error(
                        lv.span,
                        format!(
                            "cannot assign `{}` from `{}` to `{}`",
                            ret_ty.display(),
                            mname,
                            lv.ty.display()
                        ),
                    )
                    .with_note(crate::ir::cast_hint_pub(ret_ty, &lv.ty)),
                );
                return None;
            }
            HirStateCallDest::Assign(lv)
        }
    };

    out.push(HirStmt::StateCallStmt {
        receiver: sref,
        method: sig.id,
        args: hir_args,
        dest,
        span,
    });
    Some(())
}

fn check_multi_out_call_decl(
    ctx: &mut TypeckCtx,
    decl: &VarDeclStmt,
    base: &PrecResExpr,
    args: &[PrecResExpr],
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let hspan = ctx.db.span_of(&decl.head_name());
    let Some((fun_id, sig, call_args)) =
        typeck_expr::resolve_free_or_assoc_call(ctx, base, args, None, true)?
    else {
        ctx.db.err_span(hspan, "only a multi-output `fun` or built-in pair can fill a tuple binding");
        return None;
    };
    let out_info: Vec<(String, Ty)> = if let Some(rt) = &sig.return_ty {
        vec![("return".to_string(), rt.clone())]
    } else {
        sig.params
            .iter()
            .filter(|(_, d, _)| *d == ParamDir::Out)
            .map(|(n, _, t)| (n.clone(), t.clone()))
            .collect()
    };
    if out_info.is_empty() {
        ctx.db.err_span(hspan, format!("`{}` has no `out` parameters to bind", sig.name));
        return None;
    }
    if out_info.len() != decl.names().len() {
        let names_list: Vec<&str> = out_info.iter().map(|(n, _)| n.as_str()).collect();
        ctx.db.push_diag(
            Diag::error(
                hspan,
                format!(
                    "`{}` has {} outputs but {} name(s) were given",
                    sig.name,
                    out_info.len(),
                    decl.names().len()
                ),
            )
            .with_note(format!("its outputs are: {}", names_list.join(", "))),
        );
        return None;
    }
    let mut dests = Vec::with_capacity(out_info.len());
    for (nspan, (_, ty)) in decl.names().iter().zip(out_info) {
        let n = anumspan_to_str(nspan).to_string();
        let sp = ctx.db.span_of(nspan);
        if n == "_" {
            dests.push(None);
        } else {
            dests.push(Some(ctx.bind_local(n, ty, decl.is_mutable, false, sp)));
        }
    }
    out.push(HirStmt::CallMulti { fun: fun_id, args: call_args, dests, assign_dest: None, span });
    Some(())
}

#[allow(clippy::too_many_arguments)]
fn try_check_single_inout_call_decl(
    ctx: &mut TypeckCtx,
    vname: &str,
    declared_ty: Option<&Ty>,
    is_mutable: bool,
    vspan: Span,
    base: &PrecResExpr,
    args: &[PrecResExpr],
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<Option<()>> {
    // Value method with `inout self` or `inout` arg (`let already = b.try_set(i)`).
    if let Some((recv, mspan, m_gargs)) = split_method_call(ctx, base) {
        let (fun_id, sig, call_args) = typeck_expr::resolve_value_method_call(
            ctx,
            recv,
            mspan,
            m_gargs,
            args,
            declared_ty,
            true,
        )?;
        if sig.inouts().next().is_none() {
            // Pure method call — still valid as CallMulti, or emit Bind(Call)!
            let Some(ret_ty) = single_output_ty(&sig) else {
                ctx.db.err_span(vspan, format!("`{}` does not return a single value", sig.name));
                return None;
            };
            if let Some(want) = declared_ty
                && want != &ret_ty
            {
                ctx.db.push_diag(
                    Diag::error(
                        vspan,
                        format!("`{}` is declared `{}` but `{}` produces `{}`", vname, want.display(), sig.name, ret_ty.display()),
                    )
                    .with_note(crate::ir::cast_hint_pub(&ret_ty, want)),
                );
                return None;
            }
            let pure_args: Vec<HirExpr> = call_args
                .into_iter()
                .map(|a| match a {
                    HirCallArg::In(e) => e,
                    HirCallArg::InOut { read, .. } => read,
                })
                .collect();
            let call_expr = HirExpr::new(ret_ty.clone(), span, HirExprKind::Call { fun: fun_id, args: pure_args });
            if vname != "_" {
                let lid = ctx.bind_local(vname.to_string(), ret_ty, is_mutable, false, vspan);
                out.push(HirStmt::Bind { local: lid, init: call_expr, span });
            }
            return Some(Some(()));
        }
        let Some(ret_ty) = single_output_ty(&sig) else {
            ctx.db.err_span(vspan, format!("`{}` does not return a single value", sig.name));
            return None;
        };
        if let Some(want) = declared_ty
            && want != &ret_ty
        {
            ctx.db.push_diag(
                Diag::error(
                    vspan,
                    format!("`{}` is declared `{}` but `{}` produces `{}`", vname, want.display(), sig.name, ret_ty.display()),
                )
                .with_note(crate::ir::cast_hint_pub(&ret_ty, want)),
            );
            return None;
        }
        let dest = if vname == "_" {
            None
        } else {
            Some(ctx.bind_local(vname.to_string(), ret_ty, is_mutable, false, vspan))
        };
        out.push(HirStmt::CallMulti { fun: fun_id, args: call_args, dests: vec![dest], assign_dest: None, span });
        return Some(Some(()));
    }

    // Free / associated function with `inout` arg (`let r = f(a, mut_b)`).
    if typeck_expr::looks_like_inout_free_call(ctx, base) {
        let Some((fun_id, sig, call_args)) =
            typeck_expr::resolve_free_or_assoc_call(ctx, base, args, declared_ty, true)?
        else {
            return Some(None);
        };
        let Some(ret_ty) = single_output_ty(&sig) else {
            ctx.db.err_span(vspan, format!("`{}` does not return a single value", sig.name));
            return None;
        };
        if let Some(want) = declared_ty
            && want != &ret_ty
        {
            ctx.db.push_diag(
                Diag::error(
                    vspan,
                    format!("`{}` is declared `{}` but `{}` produces `{}`", vname, want.display(), sig.name, ret_ty.display()),
                )
                .with_note(crate::ir::cast_hint_pub(&ret_ty, want)),
            );
            return None;
        }
        let dest = if vname == "_" {
            None
        } else {
            Some(ctx.bind_local(vname.to_string(), ret_ty, is_mutable, false, vspan))
        };
        out.push(HirStmt::CallMulti { fun: fun_id, args: call_args, dests: vec![dest], assign_dest: None, span });
        return Some(Some(()));
    }
    Some(None)
}

fn try_check_assign_inout_call(
    ctx: &mut TypeckCtx,
    lv: HirLvalue,
    base: &PrecResExpr,
    args: &[PrecResExpr],
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<bool> {
    if let Some((recv, mspan, m_gargs)) = split_method_call(ctx, base) {
        let (fun_id, sig, call_args) =
            typeck_expr::resolve_value_method_call(ctx, recv, mspan, m_gargs, args, Some(&lv.ty), true)?;
        let Some(ret_ty) = single_output_ty(&sig) else {
            ctx.db.err_span(lv.span, format!("`{}` does not return a single value", sig.name));
            return None;
        };
        if ret_ty != lv.ty {
            ctx.db.push_diag(
                Diag::error(
                    lv.span,
                    format!("cannot assign `{}` from `{}` to `{}`", ret_ty.display(), sig.name, lv.ty.display()),
                )
                .with_note(crate::ir::cast_hint_pub(&ret_ty, &lv.ty)),
            );
            return None;
        }
        if sig.inouts().next().is_some() {
            out.push(HirStmt::CallMulti {
                fun: fun_id,
                args: call_args,
                dests: Vec::new(),
                assign_dest: Some(lv),
                span,
            });
            return Some(true);
        }
        let pure_args: Vec<HirExpr> = call_args
            .into_iter()
            .map(|a| match a {
                HirCallArg::In(e) => e,
                HirCallArg::InOut { read, .. } => read,
            })
            .collect();
        let call_expr = HirExpr::new(ret_ty, span, HirExprKind::Call { fun: fun_id, args: pure_args });
        out.push(HirStmt::Assign { lvalue: lv, rvalue: call_expr, span });
        return Some(true);
    }

    if typeck_expr::looks_like_inout_free_call(ctx, base) {
        let Some((fun_id, sig, call_args)) =
            typeck_expr::resolve_free_or_assoc_call(ctx, base, args, Some(&lv.ty), true)?
        else {
            return Some(false);
        };
        let Some(ret_ty) = single_output_ty(&sig) else {
            ctx.db.err_span(lv.span, format!("`{}` does not return a single value", sig.name));
            return None;
        };
        if ret_ty != lv.ty {
            ctx.db.push_diag(
                Diag::error(
                    lv.span,
                    format!("cannot assign `{}` from `{}` to `{}`", ret_ty.display(), sig.name, lv.ty.display()),
                )
                .with_note(crate::ir::cast_hint_pub(&ret_ty, &lv.ty)),
            );
            return None;
        }
        out.push(HirStmt::CallMulti {
            fun: fun_id,
            args: call_args,
            dests: Vec::new(),
            assign_dest: Some(lv),
            span,
        });
        return Some(true);
    }
    Some(false)
}

pub(crate) fn single_output_ty(sig: &crate::hir::HirFuncSig) -> Option<Ty> {
    if let Some(rt) = &sig.return_ty {
        return Some(rt.clone());
    }
    let outs: Vec<&Ty> = sig
        .params
        .iter()
        .filter(|(_, d, _)| *d == ParamDir::Out)
        .map(|(_, _, t)| t)
        .collect();
    if outs.len() == 1 {
        Some(outs[0].clone())
    } else {
        None
    }
}

pub(crate) fn split_method_call<'e>(
    _ctx: &TypeckCtx,
    base: &'e PrecResExpr,
) -> Option<(&'e PrecResExpr, &'e AlphanumSpan, &'e [crate::parse::PrecGenericArg])> {
    match base {
        PrecResExpr::FieldAccess { base: recv, field_name } => Some((recv, field_name, &[])),
        PrecResExpr::Turbofish { base: inner, args } => match &**inner {
            PrecResExpr::FieldAccess { base: recv, field_name } => Some((recv, field_name, args)),
            _ => None,
        },
        _ => None,
    }
}

// ---- `match` Exhaustiveness & Typing -------------------------------------

fn check_match_stmt(
    ctx: &mut TypeckCtx,
    m: &MatchStmt,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    if m.scrutinees.len() != 1 {
        ctx.db.err_span(
            span,
            format!("`match` takes one scrutinee here, found {}", m.scrutinees.len()),
        );
        return None;
    }
    if m.cases.is_empty() {
        ctx.db.err_span(span, "match has no arms");
        return None;
    }
    if expr_contains_blocking_op(&m.scrutinees[0]) {
        ctx.db.push_diag(
            Diag::error(
                expr_span(ctx.db.map, &m.scrutinees[0]),
                "a `match` scrutinee cannot contain a blocking `@rcv` or `@send`",
            )
            .with_note("bind it first -- `let v = @rcv(p)` on its own line -- then match the name here"),
        );
        return None;
    }
    let scrutinee = typeck_expr::check_expr(ctx, &m.scrutinees[0])?;
    let Ty::Enum { name: enum_name, .. } = &scrutinee.ty else {
        ctx.db.push_diag(
            Diag::error(
                scrutinee.span,
                format!("`match` needs an enum, found `{}`", scrutinee.ty.display()),
            )
            .with_note("convert raw integers with `let (v, ok) = @try_cast(MyEnum, raw)` first"),
        );
        return None;
    };
    let edef = ctx.db.lookup_enum_def_by_mangled(enum_name, scrutinee.span)?;
    let tag_lo = edef.payload_width;
    let tag_hi = edef.width - 1;
    let tag_width = edef.tag_width;
    let known_variants = || {
        edef.variants
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };

    let mut covered: HashSet<String> = HashSet::new();
    let mut catch_all_seen = false;
    let mut arms = Vec::with_capacity(m.cases.len());

    for arm in &m.cases {
        if arm.binding_patterns.len() != 1 {
            ctx.db.err_span(span, "wrong number of patterns in match arm");
            return None;
        }
        let pat = &arm.binding_patterns[0];
        let pat_span = first_pattern_span(ctx.db.map, pat).unwrap_or(span);
        if catch_all_seen {
            ctx.db.err_span(pat_span, "unreachable match arm after `_` catch-all");
            return None;
        }

        let is_unreach = matches!(arm.rhs, PrecResExpr::Builtin(BuiltinOp::Unreachable));
        let labels: Option<Vec<u128>>;
        let mut payload_bind: Option<(String, Span, u32, u32, Ty)> = None;

        match pat {
            BindingPattern::Alphanum(sp) if anumspan_to_str(sp) == "_" => {
                let all_covered = edef.variants.iter().all(|(vn, _)| covered.contains(vn));
                if all_covered {
                    ctx.db.err_span(
                        ctx.db.span_of(sp),
                        format!(
                            "this arm is unreachable: every variant of `{}` is already covered",
                            edef.name
                        ),
                    );
                    return None;
                }
                if !is_unreach {
                    catch_all_seen = true;
                }
                labels = None;
            }
            BindingPattern::Alphanum(sp) => {
                let vn = anumspan_to_str(sp);
                let Some(disc) = edef.discriminant_of(vn) else {
                    ctx.db.push_diag(
                        Diag::error(
                            ctx.db.span_of(sp),
                            format!("`{}` is not a variant of `{}`", vn, edef.name),
                        )
                        .with_note(format!("variants of `{}` are: {}", edef.name, known_variants())),
                    );
                    return None;
                };
                if edef.payload_of(vn).is_some() {
                    ctx.db.err_span(
                        ctx.db.span_of(sp),
                        format!("variant `{}` carries a payload; bind or discard it (`.{} _ =>`)", vn, vn),
                    );
                    return None;
                }
                if !covered.insert(vn.to_string()) {
                    ctx.db.err_span(ctx.db.span_of(sp), format!("`{}` is matched twice", vn));
                    return None;
                }
                labels = Some(vec![disc]);
            }
            BindingPattern::EnumCase { base: case_name, subbinding } => {
                let vn = anumspan_to_str(case_name);
                let cspan = ctx.db.span_of(case_name);
                let Some(disc) = edef.discriminant_of(vn) else {
                    ctx.db.push_diag(
                        Diag::error(cspan, format!("`{}` is not a variant of `{}`", vn, edef.name))
                            .with_note(format!("variants of `{}` are: {}", edef.name, known_variants())),
                    );
                    return None;
                };
                if !covered.insert(vn.to_string()) {
                    ctx.db.err_span(cspan, format!("`{}` is matched twice", vn));
                    return None;
                }
                match (edef.payload_of(vn), subbinding) {
                    (Some(pty), Some(sub)) => {
                        let sname = anumspan_to_str(sub).to_string();
                        if sname != "_" {
                            let pw = pty.bit_width();
                            let hi = edef.payload_width - 1;
                            let lo = edef.payload_width - pw;
                            payload_bind = Some((sname, ctx.db.span_of(sub), hi, lo, pty.clone()));
                        }
                    }
                    (Some(_), None) => {
                        ctx.db.err_span(
                            cspan,
                            format!("variant `{}` carries a payload; write `.{} x =>` or `.{} _ =>`", vn, vn, vn),
                        );
                        return None;
                    }
                    (None, Some(sub)) => {
                        ctx.db.err_span(
                            ctx.db.span_of(sub),
                            format!("`{}` carries no payload to bind", vn),
                        );
                        return None;
                    }
                    (None, None) => {}
                }
                labels = Some(vec![disc]);
            }
            BindingPattern::AnyOf(ps) => {
                let mut discs = Vec::with_capacity(ps.len());
                for sub_p in ps {
                    let (vn, vspan, subbind, is_bare) = match sub_p {
                        BindingPattern::Alphanum(sp) => {
                            (anumspan_to_str(sp), ctx.db.span_of(sp), None, true)
                        }
                        BindingPattern::EnumCase { base: case_name, subbinding } => {
                            (anumspan_to_str(case_name), ctx.db.span_of(case_name), subbinding.as_ref(), false)
                        }
                        _ => {
                            ctx.db.err_span(pat_span, "nested or-pattern is not supported");
                            return None;
                        }
                    };
                    if is_bare && (vn == "_" || edef.discriminant_of(vn).is_none()) {
                        ctx.db.err_span(
                            vspan,
                            "cannot mix a catch-all binding with variants in an `|` pattern",
                        );
                        return None;
                    }
                    let Some(disc) = edef.discriminant_of(vn) else {
                        ctx.db.push_diag(
                            Diag::error(vspan, format!("`{}` is not a variant of `{}`", vn, edef.name))
                                .with_note(format!("variants of `{}` are: {}", edef.name, known_variants())),
                        );
                        return None;
                    };
                    if let Some(sb) = subbind
                        && anumspan_to_str(sb) != "_"
                    {
                        ctx.db.err_span(ctx.db.span_of(sb), "cannot bind a payload inside an `|` or-pattern");
                        return None;
                    }
                    if !covered.insert(vn.to_string()) {
                        ctx.db.err_span(vspan, format!("`{}` is matched twice", vn));
                        return None;
                    }
                    discs.push(disc);
                }
                labels = Some(discs);
            }
        }

        if is_unreach && labels.is_some() {
            ctx.db.err_span(pat_span, "`@unreachable` belongs on a `_` arm");
            return None;
        }

        ctx.push_scope();
        let hir_bind = payload_bind.map(|(bn, bsp, hi, lo, pty)| {
            let lid = ctx.bind_local(bn, pty.clone(), false, false, bsp);
            (lid, hi, lo, pty)
        });
        let mut arm_body = Vec::new();
        let ok = if is_unreach {
            Some(())
        } else {
            check_branch(ctx, &arm.rhs, &mut arm_body)
        };
        ctx.pop_scope();
        ok?;

        arms.push(HirMatchArm {
            labels,
            payload_bind: hir_bind,
            is_unreachable: is_unreach,
            body: arm_body,
            span: pat_span,
        });
    }

    if !catch_all_seen {
        let missing: Vec<&str> = edef
            .variants
            .iter()
            .filter(|(vn, _)| !covered.contains(vn))
            .map(|(vn, _)| vn.as_str())
            .collect();
        if !missing.is_empty() {
            let err_span = first_pattern_span(ctx.db.map, &m.cases[0].binding_patterns[0])
                .unwrap_or(span);
            ctx.db.push_diag(
                Diag::error(
                    err_span,
                    format!("`match` on `{}` does not cover {}", edef.name, missing.join(", ")),
                )
                .with_note("an unhandled variant would infer a latch; cover every variant or add a `_ =>` arm"),
            );
            return None;
        }
    }

    out.push(HirStmt::Match {
        scrutinee,
        tag_hi,
        tag_lo,
        tag_width,
        arms,
        span,
    });
    Some(())
}

fn expr_contains_blocking_op(e: &PrecResExpr) -> bool {
    match e {
        PrecResExpr::Call { base, args } => {
            if matches!(
                &**base,
                PrecResExpr::Builtin(BuiltinOp::BlockingRecieve | BuiltinOp::BlockingSend)
            ) {
                return true;
            }
            expr_contains_blocking_op(base) || args.iter().any(expr_contains_blocking_op)
        }
        PrecResExpr::FieldAccess { base, .. }
        | PrecResExpr::Path { base, .. }
        | PrecResExpr::Turbofish { base, .. } => expr_contains_blocking_op(base),
        PrecResExpr::SubscriptAccess(s) => {
            expr_contains_blocking_op(&s.base) || expr_contains_blocking_op(&s.index)
        }
        PrecResExpr::Splice(ps) => ps.iter().any(expr_contains_blocking_op),
        PrecResExpr::Span(sp) => {
            expr_contains_blocking_op(&sp.left) || expr_contains_blocking_op(&sp.right)
        }
        PrecResExpr::TryCast { arg, .. } => expr_contains_blocking_op(arg),
        _ => false,
    }
}

fn first_pattern_span(map: &SourceMap, pat: &BindingPattern) -> Option<Span> {
    match pat {
        BindingPattern::Alphanum(s) => Some(map.span_of(s)),
        BindingPattern::EnumCase { base: case_name, .. } => Some(map.span_of(case_name)),
        BindingPattern::AnyOf(ps) => ps.first().and_then(|p| first_pattern_span(map, p)),
    }
}

// ---- `for` Loop Unrolling in `typeck` ------------------------------------

fn check_for_loop(
    ctx: &mut TypeckCtx,
    fl: &crate::parse::ForLoopStmt,
    span: Span,
    out: &mut Vec<HirStmt>,
) -> Option<()> {
    let bspan = ctx.db.span_of(&fl.binding);
    let bname = anumspan_to_str(&fl.binding).to_string();
    let lconsts = ctx.local_consts_snapshot();

    let (lo, hi) = match &fl.target {
        PrecResExpr::Span(sp) => {
            if !typeck_expr::is_pure_const_syntax(ctx, &sp.left)
                || !typeck_expr::is_pure_const_syntax(ctx, &sp.right)
            {
                ctx.db.push_diag(
                    Diag::error(bspan, "this `for` bound is not known at compile time")
                        .with_note("a `for` is unrolled, so its bounds must be compile-time constants"),
                );
                return None;
            }
            let lo = ctx.db.eval_const_u128(&sp.left, &ctx.genv, &lconsts, bspan)?;
            let hi = ctx.db.eval_const_u128(&sp.right, &ctx.genv, &lconsts, bspan)?;
            if hi < lo {
                ctx.db.push_diag(
                    Diag::error(bspan, format!("this range runs backwards: `{}..{}`", lo, hi))
                        .with_note("a `for` range is half-open and counts up"),
                );
                return None;
            }
            (lo, hi)
        }
        PrecResExpr::Ref(r) => {
            if let Some((_, _, len, _, _)) = ctx.resolve_mem_ref(&PrecResExpr::Ref(r.clone())) {
                (0, len as u128)
            } else {
                ctx.db.push_diag(
                    Diag::error(bspan, "a `for` iterates a range or an array")
                        .with_note("write `for i in 0..n`, or name an array to walk its indices"),
                );
                return None;
            }
        }
        _ => {
            ctx.db.push_diag(
                Diag::error(bspan, "a `for` iterates a range or an array")
                    .with_note("write `for i in 0..n`, or name an array to walk its indices"),
            );
            return None;
        }
    };

    if hi.saturating_sub(lo) > MAX_FOR_TRIP {
        ctx.db.push_diag(
            Diag::error(bspan, format!("this `for` would unroll {} times", hi - lo))
                .with_note(format!(
                    "a `for` is unrolled, so every iteration is its own logic; the limit is {}",
                    MAX_FOR_TRIP
                )),
        );
        return None;
    }

    let body_stmts = match &fl.body {
        PrecResExpr::StmtBlock(b) => b.components.as_slice(),
        _ => {
            ctx.db.err_span(span, "a `for` needs an indented body");
            return None;
        }
    };

    if raw_stmts_need_states(ctx, body_stmts) {
        ctx.db.err_span(
            bspan,
            "a `for` body must be combinational; blocking transfers, synchronous reads, `loop`, and `break` require an explicit process loop",
        );
        return None;
    }

    let mut unrolled = Vec::new();
    for i in lo..hi {
        ctx.push_scope();
        ctx.insert_scope(bname.clone(), ScopeBinding::Const(ConstVal::unsized_uint(i)));
        let r = check_stmts(ctx, body_stmts, &mut unrolled);
        ctx.pop_scope();
        r?;
    }
    if hir_stmts_need_states(ctx, &unrolled) {
        ctx.db.err_span(
            bspan,
            "a `for` body must be combinational; blocking transfers, synchronous reads, `loop`, and `break` require an explicit process loop",
        );
        return None;
    }
    out.extend(unrolled);
    Some(())
}

fn raw_stmts_need_states(ctx: &TypeckCtx, stmts: &[PrecResInnerStmt]) -> bool {
    stmts.iter().any(|s| match s {
        PrecResInnerStmt::Loop(_) | PrecResInnerStmt::Break => true,
        PrecResInnerStmt::VarDecl(v) => v.assign_val.as_ref().is_some_and(|e| raw_expr_needs_states(ctx, e)),
        PrecResInnerStmt::AssignStmt(a) => raw_expr_needs_states(ctx, &a.rvalue),
        PrecResInnerStmt::CallStmt(c) => {
            matches!(c.base, PrecResExpr::Builtin(BuiltinOp::BlockingSend | BuiltinOp::BlockingRecieve))
                || raw_expr_needs_states(ctx, &c.base)
                || c.args.iter().any(|a| raw_expr_needs_states(ctx, a))
        }
        PrecResInnerStmt::IfThenElse(i) => {
            raw_expr_needs_states(ctx, &i.condition)
                || raw_expr_needs_states(ctx, &i.then_case)
                || i.else_case.as_ref().is_some_and(|e| raw_expr_needs_states(ctx, e))
        }
        PrecResInnerStmt::MatchStmt(m) => {
            m.scrutinees.iter().any(|e| raw_expr_needs_states(ctx, e))
                || m.cases.iter().any(|c| raw_expr_needs_states(ctx, &c.rhs))
        }
        PrecResInnerStmt::ForLoop(f) => raw_expr_needs_states(ctx, &f.body),
        PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => raw_expr_needs_states(ctx, e),
        PrecResInnerStmt::ConstDecl(_) | PrecResInnerStmt::ReturnStmt(None) => false,
    })
}

fn raw_expr_needs_states(ctx: &TypeckCtx, expr: &PrecResExpr) -> bool {
    match expr {
        PrecResExpr::StmtBlock(b) => raw_stmts_need_states(ctx, &b.components),
        PrecResExpr::Call { base, args } => {
            matches!(&**base, PrecResExpr::Builtin(BuiltinOp::BlockingSend | BuiltinOp::BlockingRecieve))
                || raw_expr_needs_states(ctx, base)
                || args.iter().any(|a| raw_expr_needs_states(ctx, a))
        }
        PrecResExpr::SubscriptAccess(s) => {
            if let Some((_, _, _, kind, _)) = ctx.resolve_mem_ref(&s.base)
                && !kind.reads_async()
            {
                return true;
            }
            raw_expr_needs_states(ctx, &s.base) || raw_expr_needs_states(ctx, &s.index)
        }
        PrecResExpr::FieldAccess { base, .. }
        | PrecResExpr::Path { base, .. }
        | PrecResExpr::Turbofish { base, .. } => raw_expr_needs_states(ctx, base),
        PrecResExpr::Splice(ps) => ps.iter().any(|p| raw_expr_needs_states(ctx, p)),
        PrecResExpr::Span(s) => {
            raw_expr_needs_states(ctx, &s.left) || raw_expr_needs_states(ctx, &s.right)
        }
        PrecResExpr::TryCast { arg, .. } => raw_expr_needs_states(ctx, arg),
        _ => false,
    }
}

fn hir_stmts_need_states(ctx: &TypeckCtx, stmts: &[HirStmt]) -> bool {
    stmts.iter().any(|s| match s {
        HirStmt::BlockingRecv { .. }
        | HirStmt::BlockingSend { .. }
        | HirStmt::Loop { .. }
        | HirStmt::Break { .. } => true,
        HirStmt::Bind { init, .. }
        | HirStmt::Assign { rvalue: init, .. }
        | HirStmt::EffectExpr { expr: init, .. } => hir_expr_needs_states(ctx, init),
        HirStmt::PriorityEnc { mask, .. } => hir_expr_needs_states(ctx, mask),
        HirStmt::TryCast { arg, .. } => hir_expr_needs_states(ctx, arg),
        HirStmt::Return { value: Some(e), .. } => hir_expr_needs_states(ctx, e),
        HirStmt::If { cond, then_body, else_body, .. } => {
            hir_expr_needs_states(ctx, cond)
                || hir_stmts_need_states(ctx, then_body)
                || hir_stmts_need_states(ctx, else_body)
        }
        HirStmt::Match { scrutinee, arms, .. } => {
            hir_expr_needs_states(ctx, scrutinee)
                || arms.iter().any(|a| hir_stmts_need_states(ctx, &a.body))
        }
        HirStmt::For { body, .. } => hir_stmts_need_states(ctx, body),
        HirStmt::Assert { cond, .. } => hir_expr_needs_states(ctx, cond),
        HirStmt::CallMulti { args, .. } | HirStmt::StateCallStmt { args, .. } => {
            args.iter().any(|a| match a {
                crate::hir::HirCallArg::In(e) | crate::hir::HirCallArg::InOut { read: e, .. } => {
                    hir_expr_needs_states(ctx, e)
                }
            })
        }
        HirStmt::TryRecv { .. } | HirStmt::Peek { .. } | HirStmt::Return { value: None, .. } => {
            false
        }
    })
}

fn hir_expr_needs_states(ctx: &TypeckCtx, e: &crate::hir::HirExpr) -> bool {
    use crate::hir::{HirExprKind, HirMemRef};
    match &e.kind {
        HirExprKind::MemRead { mem, index } => {
            let sync = match mem {
                HirMemRef::Direct(mid) => !ctx.mems[mid.0 as usize].kind.reads_async(),
                HirMemRef::StateField { receiver, field_ix } => {
                    match &ctx.db.state_def(receiver.state_id).fields[*field_ix].kind {
                        HirStateFieldKind::Mem { kind, .. } => !kind.reads_async(),
                        _ => false,
                    }
                }
            };
            sync || hir_expr_needs_states(ctx, index)
        }
        HirExprKind::Un { arg, .. }
        | HirExprKind::Slice { arg, .. }
        | HirExprKind::Field { base: arg, .. }
        | HirExprKind::ZExt { arg, .. }
        | HirExprKind::SExt { arg, .. }
        | HirExprKind::Trunc { arg, .. }
        | HirExprKind::Cast { arg }
        | HirExprKind::Repeat { arg, .. }
        | HirExprKind::Popcount { mask: arg } => hir_expr_needs_states(ctx, arg),
        HirExprKind::Bin { lhs, rhs, .. }
        | HirExprKind::Cmp { lhs, rhs, .. }
        | HirExprKind::Pow { lhs, rhs }
        | HirExprKind::DynSlice { arg: lhs, base: rhs, .. }
        | HirExprKind::ArrayIndex { base: lhs, index: rhs, .. }
        | HirExprKind::OneHotMux { mask: lhs, array: rhs } => {
            hir_expr_needs_states(ctx, lhs) || hir_expr_needs_states(ctx, rhs)
        }
        HirExprKind::Select { cond, then_val, else_val } => {
            hir_expr_needs_states(ctx, cond)
                || hir_expr_needs_states(ctx, then_val)
                || hir_expr_needs_states(ctx, else_val)
        }
        HirExprKind::Concat(ps) | HirExprKind::Call { args: ps, .. } => {
            ps.iter().any(|p| hir_expr_needs_states(ctx, p))
        }
        HirExprKind::StateCall { args, .. } => args.iter().any(|p| hir_expr_needs_states(ctx, p)),
        HirExprKind::TrySend { value, .. } => hir_expr_needs_states(ctx, value),
        HirExprKind::Const(_)
        | HirExprKind::Uninit
        | HirExprKind::Local(_)
        | HirExprKind::Reg(_)
        | HirExprKind::StateField { .. }
        | HirExprKind::DropPipe { .. } => false,
    }
}

// ---- Exhaustive Return Check & Span Helpers ------------------------------

fn stmts_definitely_return(stmts: &[HirStmt]) -> bool {
    for st in stmts {
        match st {
            HirStmt::Return { .. } => return true,
            HirStmt::If { then_body, else_body, .. } => {
                if !else_body.is_empty()
                    && stmts_definitely_return(then_body)
                    && stmts_definitely_return(else_body)
                {
                    return true;
                }
            }
            HirStmt::Match { arms, .. }
                if !arms.is_empty()
                    && arms
                        .iter()
                        .all(|a| a.is_unreachable || stmts_definitely_return(&a.body)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

pub fn expr_span(map: &SourceMap, expr: &PrecResExpr) -> Span {
    expr_anchor(expr)
        .map(|a| map.span_of(&a))
        .unwrap_or(Span::new(0, 0))
}

pub(crate) fn expr_anchor(expr: &PrecResExpr) -> Option<AlphanumSpan> {
    match expr {
        PrecResExpr::Ref(n) | PrecResExpr::DotVariant(n) => Some(n.clone()),
        PrecResExpr::FieldAccess { field_name, .. } | PrecResExpr::Path { member: field_name, .. } => {
            Some(field_name.clone())
        }
        PrecResExpr::Turbofish { base, .. } => expr_anchor(base),
        PrecResExpr::Call { base, args } => {
            expr_anchor(base).or_else(|| args.iter().find_map(expr_anchor))
        }
        PrecResExpr::SubscriptAccess(s) => expr_anchor(&s.base).or_else(|| expr_anchor(&s.index)),
        PrecResExpr::Splice(ps) => ps.iter().find_map(expr_anchor),
        PrecResExpr::Span(s) => expr_anchor(&s.left).or_else(|| expr_anchor(&s.right)),
        PrecResExpr::TryCast { arg, .. } => expr_anchor(arg),
        PrecResExpr::StmtBlock(b) => b.components.iter().find_map(stmt_anchor),
        _ => None,
    }
}

fn stmt_anchor(stmt: &PrecResInnerStmt) -> Option<AlphanumSpan> {
    match stmt {
        PrecResInnerStmt::VarDecl(d) => Some(d.head_name()),
        PrecResInnerStmt::ConstDecl(c) => Some(c.name.clone()),
        PrecResInnerStmt::AssignStmt(a) => expr_anchor(&a.lvalue),
        PrecResInnerStmt::CallStmt(c) => {
            expr_anchor(&c.base).or_else(|| c.args.iter().find_map(expr_anchor))
        }
        PrecResInnerStmt::IfThenElse(i) => expr_anchor(&i.condition),
        PrecResInnerStmt::MatchStmt(m) => m.scrutinees.iter().find_map(expr_anchor),
        PrecResInnerStmt::ForLoop(f) => Some(f.binding.clone()),
        PrecResInnerStmt::Loop(l) => expr_anchor(&l.repeat_expr),
        PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => expr_anchor(e),
        PrecResInnerStmt::Break | PrecResInnerStmt::ReturnStmt(None) => None,
    }
}

fn stmt_span(map: &SourceMap, stmt: &PrecResInnerStmt) -> Option<Span> {
    stmt_anchor(stmt).map(|a| map.span_of(&a))
}

fn compound_op(kind: AssignStmtKind) -> Option<BuiltinOp> {
    Some(match kind {
        AssignStmtKind::AddAssign => BuiltinOp::Add,
        AssignStmtKind::SubAssign => BuiltinOp::Sub,
        AssignStmtKind::MulAssign => BuiltinOp::Mul,
        AssignStmtKind::DivAssign => BuiltinOp::Div,
        AssignStmtKind::ModAssign => BuiltinOp::Mod,
        AssignStmtKind::AndAssign => BuiltinOp::And,
        AssignStmtKind::OrAssign => BuiltinOp::Or,
        AssignStmtKind::XorAssign => BuiltinOp::Xor,
        AssignStmtKind::ShlAssign => BuiltinOp::Shl,
        AssignStmtKind::ShrAssign => BuiltinOp::Shr,
        AssignStmtKind::PlainAssign | AssignStmtKind::InvertAssign => return None,
    })
}

fn compound_spelling(kind: AssignStmtKind) -> &'static str {
    match kind {
        AssignStmtKind::AddAssign => "+=",
        AssignStmtKind::SubAssign => "-=",
        AssignStmtKind::MulAssign => "*=",
        AssignStmtKind::DivAssign => "/=",
        AssignStmtKind::ModAssign => "%=",
        AssignStmtKind::AndAssign => "&=",
        AssignStmtKind::OrAssign => "|=",
        AssignStmtKind::XorAssign => "^=",
        AssignStmtKind::ShlAssign => "<<=",
        AssignStmtKind::ShrAssign => ">>=",
        AssignStmtKind::InvertAssign => "~=",
        AssignStmtKind::PlainAssign => "=",
    }
}
