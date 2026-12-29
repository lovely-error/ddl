// `sequence` lowered to a pipeline from Typed HIR.
//
// `|||` cuts the body into stages (`HirSequence.stages`). Everything inside a
// stage is combinational; every cut becomes a register bank, and a validity
// bit rides alongside the data -- desc.md:80's "implicit is_valid condition at
// each stage".
//
// Backpressure follows desc.md:77's "pipeline fires when all buffer sinks have
// slots", applied per stage: only stages with an output send wait on room.
// Input receives follow desc.md:76: the head reads blocking `@rcv`, while any
// stage may sample nonblocking inputs or send outputs.

use std::collections::{HashMap, HashSet};

use crate::bitval::BitVal;
use crate::diag::{Diag, DiagSink, SourceMap};
use crate::hir::{
    HirCallArg, HirExpr, HirExprKind, HirFun, HirLocal, HirLvalue, HirLvalueBase, HirLvalueStep,
    HirMemRef, HirSequence, HirStmt, LocalId, MemId, PipeId, RegId,
};
use crate::ir::{
    BinOp, Binding, Env, Lowerer, Op, PortId, ReadPort, Reg, SALT, UnOp, ValueId,
};
use crate::ir_fsm::{as_sync_read, local_defs_of_stmt, local_reads_of_stmt};
use crate::ty::{MemKind, Ty};

fn never_taken_note(name: &str) -> String {
    format!(
        "a sequence takes from every one of its `in` pipes, or the pipe never drains and its producer waits forever; add `let x = @rcv({name})` above the first `|||`, or take from it in any one stage with `let (x, ok) = @try_rcv({name})` or `@drop({name})` -- a `@peek` looks and takes nothing",
    )
}

struct IssuedRead {
    mem_ix: usize,
    port: Option<usize>,
    bind_rtl: String,
    stage: usize,
    forward: Option<(ValueId, ValueId)>,
    in_bounds: Option<ValueId>,
}

struct LiveStateReg {
    name: String,
    ty: Ty,
    slot: usize,
    held: ValueId,
    owner: Option<usize>,
    final_val: Option<ValueId>,
}

// ---- Exact Per-Stage Touch Collectors on Typed HIR -----------------------

#[derive(Default)]
struct StageTouches {
    pipes: HashSet<PipeId>,
    mems_read: HashSet<MemId>,
    mems_written: HashSet<MemId>,
    regs_read: HashSet<RegId>,
    regs_written: HashSet<RegId>,
    locals_def: HashSet<String>,
    locals_read: HashSet<String>,
}

fn collect_expr_touches(e: &HirExpr, t: &mut StageTouches) {
    match &e.kind {
        HirExprKind::Reg(rid) => {
            t.regs_read.insert(*rid);
        }
        HirExprKind::MemRead { mem: HirMemRef::Direct(mid), index } => {
            t.mems_read.insert(*mid);
            collect_expr_touches(index, t);
        }
        HirExprKind::TrySend { pipe, value } => {
            t.pipes.insert(*pipe);
            collect_expr_touches(value, t);
        }
        HirExprKind::DropPipe { pipe } => {
            t.pipes.insert(*pipe);
        }
        HirExprKind::Bin { lhs, rhs, .. }
        | HirExprKind::Pow { lhs, rhs }
        | HirExprKind::Cmp { lhs, rhs, .. }
        | HirExprKind::DynSlice { arg: lhs, base: rhs, .. }
        | HirExprKind::ArrayIndex { base: lhs, index: rhs, .. }
        | HirExprKind::OneHotMux { mask: lhs, array: rhs } => {
            collect_expr_touches(lhs, t);
            collect_expr_touches(rhs, t);
        }
        HirExprKind::Un { arg, .. }
        | HirExprKind::Slice { arg, .. }
        | HirExprKind::Field { base: arg, .. }
        | HirExprKind::Repeat { arg, .. }
        | HirExprKind::ZExt { arg, .. }
        | HirExprKind::SExt { arg, .. }
        | HirExprKind::Trunc { arg, .. }
        | HirExprKind::Cast { arg }
        | HirExprKind::Popcount { mask: arg } => collect_expr_touches(arg, t),
        HirExprKind::Select { cond, then_val, else_val } => {
            collect_expr_touches(cond, t);
            collect_expr_touches(then_val, t);
            collect_expr_touches(else_val, t);
        }
        HirExprKind::Concat(ps) | HirExprKind::Call { args: ps, .. } => {
            for p in ps {
                collect_expr_touches(p, t);
            }
        }
        _ => {}
    }
}

fn collect_lvalue_touches(lv: &HirLvalue, t: &mut StageTouches) {
    match lv.base {
        HirLvalueBase::Mem(HirMemRef::Direct(mid)) => {
            t.mems_written.insert(mid);
            if lv.steps.len() > 1 {
                t.mems_read.insert(mid);
            }
        }
        HirLvalueBase::Reg(rid) => {
            t.regs_written.insert(rid);
            if !lv.steps.is_empty() {
                t.regs_read.insert(rid);
            }
        }
        _ => {}
    }
    for step in &lv.steps {
        if let HirLvalueStep::DynIndex { index, .. } = step {
            collect_expr_touches(index, t);
        }
    }
}

