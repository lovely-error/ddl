//! Typed stateful container (`state`) flattening and hygienic method inlining.
//!
//! Operates directly on `HirProgram` after `sema`/`typeck` and before hardware
//! IR lowering (`ir*`). Every `var s: SomeState` on a `process` or `sequence`
//! is recursively flattened into `{var}__{field}` (`HirReg` / `HirMem`),
//! preserving each field's original source `Span` and evaluated `BitVal` reset.
//! Every `StateCall` / `StateCallStmt` is hygienically inlined using fresh
//! `LocalId`s in the caller's `locals` table — with zero string-renaming hacks.
//!
//! Downstream hardware passes (`ir`, `ir_fsm`, `ir_pipe`) therefore see only
//! concrete `RegId`, `MemId`, `LocalId`, and standard control flow.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::bitval::{BitVal, ConstVal};
use crate::diag::{Diag, DiagSink, Span};
use crate::hir::{
    HirCallArg, HirExpr, HirExprKind, HirLocal, HirLvalue, HirLvalueBase, HirLvalueStep,
    HirMatchArm, HirMem, HirMemRef, HirProcess, HirProgram, HirReg, HirSequence,
    HirStateCallDest, HirStateDef, HirStateFieldKind, HirStateMethod, HirStateRef, HirStateRoot,
    HirStateVar, HirStmt, LocalId, MemId, ParamDir, RegId, StateId, StateMethodId, StateVarId,
};
use crate::ir::UnOp;
use crate::ty::{MemKind, Ty};

const MAX_INLINE_DEPTH: usize = 32;

/// Flattens all `state` containers and inlines all `state` method calls across
/// every `process` and `sequence` in `program`.
pub fn flatten_program(mut program: HirProgram, sink: &mut DiagSink) -> HirProgram {
    let states: HashMap<StateId, HirStateDef> = program
        .states
        .iter()
        .cloned()
        .map(|s| (s.id, s))
        .collect();
    let methods: HashMap<StateMethodId, HirStateMethod> = program
        .state_methods
        .iter()
        .cloned()
        .map(|m| (m.id, m))
        .collect();

    // Emit non-fatal timing warnings before flattening/inlining erases the
    // original receiver names and method boundaries.
    warn_chained_state_calls(&program, &states, &methods, sink);

    let any_state_vars = program.procs.iter().any(|p| !p.state_vars.is_empty())
        || program.seqs.iter().any(|s| !s.state_vars.is_empty());
    if !any_state_vars {
        program.states.clear();
        program.state_methods.clear();
        return program;
    }

    for proc in &mut program.procs {
        if !proc.state_vars.is_empty() {
            flatten_process(proc, &states, &methods, sink);
        }
    }
    for seq in &mut program.seqs {
        if !seq.state_vars.is_empty() {
            flatten_sequence(seq, &states, &methods, sink);
        }
    }

    program.states.clear();
    program.state_methods.clear();
    program
}

// ---- Chained Same-Cycle `state` Method Timing Warning --------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ChainRoot {
    Var(StateVarId),
    SelfParam,
}

type LeafKey = (ChainRoot, Vec<usize>);

#[derive(Debug, Clone)]
struct PriorMutation {
    recv_name: String,
    method_name: String,
    span: Span,
}

type MutMap = BTreeMap<LeafKey, PriorMutation>;

#[derive(Debug, Clone, Default)]
struct MethodFootprint {
    /// Leaf field paths relative to `self` (`[sub_state_ix..., leaf_field_ix]`)
    /// read by this method (including transitive helper calls on `self`).
    reads: BTreeSet<Vec<usize>>,
    /// Leaf field paths relative to `self` (`[sub_state_ix..., leaf_field_ix]`)
    /// written by this method (including transitive helper calls on `self`).
    writes: BTreeSet<Vec<usize>>,
}

fn compute_all_footprints(
    methods: &HashMap<StateMethodId, HirStateMethod>,
) -> HashMap<StateMethodId, MethodFootprint> {
    let mut cache: HashMap<StateMethodId, MethodFootprint> = HashMap::new();
    let mut visiting: HashSet<StateMethodId> = HashSet::new();
    let mut ids: Vec<StateMethodId> = methods.keys().copied().collect();
    ids.sort_by_key(|id| id.0);
    for id in ids {
        compute_method_footprint(id, methods, &mut cache, &mut visiting);
    }
    cache
}

fn compute_method_footprint(
    method_id: StateMethodId,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    cache: &mut HashMap<StateMethodId, MethodFootprint>,
    visiting: &mut HashSet<StateMethodId>,
) -> MethodFootprint {
    if let Some(cached) = cache.get(&method_id) {
        return cached.clone();
    }
    if !visiting.insert(method_id) {
        return MethodFootprint::default();
    }
    let mut fp = MethodFootprint::default();
    if let Some(method) = methods.get(&method_id) {
        collect_fp_stmts(&method.body, methods, cache, visiting, &mut fp);
    }
    visiting.remove(&method_id);
    cache.insert(method_id, fp.clone());
    fp
}

fn push_self_leaf(receiver: &HirStateRef, field_ix: usize, set: &mut BTreeSet<Vec<usize>>) {
    if receiver.root != HirStateRoot::SelfParam {
        return;
    }
    let mut path = receiver.sub_path.clone();
    path.push(field_ix);
    set.insert(path);
}

fn propagate_callee_fp(
    receiver: &HirStateRef,
    callee_id: StateMethodId,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    cache: &mut HashMap<StateMethodId, MethodFootprint>,
    visiting: &mut HashSet<StateMethodId>,
    out: &mut MethodFootprint,
) {
    if receiver.root != HirStateRoot::SelfParam {
        return;
    }
    let sub = compute_method_footprint(callee_id, methods, cache, visiting);
    for r in &sub.reads {
        let mut full = receiver.sub_path.clone();
        full.extend_from_slice(r);
        out.reads.insert(full);
    }
    for w in &sub.writes {
        let mut full = receiver.sub_path.clone();
        full.extend_from_slice(w);
        out.writes.insert(full);
    }
}

fn collect_fp_lvalue(
    lv: &HirLvalue,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    cache: &mut HashMap<StateMethodId, MethodFootprint>,
    visiting: &mut HashSet<StateMethodId>,
    fp: &mut MethodFootprint,
) {
    match &lv.base {
        HirLvalueBase::StateField { receiver, field_ix } => {
            push_self_leaf(receiver, *field_ix, &mut fp.writes);
            // Partial update (`self.arr[i] = v` or `self.s.f = v`) preserves
            // untouched bits/elements, so it also reads the leaf register.
            if !lv.steps.is_empty() {
                push_self_leaf(receiver, *field_ix, &mut fp.reads);
            }
        }
        HirLvalueBase::Mem(HirMemRef::StateField { receiver, field_ix }) => {
            push_self_leaf(receiver, *field_ix, &mut fp.writes);
        }
        HirLvalueBase::Local(_)
        | HirLvalueBase::Reg(_)
        | HirLvalueBase::Mem(HirMemRef::Direct(_)) => {}
    }
    for st in &lv.steps {
        if let HirLvalueStep::DynIndex { index, .. } = st {
            collect_fp_expr(index, methods, cache, visiting, fp);
        }
    }
}

fn collect_fp_call_arg(
    arg: &HirCallArg,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    cache: &mut HashMap<StateMethodId, MethodFootprint>,
    visiting: &mut HashSet<StateMethodId>,
    fp: &mut MethodFootprint,
) {
    match arg {
        HirCallArg::In(e) => collect_fp_expr(e, methods, cache, visiting, fp),
        HirCallArg::InOut { read, target } => {
            collect_fp_expr(read, methods, cache, visiting, fp);
            collect_fp_lvalue(target, methods, cache, visiting, fp);
        }
    }
}

fn collect_fp_stmts(
    stmts: &[HirStmt],
    methods: &HashMap<StateMethodId, HirStateMethod>,
    cache: &mut HashMap<StateMethodId, MethodFootprint>,
    visiting: &mut HashSet<StateMethodId>,
    fp: &mut MethodFootprint,
) {
    for stmt in stmts {
        match stmt {
            HirStmt::Bind { init, .. }
            | HirStmt::BlockingSend { value: init, .. }
            | HirStmt::PriorityEnc { mask: init, .. }
            | HirStmt::TryCast { arg: init, .. }
            | HirStmt::EffectExpr { expr: init, .. }
            | HirStmt::Assert { cond: init, .. } => {
                collect_fp_expr(init, methods, cache, visiting, fp);
            }
            HirStmt::CallMulti { args, assign_dest, .. } => {
                for a in args {
                    collect_fp_call_arg(a, methods, cache, visiting, fp);
                }
                if let Some(lv) = assign_dest {
                    collect_fp_lvalue(lv, methods, cache, visiting, fp);
                }
            }
            HirStmt::StateCallStmt { receiver, method, args, dest, .. } => {
                for a in args {
                    collect_fp_call_arg(a, methods, cache, visiting, fp);
                }
                if let HirStateCallDest::Assign(lv) = dest {
                    collect_fp_lvalue(lv, methods, cache, visiting, fp);
                }
                propagate_callee_fp(receiver, *method, methods, cache, visiting, fp);
            }
            HirStmt::Assign { lvalue, rvalue, .. } => {
                collect_fp_lvalue(lvalue, methods, cache, visiting, fp);
                collect_fp_expr(rvalue, methods, cache, visiting, fp);
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                collect_fp_expr(cond, methods, cache, visiting, fp);
                collect_fp_stmts(then_body, methods, cache, visiting, fp);
                collect_fp_stmts(else_body, methods, cache, visiting, fp);
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                collect_fp_expr(scrutinee, methods, cache, visiting, fp);
                for arm in arms {
                    collect_fp_stmts(&arm.body, methods, cache, visiting, fp);
                }
            }
            HirStmt::For { lo, hi, body, .. } => {
                if *hi > *lo {
                    collect_fp_stmts(body, methods, cache, visiting, fp);
                }
            }
            HirStmt::Loop { body, .. } => {
                collect_fp_stmts(body, methods, cache, visiting, fp);
            }
            HirStmt::Return { value: Some(v), .. } => {
                collect_fp_expr(v, methods, cache, visiting, fp);
            }
            HirStmt::Return { value: None, .. }
            | HirStmt::BlockingRecv { .. }
            | HirStmt::TryRecv { .. }
            | HirStmt::Peek { .. }
            | HirStmt::Break { .. } => {}
        }
    }
}

