// Blocking channel operations, lowered to a state machine from Typed HIR.
//
// `@rcv`, `@send`, and synchronous `bram` reads stall or spend a cycle, so a
// process using them is scheduled into states: everything between two barriers
// is combinational logic belonging to one state, and the barrier itself is
// what the state waits on.
//
// A process without `loop`, or one that executes `break` at the top level,
// enters a terminal state (desc.md:37, "may stop (reach terminal state)").
// `loop` is what makes it repeat from state 0.

use std::collections::{HashMap, HashSet};

use crate::bitval::BitVal;
use crate::diag::{DiagSink, Span};
use crate::hir::{
    HirCallArg, HirExpr, HirExprKind, HirLocal, HirLvalue, HirLvalueBase, HirLvalueStep,
    HirMatchArm, HirMemRef, HirProcess, HirStmt, LocalId,
};
use crate::ir::{BinOp, Binding, CmpOp, Env, Lowerer, Op, Reg, SALT, UnOp, ValueId};
use crate::ty::{MemKind, Ty};

type SwitchSel = (ValueId, Vec<Option<Vec<u128>>>);

struct LocalReg {
    name: String,
    ty: Ty,
    held: ValueId,
    writes: Vec<(usize, ValueId)>,
}

pub struct Barrier {
    pub pipe_ix: usize,
    pub is_recv: bool,
    pub bind: Option<LocalId>,
    pub value: Option<HirExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    State(usize),
    Exit,
    Halt,
}

#[derive(Clone)]
pub enum Next {
    Straight(Target),
    Branch {
        cond: HirExpr,
        then_t: Target,
        else_t: Target,
    },
    Switch {
        scrutinee: HirExpr,
        tag_hi: u32,
        tag_lo: u32,
        tag_width: u32,
        arms: Vec<HirMatchArm>,
        targets: Vec<Target>,
    },
}

pub struct MemRead<'a> {
    pub mem_ix: usize,
    pub addr: &'a HirExpr,
    pub bind: LocalId,
    pub span: Span,
}

pub struct State<'a> {
    pub stmts: Vec<&'a HirStmt>,
    pub barrier: Option<Barrier>,
    pub mem_read: Option<MemRead<'a>>,
    pub post: Vec<&'a HirStmt>,
    pub next: Next,
    pub pinned: bool,
}

impl<'a> State<'a> {
    fn is_bare_branch(&self) -> bool {
        let forks = matches!(self.next, Next::Branch { .. } | Next::Switch { .. });
        !self.pinned && self.barrier.is_none() && self.mem_read.is_none() && forks
    }

    fn dead() -> Self {
        State {
            stmts: Vec::new(),
            barrier: None,
            mem_read: None,
            post: Vec::new(),
            next: Next::Straight(Target::Exit),
            pinned: false,
        }
    }
}

/// True if this statement contains a blocking `@rcv` or `@send` anywhere inside it.
pub fn contains_barrier(stmt: &HirStmt) -> bool {
    match stmt {
        HirStmt::BlockingRecv { .. } | HirStmt::BlockingSend { .. } => true,
        HirStmt::If { then_body, else_body, .. } => {
            then_body.iter().any(contains_barrier) || else_body.iter().any(contains_barrier)
        }
        HirStmt::Match { arms, .. } => arms.iter().any(|a| a.body.iter().any(contains_barrier)),
        HirStmt::For { body, .. } | HirStmt::Loop { body, .. } => body.iter().any(contains_barrier),
        _ => false,
    }
}

/// Recognises `let x = mem[i]` where `mem` reads synchronously (`bram`).
pub(crate) fn as_sync_read<'a>(
    stmt: &'a HirStmt,
    locals: &[HirLocal],
    sync_mem: &dyn Fn(usize) -> bool,
) -> Option<MemRead<'a>> {
    let HirStmt::Bind { local, init, span } = stmt else {
        return None;
    };
    if locals[local.0 as usize].is_mutable {
        return None;
    }
    let HirExprKind::MemRead { mem: HirMemRef::Direct(mid), index } = &init.kind else {
        return None;
    };
    let mem_ix = mid.0 as usize;
    if !sync_mem(mem_ix) {
        return None;
    }
    Some(MemRead { mem_ix, addr: index, bind: *local, span: *span })
}

// ---- Synchronous Read Hoisting -------------------------------------------

struct Hoister<'a> {
    locals: Vec<HirLocal>,
    sync_mem: &'a dyn Fn(usize) -> bool,
    next: u32,
}

impl<'a> Hoister<'a> {
    fn fresh_local(&mut self, ty: Ty, span: Span) -> LocalId {
        let name = format!("@rd{}", self.next);
        self.next += 1;
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(HirLocal {
            id,
            name: name.clone(),
            rtl_name: name,
            ty,
            is_mutable: false,
            is_output: false,
            span,
        });
        id
    }

    fn is_sync_read(&self, e: &HirExpr) -> bool {
        matches!(
            e.kind,
            HirExprKind::MemRead { mem: HirMemRef::Direct(mid), .. } if (self.sync_mem)(mid.0 as usize)
        )
    }

    fn expr(&mut self, e: &HirExpr, pre: &mut Vec<HirStmt>) -> HirExpr {
        if self.is_sync_read(e) {
            let HirExprKind::MemRead { mem, index } = &e.kind else {
                unreachable!()
            };
            let new_idx = self.expr(index, pre);
            let lid = self.fresh_local(e.ty.clone(), e.span);
            pre.push(HirStmt::Bind {
                local: lid,
                init: HirExpr::new(
                    e.ty.clone(),
                    e.span,
                    HirExprKind::MemRead { mem: mem.clone(), index: Box::new(new_idx) },
                ),
                span: e.span,
            });
            return HirExpr::new(e.ty.clone(), e.span, HirExprKind::Local(lid));
        }

        let ty = e.ty.clone();
        let span = e.span;
        let kind = match &e.kind {
            HirExprKind::Select { cond, then_val, else_val } => {
                let c = self.expr(cond, pre);
                let mut then_reads = Vec::new();
                let mut else_reads = Vec::new();
                let tv = self.expr(then_val, &mut then_reads);
                let ev = self.expr(else_val, &mut else_reads);
                let c = if then_reads.is_empty() && else_reads.is_empty() {
                    c
                } else {
                    let cid = self.fresh_local(Ty::BOOL, span);
                    pre.push(HirStmt::Bind { local: cid, init: c, span });
                    let cref = HirExpr::new(Ty::BOOL, span, HirExprKind::Local(cid));
                    pre.push(HirStmt::If {
                        cond: cref.clone(),
                        then_body: then_reads,
                        else_body: else_reads,
                        span,
                    });
                    cref
                };
                HirExprKind::Select {
                    cond: Box::new(c),
                    then_val: Box::new(tv),
                    else_val: Box::new(ev),
                }
            }
            HirExprKind::MemRead { mem, index } => HirExprKind::MemRead {
                mem: mem.clone(),
                index: Box::new(self.expr(index, pre)),
            },
            HirExprKind::Bin { op, lhs, rhs } => HirExprKind::Bin {
                op: *op,
                lhs: Box::new(self.expr(lhs, pre)),
                rhs: Box::new(self.expr(rhs, pre)),
            },
            HirExprKind::Pow { lhs, rhs } => HirExprKind::Pow {
                lhs: Box::new(self.expr(lhs, pre)),
                rhs: Box::new(self.expr(rhs, pre)),
            },
            HirExprKind::Cmp { op, lhs, rhs } => HirExprKind::Cmp {
                op: *op,
                lhs: Box::new(self.expr(lhs, pre)),
                rhs: Box::new(self.expr(rhs, pre)),
            },
            HirExprKind::Un { op, arg } => {
                HirExprKind::Un { op: *op, arg: Box::new(self.expr(arg, pre)) }
            }
            HirExprKind::Slice { arg, hi, lo } => {
                HirExprKind::Slice { arg: Box::new(self.expr(arg, pre)), hi: *hi, lo: *lo }
            }
            HirExprKind::Field { base, hi, lo } => {
                HirExprKind::Field { base: Box::new(self.expr(base, pre)), hi: *hi, lo: *lo }
            }
            HirExprKind::DynSlice { arg, base, width } => HirExprKind::DynSlice {
                arg: Box::new(self.expr(arg, pre)),
                base: Box::new(self.expr(base, pre)),
                width: *width,
            },
            HirExprKind::ArrayIndex { base, index, elem_ty, len } => HirExprKind::ArrayIndex {
                base: Box::new(self.expr(base, pre)),
                index: Box::new(self.expr(index, pre)),
                elem_ty: elem_ty.clone(),
                len: *len,
            },
            HirExprKind::Concat(ps) => {
                HirExprKind::Concat(ps.iter().map(|p| self.expr(p, pre)).collect())
            }
            HirExprKind::Repeat { arg, times } => {
                HirExprKind::Repeat { arg: Box::new(self.expr(arg, pre)), times: *times }
            }
            HirExprKind::ZExt { arg, to } => {
                HirExprKind::ZExt { arg: Box::new(self.expr(arg, pre)), to: *to }
            }
            HirExprKind::SExt { arg, to } => {
                HirExprKind::SExt { arg: Box::new(self.expr(arg, pre)), to: *to }
            }
            HirExprKind::Trunc { arg, to } => {
                HirExprKind::Trunc { arg: Box::new(self.expr(arg, pre)), to: *to }
            }
            HirExprKind::Cast { arg } => HirExprKind::Cast { arg: Box::new(self.expr(arg, pre)) },
            HirExprKind::OneHotMux { mask, array } => HirExprKind::OneHotMux {
                mask: Box::new(self.expr(mask, pre)),
                array: Box::new(self.expr(array, pre)),
            },
            HirExprKind::Popcount { mask } => {
                HirExprKind::Popcount { mask: Box::new(self.expr(mask, pre)) }
            }
            HirExprKind::Call { fun, args } => HirExprKind::Call {
                fun: *fun,
                args: args.iter().map(|a| self.expr(a, pre)).collect(),
            },
            HirExprKind::TrySend { pipe, value } => {
                HirExprKind::TrySend { pipe: *pipe, value: Box::new(self.expr(value, pre)) }
            }
            other => other.clone(),
        };
        HirExpr::new(ty, span, kind)
    }