fn collect_stmt_touches(stmt: &HirStmt, locals: &[HirLocal], t: &mut StageTouches) {
    local_defs_of_stmt(stmt, locals, &mut t.locals_def);
    local_reads_of_stmt(stmt, locals, &mut t.locals_read);
    match stmt {
        HirStmt::Bind { init, .. }
        | HirStmt::EffectExpr { expr: init, .. }
        | HirStmt::PriorityEnc { mask: init, .. }
        | HirStmt::TryCast { arg: init, .. }
        | HirStmt::Assert { cond: init, .. } => collect_expr_touches(init, t),
        HirStmt::BlockingRecv { pipe, .. }
        | HirStmt::TryRecv { pipe, .. }
        | HirStmt::Peek { pipe, .. } => {
            t.pipes.insert(*pipe);
        }
        HirStmt::BlockingSend { pipe, value, .. } => {
            t.pipes.insert(*pipe);
            collect_expr_touches(value, t);
        }
        HirStmt::Assign { lvalue, rvalue, .. } => {
            collect_lvalue_touches(lvalue, t);
            collect_expr_touches(rvalue, t);
        }
        HirStmt::CallMulti { args, assign_dest, .. } => {
            for a in args {
                match a {
                    HirCallArg::In(e) => collect_expr_touches(e, t),
                    HirCallArg::InOut { read, target } => {
                        collect_expr_touches(read, t);
                        collect_lvalue_touches(target, t);
                    }
                }
            }
            if let Some(lv) = assign_dest {
                collect_lvalue_touches(lv, t);
            }
        }
        HirStmt::If { cond, then_body, else_body, .. } => {
            collect_expr_touches(cond, t);
            for s in then_body {
                collect_stmt_touches(s, locals, t);
            }
            for s in else_body {
                collect_stmt_touches(s, locals, t);
            }
        }
        HirStmt::Match { scrutinee, arms, .. } => {
            collect_expr_touches(scrutinee, t);
            for a in arms {
                for s in &a.body {
                    collect_stmt_touches(s, locals, t);
                }
            }
        }
        HirStmt::For { body, .. } | HirStmt::Loop { body, .. } => {
            for s in body {
                collect_stmt_touches(s, locals, t);
            }
        }
        HirStmt::Return { value: Some(e), .. } => collect_expr_touches(e, t),
        _ => {}
    }
}

// ---- Head-Input Analysis for Graph Deadlock Detection --------------------

pub struct HeadInputs {
    pub blocking: Vec<String>,
    pub optional: HashSet<String>,
}

pub fn head_inputs_of(seq: &HirSequence) -> HeadInputs {
    let mut inputs = HeadInputs { blocking: Vec::new(), optional: HashSet::new() };
    let Some(stage0) = seq.stages.first() else {
        return inputs;
    };
    let mut nonblocking_touches = StageTouches::default();
    for stmt in stage0 {
        if let HirStmt::BlockingRecv { pipe, .. } = stmt {
            inputs.blocking.push(seq.pipes[pipe.0 as usize].name.clone());
        } else {
            collect_stmt_touches(stmt, &seq.locals, &mut nonblocking_touches);
        }
    }
    for pid in nonblocking_touches.pipes {
        let p = &seq.pipes[pid.0 as usize];
        if p.is_input {
            inputs.optional.insert(p.name.clone());
        }
    }
    inputs
}

// ---- Pipeline Helpers ----------------------------------------------------

#[allow(clippy::type_complexity)]
fn cross(
    low: &mut Lowerer,
    loads: &mut Vec<(usize, String, Ty, ValueId, ValueId, usize)>,
    next_slot: &mut usize,
    name: String,
    ty: Ty,
    v: ValueId,
    stage: usize,
) -> ValueId {
    let slot = *next_slot;
    *next_slot += 1;
    let held = low.emit(ty.clone(), Op::RegRead(slot as u32));
    low.name_value(held, name.clone());
    loads.push((slot, name, ty, v, held, stage));
    held
}

fn load_on(
    low: &mut Lowerer,
    shift: Option<ValueId>,
    ty: Ty,
    v: ValueId,
    held: ValueId,
) -> ValueId {
    match shift {
        Some(cond) => low.emit(ty, Op::Mux { cond, then_val: v, else_val: held }),
        None => v,
    }
}

fn moving(low: &mut Lowerer, live: ValueId, shift: Option<ValueId>) -> ValueId {
    match shift {
        Some(s) => low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: live, rhs: s }),
        None => live,
    }
}

fn per_stage(base: &str, k: usize, of: usize) -> String {
    if of == 1 { base.to_string() } else { format!("{}{}", base, k) }
}

struct Head {
    ix: Vec<usize>,
    blocking: Vec<bool>,
    owner: Vec<usize>,
    rsalt_q: Vec<ValueId>,
    rsalt_slot: Vec<usize>,
    item: Vec<ValueId>,
    present: Vec<Option<ValueId>>,
}

struct Tail {
    ix: Vec<usize>,
    wsalt_q: Vec<ValueId>,
    base: Vec<usize>,
}