fn collect_fp_expr(
    expr: &HirExpr,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    cache: &mut HashMap<StateMethodId, MethodFootprint>,
    visiting: &mut HashSet<StateMethodId>,
    fp: &mut MethodFootprint,
) {
    match &expr.kind {
        HirExprKind::StateField { receiver, field_ix } => {
            push_self_leaf(receiver, *field_ix, &mut fp.reads);
        }
        HirExprKind::MemRead { mem, index } => {
            if let HirMemRef::StateField { receiver, field_ix } = mem {
                push_self_leaf(receiver, *field_ix, &mut fp.reads);
            }
            collect_fp_expr(index, methods, cache, visiting, fp);
        }
        HirExprKind::StateCall { receiver, method, args } => {
            for a in args {
                collect_fp_expr(a, methods, cache, visiting, fp);
            }
            propagate_callee_fp(receiver, *method, methods, cache, visiting, fp);
        }
        HirExprKind::Bin { lhs, rhs, .. }
        | HirExprKind::Pow { lhs, rhs }
        | HirExprKind::Cmp { lhs, rhs, .. } => {
            collect_fp_expr(lhs, methods, cache, visiting, fp);
            collect_fp_expr(rhs, methods, cache, visiting, fp);
        }
        HirExprKind::Un { arg, .. }
        | HirExprKind::Slice { arg, .. }
        | HirExprKind::Field { base: arg, .. }
        | HirExprKind::Repeat { arg, .. }
        | HirExprKind::ZExt { arg, .. }
        | HirExprKind::SExt { arg, .. }
        | HirExprKind::Trunc { arg, .. }
        | HirExprKind::Cast { arg }
        | HirExprKind::Popcount { mask: arg }
        | HirExprKind::TrySend { value: arg, .. } => {
            collect_fp_expr(arg, methods, cache, visiting, fp);
        }
        HirExprKind::DynSlice { arg, base, .. } => {
            collect_fp_expr(arg, methods, cache, visiting, fp);
            collect_fp_expr(base, methods, cache, visiting, fp);
        }
        HirExprKind::ArrayIndex { base, index, .. } => {
            collect_fp_expr(base, methods, cache, visiting, fp);
            collect_fp_expr(index, methods, cache, visiting, fp);
        }
        HirExprKind::OneHotMux { mask, array } => {
            collect_fp_expr(mask, methods, cache, visiting, fp);
            collect_fp_expr(array, methods, cache, visiting, fp);
        }
        HirExprKind::Concat(ps) | HirExprKind::Call { args: ps, .. } => {
            for p in ps {
                collect_fp_expr(p, methods, cache, visiting, fp);
            }
        }
        HirExprKind::Select { cond, then_val, else_val } => {
            collect_fp_expr(cond, methods, cache, visiting, fp);
            collect_fp_expr(then_val, methods, cache, visiting, fp);
            collect_fp_expr(else_val, methods, cache, visiting, fp);
        }
        HirExprKind::Const(_)
        | HirExprKind::Uninit
        | HirExprKind::Local(_)
        | HirExprKind::Reg(_)
        | HirExprKind::DropPipe { .. } => {}
    }
}

fn warn_chained_state_calls(
    program: &HirProgram,
    states: &HashMap<StateId, HirStateDef>,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    sink: &mut DiagSink,
) {
    let footprints = compute_all_footprints(methods);
    let mut warned_spans: HashSet<Span> = HashSet::new();

    for m in &program.state_methods {
        let mut checker = ChainChecker {
            states,
            methods,
            footprints: &footprints,
            state_vars: &[],
            self_state_id: Some(m.state_id),
            sink,
            warned_spans: &mut warned_spans,
        };
        let mut mutated = MutMap::new();
        checker.check_stmts(&m.body, &mut mutated);
    }

    for proc in &program.procs {
        if proc.state_vars.is_empty() {
            continue;
        }
        let mut checker = ChainChecker {
            states,
            methods,
            footprints: &footprints,
            state_vars: &proc.state_vars,
            self_state_id: None,
            sink,
            warned_spans: &mut warned_spans,
        };
        let mut mutated = MutMap::new();
        checker.check_stmts(&proc.body, &mut mutated);
    }

    for seq in &program.seqs {
        if seq.state_vars.is_empty() {
            continue;
        }
        let mut checker = ChainChecker {
            states,
            methods,
            footprints: &footprints,
            state_vars: &seq.state_vars,
            self_state_id: None,
            sink,
            warned_spans: &mut warned_spans,
        };
        // Each `|||` stage in a `sequence` is a distinct clock cycle.
        for stage in &seq.stages {
            let mut mutated = MutMap::new();
            checker.check_stmts(stage, &mut mutated);
        }
    }
}

struct ChainChecker<'a, 'b> {
    states: &'a HashMap<StateId, HirStateDef>,
    methods: &'a HashMap<StateMethodId, HirStateMethod>,
    footprints: &'a HashMap<StateMethodId, MethodFootprint>,
    state_vars: &'a [HirStateVar],
    self_state_id: Option<StateId>,
    sink: &'a mut DiagSink<'b>,
    warned_spans: &'a mut HashSet<Span>,
}

fn chain_root_of(receiver: &HirStateRef) -> ChainRoot {
    match receiver.root {
        HirStateRoot::Var(id) => ChainRoot::Var(id),
        HirStateRoot::SelfParam => ChainRoot::SelfParam,
    }
}

fn merge_muts(mut a: MutMap, b: MutMap) -> MutMap {
    for (k, v) in b {
        a.entry(k)
            .and_modify(|cur| {
                if v.span.lo >= cur.span.lo {
                    *cur = v.clone();
                }
            })
            .or_insert(v);
    }
    a
}

fn stmts_always_exit(stmts: &[HirStmt]) -> bool {
    stmts.iter().any(|s| match s {
        HirStmt::Return { .. } | HirStmt::Break { .. } => true,
        HirStmt::If { then_body, else_body, .. } => {
            !else_body.is_empty()
                && stmts_always_exit(then_body)
                && stmts_always_exit(else_body)
        }
        HirStmt::Match { arms, .. } => {
            !arms.is_empty()
                && arms.iter().all(|a| a.is_unreachable || stmts_always_exit(&a.body))
        }
        _ => false,
    })
}

impl<'a, 'b> ChainChecker<'a, 'b> {
    fn format_path(&self, root: ChainRoot, path: &[usize]) -> String {
        let (mut name, mut cur_state) = match root {
            ChainRoot::Var(sv_id) => {
                let sv = &self.state_vars[sv_id.0 as usize];
                (sv.name.clone(), Some(sv.state_id))
            }
            ChainRoot::SelfParam => ("self".to_string(), self.self_state_id),
        };
        for &fix in path {
            if let Some(sid) = cur_state
                && let Some(sdef) = self.states.get(&sid)
                && let Some(field) = sdef.fields.get(fix)
            {
                name.push('.');
                name.push_str(&field.name);
                cur_state = match &field.kind {
                    HirStateFieldKind::SubState(sub_id) => Some(*sub_id),
                    _ => None,
                };
            }
        }
        name
    }

    fn format_field_list(&self, keys: &[LeafKey]) -> String {
        const MAX_LISTED: usize = 3;
        let mut parts: Vec<String> = keys
            .iter()
            .take(MAX_LISTED)
            .map(|(root, path)| format!("`{}`", self.format_path(*root, path)))
            .collect();
        if keys.len() > MAX_LISTED {
            parts.push(format!("... (+{} more)", keys.len() - MAX_LISTED));
        }
        parts.join(", ")
    }

    fn record_state_call(
        &mut self,
        receiver: &HirStateRef,
        method_id: StateMethodId,
        span: Span,
        mutated: &mut MutMap,
    ) {
        let Some(method) = self.methods.get(&method_id) else {
            return;
        };
        let Some(fp) = self.footprints.get(&method_id) else {
            return;
        };

        let root = chain_root_of(receiver);
        let recv_name = self.format_path(root, &receiver.sub_path);

        let qualify = |rel: &[usize]| -> LeafKey {
            let mut full = receiver.sub_path.clone();
            full.extend_from_slice(rel);
            (root, full)
        };

        let mut overlapping_keys: Vec<LeafKey> = Vec::new();
        let mut latest_prev: Option<PriorMutation> = None;
        for rel in fp.reads.union(&fp.writes) {
            let key = qualify(rel);
            if let Some(prev) = mutated.get(&key) {
                overlapping_keys.push(key);
                let replace = match &latest_prev {
                    None => true,
                    Some(cur) => prev.span.lo >= cur.span.lo,
                };
                if replace {
                    latest_prev = Some(prev.clone());
                }
            }
        }

        let is_mutating_call = method.self_mut && !fp.writes.is_empty();

        if let Some(prev) = latest_prev
            && self.warned_spans.insert(span)
        {
            let field_list = self.format_field_list(&overlapping_keys);
            let diag = if is_mutating_call {
                Diag::warning(
                    span,
                    format!(
                        "chained mutating state call `{}.{}(...)` after `{}.{}(...)` in the same cycle",
                        recv_name, method.name, prev.recv_name, prev.method_name
                    ),
                )
                .with_note(format!(
                    "both touch {}; sequential `inout self` calls on overlapping `state` fields stack their combinational logic in series; consider combining them into one parallel method or splitting across cycles",
                    field_list
                ))
            } else {
                Diag::warning(
                    span,
                    format!(
                        "state read `{}.{}(...)` follows mutating call `{}.{}(...)` in the same cycle",
                        recv_name, method.name, prev.recv_name, prev.method_name
                    ),
                )
                .with_note(format!(
                    "reads {} mutated earlier in the same cycle; reading a `state` field after mutating it chains the lookup behind the update mux network; consider reading before mutating with an explicit bypass",
                    field_list
                ))
            };
            self.sink.push(diag);
        }

        if method.is_proc {
            // A `proc` state method may cross clock cycles before returning.
            mutated.clear();
        } else if is_mutating_call {
            let pm = PriorMutation {
                recv_name,
                method_name: method.name.clone(),
                span,
            };
            for rel in &fp.writes {
                mutated.insert(qualify(rel), pm.clone());
            }
        }
    }

    fn check_stmts(&mut self, stmts: &[HirStmt], mutated: &mut MutMap) {
        for stmt in stmts {
            self.check_stmt(stmt, mutated);
            if matches!(stmt, HirStmt::Return { .. } | HirStmt::Break { .. }) {
                break;
            }
        }
    }