    fn lvalue(&mut self, lv: &HirLvalue, pre: &mut Vec<HirStmt>) -> HirLvalue {
        let steps = lv
            .steps
            .iter()
            .map(|st| match st {
                HirLvalueStep::DynIndex { index, elem_ty, len } => HirLvalueStep::DynIndex {
                    index: self.expr(index, pre),
                    elem_ty: elem_ty.clone(),
                    len: *len,
                },
                other => other.clone(),
            })
            .collect();
        HirLvalue {
            base: lv.base.clone(),
            base_ty: lv.base_ty.clone(),
            steps,
            ty: lv.ty.clone(),
            span: lv.span,
        }
    }

    fn block(&mut self, stmts: &[HirStmt]) -> Vec<HirStmt> {
        let mut out = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            self.stmt(stmt, &mut out);
        }
        out
    }

    fn stmt(&mut self, stmt: &HirStmt, out: &mut Vec<HirStmt>) {
        // `let x = m[i]` on its own line (immutable) is already a sync read state.
        if let HirStmt::Bind { local, init, span } = stmt
            && !self.locals[local.0 as usize].is_mutable
            && self.is_sync_read(init)
        {
            let HirExprKind::MemRead { mem, index } = &init.kind else {
                unreachable!()
            };
            let mut pre = Vec::new();
            let new_idx = self.expr(index, &mut pre);
            out.append(&mut pre);
            out.push(HirStmt::Bind {
                local: *local,
                init: HirExpr::new(
                    init.ty.clone(),
                    init.span,
                    HirExprKind::MemRead { mem: mem.clone(), index: Box::new(new_idx) },
                ),
                span: *span,
            });
            return;
        }

        let mut pre = Vec::new();
        let rewritten = match stmt {
            HirStmt::Bind { local, init, span } => HirStmt::Bind {
                local: *local,
                init: self.expr(init, &mut pre),
                span: *span,
            },
            HirStmt::BlockingSend { pipe, value, span } => HirStmt::BlockingSend {
                pipe: *pipe,
                value: self.expr(value, &mut pre),
                span: *span,
            },
            HirStmt::PriorityEnc { is_last, mask, idx, found, span } => HirStmt::PriorityEnc {
                is_last: *is_last,
                mask: self.expr(mask, &mut pre),
                idx: *idx,
                found: *found,
                span: *span,
            },
            HirStmt::TryCast {
                enum_ty,
                all_covered,
                valid_discriminants,
                arg,
                val,
                valid,
                span,
            } => HirStmt::TryCast {
                enum_ty: enum_ty.clone(),
                all_covered: *all_covered,
                valid_discriminants: valid_discriminants.clone(),
                arg: self.expr(arg, &mut pre),
                val: *val,
                valid: *valid,
                span: *span,
            },
            HirStmt::CallMulti { fun, args, dests, assign_dest, span } => {
                let new_args = args
                    .iter()
                    .map(|a| match a {
                        HirCallArg::In(e) => HirCallArg::In(self.expr(e, &mut pre)),
                        HirCallArg::InOut { read, target } => HirCallArg::InOut {
                            read: self.expr(read, &mut pre),
                            target: self.lvalue(target, &mut pre),
                        },
                    })
                    .collect();
                let new_assign = assign_dest.as_ref().map(|lv| self.lvalue(lv, &mut pre));
                HirStmt::CallMulti {
                    fun: *fun,
                    args: new_args,
                    dests: dests.clone(),
                    assign_dest: new_assign,
                    span: *span,
                }
            }
            HirStmt::Assign { lvalue, rvalue, span } => HirStmt::Assign {
                lvalue: self.lvalue(lvalue, &mut pre),
                rvalue: self.expr(rvalue, &mut pre),
                span: *span,
            },
            HirStmt::EffectExpr { expr, span } => {
                HirStmt::EffectExpr { expr: self.expr(expr, &mut pre), span: *span }
            }
            HirStmt::If { cond, then_body, else_body, span } => {
                let c = self.expr(cond, &mut pre);
                HirStmt::If {
                    cond: c,
                    then_body: self.block(then_body),
                    else_body: self.block(else_body),
                    span: *span,
                }
            }
            HirStmt::Match { scrutinee, tag_hi, tag_lo, tag_width, arms, span } => {
                let sc = self.expr(scrutinee, &mut pre);
                let new_arms = arms
                    .iter()
                    .map(|a| HirMatchArm {
                        labels: a.labels.clone(),
                        payload_bind: a.payload_bind.clone(),
                        is_unreachable: a.is_unreachable,
                        body: self.block(&a.body),
                        span: a.span,
                    })
                    .collect();
                HirStmt::Match {
                    scrutinee: sc,
                    tag_hi: *tag_hi,
                    tag_lo: *tag_lo,
                    tag_width: *tag_width,
                    arms: new_arms,
                    span: *span,
                }
            }
            HirStmt::For { binding, lo, hi, body, span } => HirStmt::For {
                binding: *binding,
                lo: *lo,
                hi: *hi,
                body: self.block(body),
                span: *span,
            },
            HirStmt::Loop { body, span } => {
                HirStmt::Loop { body: self.block(body), span: *span }
            }
            HirStmt::Assert { cond, message, is_fatal, span } => HirStmt::Assert {
                cond: self.expr(cond, &mut pre),
                message: message.clone(),
                is_fatal: *is_fatal,
                span: *span,
            },
            other => other.clone(),
        };
        out.append(&mut pre);
        out.push(rewritten);
    }
}

fn hoist_sync_reads(
    body: &[HirStmt],
    locals: &[HirLocal],
    sync_mem: &dyn Fn(usize) -> bool,
) -> (Vec<HirStmt>, Vec<HirLocal>) {
    let mut h = Hoister { locals: locals.to_vec(), sync_mem, next: 0 };
    let stmts = h.block(body);
    (stmts, h.locals)
}