fn head_present(low: &mut Lowerer, head: &mut Head, j: usize) -> ValueId {
    if let Some(v) = head.present[j] {
        return v;
    }
    let ix = head.ix[j];
    let empty = low.pipe_empty(ix, head.rsalt_q[j]);
    let v = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: empty });
    let name = format!("{}_present", low.pipes[ix].name);
    low.name_value_safe(v, name);
    head.present[j] = Some(v);
    v
}

fn stage_live(
    low: &mut Lowerer,
    k: usize,
    offered: &mut Option<ValueId>,
    head: &mut Head,
    valid_base: usize,
) -> ValueId {
    if k == 0 {
        if let Some(v) = offered {
            return *v;
        }
        let blocking: Vec<usize> = (0..head.ix.len()).filter(|j| head.blocking[*j]).collect();
        let is_a_join = !blocking.is_empty();
        let which: Vec<usize> = if is_a_join {
            blocking
        } else {
            (0..head.ix.len()).filter(|j| head.owner[*j] == 0).collect()
        };
        let mut have = Vec::with_capacity(which.len());
        for j in which {
            have.push(head_present(low, head, j));
        }
        let v = if is_a_join {
            crate::ir_comb::all_of(low, &have)
        } else {
            crate::ir_comb::any_of(low, &have)
        };
        if have.len() > 1 {
            low.name_value_safe(v, "offered".to_string());
        }
        *offered = Some(v);
        return v;
    }
    let bit = low.emit(Ty::BOOL, Op::RegRead((valid_base + k - 1) as u32));
    low.name_value_safe(bit, format!("v{}", k - 1));
    bit
}

#[allow(clippy::too_many_arguments)]
fn gate_writes(
    low: &mut Lowerer,
    k: usize,
    owner: &[Option<usize>],
    env: &mut Env,
    shift: Option<ValueId>,
    offered: &mut Option<ValueId>,
    head: &mut Head,
    valid_base: usize,
) {
    let mut gate: Option<ValueId> = None;
    for (ix, _) in owner.iter().enumerate().filter(|(_, o)| **o == Some(k)) {
        for slot in 0..low.mem_slots(ix) {
            let (we_key, _, _) = Lowerer::mem_port_keys(&low.mems[ix].name, slot);
            let Some(we) = env.get(&we_key).and_then(|b| b.value) else {
                continue;
            };
            if low.const_of(we) == Some(0) {
                continue;
            }
            let g = match gate {
                Some(g) => g,
                None => {
                    let live = stage_live(low, k, offered, head, valid_base);
                    let g = moving(low, live, shift);
                    gate = Some(g);
                    g
                }
            };
            let gated = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: we, rhs: g });
            env.insert(we_key, Binding::constant(gated, Ty::BOOL));
        }
    }
}

// ---- Main Sequence Pipeline Lowerer --------------------------------------