    fn check_stmt(&mut self, stmt: &HirStmt, mutated: &mut MutMap) {
        match stmt {
            HirStmt::Bind { init, .. } => self.check_expr(init, mutated),
            HirStmt::BlockingRecv { .. } => {
                mutated.clear();
            }
            HirStmt::BlockingSend { value, .. } => {
                self.check_expr(value, mutated);
                mutated.clear();
            }
            HirStmt::TryRecv { .. } | HirStmt::Peek { .. } | HirStmt::Break { .. } => {}
            HirStmt::PriorityEnc { mask, .. } => self.check_expr(mask, mutated),
            HirStmt::TryCast { arg, .. } => self.check_expr(arg, mutated),
            HirStmt::CallMulti { args, assign_dest, .. } => {
                for a in args {
                    self.check_call_arg(a, mutated);
                }
                if let Some(lv) = assign_dest {
                    self.check_lvalue(lv, mutated);
                }
            }
            HirStmt::StateCallStmt { receiver, method, args, dest, span } => {
                for a in args {
                    self.check_call_arg(a, mutated);
                }
                if let HirStateCallDest::Assign(lv) = dest {
                    self.check_lvalue(lv, mutated);
                }
                self.record_state_call(receiver, *method, *span, mutated);
            }
            HirStmt::Assign { lvalue, rvalue, .. } => {
                self.check_lvalue(lvalue, mutated);
                self.check_expr(rvalue, mutated);
            }
            HirStmt::EffectExpr { expr, .. } => self.check_expr(expr, mutated),
            HirStmt::If { cond, then_body, else_body, .. } => {
                self.check_expr(cond, mutated);
                let mut then_mut = mutated.clone();
                let mut else_mut = mutated.clone();
                self.check_stmts(then_body, &mut then_mut);
                self.check_stmts(else_body, &mut else_mut);
                let then_exits = stmts_always_exit(then_body);
                let else_exits = !else_body.is_empty() && stmts_always_exit(else_body);
                *mutated = match (then_exits, else_exits) {
                    (true, true) => MutMap::new(),
                    (true, false) => else_mut,
                    (false, true) => then_mut,
                    (false, false) => merge_muts(then_mut, else_mut),
                };
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                self.check_expr(scrutinee, mutated);
                if arms.is_empty() {
                    return;
                }
                let mut merged = MutMap::new();
                for arm in arms {
                    let mut arm_mut = mutated.clone();
                    self.check_stmts(&arm.body, &mut arm_mut);
                    if !arm.is_unreachable && !stmts_always_exit(&arm.body) {
                        merged = merge_muts(merged, arm_mut);
                    }
                }
                *mutated = merged;
            }
            HirStmt::For { lo, hi, body, .. } => {
                if *hi <= *lo {
                    return;
                }
                self.check_stmts(body, mutated);
                // A `for` loop with >= 2 iterations unrolls in the same cycle;
                // a second pass catches iteration-to-iteration chaining.
                if hi.saturating_sub(*lo) >= 2 {
                    self.check_stmts(body, mutated);
                }
            }
            HirStmt::Loop { body, .. } => {
                let mut loop_mut = MutMap::new();
                self.check_stmts(body, &mut loop_mut);
                mutated.clear();
            }
            HirStmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.check_expr(v, mutated);
                }
            }
            HirStmt::Assert { cond, .. } => self.check_expr(cond, mutated),
        }
    }

    fn check_call_arg(&mut self, arg: &HirCallArg, mutated: &mut MutMap) {
        match arg {
            HirCallArg::In(e) => self.check_expr(e, mutated),
            HirCallArg::InOut { read, target } => {
                self.check_expr(read, mutated);
                self.check_lvalue(target, mutated);
            }
        }
    }

    fn check_lvalue(&mut self, lv: &HirLvalue, mutated: &mut MutMap) {
        for st in &lv.steps {
            if let HirLvalueStep::DynIndex { index, .. } = st {
                self.check_expr(index, mutated);
            }
        }
    }

    fn check_expr(&mut self, expr: &HirExpr, mutated: &mut MutMap) {
        match &expr.kind {
            HirExprKind::StateCall { receiver, method, args } => {
                for a in args {
                    self.check_expr(a, mutated);
                }
                self.record_state_call(receiver, *method, expr.span, mutated);
            }
            HirExprKind::MemRead { index, .. } => self.check_expr(index, mutated),
            HirExprKind::Bin { lhs, rhs, .. }
            | HirExprKind::Pow { lhs, rhs }
            | HirExprKind::Cmp { lhs, rhs, .. } => {
                self.check_expr(lhs, mutated);
                self.check_expr(rhs, mutated);
            }
            HirExprKind::Un { arg, .. }
            | HirExprKind::Slice { arg, .. }
            | HirExprKind::Field { base: arg, .. }
            | HirExprKind::Repeat { arg, .. }
            | HirExprKind::ZExt { arg, .. }
            | HirExprKind::SExt { arg, .. }
            | HirExprKind::Trunc { arg, .. }
            | HirExprKind::Cast { arg }
            | HirExprKind::Popcount { mask: arg }
            | HirExprKind::TrySend { value: arg, .. } => self.check_expr(arg, mutated),
            HirExprKind::DynSlice { arg, base, .. } => {
                self.check_expr(arg, mutated);
                self.check_expr(base, mutated);
            }
            HirExprKind::ArrayIndex { base, index, .. } => {
                self.check_expr(base, mutated);
                self.check_expr(index, mutated);
            }
            HirExprKind::OneHotMux { mask, array } => {
                self.check_expr(mask, mutated);
                self.check_expr(array, mutated);
            }
            HirExprKind::Concat(ps) => {
                for p in ps {
                    self.check_expr(p, mutated);
                }
            }
            HirExprKind::Select { cond, then_val, else_val } => {
                self.check_expr(cond, mutated);
                self.check_expr(then_val, mutated);
                self.check_expr(else_val, mutated);
            }
            HirExprKind::Call { args, .. } => {
                for a in args {
                    self.check_expr(a, mutated);
                }
            }
            HirExprKind::Const(_)
            | HirExprKind::Uninit
            | HirExprKind::Local(_)
            | HirExprKind::Reg(_)
            | HirExprKind::StateField { .. }
            | HirExprKind::DropPipe { .. } => {}
        }
    }
}

// ---- Per-Module Flattening Context ---------------------------------------

#[derive(Debug, Clone, Copy)]
enum LeafSlot {
    Reg(RegId),
    Mem(MemId),
}

struct ModuleFlattener<'a, 'b> {
    states: &'a HashMap<StateId, HirStateDef>,
    methods: &'a HashMap<StateMethodId, HirStateMethod>,
    sink: &'a mut DiagSink<'b>,
    in_sequence: bool,
    regs: Vec<HirReg>,
    mems: Vec<HirMem>,
    locals: Vec<HirLocal>,
    used_rtl_names: HashSet<String>,
    /// `(state_var_id, path_of_field_indices_including_leaf) -> LeafSlot`.
    leaf_map: HashMap<(StateVarId, Vec<usize>), LeafSlot>,
    next_inline_id: usize,
    inline_depth: usize,
}

#[derive(Clone, Default)]
struct FrameCtx {
    /// Concrete `(StateVarId, sub_path)` bound to `self` inside a state method.
    current_self: Option<(StateVarId, Vec<usize>)>,
    /// Mapping from callee `LocalId` to freshly allocated caller `LocalId`.
    /// `None` at the top level of the enclosing `process`/`sequence`.
    local_map: Option<Vec<LocalId>>,
}

impl FrameCtx {
    fn map_local(&self, id: LocalId) -> LocalId {
        match &self.local_map {
            Some(map) => map[id.0 as usize],
            None => id,
        }
    }

    fn map_opt_local(&self, id: Option<LocalId>) -> Option<LocalId> {
        id.map(|l| self.map_local(l))
    }

    fn resolve_state_ref(&self, sref: &HirStateRef) -> (StateVarId, Vec<usize>) {
        match sref.root {
            HirStateRoot::Var(sv_id) => (sv_id, sref.sub_path.clone()),
            HirStateRoot::SelfParam => {
                let (sv_id, base_path) = self
                    .current_self
                    .as_ref()
                    .expect("SelfParam used outside a state method");
                let mut full = base_path.clone();
                full.extend_from_slice(&sref.sub_path);
                (*sv_id, full)
            }
        }
    }
}

fn flatten_process(
    proc: &mut HirProcess,
    states: &HashMap<StateId, HirStateDef>,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    sink: &mut DiagSink,
) {
    let mut used = HashSet::new();
    for p in &proc.pipes {
        used.insert(p.name.clone());
    }
    for r in &proc.regs {
        used.insert(r.name.clone());
    }
    for m in &proc.mems {
        used.insert(m.name.clone());
    }
    for l in &proc.locals {
        used.insert(l.rtl_name.clone());
    }

    let mut fl = ModuleFlattener {
        states,
        methods,
        sink,
        in_sequence: false,
        regs: std::mem::take(&mut proc.regs),
        mems: std::mem::take(&mut proc.mems),
        locals: std::mem::take(&mut proc.locals),
        used_rtl_names: used,
        leaf_map: HashMap::new(),
        next_inline_id: 0,
        inline_depth: 0,
    };

    let state_vars = std::mem::take(&mut proc.state_vars);
    fl.flatten_state_vars(&state_vars);

    let raw_body = std::mem::take(&mut proc.body);
    let ctx = FrameCtx::default();
    let new_body = fl.rewrite_stmts(&raw_body, &ctx);

    proc.regs = fl.regs;
    proc.mems = fl.mems;
    proc.locals = fl.locals;
    proc.body = new_body;
}

fn flatten_sequence(
    seq: &mut HirSequence,
    states: &HashMap<StateId, HirStateDef>,
    methods: &HashMap<StateMethodId, HirStateMethod>,
    sink: &mut DiagSink,
) {
    let mut used = HashSet::new();
    for p in &seq.pipes {
        used.insert(p.name.clone());
    }
    for r in &seq.regs {
        used.insert(r.name.clone());
    }
    for m in &seq.mems {
        used.insert(m.name.clone());
    }
    for l in &seq.locals {
        used.insert(l.rtl_name.clone());
    }

    let mut fl = ModuleFlattener {
        states,
        methods,
        sink,
        in_sequence: true,
        regs: std::mem::take(&mut seq.regs),
        mems: std::mem::take(&mut seq.mems),
        locals: std::mem::take(&mut seq.locals),
        used_rtl_names: used,
        leaf_map: HashMap::new(),
        next_inline_id: 0,
        inline_depth: 0,
    };

    let state_vars = std::mem::take(&mut seq.state_vars);
    fl.flatten_state_vars(&state_vars);

    let raw_stages = std::mem::take(&mut seq.stages);
    let ctx = FrameCtx::default();
    let mut new_stages = Vec::with_capacity(raw_stages.len());
    for stage in &raw_stages {
        new_stages.push(fl.rewrite_stmts(stage, &ctx));
    }

    seq.regs = fl.regs;
    seq.mems = fl.mems;
    seq.locals = fl.locals;
    seq.stages = new_stages;
}