// ---- Scheduling ----------------------------------------------------------

fn needs_states(stmt: &HirStmt, locals: &[HirLocal], sync_mem: &dyn Fn(usize) -> bool) -> bool {
    if contains_barrier(stmt) {
        return true;
    }
    match stmt {
        HirStmt::Break { .. } | HirStmt::Loop { .. } => true,
        _ if as_sync_read(stmt, locals, sync_mem).is_some() => true,
        HirStmt::If { then_body, else_body, .. } => {
            then_body.iter().any(|s| needs_states(s, locals, sync_mem))
                || else_body.iter().any(|s| needs_states(s, locals, sync_mem))
        }
        HirStmt::Match { arms, .. } => {
            arms.iter().any(|a| a.body.iter().any(|s| needs_states(s, locals, sync_mem)))
        }
        HirStmt::For { body, .. } => body.iter().any(|s| needs_states(s, locals, sync_mem)),
        _ => false,
    }
}

fn stmt_span(stmt: &HirStmt) -> Span {
    match stmt {
        HirStmt::Bind { span, .. }
        | HirStmt::BlockingRecv { span, .. }
        | HirStmt::BlockingSend { span, .. }
        | HirStmt::TryRecv { span, .. }
        | HirStmt::Peek { span, .. }
        | HirStmt::PriorityEnc { span, .. }
        | HirStmt::TryCast { span, .. }
        | HirStmt::CallMulti { span, .. }
        | HirStmt::StateCallStmt { span, .. }
        | HirStmt::Assign { span, .. }
        | HirStmt::EffectExpr { span, .. }
        | HirStmt::If { span, .. }
        | HirStmt::Match { span, .. }
        | HirStmt::For { span, .. }
        | HirStmt::Loop { span, .. }
        | HirStmt::Break { span }
        | HirStmt::Return { span, .. }
        | HirStmt::Assert { span, .. } => *span,
    }
}

fn place_pending<'a>(
    pending: &mut Vec<&'a HirStmt>,
    target: Target,
    cont: Target,
    states: &mut Vec<State<'a>>,
) -> Target {
    if pending.is_empty() {
        return target;
    }
    let leading: Vec<&'a HirStmt> = pending.drain(..).rev().collect();
    match target {
        Target::State(ix) if target != cont && !states[ix].pinned => {
            let mut merged = leading;
            merged.extend(std::mem::take(&mut states[ix].stmts));
            states[ix].stmts = merged;
            Target::State(ix)
        }
        other => {
            states.push(State {
                stmts: leading,
                barrier: None,
                mem_read: None,
                post: Vec::new(),
                next: Next::Straight(other),
                pinned: false,
            });
            Target::State(states.len() - 1)
        }
    }
}