pub fn lower_sequence(
    map: &SourceMap,
    funcs: &[HirFun],
    seq: &HirSequence,
    sink: &mut DiagSink,
) -> Option<crate::ir::Module> {
    let errors_before = sink.error_mark();
    let mut low = Lowerer::new(map, funcs);
    low.push_locals(&seq.locals);
    let mut env: Env = Env::new();
    low.declare_clock(&mut env);
    low.params = seq.params.clone();

    for p in &seq.pipes {
        low.declare_pipe(p.name.clone(), p.ty.clone(), p.is_input);
    }

    let inputs: Vec<usize> = (0..low.pipes.len()).filter(|i| low.pipes[*i].is_input).collect();
    let outputs: Vec<usize> = (0..low.pipes.len()).filter(|i| !low.pipes[*i].is_input).collect();
    if inputs.is_empty() {
        sink.push(
            Diag::error(seq.span, "a sequence has no `in` pipe, so nothing ever enters it")
                .with_note(
                    "a pipeline advances on an item arriving; a block that produces without consuming is a `process` with a `loop`",
                ),
        );
        return None;
    }
    if outputs.is_empty() {
        sink.push(
            Diag::error(seq.span, "a sequence has no `out` pipe, so nothing ever leaves it")
                .with_note(
                    "the pipeline shifts when its sinks have room, and with no sink there is nothing to shift for; a block that consumes without producing is a `process` with a `loop`",
                ),
        );
        return None;
    }

    low.in_pipeline = true;
    for m in &seq.mems {
        low.declare_memory(
            m.name.clone(),
            m.elem.clone(),
            m.len,
            m.kind,
            m.reset.clone(),
            &mut env,
        );
    }
    low.set_reg_names(seq.regs.iter().map(|r| r.name.clone()).collect());

    let sync_mems: HashSet<usize> = low
        .mems
        .iter()
        .enumerate()
        .filter(|(_, m)| m.kind != MemKind::LutRam)
        .map(|(ix, _)| ix)
        .collect();
    let sync_mem = |ix: usize| sync_mems.contains(&ix);

    let n = seq.stages.len();
    let mut recv_of: Vec<Option<Option<LocalId>>> = vec![None; low.pipes.len()];
    let mut send_stage: Vec<Option<usize>> = vec![None; low.pipes.len()];

    for (k, stage) in seq.stages.iter().enumerate() {
        for stmt in stage {
            if let HirStmt::BlockingRecv { local, pipe, span } = stmt {
                if k != 0 {
                    sink.push(
                        Diag::error(*span, "only the first stage of a sequence may block on a read")
                            .with_note(
                                "a blocking read below the head would hold every stage above it waiting for an item that belongs to a different one; use `@try_rcv` there, which samples for the item its stage holds",
                            ),
                    );
                    return None;
                }
                let ix = pipe.0 as usize;
                if recv_of[ix].is_some() {
                    sink.err_span(
                        *span,
                        format!(
                            "`{}` is received from twice; the head of a sequence takes exactly one item from each of its `in` pipes",
                            low.pipes[ix].name
                        ),
                    );
                    return None;
                }
                recv_of[ix] = Some(*local);
            }
        }
    }

    let touches: Vec<StageTouches> = seq
        .stages
        .iter()
        .map(|stage| {
            let mut t = StageTouches::default();
            for stmt in stage {
                collect_stmt_touches(stmt, &seq.locals, &mut t);
            }
            t
        })
        .collect();

    let mut owner_of: Vec<Option<usize>> = vec![None; low.pipes.len()];
    for &ix in &inputs {
        let pid = PipeId(ix as u32);
        let name = low.pipes[ix].name.clone();
        let touching: Vec<usize> = (0..n).filter(|k| touches[*k].pipes.contains(&pid)).collect();
        if touching.is_empty() {
            sink.push(
                Diag::error(seq.span, format!("`{}` is never received from", name))
                    .with_note(never_taken_note(&name)),
            );
            return None;
        }
        if touching.len() > 1 {
            let stages: Vec<String> = touching.iter().map(|k| format!("stage {}", k)).collect();
            sink.push(
                Diag::error(seq.span, format!("`{}` is received from in {}", name, stages.join(" and ")))
                    .with_note(
                        "every stage of a pipeline is live at once holding a different item, so an operation on an `in` pipe belongs to one item and one in another stage belongs to another; put every operation on this pipe in one stage",
                    ),
            );
            return None;
        }
        owner_of[ix] = Some(touching[0]);
    }
    if !inputs.iter().any(|ix| owner_of[*ix] == Some(0)) {
        sink.push(
            Diag::error(
                seq.span,
                "nothing enters this sequence: its first stage receives from none of its `in` pipes",
            )
            .with_note(
                "a pipeline's items are the ones its first stage takes, and an operation in a later stage only samples for the item that stage holds; receive from a pipe above the first `|||`, with `@rcv` to wait for it or `@try_rcv` not to",
            ),
        );
        return None;
    }

    for &ix in &outputs {
        let pid = PipeId(ix as u32);
        let name = low.pipes[ix].name.clone();
        let touching: Vec<usize> = (0..n).filter(|k| touches[*k].pipes.contains(&pid)).collect();
        if touching.is_empty() {
            sink.push(
                Diag::error(seq.span, format!("`{}` is never sent to", name)).with_note(format!(
                    "a sequence sends to every one of its `out` pipes from one stage, at most once per item; add `@send({}, ..)` to one, under whatever condition the item needs",
                    name
                )),
            );
            return None;
        }
        if touching.len() > 1 {
            let stages: Vec<String> = touching.iter().map(|k| format!("stage {}", k)).collect();
            sink.push(
                Diag::error(seq.span, format!("`{}` is sent to in {}", name, stages.join(" and ")))
                    .with_note(
                        "every stage of a pipeline is live at once holding a different item, so sends to one pipe from two stages would be two items competing for one slot, in no order the source says; put every send to this pipe in one stage",
                    ),
            );
            return None;
        }
        send_stage[ix] = Some(touching[0]);
    }

    let mut regs: Vec<Reg> = Vec::new();
    let valid_base = 0usize;
    let chain = n - 1;

    let mut next_slot = chain;
    let mut head = Head {
        ix: Vec::new(),
        blocking: Vec::new(),
        owner: Vec::new(),
        rsalt_q: Vec::new(),
        rsalt_slot: Vec::new(),
        item: Vec::new(),
        present: Vec::new(),
    };
    let mut tail = Tail { ix: Vec::new(), wsalt_q: Vec::new(), base: Vec::new() };
    for (ix, received) in recv_of.iter().enumerate() {
        if !low.pipes[ix].is_input {
            tail.ix.push(ix);
            tail.base.push(next_slot);
            next_slot += 3;
            continue;
        }
        head.ix.push(ix);
        head.blocking.push(received.is_some());
        head.owner.push(owner_of[ix].expect("every `in` pipe was touched"));
        head.rsalt_slot.push(next_slot);
        next_slot += 1;
    }
    for j in 0..head.ix.len() {
        let name = low.pipes[head.ix[j]].name.clone();
        let q = low.emit(SALT, Op::RegRead(head.rsalt_slot[j] as u32));
        low.name_value(q, format!("{}_rsalt_q", name));
        head.rsalt_q.push(q);
        head.present.push(None);
    }
    for j in 0..tail.ix.len() {
        let name = low.pipes[tail.ix[j]].name.clone();
        let q = low.emit(SALT, Op::RegRead((tail.base[j] + 2) as u32));
        low.name_value(q, format!("{}_wsalt_q", name));
        tail.wsalt_q.push(q);
    }

    let mut full: Vec<ValueId> = Vec::with_capacity(tail.ix.len());
    let mut room_of: Vec<Option<ValueId>> = vec![None; low.pipes.len()];
    for j in 0..tail.ix.len() {
        let ix = tail.ix[j];
        let name = low.pipes[ix].name.clone();
        let is_full = low.pipe_full(ix, tail.wsalt_q[j]);
        let room = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: is_full });
        low.name_value_safe(room, format!("{}_room", name));
        full.push(is_full);
        room_of[ix] = Some(room);
        low.pipes[ix].fired = Some(room);
    }

    for j in 0..head.ix.len() {
        let ix = head.ix[j];
        let item = low.pipe_item_at(ix, head.rsalt_q[j]);
        head.item.push(item);
        low.pipes[ix].item = Some(item);
        low.pipes[ix].salt_reg = Some(head.rsalt_slot[j]);
    }

    let mut head_nonblocking_pipes = HashSet::new();
    for stmt in &seq.stages[0] {
        if !matches!(stmt, HirStmt::BlockingRecv { .. }) {
            let mut t = StageTouches::default();
            collect_stmt_touches(stmt, &seq.locals, &mut t);
            head_nonblocking_pipes.extend(t.pipes);
        }
    }
    for j in 0..head.ix.len() {
        let ix = head.ix[j];
        let pid = PipeId(ix as u32);
        if !head.blocking[j] || head_nonblocking_pipes.contains(&pid) {
            let present = head_present(&mut low, &mut head, j);
            low.pipes[ix].fired = Some(present);
        }
    }

    // ---- Memory Ownership Across Stages ----------------------------------
    let mut mem_owner: Vec<Option<usize>> = vec![None; low.mems.len()];
    for (ix, owner_slot) in mem_owner.iter_mut().enumerate() {
        let mid = MemId(ix as u32);
        let is_written = (0..n).any(|k| touches[k].mems_written.contains(&mid));
        if !is_written {
            continue;
        }
        let touching: Vec<usize> = (0..n)
            .filter(|&k| touches[k].mems_read.contains(&mid) || touches[k].mems_written.contains(&mid))
            .collect();
        if touching.len() > 1 {
            let stages: Vec<String> = touching.iter().map(|k| format!("stage {}", k)).collect();
            sink.push(
                Diag::error(
                    seq.span,
                    format!("`{}` is written, and is touched in {}", low.mems[ix].name, stages.join(" and ")),
                )
                .with_note(
                    "every stage of a pipeline is live at once holding a different item, so a write belongs to one item and a read in another stage belongs to another; put every read and write of a memory that is written in one stage, or make it read-only and it may be read anywhere",
                ),
            );
            return None;
        }
        *owner_slot = touching.first().copied();
    }

    // ---- Persistent `state` Register Ownership Across Stages -------------
    let mut state_reg_resets: HashMap<usize, BitVal> = HashMap::new();
    let mut state_regs: Vec<LiveStateReg> = Vec::with_capacity(seq.regs.len());
    for (rix, sr) in seq.regs.iter().enumerate() {
        let rid = RegId(rix as u32);
        let is_written = (0..n).any(|k| touches[k].regs_written.contains(&rid));
        let touching: Vec<usize> = (0..n)
            .filter(|&k| touches[k].regs_read.contains(&rid) || touches[k].regs_written.contains(&rid))
            .collect();
        if is_written && touching.len() > 1 {
            let stages_list: Vec<String> = touching.iter().map(|k| format!("stage {}", k)).collect();
            sink.push(
                Diag::error(
                    sr.span,
                    format!(
                        "`{}` is mutable `state` storage, and is touched in {}",
                        sr.name,
                        stages_list.join(" and ")
                    ),
                )
                .with_note(
                    "every stage of a pipeline is live at once holding a different item; put every read and write of mutable `state` storage in one stage",
                ),
            );
            return None;
        }
        let slot = next_slot;
        next_slot += 1;
        let held = low.emit(sr.ty.clone(), Op::RegRead(slot as u32));
        low.name_value_safe(held, sr.name.clone());
        state_reg_resets.insert(slot, sr.reset.clone());
        env.insert(sr.name.clone(), Binding::variable(held, sr.ty.clone()));
        state_regs.push(LiveStateReg {
            name: sr.name.clone(),
            ty: sr.ty.clone(),
            slot,
            held,
            owner: if is_written { touching.first().copied() } else { None },
            final_val: None,
        });
    }

    let mut offered: Option<ValueId> = None;
    let mut pending: Vec<(usize, String, Ty, ValueId)> = Vec::new();
    let mut issued: Vec<IssuedRead> = Vec::new();
    let mut loads: Vec<(usize, String, Ty, ValueId, ValueId, usize)> = Vec::new();
    let mut stage_asserts: Vec<(usize, usize, usize)> = Vec::new();

    for (k, stage) in seq.stages.iter().enumerate() {
        let assertion_start = low.asserts.len();
        for stmt in stage {
            if let HirStmt::BlockingRecv { local, pipe, span } = stmt {
                let ix = pipe.0 as usize;
                let j = head.ix.iter().position(|h| *h == ix).expect("in pipe in head");
                let ty = low.pipes[ix].ty.clone();
                let item = head.item[j];
                let pname = low.pipes[ix].name.clone();
                let depth = low.push_anchor(*span);
                let claimed = low.claim_transfer(&pname, false, true, sink);
                low.pop_anchor(depth);
                claimed?;
                if let Some(lid) = local {
                    let loc = &seq.locals[lid.0 as usize];
                    let binding = if loc.is_mutable {
                        Binding::variable(item, ty)
                    } else {
                        Binding::constant(item, ty)
                    };
                    env.insert(loc.rtl_name.clone(), binding);
                }
                continue;
            }

            if let Some(r) = as_sync_read(stmt, &seq.locals, &sync_mem) {
                let bind_rtl = seq.locals[r.bind.0 as usize].rtl_name.clone();
                if k + 1 == n {
                    sink.push(
                        Diag::error(
                            r.span,
                            format!(
                                "`{}` is read in the last stage, and the value arrives a cycle later",
                                low.mems[r.mem_ix].name
                            ),
                        )
                        .with_note(
                            "put a `|||` after this line; the read is presented in the stage that names the address and lands in the one below",
                        ),
                    );
                    return None;
                }
                if touches[k].locals_read.contains(&bind_rtl) {
                    sink.push(
                        Diag::error(
                            r.span,
                            format!("`{}` is used in the stage that asked for it", seq.locals[r.bind.0 as usize].name),
                        )
                        .with_note(
                            "a `bram` answers a cycle after the address, and that cycle is the `|||` below; move what reads it past the cut",
                        ),
                    );
                    return None;
                }
                let addr = crate::ir::lower_expr(&mut low, r.addr, &env, sink)?;
                let forward = low.pending_write(r.mem_ix, addr, &env);
                let in_bounds = low.address_in_bounds(r.mem_ix, addr);
                let settled = forward.is_some_and(|(hit, _)| low.const_of(hit) == Some(1));
                let port = if settled {
                    None
                } else {
                    let p = low.mems[r.mem_ix].read.len();
                    low.mems[r.mem_ix].read.push(ReadPort { addr, en: addr });
                    Some(p)
                };
                issued.push(IssuedRead {
                    mem_ix: r.mem_ix,
                    port,
                    bind_rtl,
                    stage: k,
                    forward,
                    in_bounds,
                });
                continue;
            }

            crate::ir::lower_stmt_pub(&mut low, stmt, &mut env, sink)?;
        }

        if low.asserts.len() != assertion_start {
            stage_asserts.push((k, assertion_start, low.asserts.len()));
        }
        for sr in &mut state_regs {
            if sr.owner == Some(k) {
                sr.final_val = env.get(&sr.name).and_then(|b| b.value);
                env.insert(sr.name.clone(), Binding::variable(sr.held, sr.ty.clone()));
            }
        }
        low.transfer_paths.clear();
        if k + 1 == n {
            break;
        }

        let mut crossing: Vec<String> = Vec::new();
        for name in env.keys() {
            let defined_by_now = touches.iter().take(k + 1).any(|t| t.locals_def.contains(name));
            let read_later = touches.iter().skip(k + 1).any(|t| t.locals_read.contains(name));
            if defined_by_now && read_later {
                crossing.push(name.clone());
            }
        }
        crossing.sort();
        for name in crossing {
            let Some(b) = env.get(&name).cloned() else {
                continue;
            };
            let Some(v) = b.value else {
                continue;
            };
            let slot = next_slot;
            next_slot += 1;
            let held = low.emit(b.ty.clone(), Op::RegRead(slot as u32));
            low.name_value(held, format!("{}_s{}", name, k + 1));
            loads.push((slot, format!("{}_s{}", name, k + 1), b.ty.clone(), v, held, k));
            let stays_mutable = b.is_mutable;
            env.insert(
                name,
                Binding {
                    value: Some(held),
                    ty: b.ty,
                    is_output: false,
                    is_mutable: stays_mutable,
                },
            );
        }

        for r in issued.iter().filter(|r| r.stage == k) {
            let elem = low.mems[r.mem_ix].elem.clone();
            let mem = low.mems[r.mem_ix].name.clone();
            let value = match (r.port, r.forward) {
                (Some(p), None) => {
                    low.emit(elem.clone(), Op::MemReadReg { mem: r.mem_ix as u32, port: p as u32 })
                }
                (None, Some((_, wdata))) => cross(
                    &mut low,
                    &mut loads,
                    &mut next_slot,
                    format!("{}_s{}", r.bind_rtl, k + 1),
                    elem.clone(),
                    wdata,
                    k,
                ),
                (Some(p), Some((hit, wdata))) => {
                    let q = low.emit(
                        elem.clone(),
                        Op::MemReadReg { mem: r.mem_ix as u32, port: p as u32 },
                    );
                    let hit_q = cross(
                        &mut low,
                        &mut loads,
                        &mut next_slot,
                        format!("{}_fwd{}_s{}", mem, p, k + 1),
                        Ty::BOOL,
                        hit,
                        k,
                    );
                    let data_q = cross(
                        &mut low,
                        &mut loads,
                        &mut next_slot,
                        format!("{}_wdata{}_s{}", mem, p, k + 1),
                        elem.clone(),
                        wdata,
                        k,
                    );
                    low.emit(elem.clone(), Op::Mux { cond: hit_q, then_val: data_q, else_val: q })
                }
                (None, None) => unreachable!("a read with no port was answered by a write"),
            };
            let value = match r.in_bounds {
                None => value,
                Some(ok) => {
                    let ok_q = cross(
                        &mut low,
                        &mut loads,
                        &mut next_slot,
                        format!("{}_inrange{}_s{}", mem, r.port.unwrap_or(0), k + 1),
                        Ty::BOOL,
                        ok,
                        k,
                    );
                    low.guarded_read(Some(ok_q), value, &elem)
                }
            };
            env.insert(r.bind_rtl.clone(), Binding::constant(value, elem));
        }
    }

    // ---- Shift Enables ---------------------------------------------------
    let mut rooms_at: Vec<Vec<ValueId>> = vec![Vec::new(); n];
    for j in 0..tail.ix.len() {
        let ix = tail.ix[j];
        if !low.pipes[ix].waits {
            continue;
        }
        let room = room_of[ix].expect("output room emitted");
        let k = send_stage[ix].expect("output pipe sent to");
        let term = match low.pipes[ix].wait_guard {
            None => room,
            Some(waits) => {
                let skips = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: waits });
                let clear = low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: room, rhs: skips });
                let name = format!("{}_clear", low.pipes[ix].name);
                low.name_value_safe(clear, name);
                clear
            }
        };
        rooms_at[k].push(term);
    }

    let mut room_at: Vec<Option<ValueId>> = vec![None; n];
    let mut open_at: Vec<Option<ValueId>> = vec![None; chain];
    let mut shift_at: Vec<Option<ValueId>> = vec![None; n];
    for k in (0..n).rev() {
        let room = (!rooms_at[k].is_empty()).then(|| crate::ir_comb::all_of(&mut low, &rooms_at[k]));
        let has_a_cut_below = k < chain;
        let below = if has_a_cut_below { shift_at[k + 1] } else { None };
        let open = below.map(|below| {
            let occupied = low.emit(Ty::BOOL, Op::RegRead((valid_base + k) as u32));
            let vacant = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: occupied });
            low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: vacant, rhs: below })
        });
        let shift = match (room, open) {
            (Some(r), Some(o)) => {
                if rooms_at[k].len() > 1 {
                    low.name_value_safe(r, per_stage("room", k, n));
                }
                low.name_value_safe(o, per_stage("open", k, n));
                Some(low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: r, rhs: o }))
            }
            (Some(r), None) => Some(r),
            (None, Some(o)) => Some(o),
            (None, None) => None,
        };
        if let Some(s) = shift {
            low.name_value(s, per_stage("shift", k, n));
        }
        room_at[k] = room;
        if has_a_cut_below {
            open_at[k] = open;
        }
        shift_at[k] = shift;
    }

    for (k, start, end) in stage_asserts {
        let live = stage_live(&mut low, k, &mut offered, &mut head, valid_base);
        let executing = moving(&mut low, live, shift_at[k]);
        gate_assertions(&mut low, start, end, executing);
    }
    for (k, shift) in shift_at.iter().enumerate() {
        gate_writes(&mut low, k, &mem_owner, &mut env, *shift, &mut offered, &mut head, valid_base);
    }
    for sr in &state_regs {
        let next = match (sr.owner, sr.final_val) {
            (Some(k), Some(v)) if v != sr.held => {
                let live = stage_live(&mut low, k, &mut offered, &mut head, valid_base);
                let en = moving(&mut low, live, shift_at[k]);
                low.emit(
                    sr.ty.clone(),
                    Op::Mux { cond: en, then_val: v, else_val: sr.held },
                )
            }
            _ => sr.held,
        };
        pending.push((sr.slot, sr.name.clone(), sr.ty.clone(), next));
    }
    for (slot, name, ty, v, held, k) in loads {
        let next = load_on(&mut low, shift_at[k], ty.clone(), v, held);
        pending.push((slot, name, ty, next));
    }

    let offered = stage_live(&mut low, 0, &mut offered, &mut head, valid_base);

    if sink.errored_since(errors_before) {
        return None;
    }
    for j in 0..head.ix.len() {
        let ix = head.ix[j];
        if head.blocking[j] || low.pipes[ix].used {
            continue;
        }
        let name = low.pipes[ix].name.clone();
        sink.push(
            Diag::error(seq.span, format!("`{}` is never received from", name))
                .with_note(never_taken_note(&name)),
        );
        return None;
    }

    let mut cached = Some(offered);
    for r in &issued {
        let Some(p) = r.port else { continue };
        let held = stage_live(&mut low, r.stage, &mut cached, &mut head, valid_base);
        let rd_en = moving(&mut low, held, shift_at[r.stage]);
        let label = if low.mems[r.mem_ix].read.len() > 1 {
            format!("{}_re{}", low.mems[r.mem_ix].name, p)
        } else {
            format!("{}_re", low.mems[r.mem_ix].name)
        };
        low.name_value_safe(rd_en, label);
        let addr = low.mems[r.mem_ix].read[p].addr;
        low.mems[r.mem_ix].read[p] = ReadPort { addr, en: rd_en };
    }
    low.settle_memories(&env);

    let sending: Vec<usize> = (0..n).filter(|k| send_stage.contains(&Some(*k))).collect();
    let mut push_at: Vec<Option<ValueId>> = vec![None; n];
    for &k in &sending {
        let live = if k == 0 {
            offered
        } else {
            low.emit(Ty::BOOL, Op::RegRead((valid_base + k - 1) as u32))
        };
        let push = match shift_at[k] {
            Some(shift) => {
                let push = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: shift, rhs: live });
                let name = if sending.len() == 1 {
                    "push".to_string()
                } else {
                    format!("push{}", k)
                };
                low.name_value(push, name);
                push
            }
            None => live,
        };
        push_at[k] = Some(push);
    }

    let mut drivers: Vec<(PortId, ValueId)> = Vec::new();
    for (j, is_full) in full.iter().enumerate() {
        let ix = tail.ix[j];
        let name = low.pipes[ix].name.clone();
        let ty = low.pipes[ix].ty.clone();
        let base = tail.base[j];
        let e0 = low.emit(ty.clone(), Op::RegRead(base as u32));
        low.name_value(e0, format!("{}_e0", name));
        let e1 = low.emit(ty.clone(), Op::RegRead((base + 1) as u32));
        low.name_value(e1, format!("{}_e1", name));
        let widx = low.salt_idx(tail.wsalt_q[j], format!("{}_widx", name));
        let side = crate::ir_comb::OutSide {
            e0,
            e1,
            wsalt_q: tail.wsalt_q[j],
            widx,
            full: *is_full,
            base,
        };
        let item = low.pipes[ix].sent.expect("every `out` pipe was sent to");
        let stage = send_stage[ix].expect("every `out` pipe was sent to");
        let stage_push = push_at[stage].expect("sending stage has a push");
        let wants = low.pipes[ix].send_guard;
        let offers = low.pipes[ix].offers;
        let push = if wants.is_none() && !offers {
            stage_push
        } else {
            let mut push = stage_push;
            if let Some(wants) = wants {
                push = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: push, rhs: wants });
            }
            if offers {
                let room = room_of[ix].expect("output room emitted");
                push = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: push, rhs: room });
            }
            low.name_value_safe(push, format!("{}_push", name));
            push
        };
        crate::ir_comb::push_out(&mut low, ix, &side, item, push, &mut pending, &mut drivers);
    }

    let take = match shift_at[0] {
        Some(head_shift) => {
            let take = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: offered, rhs: head_shift });
            low.name_value(take, "take".to_string());
            take
        }
        None => offered,
    };
    let mut moving_at: Vec<Option<ValueId>> = vec![None; n];
    moving_at[0] = Some(take);
    for j in 0..head.ix.len() {
        let ix = head.ix[j];
        let name = low.pipes[ix].name.clone();
        let advance = if head.blocking[j] {
            take
        } else {
            let k = head.owner[j];
            let stage_moves = match moving_at[k] {
                Some(m) => m,
                None => {
                    let live = stage_live(&mut low, k, &mut None, &mut head, valid_base);
                    let m = moving(&mut low, live, shift_at[k]);
                    moving_at[k] = Some(m);
                    m
                }
            };
            let transfer = low.pipe_transfer(ix);
            let v = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: stage_moves, rhs: transfer });
            low.name_value_safe(v, format!("{}_take", name));
            v
        };
        let ridx = low.pipes[ix].idx.expect("input index emitted");
        let next = low.salt_next(head.rsalt_q[j], ridx, advance);
        pending.push((head.rsalt_slot[j], format!("{}_rsalt_q", name), SALT, next));
        drivers.push((low.pipes[ix].rsalt_port, head.rsalt_q[j]));
    }

    let mut valid_regs: Vec<Reg> = Vec::with_capacity(chain);
    for k in 0..chain {
        let cur = low.emit(Ty::BOOL, Op::RegRead((valid_base + k) as u32));
        low.name_value(cur, format!("v{}", k));
        let live = if k == 0 {
            offered
        } else {
            low.emit(Ty::BOOL, Op::RegRead((valid_base + k - 1) as u32))
        };
        let leaving = match room_at[k] {
            Some(room) => low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: live, rhs: room }),
            None => live,
        };
        let next = load_on(&mut low, open_at[k], Ty::BOOL, leaving, cur);
        valid_regs.push(Reg {
            name: format!("v{}", k),
            ty: Ty::BOOL,
            reset: BitVal::zero(1),
            next,
        });
    }
    debug_assert_eq!(valid_regs.len() + pending.len(), next_slot);
    regs.extend(valid_regs);
    pending.sort_by_key(|(slot, _, _, _)| *slot);
    for (slot, name, ty, next) in pending {
        let reset = state_reg_resets
            .remove(&slot)
            .unwrap_or_else(|| BitVal::zero(ty.bit_width()));
        regs.push(Reg { name, ty, reset, next });
    }

    low.pop_locals();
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
        name: seq.name.clone(),
        ports,
        values,
        drivers,
        regs,
        nets: Vec::new(),
        instances: Vec::new(),
    })
}

fn gate_assertions(low: &mut Lowerer, start: usize, end: usize, executing: ValueId) {
    let inactive = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: executing });
    for ix in start..end {
        let cond = low.asserts[ix].cond;
        low.asserts[ix].cond =
            low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: inactive, rhs: cond });
    }
}