impl<'a, 'b> ModuleFlattener<'a, 'b> {
    fn alloc_rtl_name(&mut self, preferred: &str) -> String {
        if self.used_rtl_names.insert(preferred.to_string()) {
            return preferred.to_string();
        }
        let mut suffix = 2usize;
        loop {
            let cand = format!("{}_{}", preferred, suffix);
            if self.used_rtl_names.insert(cand.clone()) {
                return cand;
            }
            suffix += 1;
        }
    }

    fn alloc_local(&mut self, name: String, rtl_base: &str, ty: Ty, is_mutable: bool, span: Span) -> LocalId {
        let id = LocalId(self.locals.len() as u32);
        let rtl_name = self.alloc_rtl_name(rtl_base);
        self.locals.push(HirLocal {
            id,
            name,
            rtl_name,
            ty,
            is_mutable,
            is_output: false,
            span,
        });
        id
    }

    fn flatten_state_vars(&mut self, state_vars: &[HirStateVar]) {
        for (ix, sv) in state_vars.iter().enumerate() {
            let sv_id = StateVarId(ix as u32);
            let mut path = Vec::new();
            self.flatten_state_recursive(sv_id, sv.state_id, &sv.name, &mut path);
        }
    }

    fn flatten_state_recursive(
        &mut self,
        sv_id: StateVarId,
        state_id: StateId,
        prefix: &str,
        path: &mut Vec<usize>,
    ) {
        let Some(sdef) = self.states.get(&state_id) else {
            return;
        };
        for (fix, field) in sdef.fields.iter().enumerate() {
            let flat_name = format!("{}__{}", prefix, field.name);
            path.push(fix);
            match &field.kind {
                HirStateFieldKind::Reg { ty, reset } => {
                    let rid = RegId(self.regs.len() as u32);
                    self.used_rtl_names.insert(flat_name.clone());
                    self.regs.push(HirReg {
                        name: flat_name,
                        ty: ty.clone(),
                        reset: reset.clone(),
                        is_persistent: self.in_sequence,
                        span: field.span,
                    });
                    self.leaf_map.insert((sv_id, path.clone()), LeafSlot::Reg(rid));
                }
                HirStateFieldKind::Mem { elem, len, kind, addr_width, reset } => {
                    let mid = MemId(self.mems.len() as u32);
                    self.used_rtl_names.insert(flat_name.clone());
                    self.mems.push(HirMem {
                        name: flat_name,
                        elem: elem.clone(),
                        len: *len,
                        kind: *kind,
                        addr_width: *addr_width,
                        reset: reset.clone(),
                        span: field.span,
                    });
                    self.leaf_map.insert((sv_id, path.clone()), LeafSlot::Mem(mid));
                }
                HirStateFieldKind::SubState(sub_id) => {
                    self.flatten_state_recursive(sv_id, *sub_id, &flat_name, path);
                }
            }
            path.pop();
        }
    }

    fn resolve_leaf_reg(&self, receiver: &HirStateRef, field_ix: usize, ctx: &FrameCtx) -> RegId {
        let (sv_id, mut path) = ctx.resolve_state_ref(receiver);
        path.push(field_ix);
        match self.leaf_map.get(&(sv_id, path)) {
            Some(LeafSlot::Reg(rid)) => *rid,
            other => panic!("expected flattened Reg for state field, found {:?}", other),
        }
    }

    fn resolve_leaf_mem(&self, receiver: &HirStateRef, field_ix: usize, ctx: &FrameCtx) -> MemId {
        let (sv_id, mut path) = ctx.resolve_state_ref(receiver);
        path.push(field_ix);
        match self.leaf_map.get(&(sv_id, path)) {
            Some(LeafSlot::Mem(mid)) => *mid,
            other => panic!("expected flattened Mem for state field, found {:?}", other),
        }
    }

    fn rewrite_mem_ref(&self, mref: &HirMemRef, ctx: &FrameCtx) -> HirMemRef {
        match mref {
            HirMemRef::Direct(mid) => HirMemRef::Direct(*mid),
            HirMemRef::StateField { receiver, field_ix } => {
                HirMemRef::Direct(self.resolve_leaf_mem(receiver, *field_ix, ctx))
            }
        }
    }

    // ---- Statement & Expression Rewriting --------------------------------