fn retarget(states: &mut [State], from: usize, to: Target) {
    fn swap(t: &mut Target, from: usize, to: Target) {
        if *t == Target::State(from) {
            *t = to;
        }
    }
    for st in states.iter_mut() {
        match &mut st.next {
            Next::Straight(t) => swap(t, from, to),
            Next::Branch { then_t, else_t, .. } => {
                swap(then_t, from, to);
                swap(else_t, from, to);
            }
            Next::Switch { targets, .. } => {
                for t in targets.iter_mut() {
                    swap(t, from, to);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn schedule<'a>(
    stmts: &'a [HirStmt],
    cont: Target,
    brk: Target,
    states: &mut Vec<State<'a>>,
    locals: &[HirLocal],
    sync_mem: &dyn Fn(usize) -> bool,
    sink: &mut DiagSink,
) -> Option<Target> {
    let mut target = cont;
    let mut pending: Vec<&'a HirStmt> = Vec::new();

    for stmt in stmts.iter().rev() {
        if let HirStmt::For { span, .. } = stmt
            && needs_states(stmt, locals, sync_mem)
        {
            sink.err_span(
                *span,
                "a `for` body must be combinational; blocking transfers, synchronous reads, `loop`, and `break` require an explicit process loop",
            );
            return None;
        }

        // Blocking receive / send barrier.
        let barrier = match stmt {
            HirStmt::BlockingRecv { local, pipe, span } => Some(Barrier {
                pipe_ix: pipe.0 as usize,
                is_recv: true,
                bind: *local,
                value: None,
                span: *span,
            }),
            HirStmt::BlockingSend { pipe, value, span } => Some(Barrier {
                pipe_ix: pipe.0 as usize,
                is_recv: false,
                bind: None,
                value: Some(value.clone()),
                span: *span,
            }),
            _ => None,
        };
        if let Some(barrier) = barrier {
            let mut post: Vec<&HirStmt> = pending.drain(..).rev().collect();
            let next = match target {
                Target::State(ix) if states[ix].is_bare_branch() => {
                    post.extend(states[ix].stmts.iter().copied());
                    states[ix].next.clone()
                }
                other => Next::Straight(other),
            };
            states.push(State {
                stmts: Vec::new(),
                barrier: Some(barrier),
                mem_read: None,
                post,
                next,
                pinned: false,
            });
            target = Target::State(states.len() - 1);
            continue;
        }

        if let Some(read) = as_sync_read(stmt, locals, sync_mem) {
            target = place_pending(&mut pending, target, cont, states);
            states.push(State {
                stmts: Vec::new(),
                barrier: None,
                mem_read: Some(read),
                post: Vec::new(),
                next: Next::Straight(target),
                pinned: false,
            });
            target = Target::State(states.len() - 1);
            continue;
        }

        if let HirStmt::If { cond, then_body, else_body, .. } = stmt
            && needs_states(stmt, locals, sync_mem)
        {
            target = place_pending(&mut pending, target, cont, states);
            let then_t = schedule(then_body, target, brk, states, locals, sync_mem, sink)?;
            let else_t = if else_body.is_empty() {
                target
            } else {
                schedule(else_body, target, brk, states, locals, sync_mem, sink)?
            };
            states.push(State {
                stmts: Vec::new(),
                barrier: None,
                mem_read: None,
                post: Vec::new(),
                next: Next::Branch { cond: cond.clone(), then_t, else_t },
                pinned: false,
            });
            target = Target::State(states.len() - 1);
            continue;
        }

        if let HirStmt::Match { scrutinee, tag_hi, tag_lo, tag_width, arms, .. } = stmt
            && needs_states(stmt, locals, sync_mem)
        {
            target = place_pending(&mut pending, target, cont, states);
            let mut targets = Vec::with_capacity(arms.len());
            for arm in arms {
                let t = if arm.is_unreachable {
                    target
                } else {
                    schedule(&arm.body, target, brk, states, locals, sync_mem, sink)?
                };
                targets.push(t);
            }
            states.push(State {
                stmts: Vec::new(),
                barrier: None,
                mem_read: None,
                post: Vec::new(),
                next: Next::Switch {
                    scrutinee: scrutinee.clone(),
                    tag_hi: *tag_hi,
                    tag_lo: *tag_lo,
                    tag_width: *tag_width,
                    arms: arms.clone(),
                    targets,
                },
                pinned: false,
            });
            target = Target::State(states.len() - 1);
            continue;
        }

        if matches!(stmt, HirStmt::Break { .. }) {
            pending.clear();
            target = brk;
            continue;
        }

        if let HirStmt::Loop { body, span } = stmt {
            let after = place_pending(&mut pending, target, cont, states);
            if let Target::State(ix) = after {
                states[ix].pinned = true;
            }
            states.push(State::dead());
            let head = states.len() - 1;
            let entry = schedule(body, Target::State(head), after, states, locals, sync_mem, sink)?;
            if entry == Target::State(head) {
                sink.err_span(*span, "a `loop` with no blocking operation would never advance");
                return None;
            }
            retarget(states, head, entry);
            if let Target::State(ix) = entry {
                states[ix].pinned = true;
            }
            target = entry;
            continue;
        }

        if needs_states(stmt, locals, sync_mem) {
            sink.err_span(
                stmt_span(stmt),
                "a blocking `@rcv`, a `@send`, a `break` or a `bram` read needs a statement that can hold states: an `if`, a `match` or a `loop`",
            );
            return None;
        }
        pending.push(stmt);
    }

    Some(place_pending(&mut pending, target, cont, states))
}

fn schedule_body<'a>(
    body: &'a [HirStmt],
    locals: &[HirLocal],
    sync_mem: &dyn Fn(usize) -> bool,
    sink: &mut DiagSink,
) -> Option<Vec<State<'a>>> {
    let mut built: Vec<State<'a>> = Vec::new();
    let entry = schedule(body, Target::Exit, Target::Halt, &mut built, locals, sync_mem, sink)?;

    let entry = match entry {
        Target::State(ix) => ix,
        Target::Exit | Target::Halt => {
            sink.err_span(
                body.first().map(stmt_span).unwrap_or_else(crate::driver::nowhere),
                "a `loop` with no blocking operation would never advance",
            );
            return None;
        }
    };

    let mut order: Vec<usize> = Vec::new();
    let mut seen = vec![false; built.len()];
    let mut stack = vec![entry];
    while let Some(ix) = stack.pop() {
        if seen[ix] {
            continue;
        }
        seen[ix] = true;
        order.push(ix);
        match &built[ix].next {
            Next::Straight(Target::State(j)) => stack.push(*j),
            Next::Branch { then_t, else_t, .. } => {
                if let Target::State(j) = else_t {
                    stack.push(*j);
                }
                if let Target::State(j) = then_t {
                    stack.push(*j);
                }
            }
            Next::Switch { targets, .. } => {
                for t in targets.iter().rev() {
                    if let Target::State(j) = t {
                        stack.push(*j);
                    }
                }
            }
            _ => {}
        }
    }

    let mut new_ix = vec![usize::MAX; built.len()];
    for (new, old) in order.iter().enumerate() {
        new_ix[*old] = new;
    }
    let remap = |t: Target| match t {
        Target::State(ix) => Target::State(new_ix[ix]),
        other => other,
    };

    let mut slots: Vec<Option<State<'a>>> = built.into_iter().map(Some).collect();
    let mut states: Vec<State<'a>> = Vec::with_capacity(order.len());
    for old in &order {
        let mut st = slots[*old].take().expect("each state is visited once");
        st.next = match st.next {
            Next::Straight(t) => Next::Straight(remap(t)),
            Next::Branch { cond, then_t, else_t } => {
                Next::Branch { cond, then_t: remap(then_t), else_t: remap(else_t) }
            }
            Next::Switch { scrutinee, tag_hi, tag_lo, tag_width, arms, targets } => Next::Switch {
                scrutinee,
                tag_hi,
                tag_lo,
                tag_width,
                arms,
                targets: targets.into_iter().map(remap).collect(),
            },
        };
        states.push(st);
    }

    if states.iter().all(|s| s.barrier.is_none() && s.mem_read.is_none()) {
        sink.err_span(
            body.first().map(stmt_span).unwrap_or_else(crate::driver::nowhere),
            "a `loop` with no blocking operation would never advance",
        );
        return None;
    }
    Some(states)
}

fn lowering_order(states: &[State]) -> Vec<usize> {
    let mut seen = vec![false; states.len()];
    let mut post = Vec::new();
    let mut stack = vec![(0, false)];
    while let Some((ix, leaving)) = stack.pop() {
        if leaving {
            post.push(ix);
            continue;
        }
        if seen[ix] {
            continue;
        }
        seen[ix] = true;
        stack.push((ix, true));
        let mut visit = |target: Target| {
            if let Target::State(next) = target {
                stack.push((next, false));
            }
        };
        match &states[ix].next {
            Next::Straight(target) => visit(*target),
            Next::Branch { then_t, else_t, .. } => {
                visit(*then_t);
                visit(*else_t);
            }
            Next::Switch { targets, .. } => {
                for target in targets {
                    visit(*target);
                }
            }
        }
    }
    post.reverse();
    post
}

// ---- Liveness & Crossing Analysis on Typed HIR ---------------------------

pub(crate) fn local_reads_of_expr(e: &HirExpr, locals: &[HirLocal], out: &mut HashSet<String>) {
    match &e.kind {
        HirExprKind::Local(lid) => {
            out.insert(locals[lid.0 as usize].rtl_name.clone());
        }
        HirExprKind::MemRead { index, .. } => local_reads_of_expr(index, locals, out),
        HirExprKind::Bin { lhs, rhs, .. }
        | HirExprKind::Pow { lhs, rhs }
        | HirExprKind::Cmp { lhs, rhs, .. }
        | HirExprKind::DynSlice { arg: lhs, base: rhs, .. }
        | HirExprKind::ArrayIndex { base: lhs, index: rhs, .. }
        | HirExprKind::OneHotMux { mask: lhs, array: rhs } => {
            local_reads_of_expr(lhs, locals, out);
            local_reads_of_expr(rhs, locals, out);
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
        | HirExprKind::TrySend { value: arg, .. } => local_reads_of_expr(arg, locals, out),
        HirExprKind::Select { cond, then_val, else_val } => {
            local_reads_of_expr(cond, locals, out);
            local_reads_of_expr(then_val, locals, out);
            local_reads_of_expr(else_val, locals, out);
        }
        HirExprKind::Concat(ps) | HirExprKind::Call { args: ps, .. } => {
            for p in ps {
                local_reads_of_expr(p, locals, out);
            }
        }
        _ => {}
    }
}

fn local_reads_of_lvalue(lv: &HirLvalue, locals: &[HirLocal], out: &mut HashSet<String>) {
    if let HirLvalueBase::Local(lid) = lv.base
        && !lv.steps.is_empty()
    {
        out.insert(locals[lid.0 as usize].rtl_name.clone());
    }
    for step in &lv.steps {
        if let HirLvalueStep::DynIndex { index, .. } = step {
            local_reads_of_expr(index, locals, out);
        }
    }
}

pub(crate) fn local_reads_of_stmt(stmt: &HirStmt, locals: &[HirLocal], out: &mut HashSet<String>) {
    match stmt {
        HirStmt::Bind { init, .. }
        | HirStmt::BlockingSend { value: init, .. }
        | HirStmt::EffectExpr { expr: init, .. }
        | HirStmt::PriorityEnc { mask: init, .. }
        | HirStmt::TryCast { arg: init, .. }
        | HirStmt::Assert { cond: init, .. } => local_reads_of_expr(init, locals, out),
        HirStmt::Assign { lvalue, rvalue, .. } => {
            local_reads_of_lvalue(lvalue, locals, out);
            local_reads_of_expr(rvalue, locals, out);
        }
        HirStmt::CallMulti { args, assign_dest, .. } => {
            for a in args {
                match a {
                    HirCallArg::In(e) => local_reads_of_expr(e, locals, out),
                    HirCallArg::InOut { read, target } => {
                        local_reads_of_expr(read, locals, out);
                        local_reads_of_lvalue(target, locals, out);
                    }
                }
            }
            if let Some(lv) = assign_dest {
                local_reads_of_lvalue(lv, locals, out);
            }
        }
        HirStmt::If { cond, then_body, else_body, .. } => {
            local_reads_of_expr(cond, locals, out);
            for s in then_body {
                local_reads_of_stmt(s, locals, out);
            }
            for s in else_body {
                local_reads_of_stmt(s, locals, out);
            }
        }
        HirStmt::Match { scrutinee, arms, .. } => {
            local_reads_of_expr(scrutinee, locals, out);
            for a in arms {
                for s in &a.body {
                    local_reads_of_stmt(s, locals, out);
                }
            }
        }
        HirStmt::For { body, .. } | HirStmt::Loop { body, .. } => {
            for s in body {
                local_reads_of_stmt(s, locals, out);
            }
        }
        HirStmt::Return { value: Some(e), .. } => local_reads_of_expr(e, locals, out),
        _ => {}
    }
}

pub(crate) fn local_defs_of_stmt(stmt: &HirStmt, locals: &[HirLocal], out: &mut HashSet<String>) {
    let mut add = |lid: LocalId| {
        out.insert(locals[lid.0 as usize].rtl_name.clone());
    };
    match stmt {
        HirStmt::Bind { local, .. } => add(*local),
        HirStmt::BlockingRecv { local: Some(l), .. } => add(*l),
        HirStmt::TryRecv { val, ok, .. } | HirStmt::Peek { val, ok, .. } => {
            if let Some(l) = val {
                add(*l);
            }
            if let Some(l) = ok {
                add(*l);
            }
        }
        HirStmt::PriorityEnc { idx, found, .. } => {
            if let Some(l) = idx {
                add(*l);
            }
            if let Some(l) = found {
                add(*l);
            }
        }
        HirStmt::TryCast { val, valid, .. } => {
            if let Some(l) = val {
                add(*l);
            }
            if let Some(l) = valid {
                add(*l);
            }
        }
        HirStmt::CallMulti { dests, .. } => {
            for l in dests.iter().flatten() {
                add(*l);
            }
        }
        _ => {}
    }
}

fn defines_of(st: &State, locals: &[HirLocal]) -> HashSet<String> {
    let mut out = HashSet::new();
    for stmt in st.stmts.iter().chain(st.post.iter()) {
        local_defs_of_stmt(stmt, locals, &mut out);
    }
    if let Some(lid) = st.barrier.as_ref().and_then(|b| b.bind) {
        out.insert(locals[lid.0 as usize].rtl_name.clone());
    }
    if let Some(read) = &st.mem_read {
        out.insert(locals[read.bind.0 as usize].rtl_name.clone());
    }
    if let Next::Switch { arms, .. } = &st.next {
        for arm in arms {
            if let Some((lid, _, _, _)) = arm.payload_bind {
                out.insert(locals[lid.0 as usize].rtl_name.clone());
            }
        }
    }
    out
}

fn mutable_definitions(st: &State, locals: &[HirLocal]) -> Vec<String> {
    let mut defs = HashSet::new();
    for stmt in st.stmts.iter().chain(st.post.iter()) {
        local_defs_of_stmt(stmt, locals, &mut defs);
    }
    if let Some(lid) = st.barrier.as_ref().and_then(|b| b.bind) {
        defs.insert(locals[lid.0 as usize].rtl_name.clone());
    }
    let mut out: Vec<String> = locals
        .iter()
        .filter(|l| l.is_mutable && defs.contains(&l.rtl_name))
        .map(|l| l.rtl_name.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn reads_in(st: &State, locals: &[HirLocal]) -> HashSet<String> {
    let mut r = HashSet::new();
    for stmt in st.stmts.iter().chain(st.post.iter()) {
        local_reads_of_stmt(stmt, locals, &mut r);
    }
    if let Some(v) = st.barrier.as_ref().and_then(|b| b.value.as_ref()) {
        local_reads_of_expr(v, locals, &mut r);
    }
    if let Some(read) = &st.mem_read {
        local_reads_of_expr(read.addr, locals, &mut r);
    }
    if let Next::Branch { cond, .. } = &st.next {
        local_reads_of_expr(cond, locals, &mut r);
    }
    if let Next::Switch { scrutinee, .. } = &st.next {
        local_reads_of_expr(scrutinee, locals, &mut r);
    }
    r
}

fn crossing(states: &[State], locals: &[HirLocal]) -> Vec<HashSet<String>> {
    let defines: Vec<HashSet<String>> = states.iter().map(|s| defines_of(s, locals)).collect();
    let reads: Vec<HashSet<String>> = states.iter().map(|s| reads_in(s, locals)).collect();

    (0..states.len())
        .map(|i| {
            defines[i]
                .iter()
                .filter(|name| {
                    reads.iter().enumerate().any(|(j, r)| j != i && r.contains(*name))
                })
                .cloned()
                .collect()
        })
        .collect()
}

pub fn in_state(low: &mut Lowerer, state: ValueId, ty: &Ty, k: u128) -> ValueId {
    let konst = low.emit_const(ty.clone(), k);
    low.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Eq, lhs: state, rhs: konst })
}

pub fn any_of(low: &mut Lowerer, conds: &[ValueId]) -> ValueId {
    let mut acc: Option<ValueId> = None;
    for c in conds {
        acc = Some(match acc {
            None => *c,
            Some(prev) => low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: prev, rhs: *c }),
        });
    }
    acc.unwrap_or_else(|| low.emit_const(Ty::BOOL, 0))
}

pub fn state_width(n: usize) -> u32 {
    let mut w = 1u32;
    while (1usize << w) < n {
        w += 1;
    }
    w
}

// ---- Blocking FSM Lowering -----------------------------------------------

pub fn lower_blocking(
    proc: &HirProcess,
    mut low: Lowerer,
    mut env: Env,
    reg_names: Vec<String>,
    reg_tys: Vec<Ty>,
    reg_resets: Vec<BitVal>,
    sink: &mut DiagSink,
) -> Option<crate::ir::Module> {
    let errors_before = sink.error_mark();
    // Pop the un-hoisted `proc.locals` pushed by `lower_process`; we will push
    // `hoisted_locals` once synchronous reads have been lifted.
    low.pop_locals();

    let sync_mems: Vec<usize> = (0..low.mems.len())
        .filter(|ix| low.mems[*ix].kind != MemKind::LutRam)
        .collect();
    let sync_mem = |ix: usize| sync_mems.contains(&ix);

    let (hoisted_stmts, hoisted_locals) = hoist_sync_reads(&proc.body, &proc.locals, &sync_mem);
    let states_sched = schedule_body(&hoisted_stmts, &hoisted_locals, &sync_mem, sink)?;
    let n_states = states_sched.len();

    let halts = states_sched.iter().any(|st| match &st.next {
        Next::Straight(t) => *t == Target::Halt,
        Next::Branch { then_t, else_t, .. } => *then_t == Target::Halt || *else_t == Target::Halt,
        Next::Switch { targets, .. } => targets.contains(&Target::Halt),
    });
    let done_state = n_states as u128;
    let needs_terminal = !proc.repeats || halts;
    let encoded_states = if needs_terminal { n_states + 1 } else { n_states };
    let st_ty = Ty::UInt(state_width(encoded_states));
    let st_slot = reg_names.len();
    let state = low.emit(st_ty.clone(), Op::RegRead(st_slot as u32));
    low.name_value(state, "state".to_string());

    let pipe_base = st_slot + 1;
    let mut pipe_regs: Vec<(String, Ty, usize)> = Vec::new();
    for ix in 0..low.pipes.len() {
        let name = low.pipes[ix].name.clone();
        let ty = low.pipes[ix].ty.clone();
        let slot = pipe_base + pipe_regs.len();
        if low.pipes[ix].is_input {
            pipe_regs.push((format!("{}_rsalt_q", name), SALT, slot));
            low.pipes[ix].salt_reg = Some(slot);
        } else {
            pipe_regs.push((format!("{}_e0", name), ty.clone(), slot));
            pipe_regs.push((format!("{}_e1", name), ty, slot + 1));
            pipe_regs.push((format!("{}_wsalt_q", name), SALT, slot + 2));
            low.pipes[ix].slot_reg = Some(slot);
        }
    }
    let pipe_slots = pipe_regs.len();

    for ix in 0..low.pipes.len() {
        let is_input = low.pipes[ix].is_input;
        let slot = if is_input {
            low.pipes[ix].salt_reg.expect("input pipe rsalt")
        } else {
            low.pipes[ix].slot_reg.expect("output pipe slot") + 2
        };
        let name = low.pipes[ix].name.clone();
        let own = low.emit(SALT, Op::RegRead(slot as u32));
        let blocked = if is_input { low.pipe_empty(ix, own) } else { low.pipe_full(ix, own) };
        let movable = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: blocked });
        low.pipes[ix].movable = Some(movable);
        if is_input {
            let item = low.pipe_item_at(ix, own);
            low.pipes[ix].item = Some(item);
        } else {
            let idx = low.salt_idx(own, format!("{}_widx", name));
            low.pipes[ix].idx = Some(idx);
        }
    }

    let mut in_st: Vec<ValueId> = Vec::with_capacity(n_states);
    for k in 0..n_states {
        let c = in_state(&mut low, state, &st_ty, k as u128);
        low.name_value(c, format!("in_s{}", k));
        in_st.push(c);
    }

    let mut fires: Vec<ValueId> = Vec::with_capacity(n_states);
    for (k, st) in states_sched.iter().enumerate() {
        let Some(barrier) = &st.barrier else {
            fires.push(in_st[k]);
            continue;
        };
        let h = low.pipes[barrier.pipe_ix].movable.expect("computed once above");
        let f = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: in_st[k], rhs: h });
        low.name_value(f, format!("fire_s{}", k));
        fires.push(f);
    }

    let mut drivers: Vec<(crate::ir::PortId, ValueId)> = Vec::new();
    let mut pipe_next: Vec<(usize, ValueId)> = Vec::new();
    let mut pushes: Vec<(usize, ValueId, ValueId)> = Vec::new();

    let mut cross = crossing(&states_sched, &hoisted_locals);
    let mutable_locals: HashSet<String> = states_sched
        .iter()
        .flat_map(|s| mutable_definitions(s, &hoisted_locals))
        .collect();
    for set in &mut cross {
        set.retain(|n| !mutable_locals.contains(n));
    }

    let mut reads_per_mem = vec![0usize; low.mems.len()];
    for st in &states_sched {
        if let Some(read) = &st.mem_read {
            reads_per_mem[read.mem_ix] += 1;
        }
    }
    for (k, st) in states_sched.iter().enumerate() {
        if let Some(read) = &st.mem_read
            && reads_per_mem[read.mem_ix] == 1
        {
            cross[k].remove(&hoisted_locals[read.bind.0 as usize].rtl_name);
        }
    }

    let mut slot_of: HashMap<String, usize> = HashMap::new();
    let mut cross_order: Vec<String> = Vec::new();
    let mut read_delay_slot: Vec<Option<usize>> = vec![None; n_states];
    let mut read_delay_order: Vec<usize> = Vec::new();
    let mut next_slot = pipe_base + pipe_slots;
    for (k, st) in states_sched.iter().enumerate() {
        let crosses = st
            .mem_read
            .as_ref()
            .is_some_and(|r| cross[k].contains(&hoisted_locals[r.bind.0 as usize].rtl_name));
        if crosses {
            read_delay_slot[k] = Some(next_slot);
            read_delay_order.push(k);
            next_slot += 1;
        }
    }
    for set in &cross {
        let mut names: Vec<String> = set.iter().cloned().collect();
        names.sort();
        for n in names {
            if !slot_of.contains_key(&n) {
                slot_of.insert(n.clone(), next_slot);
                cross_order.push(n);
                next_slot += 1;
            }
        }
    }

    let mut mem_reads: Vec<(usize, usize, ValueId)> = Vec::new();
    let mut send_values: Vec<(usize, usize, ValueId)> = Vec::new();
    let mut nonblocking: Vec<Vec<ValueId>> = vec![Vec::new(); low.pipes.len()];
    let mut cross_writes: Vec<(String, ValueId, ValueId, Ty)> = Vec::new();
    let mut branch_conds: Vec<Option<ValueId>> = vec![None; n_states];
    let mut switch_sel: Vec<Option<SwitchSel>> = vec![None; n_states];
    let var_start: Vec<Option<ValueId>> = reg_names
        .iter()
        .map(|n| env.get(n).and_then(|b| b.value))
        .collect();
    let mut var_writes: Vec<Vec<(usize, ValueId)>> = vec![Vec::new(); reg_names.len()];
    let mut locals: Vec<LocalReg> = Vec::new();
    let mut mem_writes: Vec<Vec<(usize, usize, crate::ir::WritePort)>> =
        vec![Vec::new(); low.mems.len()];

    // Store owned `hoisted_locals` inside `low` for the duration of state lowering.
    low.push_owned_locals(hoisted_locals.clone());

    for k in lowering_order(&states_sched) {
        let st = &states_sched[k];
        low.transfer_paths.clear();
        for ix in 0..low.pipes.len() {
            let pipe = low.pipes[ix].clone();
            let handshake = pipe.movable.expect("computed once above");
            let f = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: fires[k], rhs: handshake });
            low.name_value_safe(f, format!("{}_xfer_s{}", pipe.name, k));
            low.pipes[ix].fired = Some(f);
            low.pipes[ix].used = st.barrier.as_ref().is_some_and(|b| b.pipe_ix == ix);
            low.pipes[ix].sent = None;
            low.pipes[ix].send_guard = None;
        }

        for (ix, name) in reg_names.iter().enumerate() {
            if let (Some(v), Some(b)) = (var_start[ix], env.get_mut(name)) {
                b.value = Some(v);
            }
        }
        for local in &locals {
            env.insert(local.name.clone(), Binding::variable(local.held, local.ty.clone()));
        }
        low.clear_write_slots(&mut env);

        let assertion_start = low.asserts.len();
        for stmt in &st.stmts {
            crate::ir::lower_stmt_pub(&mut low, stmt, &mut env, sink)?;
        }

        let barrier_value = match st.barrier.as_ref().and_then(|b| b.value.as_ref()) {
            Some(expr) => Some(crate::ir::lower_expr(&mut low, expr, &env, sink)?),
            None => None,
        };

        if let Some(read) = &st.mem_read {
            let elem = low.mems[read.mem_ix].elem.clone();
            let bind_rtl = hoisted_locals[read.bind.0 as usize].rtl_name.clone();
            let addr = crate::ir::lower_expr(&mut low, read.addr, &env, sink)?;
            mem_reads.push((read.mem_ix, k, addr));
            let q = low.emit(elem.clone(), Op::MemReadReg { mem: read.mem_ix as u32, port: 0 });
            let q = if let Some((hit, data)) = low.pending_write(read.mem_ix, addr, &env) {
                let mut held = Vec::new();
                for (suffix, ty, value) in [("hit", Ty::BOOL, hit), ("data", elem.clone(), data)] {
                    let reg = low.emit(ty.clone(), Op::RegRead(next_slot as u32));
                    next_slot += 1;
                    locals.push(LocalReg {
                        name: format!("@forward_s{}_{}", k, suffix),
                        ty,
                        held: reg,
                        writes: vec![(k, value)],
                    });
                    held.push(reg);
                }
                low.emit(elem.clone(), Op::Mux { cond: held[0], then_val: held[1], else_val: q })
            } else {
                q
            };
            let q = if let Some(ok) = low.address_in_bounds(read.mem_ix, addr) {
                let reg = low.emit(Ty::BOOL, Op::RegRead(next_slot as u32));
                next_slot += 1;
                locals.push(LocalReg {
                    name: format!("@inrange_s{}_{}", k, bind_rtl),
                    ty: Ty::BOOL,
                    held: reg,
                    writes: vec![(k, ok)],
                });
                low.guarded_read(Some(reg), q, &elem)
            } else {
                q
            };
            env.insert(bind_rtl, Binding::constant(q, elem));
        }

        if let Some(bind_lid) = st.barrier.as_ref().and_then(|b| b.bind) {
            let barrier = st.barrier.as_ref().expect("bind implies barrier");
            let pipe = low.pipes[barrier.pipe_ix].clone();
            let data = pipe.item.expect("input pipe item");
            let ty = pipe.ty;
            let loc = &hoisted_locals[bind_lid.0 as usize];
            env.insert(
                loc.rtl_name.clone(),
                if loc.is_mutable {
                    Binding::variable(data, ty)
                } else {
                    Binding::constant(data, ty)
                },
            );
        }

        for stmt in &st.post {
            crate::ir::lower_stmt_pub(&mut low, stmt, &mut env, sink)?;
        }

        if let Next::Branch { cond, .. } = &st.next {
            let v = crate::ir::lower_expr(&mut low, cond, &env, sink)?;
            low.name_value(v, format!("branch_s{}", k));
            branch_conds[k] = Some(v);
        }

        if let Next::Switch { scrutinee, tag_hi, tag_lo, tag_width, arms, .. } = &st.next {
            let sc_val = crate::ir::lower_expr(&mut low, scrutinee, &env, sink)?;
            let sc_ty = low.ty_of(sc_val);
            let tag = if *tag_lo == 0 && *tag_width == sc_ty.bit_width() {
                sc_val
            } else {
                let t = low.emit(
                    Ty::UInt(*tag_width),
                    Op::Slice { arg: sc_val, hi: *tag_hi, lo: *tag_lo },
                );
                low.name_value_safe(t, format!("sel_s{}", k));
                t
            };
            if tag == sc_val {
                low.name_value_safe(tag, format!("sel_s{}", k));
            }

            for arm in arms.iter().filter(|a| !a.is_unreachable) {
                if let Some((lid, hi, lo, pty)) = &arm.payload_bind {
                    let v = low.emit(pty.clone(), Op::Slice { arg: sc_val, hi: *hi, lo: *lo });
                    let rtl = hoisted_locals[lid.0 as usize].rtl_name.clone();
                    low.name_value_safe(v, rtl.clone());
                    env.insert(rtl, Binding::constant(v, pty.clone()));
                }
            }

            let labels = arms
                .iter()
                .map(|a| {
                    if a.is_unreachable {
                        None
                    } else {
                        Some(a.labels.clone().unwrap_or_default())
                    }
                })
                .collect();
            switch_sel[k] = Some((tag, labels));
        }

        for (ix, uses) in nonblocking.iter_mut().enumerate() {
            let used_here = low.pipes[ix].used;
            let barriered_here = st.barrier.as_ref().is_some_and(|b| b.pipe_ix == ix);
            if !used_here || barriered_here {
                continue;
            }
            uses.push(low.pipe_transfer(ix));
            if !low.pipes[ix].is_input
                && let Some(v) = low.pipes[ix].sent
            {
                send_values.push((ix, k, v));
            }
        }

        let read_ready = read_delay_slot[k].map(|slot| {
            let d = low.emit(Ty::BOOL, Op::RegRead(slot as u32));
            low.name_value_safe(d, format!("rd_valid_s{}", k));
            d
        });
        let read_bind = st
            .mem_read
            .as_ref()
            .map(|r| hoisted_locals[r.bind.0 as usize].rtl_name.clone());

        for name in mutable_definitions(st, &hoisted_locals) {
            if !locals.iter().any(|l| l.name == name) {
                let binding = env.get(&name)?;
                let ty = binding.ty.clone();
                let held = low.emit(ty.clone(), Op::RegRead(next_slot as u32));
                next_slot += 1;
                locals.push(LocalReg { name, ty, held, writes: Vec::new() });
            }
        }
        for local in &mut locals {
            if let Some(v) = env.get(&local.name).and_then(|b| b.value)
                && v != local.held
            {
                local.writes.push((k, v));
            }
        }

        for name in &cross[k] {
            let capture = match (&read_bind, read_ready) {
                (Some(bind), Some(d)) if bind == name => d,
                _ => fires[k],
            };
            if let Some(b) = env.get(name).cloned()
                && let Some(v) = b.value
            {
                cross_writes.push((name.clone(), capture, v, b.ty.clone()));
            }
        }
        for (ix, name) in reg_names.iter().enumerate() {
            let now = env.get(name).and_then(|b| b.value);
            if now != var_start[ix]
                && let Some(v) = now
            {
                var_writes[ix].push((k, v));
            }
        }
        for (ix, writes) in mem_writes.iter_mut().enumerate() {
            for slot in 0..low.mem_slots(ix) {
                if let Some(p) = low.write_slot(ix, slot, &env) {
                    writes.push((k, slot, p));
                }
            }
        }

        if let Some(v) = barrier_value {
            let barrier = st.barrier.as_ref().expect("value implies barrier");
            send_values.push((barrier.pipe_ix, k, v));
        }

        for ix in assertion_start..low.asserts.len() {
            let cond = low.asserts[ix].cond;
            let inactive = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: fires[k] });
            low.asserts[ix].cond =
                low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: inactive, rhs: cond });
        }

        for name in &cross[k] {
            if let Some(slot) = slot_of.get(name).copied() {
                let ty = cross_writes
                    .iter()
                    .rev()
                    .find(|(n, _, _, _)| n == name)
                    .map(|(_, _, _, t)| t.clone());
                if let Some(ty) = ty {
                    let r = low.emit(ty.clone(), Op::RegRead(slot as u32));
                    low.name_value(r, format!("{}_r", name));
                    let live = match (&read_bind, read_ready) {
                        (Some(bind), Some(d)) if bind == name => {
                            let fresh = env
                                .get(name)
                                .and_then(|b| b.value)
                                .expect("read binding has a value");
                            let m = low.emit(
                                ty.clone(),
                                Op::Mux { cond: d, then_val: fresh, else_val: r },
                            );
                            low.name_value_safe(m, format!("{}_live", name));
                            m
                        }
                        _ => r,
                    };
                    let stays_mutable = env.get(name).is_some_and(|b| b.is_mutable);
                    env.insert(
                        name.clone(),
                        Binding {
                            value: Some(live),
                            ty,
                            is_output: false,
                            is_mutable: stays_mutable,
                        },
                    );
                }
            }
        }
    }

    low.pop_locals();

    for (ix, uses) in nonblocking.iter().enumerate() {
        let mut asks: Vec<ValueId> = states_sched
            .iter()
            .enumerate()
            .filter(|(_, s)| s.barrier.as_ref().is_some_and(|b| b.pipe_ix == ix))
            .map(|(k, _)| fires[k])
            .collect();
        asks.extend(uses);
        let active = any_of(&mut low, &asks);
        let pipe = low.pipes[ix].clone();
        low.name_value_fresh(active, format!("{}_take", pipe.name));
        if pipe.is_input {
            let slot = pipe.salt_reg.expect("input pipe rsalt");
            let rsalt_q = low.emit(SALT, Op::RegRead(slot as u32));
            let ridx = pipe.idx.expect("computed once above");
            let next = low.salt_next(rsalt_q, ridx, active);
            pipe_next.push((slot, next));
            drivers.push((pipe.rsalt_port, rsalt_q));
        } else {
            let base = pipe.slot_reg.expect("output pipe slot");
            let wsalt_q = low.emit(SALT, Op::RegRead((base + 2) as u32));
            let widx = pipe.idx.expect("computed once above");
            let next = low.salt_next(wsalt_q, widx, active);
            pipe_next.push((base + 2, next));
            drivers.push((pipe.wsalt_port, wsalt_q));
            pushes.push((ix, active, widx));
        }
    }

    for ix in 0..low.pipes.len() {
        let pipe = low.pipes[ix].clone();
        if pipe.is_input {
            continue;
        }
        let mine: Vec<(usize, ValueId)> = send_values
            .iter()
            .filter(|(p, _, _)| *p == ix)
            .map(|(_, k, v)| (*k, *v))
            .collect();
        let mut acc = match mine.first() {
            Some((_, v)) => *v,
            None => {
                sink.err_span(proc.span, format!("`{}` is never sent to", pipe.name));
                return None;
            }
        };
        for (k, v) in mine.iter().skip(1) {
            acc = low.emit(
                pipe.ty.clone(),
                Op::Mux { cond: in_st[*k], then_val: *v, else_val: acc },
            );
        }

        let (push, widx) = pushes
            .iter()
            .find(|(p, _, _)| *p == ix)
            .map(|(_, a, w)| (*a, *w))
            .expect("output pipe was driven above");
        let base = pipe.slot_reg.expect("output pipe slot");
        let e0 = low.emit(pipe.ty.clone(), Op::RegRead(base as u32));
        let e1 = low.emit(pipe.ty.clone(), Op::RegRead((base + 1) as u32));
        let not_widx = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: widx });
        let to_e0 = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: push, rhs: not_widx });
        let to_e1 = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: push, rhs: widx });
        let e0_next =
            low.emit(pipe.ty.clone(), Op::Mux { cond: to_e0, then_val: acc, else_val: e0 });
        let e1_next =
            low.emit(pipe.ty.clone(), Op::Mux { cond: to_e1, then_val: acc, else_val: e1 });
        pipe_next.push((base, e0_next));
        pipe_next.push((base + 1, e1_next));

        let pair = low.pack_entries(e0, e1, &pipe.ty);
        drivers.push((pipe.data_port, pair));
    }

    for (ix, writes) in mem_writes.iter().enumerate() {
        let writes = writes.clone();
        let ports = writes.iter().map(|(_, slot, _)| slot + 1).max().unwrap_or(0);
        let mut settled: Vec<crate::ir::WritePort> = Vec::with_capacity(ports);
        for slot in 0..ports {
            let idle = low.idle_write(ix);
            let mut we: Option<ValueId> = None;
            let mut addr = idle.addr;
            let mut data = idle.data;
            for (k, _, p) in writes.iter().filter(|(_, s, _)| *s == slot) {
                let gated =
                    low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: fires[*k], rhs: p.we });
                we = Some(match we {
                    None => gated,
                    Some(prev) => {
                        low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: prev, rhs: gated })
                    }
                });
                let addr_ty = low.ty_of(addr);
                addr = low.emit(
                    addr_ty,
                    Op::Mux { cond: gated, then_val: p.addr, else_val: addr },
                );
                let data_ty = low.ty_of(data);
                data = low.emit(
                    data_ty,
                    Op::Mux { cond: gated, then_val: p.data, else_val: data },
                );
            }
            let we = we.expect("slot in range has at least one writer");
            settled.push(crate::ir::WritePort {
                we,
                addr: low.drop_gated_mux(addr, we),
                data: low.drop_gated_mux(data, we),
            });
        }
        low.mems[ix].write = settled;
    }

    let mut generated: Vec<Reg> = Vec::new();
    let mut next_state = low.emit_const(st_ty.clone(), 0);
    for k in (0..n_states).rev() {
        let target_of = |low: &mut Lowerer, t: Target| {
            let value = match t {
                Target::State(j) => j as u128,
                Target::Exit => {
                    if proc.repeats {
                        0u128
                    } else {
                        done_state
                    }
                }
                Target::Halt => done_state,
            };
            low.emit_const(st_ty.clone(), value)
        };
        let target = match &states_sched[k].next {
            Next::Straight(t) => target_of(&mut low, *t),
            Next::Branch { then_t, else_t, .. } => {
                let then_val = target_of(&mut low, *then_t);
                let else_val = target_of(&mut low, *else_t);
                let cond = branch_conds[k].expect("branching state lowered its condition");
                low.emit(st_ty.clone(), Op::Mux { cond, then_val, else_val })
            }
            Next::Switch { targets, .. } => {
                let (tag, labels) =
                    switch_sel[k].clone().expect("switching state resolved its patterns");
                let selectable: Vec<(Vec<u128>, Target)> = labels
                    .iter()
                    .zip(targets.iter())
                    .filter_map(|(l, t)| l.clone().map(|l| (l, *t)))
                    .collect();
                let (_, default_t) = selectable.last().expect("switch has at least one arm");
                let default = target_of(&mut low, *default_t);
                let mut arms: Vec<(Vec<u128>, ValueId)> = Vec::new();
                for (l, t) in &selectable[..selectable.len() - 1] {
                    if l.is_empty() {
                        continue;
                    }
                    let v = target_of(&mut low, *t);
                    arms.push((l.clone(), v));
                }
                if arms.is_empty() {
                    default
                } else {
                    low.emit(st_ty.clone(), Op::Case { scrutinee: tag, arms, default })
                }
            }
        };
        next_state = low.emit(
            st_ty.clone(),
            Op::Mux { cond: fires[k], then_val: target, else_val: next_state },
        );
    }
    let any_fire = any_of(&mut low, &fires);
    let held = low.emit(
        st_ty.clone(),
        Op::Mux { cond: any_fire, then_val: next_state, else_val: state },
    );
    let st_reset = BitVal::zero(st_ty.bit_width());
    generated.push(Reg { name: "state".to_string(), ty: st_ty, reset: st_reset, next: held });

    pipe_next.sort_by_key(|(slot, _)| *slot);
    debug_assert_eq!(pipe_next.len(), pipe_slots, "every pipe register has a next value");
    for ((name, ty, slot), (nslot, next)) in pipe_regs.iter().zip(pipe_next.iter()) {
        debug_assert_eq!(slot, nslot);
        let reset = BitVal::zero(ty.bit_width());
        generated.push(Reg { name: name.clone(), ty: ty.clone(), reset, next: *next });
    }

    for k in &read_delay_order {
        generated.push(Reg {
            name: format!("rd_valid_s{}", k),
            ty: Ty::BOOL,
            reset: BitVal::zero(1),
            next: fires[*k],
        });
    }

    for name in &cross_order {
        let writes: Vec<(ValueId, ValueId, Ty)> = cross_writes
            .iter()
            .filter(|(n, _, _, _)| n == name)
            .map(|(_, cond, v, t)| (*cond, *v, t.clone()))
            .collect();
        let Some((_, _, ty)) = writes.first().cloned() else {
            continue;
        };
        let slot = slot_of[name];
        let mut next = low.emit(ty.clone(), Op::RegRead(slot as u32));
        for (cond, v, _) in &writes {
            next = low.emit(ty.clone(), Op::Mux { cond: *cond, then_val: *v, else_val: next });
        }
        let reset = BitVal::zero(ty.bit_width());
        generated.push(Reg { name: format!("{}_r", name), ty, reset, next });
    }

    for local in locals {
        let mut next = local.held;
        for (k, v) in local.writes {
            next = low.emit(
                local.ty.clone(),
                Op::Mux { cond: fires[k], then_val: v, else_val: next },
            );
        }
        let reset = BitVal::zero(local.ty.bit_width());
        generated.push(Reg { name: local.name, ty: local.ty, reset, next });
    }

    for ix in 0..low.mems.len() {
        let mine: Vec<(usize, ValueId)> = mem_reads
            .iter()
            .filter(|(m, _, _)| *m == ix)
            .map(|(_, k, addr)| (*k, *addr))
            .collect();
        let Some((first_state, first_addr)) = mine.first().copied() else {
            continue;
        };
        let mut en = in_st[first_state];
        let mut addr = first_addr;
        for (k, a) in mine.iter().skip(1) {
            en = low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: en, rhs: in_st[*k] });
            let addr_ty = low.ty_of(addr);
            addr = low.emit(addr_ty, Op::Mux { cond: in_st[*k], then_val: *a, else_val: addr });
        }
        low.mems[ix].read = vec![crate::ir::ReadPort { addr, en }];
    }

    let mut regs: Vec<Reg> = Vec::new();
    for (ix, name) in reg_names.iter().enumerate() {
        let mut next = var_start[ix].expect("register is bound");
        for (k, v) in &var_writes[ix] {
            next = low.emit(
                reg_tys[ix].clone(),
                Op::Mux { cond: fires[*k], then_val: *v, else_val: next },
            );
        }
        regs.push(Reg {
            name: name.clone(),
            ty: reg_tys[ix].clone(),
            reset: reg_resets[ix].clone(),
            next,
        });
    }
    regs.extend(generated);

    if sink.errored_since(errors_before) {
        return None;
    }
    let asserts = std::mem::take(&mut low.asserts);
    let params = std::mem::take(&mut low.params);
    let mems = std::mem::take(&mut low.mems);
    let calls: Vec<String> = low.calls.iter().cloned().collect();
    let (values, ports) = low.take_values();
    Some(crate::ir::Module {
        calls,
        params,
        asserts,
        mems,
        name: proc.name.clone(),
        ports,
        values,
        drivers,
        regs,
        nets: Vec::new(),
        instances: Vec::new(),
    })
}