    fn rewrite_stmts(&mut self, stmts: &[HirStmt], ctx: &FrameCtx) -> Vec<HirStmt> {
        let mut out = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            self.rewrite_stmt(stmt, ctx, &mut out);
        }
        out
    }

    fn rewrite_stmt(&mut self, stmt: &HirStmt, ctx: &FrameCtx, out: &mut Vec<HirStmt>) {
        match stmt {
            HirStmt::Bind { local, init, span } => {
                let mut pre = Vec::new();
                let new_init = self.rewrite_expr(init, ctx, &mut pre);
                out.extend(pre);
                out.push(HirStmt::Bind {
                    local: ctx.map_local(*local),
                    init: new_init,
                    span: *span,
                });
            }
            HirStmt::BlockingRecv { local, pipe, span } => {
                out.push(HirStmt::BlockingRecv {
                    local: ctx.map_opt_local(*local),
                    pipe: *pipe,
                    span: *span,
                });
            }
            HirStmt::BlockingSend { pipe, value, span } => {
                let mut pre = Vec::new();
                let new_val = self.rewrite_expr(value, ctx, &mut pre);
                out.extend(pre);
                out.push(HirStmt::BlockingSend { pipe: *pipe, value: new_val, span: *span });
            }
            HirStmt::TryRecv { val, ok, pipe, span } => {
                out.push(HirStmt::TryRecv {
                    val: ctx.map_opt_local(*val),
                    ok: ctx.map_opt_local(*ok),
                    pipe: *pipe,
                    span: *span,
                });
            }
            HirStmt::Peek { val, ok, pipe, span } => {
                out.push(HirStmt::Peek {
                    val: ctx.map_opt_local(*val),
                    ok: ctx.map_opt_local(*ok),
                    pipe: *pipe,
                    span: *span,
                });
            }
            HirStmt::PriorityEnc { is_last, mask, idx, found, span } => {
                let mut pre = Vec::new();
                let new_mask = self.rewrite_expr(mask, ctx, &mut pre);
                out.extend(pre);
                out.push(HirStmt::PriorityEnc {
                    is_last: *is_last,
                    mask: new_mask,
                    idx: ctx.map_opt_local(*idx),
                    found: ctx.map_opt_local(*found),
                    span: *span,
                });
            }
            HirStmt::TryCast {
                enum_ty,
                all_covered,
                valid_discriminants,
                arg,
                val,
                valid,
                span,
            } => {
                let mut pre = Vec::new();
                let new_arg = self.rewrite_expr(arg, ctx, &mut pre);
                out.extend(pre);
                out.push(HirStmt::TryCast {
                    enum_ty: enum_ty.clone(),
                    all_covered: *all_covered,
                    valid_discriminants: valid_discriminants.clone(),
                    arg: new_arg,
                    val: ctx.map_opt_local(*val),
                    valid: ctx.map_opt_local(*valid),
                    span: *span,
                });
            }
            HirStmt::CallMulti { fun, args, dests, assign_dest, span } => {
                let mut pre = Vec::new();
                let new_args = self.rewrite_call_args(args, ctx, &mut pre);
                let new_assign = assign_dest
                    .as_ref()
                    .map(|lv| self.rewrite_lvalue(lv, ctx, &mut pre));
                out.extend(pre);
                out.push(HirStmt::CallMulti {
                    fun: *fun,
                    args: new_args,
                    dests: dests.iter().map(|d| ctx.map_opt_local(*d)).collect(),
                    assign_dest: new_assign,
                    span: *span,
                });
            }
            HirStmt::StateCallStmt { receiver, method, args, dest, span } => {
                let mut pre = Vec::new();
                let new_args = self.rewrite_call_args(args, ctx, &mut pre);
                let new_dest = match dest {
                    HirStateCallDest::Void => HirStateCallDest::Void,
                    HirStateCallDest::Bind(opt_id) => {
                        HirStateCallDest::Bind(ctx.map_opt_local(*opt_id))
                    }
                    HirStateCallDest::Assign(lv) => {
                        HirStateCallDest::Assign(self.rewrite_lvalue(lv, ctx, &mut pre))
                    }
                };
                out.extend(pre);
                let target_self = ctx.resolve_state_ref(receiver);
                self.inline_state_call(target_self, *method, new_args, new_dest, *span, out);
            }
            HirStmt::Assign { lvalue, rvalue, span } => {
                let mut pre = Vec::new();
                let new_lv = self.rewrite_lvalue(lvalue, ctx, &mut pre);
                let new_rv = self.rewrite_expr(rvalue, ctx, &mut pre);
                out.extend(pre);
                out.push(HirStmt::Assign { lvalue: new_lv, rvalue: new_rv, span: *span });
            }
            HirStmt::EffectExpr { expr, span } => {
                let mut pre = Vec::new();
                let new_e = self.rewrite_expr(expr, ctx, &mut pre);
                out.extend(pre);
                out.push(HirStmt::EffectExpr { expr: new_e, span: *span });
            }
            HirStmt::If { cond, then_body, else_body, span } => {
                let mut pre = Vec::new();
                let new_cond = self.rewrite_expr(cond, ctx, &mut pre);
                out.extend(pre);
                let new_then = self.rewrite_stmts(then_body, ctx);
                let new_else = self.rewrite_stmts(else_body, ctx);
                out.push(HirStmt::If {
                    cond: new_cond,
                    then_body: new_then,
                    else_body: new_else,
                    span: *span,
                });
            }
            HirStmt::Match { scrutinee, tag_hi, tag_lo, tag_width, arms, span } => {
                let mut pre = Vec::new();
                let new_sc = self.rewrite_expr(scrutinee, ctx, &mut pre);
                out.extend(pre);
                let new_arms = arms
                    .iter()
                    .map(|arm| HirMatchArm {
                        labels: arm.labels.clone(),
                        payload_bind: arm
                            .payload_bind
                            .as_ref()
                            .map(|(lid, hi, lo, ty)| (ctx.map_local(*lid), *hi, *lo, ty.clone())),
                        is_unreachable: arm.is_unreachable,
                        body: self.rewrite_stmts(&arm.body, ctx),
                        span: arm.span,
                    })
                    .collect();
                out.push(HirStmt::Match {
                    scrutinee: new_sc,
                    tag_hi: *tag_hi,
                    tag_lo: *tag_lo,
                    tag_width: *tag_width,
                    arms: new_arms,
                    span: *span,
                });
            }
            HirStmt::For { binding, lo, hi, body, span } => {
                let new_body = self.rewrite_stmts(body, ctx);
                out.push(HirStmt::For {
                    binding: ctx.map_local(*binding),
                    lo: *lo,
                    hi: *hi,
                    body: new_body,
                    span: *span,
                });
            }
            HirStmt::Loop { body, span } => {
                let new_body = self.rewrite_stmts(body, ctx);
                out.push(HirStmt::Loop { body: new_body, span: *span });
            }
            HirStmt::Break { span } => out.push(HirStmt::Break { span: *span }),
            HirStmt::Return { value, span } => {
                let mut pre = Vec::new();
                let new_val = value.as_ref().map(|e| self.rewrite_expr(e, ctx, &mut pre));
                out.extend(pre);
                out.push(HirStmt::Return { value: new_val, span: *span });
            }
            HirStmt::Assert { cond, message, is_fatal, span } => {
                let mut pre = Vec::new();
                let new_cond = self.rewrite_expr(cond, ctx, &mut pre);
                out.extend(pre);
                out.push(HirStmt::Assert {
                    cond: new_cond,
                    message: message.clone(),
                    is_fatal: *is_fatal,
                    span: *span,
                });
            }
        }
    }

    fn rewrite_call_args(
        &mut self,
        args: &[HirCallArg],
        ctx: &FrameCtx,
        pre: &mut Vec<HirStmt>,
    ) -> Vec<HirCallArg> {
        args.iter()
            .map(|a| match a {
                HirCallArg::In(e) => HirCallArg::In(self.rewrite_expr(e, ctx, pre)),
                HirCallArg::InOut { read, target } => HirCallArg::InOut {
                    read: self.rewrite_expr(read, ctx, pre),
                    target: self.rewrite_lvalue(target, ctx, pre),
                },
            })
            .collect()
    }

    fn rewrite_lvalue(
        &mut self,
        lv: &HirLvalue,
        ctx: &FrameCtx,
        pre: &mut Vec<HirStmt>,
    ) -> HirLvalue {
        let new_base = match &lv.base {
            HirLvalueBase::Local(id) => HirLvalueBase::Local(ctx.map_local(*id)),
            HirLvalueBase::Reg(rid) => HirLvalueBase::Reg(*rid),
            HirLvalueBase::StateField { receiver, field_ix } => {
                HirLvalueBase::Reg(self.resolve_leaf_reg(receiver, *field_ix, ctx))
            }
            HirLvalueBase::Mem(mref) => HirLvalueBase::Mem(self.rewrite_mem_ref(mref, ctx)),
        };
        let new_steps = lv
            .steps
            .iter()
            .map(|st| match st {
                HirLvalueStep::Field { hi, lo, ty } => {
                    HirLvalueStep::Field { hi: *hi, lo: *lo, ty: ty.clone() }
                }
                HirLvalueStep::ConstIndex { index, elem_ty } => {
                    HirLvalueStep::ConstIndex { index: *index, elem_ty: elem_ty.clone() }
                }
                HirLvalueStep::DynIndex { index, elem_ty, len } => HirLvalueStep::DynIndex {
                    index: self.rewrite_expr(index, ctx, pre),
                    elem_ty: elem_ty.clone(),
                    len: *len,
                },
            })
            .collect();
        HirLvalue {
            base: new_base,
            base_ty: lv.base_ty.clone(),
            steps: new_steps,
            ty: lv.ty.clone(),
            span: lv.span,
        }
    }

    fn rewrite_expr(
        &mut self,
        expr: &HirExpr,
        ctx: &FrameCtx,
        pre: &mut Vec<HirStmt>,
    ) -> HirExpr {
        let ty = expr.ty.clone();
        let span = expr.span;
        let kind = match &expr.kind {
            HirExprKind::Const(cv) => HirExprKind::Const(cv.clone()),
            HirExprKind::Uninit => HirExprKind::Uninit,
            HirExprKind::Local(id) => HirExprKind::Local(ctx.map_local(*id)),
            HirExprKind::Reg(rid) => HirExprKind::Reg(*rid),
            HirExprKind::StateField { receiver, field_ix } => {
                HirExprKind::Reg(self.resolve_leaf_reg(receiver, *field_ix, ctx))
            }
            HirExprKind::MemRead { mem, index } => HirExprKind::MemRead {
                mem: self.rewrite_mem_ref(mem, ctx),
                index: Box::new(self.rewrite_expr(index, ctx, pre)),
            },
            HirExprKind::Bin { op, lhs, rhs } => HirExprKind::Bin {
                op: *op,
                lhs: Box::new(self.rewrite_expr(lhs, ctx, pre)),
                rhs: Box::new(self.rewrite_expr(rhs, ctx, pre)),
            },
            HirExprKind::Pow { lhs, rhs } => HirExprKind::Pow {
                lhs: Box::new(self.rewrite_expr(lhs, ctx, pre)),
                rhs: Box::new(self.rewrite_expr(rhs, ctx, pre)),
            },
            HirExprKind::Cmp { op, lhs, rhs } => HirExprKind::Cmp {
                op: *op,
                lhs: Box::new(self.rewrite_expr(lhs, ctx, pre)),
                rhs: Box::new(self.rewrite_expr(rhs, ctx, pre)),
            },
            HirExprKind::Un { op, arg } => HirExprKind::Un {
                op: *op,
                arg: Box::new(self.rewrite_expr(arg, ctx, pre)),
            },
            HirExprKind::Slice { arg, hi, lo } => HirExprKind::Slice {
                arg: Box::new(self.rewrite_expr(arg, ctx, pre)),
                hi: *hi,
                lo: *lo,
            },
            HirExprKind::DynSlice { arg, base, width } => HirExprKind::DynSlice {
                arg: Box::new(self.rewrite_expr(arg, ctx, pre)),
                base: Box::new(self.rewrite_expr(base, ctx, pre)),
                width: *width,
            },
            HirExprKind::ArrayIndex { base, index, elem_ty, len } => HirExprKind::ArrayIndex {
                base: Box::new(self.rewrite_expr(base, ctx, pre)),
                index: Box::new(self.rewrite_expr(index, ctx, pre)),
                elem_ty: elem_ty.clone(),
                len: *len,
            },
            HirExprKind::Field { base, hi, lo } => HirExprKind::Field {
                base: Box::new(self.rewrite_expr(base, ctx, pre)),
                hi: *hi,
                lo: *lo,
            },
            HirExprKind::Concat(ps) => {
                HirExprKind::Concat(ps.iter().map(|p| self.rewrite_expr(p, ctx, pre)).collect())
            }
            HirExprKind::Repeat { arg, times } => HirExprKind::Repeat {
                arg: Box::new(self.rewrite_expr(arg, ctx, pre)),
                times: *times,
            },
            HirExprKind::ZExt { arg, to } => HirExprKind::ZExt {
                arg: Box::new(self.rewrite_expr(arg, ctx, pre)),
                to: *to,
            },
            HirExprKind::SExt { arg, to } => HirExprKind::SExt {
                arg: Box::new(self.rewrite_expr(arg, ctx, pre)),
                to: *to,
            },
            HirExprKind::Trunc { arg, to } => HirExprKind::Trunc {
                arg: Box::new(self.rewrite_expr(arg, ctx, pre)),
                to: *to,
            },
            HirExprKind::Cast { arg } => {
                HirExprKind::Cast { arg: Box::new(self.rewrite_expr(arg, ctx, pre)) }
            }
            HirExprKind::Select { cond, then_val, else_val } => HirExprKind::Select {
                cond: Box::new(self.rewrite_expr(cond, ctx, pre)),
                then_val: Box::new(self.rewrite_expr(then_val, ctx, pre)),
                else_val: Box::new(self.rewrite_expr(else_val, ctx, pre)),
            },
            HirExprKind::OneHotMux { mask, array } => HirExprKind::OneHotMux {
                mask: Box::new(self.rewrite_expr(mask, ctx, pre)),
                array: Box::new(self.rewrite_expr(array, ctx, pre)),
            },
            HirExprKind::Popcount { mask } => {
                HirExprKind::Popcount { mask: Box::new(self.rewrite_expr(mask, ctx, pre)) }
            }
            HirExprKind::Call { fun, args } => HirExprKind::Call {
                fun: *fun,
                args: args.iter().map(|a| self.rewrite_expr(a, ctx, pre)).collect(),
            },
            HirExprKind::StateCall { receiver, method, args } => {
                let call_args: Vec<HirCallArg> = args
                    .iter()
                    .map(|a| HirCallArg::In(self.rewrite_expr(a, ctx, pre)))
                    .collect();
                let tmp_ix = self.next_inline_id;
                self.next_inline_id += 1;
                let tmp_name = format!("__st_expr_{}", tmp_ix);
                let tmp_id = self.alloc_local(tmp_name.clone(), &tmp_name, ty.clone(), false, span);
                let target_self = ctx.resolve_state_ref(receiver);
                self.inline_state_call(
                    target_self,
                    *method,
                    call_args,
                    HirStateCallDest::Bind(Some(tmp_id)),
                    span,
                    pre,
                );
                HirExprKind::Local(tmp_id)
            }
            HirExprKind::TrySend { pipe, value } => HirExprKind::TrySend {
                pipe: *pipe,
                value: Box::new(self.rewrite_expr(value, ctx, pre)),
            },
            HirExprKind::DropPipe { pipe } => HirExprKind::DropPipe { pipe: *pipe },
        };
        HirExpr::new(ty, span, kind)
    }

    // ---- Hygienic State Method Inlining ----------------------------------

    fn inline_state_call(
        &mut self,
        target_self: (StateVarId, Vec<usize>),
        method_id: StateMethodId,
        args: Vec<HirCallArg>,
        dest: HirStateCallDest,
        call_span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let Some(method) = self.methods.get(&method_id) else {
            return;
        };

        if self.inline_depth >= MAX_INLINE_DEPTH {
            self.sink.push(Diag::error(
                call_span,
                format!(
                    "state method inlining depth limit ({}) exceeded on `{}` (recursive state methods are not supported in hardware)",
                    MAX_INLINE_DEPTH, method.name
                ),
            ));
            return;
        }

        let inline_id = self.next_inline_id;
        self.next_inline_id += 1;
        let prefix = format!("__s{}_", inline_id);

        // Allocate fresh caller `LocalId`s for every local in the callee.
        let mut local_map = Vec::with_capacity(method.locals.len());
        for loc in &method.locals {
            let rtl_base = format!("{}{}", prefix, loc.rtl_name);
            let mapped = self.alloc_local(
                loc.name.clone(),
                &rtl_base,
                loc.ty.clone(),
                loc.is_mutable,
                loc.span,
            );
            local_map.push(mapped);
        }

        // Bind call arguments to the callee's parameter locals, and record any
        // non-`self` `inout` parameter write-backs.
        let mut inout_writebacks: Vec<(LocalId, HirLvalue)> = Vec::new();
        for ((param_lid, dir), arg) in method.params.iter().zip(args) {
            let mapped_param = local_map[param_lid.0 as usize];
            match arg {
                HirCallArg::In(e) => {
                    out.push(HirStmt::Bind { local: mapped_param, init: e, span: call_span });
                }
                HirCallArg::InOut { read, target } => {
                    out.push(HirStmt::Bind { local: mapped_param, init: read, span: call_span });
                    if *dir == ParamDir::InOut {
                        inout_writebacks.push((mapped_param, target));
                    }
                }
            }
        }

        let inner_ctx = FrameCtx {
            current_self: Some(target_self),
            local_map: Some(local_map),
        };

        self.inline_depth += 1;
        let lowered_body = self.rewrite_stmts(&method.body, &inner_ctx);
        self.inline_depth -= 1;

        // Enforce combinational `fun` method rules: refuse non-tail `bram` reads
        // (including through nested `self.sub.<bram>` or inlined helper methods).
        if !method.is_proc
            && let Some(bad_mem_name) = self.find_illegal_bram_read(&lowered_body)
        {
            let short_field = bad_mem_name
                .rsplit("__")
                .next()
                .unwrap_or(&bad_mem_name);
            self.sink.push(
                Diag::error(
                    call_span,
                    format!(
                        "combinational `fun` method `{}` reads `bram` field `{}` which costs a cycle",
                        method.name, short_field
                    ),
                )
                .with_note(format!(
                    "declare `{}` as `proc` (for use in a `process`), or return `self.{}[idx]` directly as its final `return` so a `sequence` can place `|||` after it",
                    method.name, short_field
                )),
            );
            return;
        }

        let total_returns = count_returns(&lowered_body);

        // Fast Path A: void method with no `return` statements.
        if method.return_ty.is_none() && total_returns == 0 {
            out.extend(lowered_body);
            self.emit_inout_writebacks(&inout_writebacks, call_span, out);
            return;
        }

        // Fast Path B: single tail `return expr` as the very last statement.
        // Crucially, emits `let raw = rom__mem[addr]` directly with ZERO
        // intermediate temp variable so `ir_pipe` recognizes 1-cycle BRAM
        // reads before `|||`.
        if total_returns == 1
            && let Some(HirStmt::Return { value: Some(tail_expr), .. }) = lowered_body.last()
        {
            let tail_expr = tail_expr.clone();
            out.extend(lowered_body[..lowered_body.len() - 1].iter().cloned());
            self.emit_inout_writebacks(&inout_writebacks, call_span, out);
            emit_dest_binding(dest, tail_expr, call_span, out);
            return;
        }

        // General path with early returns.
        if method.is_proc {
            let ret_local = method.return_ty.as_ref().map(|rt| {
                let rname = format!("{}ret", prefix);
                let lid = self.alloc_local(rname.clone(), &rname, rt.clone(), true, call_span);
                out.push(HirStmt::Bind {
                    local: lid,
                    init: HirExpr::new(rt.clone(), call_span, HirExprKind::Uninit),
                    span: call_span,
                });
                (lid, rt.clone())
            });
            let flag_local = if has_return_inside_loop(&lowered_body) {
                let fname = format!("{}returned", prefix);
                let lid = self.alloc_local(fname.clone(), &fname, Ty::BOOL, true, call_span);
                out.push(HirStmt::Bind {
                    local: lid,
                    init: bool_const(false, call_span),
                    span: call_span,
                });
                Some(lid)
            } else {
                None
            };
            let mut loop_body = lower_proc_returns(
                &lowered_body,
                ret_local.as_ref().map(|(l, t)| (*l, t)),
                flag_local,
                false,
                call_span,
            );
            loop_body.push(HirStmt::Break { span: call_span });
            out.push(HirStmt::Loop { body: loop_body, span: call_span });
            self.emit_inout_writebacks(&inout_writebacks, call_span, out);
            if let Some((rlid, rty)) = ret_local {
                emit_dest_binding(
                    dest,
                    HirExpr::new(rty, call_span, HirExprKind::Local(rlid)),
                    call_span,
                    out,
                );
            }
        } else {
            // Combinational `fun` method with early returns: guard subsequent
            // statements with `__sN_done` (zero `loop`/`break`).
            let dname = format!("{}done", prefix);
            let done_local = self.alloc_local(dname.clone(), &dname, Ty::BOOL, true, call_span);
            out.push(HirStmt::Bind {
                local: done_local,
                init: bool_const(false, call_span),
                span: call_span,
            });
            let ret_local = method.return_ty.as_ref().map(|rt| {
                let rname = format!("{}ret", prefix);
                let lid = self.alloc_local(rname.clone(), &rname, rt.clone(), true, call_span);
                out.push(HirStmt::Bind {
                    local: lid,
                    init: HirExpr::new(rt.clone(), call_span, HirExprKind::Uninit),
                    span: call_span,
                });
                (lid, rt.clone())
            });
            let guarded = lower_fun_returns(
                &lowered_body,
                ret_local.as_ref().map(|(l, t)| (*l, t)),
                done_local,
                call_span,
            );
            out.extend(guarded);
            self.emit_inout_writebacks(&inout_writebacks, call_span, out);
            if let Some((rlid, rty)) = ret_local {
                emit_dest_binding(
                    dest,
                    HirExpr::new(rty, call_span, HirExprKind::Local(rlid)),
                    call_span,
                    out,
                );
            }
        }
    }

    fn emit_inout_writebacks(
        &self,
        writebacks: &[(LocalId, HirLvalue)],
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        for (mapped_param, target) in writebacks {
            out.push(HirStmt::Assign {
                lvalue: target.clone(),
                rvalue: HirExpr::new(target.ty.clone(), span, HirExprKind::Local(*mapped_param)),
                span,
            });
        }
    }

    // ---- Combinational `fun` BRAM-read validation ------------------------

    fn is_bram(&self, mref: &HirMemRef) -> Option<String> {
        let HirMemRef::Direct(mid) = mref else {
            return None;
        };
        let m = &self.mems[mid.0 as usize];
        (m.kind == MemKind::BlockRam).then(|| m.name.clone())
    }

    /// Returns the name of an illegal `bram` read inside a flattened
    /// combinational `fun` state method body, if any. A single tail
    /// `return <bram>[idx]` with no earlier returns and no BRAM read inside
    /// `idx` or earlier statements is permitted (Fast Path B).
    fn find_illegal_bram_read(&self, body: &[HirStmt]) -> Option<String> {
        let single_tail_bram = count_returns(body) == 1
            && matches!(
                body.last(),
                Some(HirStmt::Return {
                    value: Some(HirExpr { kind: HirExprKind::MemRead { mem, .. }, .. }),
                    ..
                }) if self.is_bram(mem).is_some()
            );

        let check_slice = if single_tail_bram {
            if let Some(HirStmt::Return {
                value: Some(HirExpr { kind: HirExprKind::MemRead { index, .. }, .. }),
                ..
            }) = body.last()
                && let Some(bad) = self.find_bram_in_expr(index)
            {
                return Some(bad);
            }
            &body[..body.len() - 1]
        } else {
            body
        };
        self.find_bram_in_stmts(check_slice)
    }

    fn find_bram_in_stmts(&self, stmts: &[HirStmt]) -> Option<String> {
        for s in stmts {
            match s {
                HirStmt::Bind { init, .. }
                | HirStmt::BlockingSend { value: init, .. }
                | HirStmt::EffectExpr { expr: init, .. }
                | HirStmt::PriorityEnc { mask: init, .. }
                | HirStmt::TryCast { arg: init, .. }
                | HirStmt::Assert { cond: init, .. } => {
                    if let Some(b) = self.find_bram_in_expr(init) {
                        return Some(b);
                    }
                }
                HirStmt::Assign { lvalue, rvalue, .. } => {
                    // Writing to `mem[idx] = val` is a write port, not a BRAM read;
                    // only check index expressions inside `lvalue` and `rvalue`.
                    if let Some(b) = self.find_bram_in_lvalue(lvalue)
                        .or_else(|| self.find_bram_in_expr(rvalue))
                    {
                        return Some(b);
                    }
                }
                HirStmt::CallMulti { args, assign_dest, .. } => {
                    for a in args {
                        let found = match a {
                            HirCallArg::In(e) => self.find_bram_in_expr(e),
                            HirCallArg::InOut { read, target } => self
                                .find_bram_in_expr(read)
                                .or_else(|| self.find_bram_in_lvalue(target)),
                        };
                        if found.is_some() {
                            return found;
                        }
                    }
                    if let Some(lv) = assign_dest
                        && let Some(b) = self.find_bram_in_lvalue(lv)
                    {
                        return Some(b);
                    }
                }
                HirStmt::If { cond, then_body, else_body, .. } => {
                    if let Some(b) = self
                        .find_bram_in_expr(cond)
                        .or_else(|| self.find_bram_in_stmts(then_body))
                        .or_else(|| self.find_bram_in_stmts(else_body))
                    {
                        return Some(b);
                    }
                }
                HirStmt::Match { scrutinee, arms, .. } => {
                    if let Some(b) = self.find_bram_in_expr(scrutinee) {
                        return Some(b);
                    }
                    for arm in arms {
                        if let Some(b) = self.find_bram_in_stmts(&arm.body) {
                            return Some(b);
                        }
                    }
                }
                HirStmt::For { body, .. } | HirStmt::Loop { body, .. } => {
                    if let Some(b) = self.find_bram_in_stmts(body) {
                        return Some(b);
                    }
                }
                HirStmt::Return { value: Some(e), .. } => {
                    if let Some(b) = self.find_bram_in_expr(e) {
                        return Some(b);
                    }
                }
                HirStmt::BlockingRecv { .. }
                | HirStmt::TryRecv { .. }
                | HirStmt::Peek { .. }
                | HirStmt::Break { .. }
                | HirStmt::Return { value: None, .. }
                | HirStmt::StateCallStmt { .. } => {}
            }
        }
        None
    }

    fn find_bram_in_lvalue(&self, lv: &HirLvalue) -> Option<String> {
        for step in &lv.steps {
            if let HirLvalueStep::DynIndex { index, .. } = step
                && let Some(b) = self.find_bram_in_expr(index)
            {
                return Some(b);
            }
        }
        None
    }

    fn find_bram_in_expr(&self, expr: &HirExpr) -> Option<String> {
        match &expr.kind {
            HirExprKind::MemRead { mem, index } => {
                self.is_bram(mem).or_else(|| self.find_bram_in_expr(index))
            }
            HirExprKind::Un { arg, .. }
            | HirExprKind::Slice { arg, .. }
            | HirExprKind::Field { base: arg, .. }
            | HirExprKind::Repeat { arg, .. }
            | HirExprKind::ZExt { arg, .. }
            | HirExprKind::SExt { arg, .. }
            | HirExprKind::Trunc { arg, .. }
            | HirExprKind::Cast { arg }
            | HirExprKind::Popcount { mask: arg }
            | HirExprKind::TrySend { value: arg, .. } => self.find_bram_in_expr(arg),
            HirExprKind::Bin { lhs, rhs, .. }
            | HirExprKind::Pow { lhs, rhs }
            | HirExprKind::Cmp { lhs, rhs, .. }
            | HirExprKind::DynSlice { arg: lhs, base: rhs, .. }
            | HirExprKind::ArrayIndex { base: lhs, index: rhs, .. }
            | HirExprKind::OneHotMux { mask: lhs, array: rhs } => {
                self.find_bram_in_expr(lhs).or_else(|| self.find_bram_in_expr(rhs))
            }
            HirExprKind::Select { cond, then_val, else_val } => self
                .find_bram_in_expr(cond)
                .or_else(|| self.find_bram_in_expr(then_val))
                .or_else(|| self.find_bram_in_expr(else_val)),
            HirExprKind::Concat(ps) | HirExprKind::Call { args: ps, .. } => {
                ps.iter().find_map(|p| self.find_bram_in_expr(p))
            }
            HirExprKind::Const(_)
            | HirExprKind::Uninit
            | HirExprKind::Local(_)
            | HirExprKind::Reg(_)
            | HirExprKind::StateField { .. }
            | HirExprKind::StateCall { .. }
            | HirExprKind::DropPipe { .. } => None,
        }
    }
}

// ---- Pure HIR Return-Lowering Helpers ------------------------------------

fn bool_const(v: bool, span: Span) -> HirExpr {
    HirExpr::konst(
        Ty::BOOL,
        ConstVal::typed(Ty::BOOL, BitVal::from_u128(if v { 1 } else { 0 }, 1)),
        span,
    )
}

fn local_lvalue(local: LocalId, ty: Ty, span: Span) -> HirLvalue {
    HirLvalue {
        base: HirLvalueBase::Local(local),
        base_ty: ty.clone(),
        steps: Vec::new(),
        ty,
        span,
    }
}

fn emit_dest_binding(
    dest: HirStateCallDest,
    val_expr: HirExpr,
    span: Span,
    out: &mut Vec<HirStmt>,
) {
    match dest {
        HirStateCallDest::Void | HirStateCallDest::Bind(None) => {
            if matches!(val_expr.kind, HirExprKind::TrySend { .. } | HirExprKind::DropPipe { .. }) {
                out.push(HirStmt::EffectExpr { expr: val_expr, span });
            }
        }
        HirStateCallDest::Bind(Some(local)) => {
            out.push(HirStmt::Bind { local, init: val_expr, span });
        }
        HirStateCallDest::Assign(lvalue) => {
            out.push(HirStmt::Assign { lvalue, rvalue: val_expr, span });
        }
    }
}

fn count_returns(stmts: &[HirStmt]) -> usize {
    let mut n = 0;
    for s in stmts {
        match s {
            HirStmt::Return { .. } => n += 1,
            HirStmt::If { then_body, else_body, .. } => {
                n += count_returns(then_body) + count_returns(else_body);
            }
            HirStmt::Match { arms, .. } => {
                for arm in arms {
                    n += count_returns(&arm.body);
                }
            }
            HirStmt::For { body, .. } | HirStmt::Loop { body, .. } => n += count_returns(body),
            _ => {}
        }
    }
    n
}

fn has_return_inside_loop(stmts: &[HirStmt]) -> bool {
    fn walk(stmts: &[HirStmt], in_loop: bool) -> bool {
        for s in stmts {
            match s {
                HirStmt::Return { .. } if in_loop => return true,
                HirStmt::Loop { body, .. } => {
                    if walk(body, true) {
                        return true;
                    }
                }
                HirStmt::If { then_body, else_body, .. } => {
                    if walk(then_body, in_loop) || walk(else_body, in_loop) {
                        return true;
                    }
                }
                HirStmt::Match { arms, .. } => {
                    if arms.iter().any(|a| walk(&a.body, in_loop)) {
                        return true;
                    }
                }
                HirStmt::For { body, .. } if walk(body, in_loop) => {
                    return true;
                }
                _ => {}
            }
        }
        false
    }
    walk(stmts, false)
}

/// Transforms a combinational `fun` state method body with early returns into
/// `done_local`-guarded statements (zero `loop`/`break`).
fn lower_fun_returns(
    stmts: &[HirStmt],
    ret_var: Option<(LocalId, &Ty)>,
    done_local: LocalId,
    span: Span,
) -> Vec<HirStmt> {
    let not_done = |sp: Span| {
        HirExpr::new(
            Ty::BOOL,
            sp,
            HirExprKind::Un {
                op: UnOp::LogNot,
                arg: Box::new(HirExpr::new(Ty::BOOL, sp, HirExprKind::Local(done_local))),
            },
        )
    };

    let mut out = Vec::new();
    for (idx, stmt) in stmts.iter().enumerate() {
        let mut this_may_return = false;
        match stmt {
            HirStmt::Return { value, span: rspan } => {
                if let (Some((rlid, rty)), Some(e)) = (ret_var, value) {
                    out.push(HirStmt::Assign {
                        lvalue: local_lvalue(rlid, rty.clone(), *rspan),
                        rvalue: e.clone(),
                        span: *rspan,
                    });
                }
                out.push(HirStmt::Assign {
                    lvalue: local_lvalue(done_local, Ty::BOOL, *rspan),
                    rvalue: bool_const(true, *rspan),
                    span: *rspan,
                });
                // Subsequent statements in this exact block are dead after unconditional return.
                break;
            }
            HirStmt::If { cond, then_body, else_body, span: isp } => {
                this_may_return = count_returns(std::slice::from_ref(stmt)) > 0;
                out.push(HirStmt::If {
                    cond: cond.clone(),
                    then_body: lower_fun_returns(then_body, ret_var, done_local, *isp),
                    else_body: lower_fun_returns(else_body, ret_var, done_local, *isp),
                    span: *isp,
                });
            }
            HirStmt::Match { scrutinee, tag_hi, tag_lo, tag_width, arms, span: msp } => {
                this_may_return = count_returns(std::slice::from_ref(stmt)) > 0;
                out.push(HirStmt::Match {
                    scrutinee: scrutinee.clone(),
                    tag_hi: *tag_hi,
                    tag_lo: *tag_lo,
                    tag_width: *tag_width,
                    arms: arms
                        .iter()
                        .map(|a| HirMatchArm {
                            labels: a.labels.clone(),
                            payload_bind: a.payload_bind.clone(),
                            is_unreachable: a.is_unreachable,
                            body: lower_fun_returns(&a.body, ret_var, done_local, a.span),
                            span: a.span,
                        })
                        .collect(),
                    span: *msp,
                });
            }
            HirStmt::For { binding, lo, hi, body, span: fsp } => {
                let body_returns = count_returns(body) > 0;
                this_may_return = body_returns;
                let inner = lower_fun_returns(body, ret_var, done_local, *fsp);
                let guarded_body = if body_returns {
                    vec![HirStmt::If {
                        cond: not_done(*fsp),
                        then_body: inner,
                        else_body: Vec::new(),
                        span: *fsp,
                    }]
                } else {
                    inner
                };
                out.push(HirStmt::For {
                    binding: *binding,
                    lo: *lo,
                    hi: *hi,
                    body: guarded_body,
                    span: *fsp,
                });
            }
            other => out.push(other.clone()),
        }

        if this_may_return && idx + 1 < stmts.len() {
            let rest = lower_fun_returns(&stmts[idx + 1..], ret_var, done_local, span);
            if !rest.is_empty() {
                out.push(HirStmt::If {
                    cond: not_done(span),
                    then_body: rest,
                    else_body: Vec::new(),
                    span,
                });
            }
            break;
        }
    }
    out
}

/// Transforms a multi-cycle `proc` state method body so `return [expr]` exits
/// an enclosing one-shot `loop` via `break` (with an optional `flag_local`
/// when returning from inside an inner `loop`).
fn lower_proc_returns(
    stmts: &[HirStmt],
    ret_var: Option<(LocalId, &Ty)>,
    flag_local: Option<LocalId>,
    in_inner_loop: bool,
    span: Span,
) -> Vec<HirStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        match stmt {
            HirStmt::Return { value, span: rspan } => {
                if let (Some((rlid, rty)), Some(e)) = (ret_var, value) {
                    out.push(HirStmt::Assign {
                        lvalue: local_lvalue(rlid, rty.clone(), *rspan),
                        rvalue: e.clone(),
                        span: *rspan,
                    });
                }
                if in_inner_loop
                    && let Some(flid) = flag_local
                {
                    out.push(HirStmt::Assign {
                        lvalue: local_lvalue(flid, Ty::BOOL, *rspan),
                        rvalue: bool_const(true, *rspan),
                        span: *rspan,
                    });
                }
                out.push(HirStmt::Break { span: *rspan });
            }
            HirStmt::If { cond, then_body, else_body, span: isp } => {
                out.push(HirStmt::If {
                    cond: cond.clone(),
                    then_body: lower_proc_returns(then_body, ret_var, flag_local, in_inner_loop, *isp),
                    else_body: lower_proc_returns(else_body, ret_var, flag_local, in_inner_loop, *isp),
                    span: *isp,
                });
            }
            HirStmt::Match { scrutinee, tag_hi, tag_lo, tag_width, arms, span: msp } => {
                out.push(HirStmt::Match {
                    scrutinee: scrutinee.clone(),
                    tag_hi: *tag_hi,
                    tag_lo: *tag_lo,
                    tag_width: *tag_width,
                    arms: arms
                        .iter()
                        .map(|a| HirMatchArm {
                            labels: a.labels.clone(),
                            payload_bind: a.payload_bind.clone(),
                            is_unreachable: a.is_unreachable,
                            body: lower_proc_returns(&a.body, ret_var, flag_local, in_inner_loop, a.span),
                            span: a.span,
                        })
                        .collect(),
                    span: *msp,
                });
            }
            HirStmt::Loop { body, span: lsp } => {
                let inner_has_ret = count_returns(body) > 0;
                out.push(HirStmt::Loop {
                    body: lower_proc_returns(body, ret_var, flag_local, true, *lsp),
                    span: *lsp,
                });
                if inner_has_ret
                    && let Some(flid) = flag_local
                {
                    out.push(HirStmt::If {
                        cond: HirExpr::new(Ty::BOOL, *lsp, HirExprKind::Local(flid)),
                        then_body: vec![HirStmt::Break { span: *lsp }],
                        else_body: Vec::new(),
                        span: *lsp,
                    });
                }
            }
            HirStmt::For { binding, lo, hi, body, span: fsp } => {
                out.push(HirStmt::For {
                    binding: *binding,
                    lo: *lo,
                    hi: *hi,
                    body: lower_proc_returns(body, ret_var, flag_local, in_inner_loop, *fsp),
                    span: *fsp,
                });
            }
            other => out.push(other.clone()),
        }
    }
    let _ = span;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitval::DEFAULT_MAX_CONST_STEPS;
    use crate::diag::SourceMap;
    use crate::driver::parse_source;
    use crate::sema::SemaDb;
    use crate::sema_kinds::RawProgram;

    fn flatten_src(src: &str) -> Result<HirProgram, String> {
        let map = SourceMap::new("t.ddl", src);
        let parsed = parse_source(&map).map_err(|d| map.render_all(&d))?;
        let mut sink = DiagSink::new(&map);
        let raw = RawProgram::from_decls(&map, &parsed.decls, &mut sink);
        if sink.has_errors() {
            return Err(map.render_all(&sink.into_diags()));
        }
        let mut db = SemaDb::new(&map, raw, DEFAULT_MAX_CONST_STEPS);
        let prog = db.check_all();
        if db.sink.has_errors() {
            return Err(map.render_all(&db.sink.into_diags()));
        }
        let prog = prog.expect("program");
        let mut fsink = DiagSink::new(&map);
        let flat = flatten_program(prog, &mut fsink);
        if fsink.has_errors() {
            return Err(map.render_all(&fsink.into_diags()));
        }
        Ok(flat)
    }

    #[test]
    fn fast_path_b_preserves_bare_bram_read_in_sequence() {
        let src = concat!(
            "state Rom\n",
            "  mem: #[impl(bram)] [u16; 16]\n",
            "\n",
            "impl Rom\n",
            "  fun read (self, addr: u4) -> u16\n",
            "    return self.mem[addr]\n",
            "\n",
            "sequence lookup (req: buffer in u4, resp: buffer out u16)\n",
            "  var rom: Rom\n",
            "  let addr = @rcv(req)\n",
            "  let raw = rom.read(addr)\n",
            "  |||\n",
            "  @send(resp, raw)\n",
        );
        let flat = flatten_src(src).unwrap_or_else(|e| panic!("{}", e));
        let sq = &flat.seqs[0];
        assert_eq!(sq.mems.len(), 1);
        assert_eq!(sq.mems[0].name, "rom__mem");
        assert!(sq.state_vars.is_empty());
        // Stage 0 must end directly in `Bind { init: MemRead { mem: Direct(0), .. } }`
        // with NO intermediate temp local!
        assert_eq!(sq.stages.len(), 2);
        assert_eq!(
            sq.stages[0].len(),
            3,
            "expected [BlockingRecv(addr), Bind(__s0_addr), Bind(raw = MemRead)], got {:?}",
            sq.stages[0]
        );
        assert!(matches!(
            sq.stages[0].last(),
            Some(HirStmt::Bind {
                init: HirExpr { kind: HirExprKind::MemRead { mem: HirMemRef::Direct(MemId(0)), .. }, .. },
                ..
            })
        ));
    }

    #[test]
    fn nested_state_and_inout_non_self_param_writeback_work() {
        let src = concat!(
            "state Inner\n",
            "  cnt: u8 = 8'd1\n",
            "\n",
            "impl Inner\n",
            "  fun step (inout self, out_acc: inout u8) -> u8\n",
            "    self.cnt = self.cnt + 8'd1\n",
            "    out_acc = out_acc + self.cnt\n",
            "    return self.cnt\n",
            "\n",
            "state Outer\n",
            "  sub: Inner\n",
            "\n",
            "impl Outer\n",
            "  fun run (inout self, acc: inout u8) -> u8\n",
            "    let r = self.sub.step(acc)\n",
            "    return r\n",
            "\n",
            "process p (outp: buffer out u8)\n",
            "  var o: Outer\n",
            "  var total: u8 = 8'd0\n",
            "  loop\n",
            "    let v = o.run(total)\n",
            "    @try_send(outp, v + total)\n",
        );
        let flat = flatten_src(src).unwrap_or_else(|e| panic!("{}", e));
        let p = &flat.procs[0];
        assert!(p.state_vars.is_empty());
        assert!(p.regs.iter().any(|r| r.name == "o__sub__cnt" && r.reset == BitVal::from_u128(1, 8)));
        // Verify writeback assignment to `total` (RegId(0)) exists in the flattened body!
        fn has_reg_assign(stmts: &[HirStmt], rid: RegId) -> bool {
            stmts.iter().any(|s| match s {
                HirStmt::Assign { lvalue: HirLvalue { base: HirLvalueBase::Reg(r), .. }, .. } => {
                    *r == rid
                }
                HirStmt::Loop { body, .. } => has_reg_assign(body, rid),
                _ => false,
            })
        }
        assert!(has_reg_assign(&p.body, RegId(0)));
    }

    #[test]
    fn early_return_in_fun_and_proc_with_enum_option() {
        let mut src = String::new();
        src.push_str(&std::fs::read_to_string("std/option.ddl").unwrap());
        src.push('\n');
        src.push_str(concat!(
            "state Cache\n",
            "  mem: #[impl(bram)] [u8; 4]\n",
            "  valid: u4 = 4'd0\n",
            "\n",
            "impl Cache\n",
            "  fun peek_valid (self, idx: u2) -> Option<u8>\n",
            "    if !self.valid[idx] then\n",
            "      return .None\n",
            "    return .Some(@zext(idx, 8))\n",
            "\n",
            "  proc fetch (inout self, idx: u2) -> Option<u8>\n",
            "    if !self.valid[idx] then\n",
            "      return .None\n",
            "    let v = self.mem[idx]\n",
            "    return .Some(v)\n",
            "\n",
            "process p (inp: buffer in u2, outp: buffer out u8)\n",
            "  var c: Cache\n",
            "  loop\n",
            "    let idx = @rcv(inp)\n",
            "    let a = c.peek_valid(idx)\n",
            "    let b = c.fetch(idx)\n",
            "    match b\n",
            "      .Some v =>\n",
            "        @send(outp, v)\n",
            "      .None =>\n",
            "        match a\n",
            "          .Some v2 =>\n",
            "            @send(outp, v2)\n",
            "          .None =>\n",
            "            @send(outp, 8'd0)\n",
        ));
        let flat = flatten_src(&src).unwrap_or_else(|e| panic!("{}", e));
        let p = &flat.procs[0];
        assert!(p.state_vars.is_empty());
        assert!(p.regs.iter().any(|r| r.name == "c__valid"));
        assert!(p.mems.iter().any(|m| m.name == "c__mem"));
    }

    #[test]
    fn nested_bram_read_in_comb_fun_method_is_rejected() {
        let src = concat!(
            "state Sub\n",
            "  mem: #[impl(bram)] [u8; 4]\n",
            "\n",
            "state Top\n",
            "  sub: Sub\n",
            "\n",
            "impl Top\n",
            "  fun bad (self, a: u2) -> u8\n",
            "    let v = self.sub.mem[a]\n",
            "    return v + 8'd1\n",
            "\n",
            "process p (inp: buffer in u2, outp: buffer out u8)\n",
            "  var t: Top\n",
            "  loop\n",
            "    let (a, ok) = @try_rcv(inp)\n",
            "    if ok then\n",
            "      @try_send(outp, t.bad(a))\n",
        );
        let err = flatten_src(src).expect_err("expected illegal BRAM read error");
        assert!(err.contains("reads `bram` field `mem` which costs a cycle"), "{}", err);
    }

    #[test]
    fn std_state_containers_flatten_cleanly() {
        let mut src = String::new();
        for p in [
            "std/option.ddl",
            "std/bitset.ddl",
            "std/lru.ddl",
            "std/cam.ddl",
            "std/ringbuf.ddl",
            "std/deque.ddl",
            "std/freelist.ddl",
            "std/stack.ddl",
            "std/pqueue.ddl",
            "std/direct_map.ddl",
            "std/set_assoc_map.ddl",
        ] {
            let text = std::fs::read_to_string(p).unwrap();
            for line in text.lines() {
                if !line.trim_start().starts_with("import ") {
                    src.push_str(line);
                }
                src.push('\n');
            }
        }
        src.push_str(concat!(
            "process harness (inp: buffer in u8, outp: buffer out u8)\n",
            "  var cam: Cam<u4, u8, 4>\n",
            "  var rb: LutRingBuf<u8, 4>\n",
            "  var dq: BramDeque<u8, 4>\n",
            "  var fl: BitmapFreeList<8>\n",
            "  var stk: BramStack<u8, 4>\n",
            "  var pq: ParallelPQueue<u4, u8, 4>\n",
            "  var bh: BramHeap<u4, u8, 4>\n",
            "  var dm: BramDirectMap<u8, u8, 4>\n",
            "  var sm: BramSetAssocMap<u8, u8, 4, 2>\n",
            "  loop\n",
            "    let x = @rcv(inp)\n",
            "    let _ = cam.put(x[3..0], x)\n",
            "    let _ = rb.push(x)\n",
            "    let _ = dq.pop_front()\n",
            "    let _ = fl.alloc()\n",
            "    let _ = stk.pop()\n",
            "    let _ = pq.push(x[3..0], x)\n",
            "    let _ = bh.push(x[3..0], x)\n",
            "    dm.put(x, x)\n",
            "    let _ = sm.get(x)\n",
            "    @send(outp, x)\n",
        ));
        let flat = flatten_src(&src).unwrap_or_else(|e| panic!("std flatten failed:\n{}", e));
        let p = &flat.procs[0];
        assert!(p.state_vars.is_empty());
        assert!(!p.regs.is_empty());
        assert!(!p.mems.is_empty());
    }
}
