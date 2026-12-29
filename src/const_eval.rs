//! Pure compile-time evaluator over Typed HIR (`HirExpr`, `HirStmt`, `HirFun`).
//!
//! Runs completely isolated from hardware SSA lowering (`ir.rs`): there are no
//! pipes, clocks, registers, or memories in scope, so runtime-only operations
//! cannot leak or panic. Enforces a configurable step budget
//! (`--const-steps <N>`) and recursion limit, evaluates `if`/`match` lazily,
//! supports local `var` mutation and `inout` helper calls, and checks
//! `@assert`/`@fatal` at compile time.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use crate::bitval::{BitVal, ConstVal};
use crate::diag::{Diag, Span};
use crate::hir::{
    FunId, HirCallArg, HirExpr, HirExprKind, HirFun, HirLvalue, HirLvalueBase, HirLvalueStep,
    HirStmt, LocalId, ParamDir,
};
use crate::ir::{BinOp, CmpOp, UnOp};
use crate::ty::{Ty, comparison_operand_ty};

const MAX_CONST_CALL_DEPTH: usize = 64;

/// Host interface provided by `SemaDb` so `const_eval` can pull monomorphized
/// `HirFun` bodies on demand and record constant-only call edges for export
/// root discovery.
pub trait ConstEvalHost {
    fn get_fun_hir(&mut self, fun: FunId) -> Option<Rc<HirFun>>;
    fn record_const_call(&mut self, fun: FunId);
    fn max_const_steps(&self) -> usize;
    fn push_diag(&mut self, diag: Diag);
}

struct EvalCtx<'a, H: ConstEvalHost + ?Sized> {
    host: &'a mut H,
    steps_remaining: usize,
    max_steps: usize,
    call_stack: Vec<(FunId, String, Span)>,
}

struct Frame {
    locals: HashMap<LocalId, ConstVal>,
    returned: bool,
    ret_val: Option<ConstVal>,
}

impl Frame {
    fn new() -> Self {
        Self { locals: HashMap::new(), returned: false, ret_val: None }
    }
}

/// Evaluates a standalone typed expression (with optional pre-bound local
/// constant values, e.g. process constant parameters or local `const`s).
pub fn eval_expr<H: ConstEvalHost + ?Sized>(
    host: &mut H,
    expr: &HirExpr,
    initial_locals: &HashMap<LocalId, ConstVal>,
) -> Option<ConstVal> {
    let max_steps = host.max_const_steps();
    let mut ctx = EvalCtx {
        host,
        steps_remaining: max_steps,
        max_steps,
        call_stack: Vec::new(),
    };
    let mut frame = Frame {
        locals: initial_locals.clone(),
        returned: false,
        ret_val: None,
    };
    ctx.eval_expr(expr, &mut frame)
}

impl<'a, H: ConstEvalHost + ?Sized> EvalCtx<'a, H> {
    fn tick(&mut self, span: Span) -> Option<()> {
        if self.steps_remaining == 0 {
            let mut d = Diag::error(
                span,
                format!(
                    "compile-time evaluation exceeded the {} step limit",
                    self.max_steps
                ),
            )
            .with_note("increase the budget with `--const-steps <N>` if this generator legitimately needs more work");
            self.attach_trace(&mut d);
            self.host.push_diag(d);
            return None;
        }
        self.steps_remaining -= 1;
        Some(())
    }

    fn err(&mut self, span: Span, msg: impl Into<String>, note: Option<String>) -> Option<()> {
        let mut d = Diag::error(span, msg);
        if let Some(n) = note {
            d = d.with_note(n);
        }
        self.attach_trace(&mut d);
        self.host.push_diag(d);
        None
    }

    fn attach_trace(&self, d: &mut Diag) {
        if !self.call_stack.is_empty() {
            let chain: Vec<&str> = self.call_stack.iter().map(|(_, n, _)| n.as_str()).collect();
            let trace = format!("while evaluating constant call stack: {}", chain.join(" -> "));
            match &mut d.note {
                Some(existing) => {
                    existing.push('\n');
                    existing.push_str(&trace);
                }
                None => d.note = Some(trace),
            }
        }
    }

    fn realize_typed(&mut self, val: &ConstVal, span: Span) -> Option<(Ty, BitVal)> {
        match val.provisional_typed() {
            Ok(pair) => Some(pair),
            Err(msg) => {
                self.err(span, msg, None);
                None
            }
        }
    }

    fn eval_expr(&mut self, expr: &HirExpr, frame: &mut Frame) -> Option<ConstVal> {
        self.tick(expr.span)?;
        match &expr.kind {
            HirExprKind::Const(cv) => Some(cv.clone()),
            HirExprKind::Uninit => Some(ConstVal::typed(
                expr.ty.clone(),
                BitVal::zero(expr.ty.bit_width()),
            )),
            HirExprKind::Local(id) => match frame.locals.get(id) {
                Some(v) => Some(v.clone()),
                None => {
                    self.err(expr.span, "local variable used before assignment in constant expression", None);
                    None
                }
            },
            HirExprKind::Reg(_)
            | HirExprKind::StateField { .. }
            | HirExprKind::MemRead { .. }
            | HirExprKind::StateCall { .. }
            | HirExprKind::TrySend { .. }
            | HirExprKind::DropPipe { .. } => {
                self.err(
                    expr.span,
                    "cannot evaluate runtime hardware operation at compile time",
                    None,
                );
                None
            }
            HirExprKind::Un { op, arg } => {
                let v = self.eval_expr(arg, frame)?;
                if let ConstVal::UnsizedInt { neg, mag } = v {
                    match op {
                        UnOp::Neg => return Some(ConstVal::unsized_neg(neg, mag)),
                        UnOp::LogNot => return Some(ConstVal::bool(mag == 0)),
                        UnOp::BitNot => {}
                    }
                }
                let (ty, bits) = self.realize_typed(&v, expr.span)?;
                match op {
                    UnOp::BitNot => Some(ConstVal::typed(expr.ty.clone(), bits.bit_not())),
                    UnOp::Neg => Some(ConstVal::typed(ty, bits.neg())),
                    UnOp::LogNot => Some(ConstVal::bool(bits.is_zero())),
                }
            }
            HirExprKind::Bin { op, lhs, rhs } => {
                let lv = self.eval_expr(lhs, frame)?;
                let rv = self.eval_expr(rhs, frame)?;
                if let (
                    ConstVal::UnsizedInt { neg: an, mag: am },
                    ConstVal::UnsizedInt { neg: bn, mag: bm },
                ) = (&lv, &rv)
                    && let Some(res) = eval_unsized_binop(*op, (*an, *am), (*bn, *bm))
                {
                    return match res {
                        Ok(cv) => Some(cv),
                        Err(msg) => {
                            self.err(expr.span, msg, None);
                            None
                        }
                    };
                }
                let (lty, lb) = self.realize_typed(&lv, lhs.span)?;
                let (rty, rb) = self.realize_typed(&rv, rhs.span)?;
                let out_bits = match op {
                    BinOp::Add => lb.add(&rb),
                    BinOp::Sub => lb.sub(&rb),
                    BinOp::Mul => lb.mul_full(&rb, lty.is_signed(), rty.is_signed()),
                    BinOp::Div => {
                        let pair = if lty.is_signed() {
                            lb.sdiv_rem(&rb)
                        } else {
                            lb.udiv_rem(&rb)
                        };
                        match pair {
                            Some((q, _)) => q,
                            None => {
                                self.err(expr.span, "division by zero in constant expression", None);
                                return None;
                            }
                        }
                    }
                    BinOp::Mod => {
                        let pair = if lty.is_signed() {
                            lb.sdiv_rem(&rb)
                        } else {
                            lb.udiv_rem(&rb)
                        };
                        match pair {
                            Some((_, r)) => r,
                            None => {
                                self.err(expr.span, "modulo by zero in constant expression", None);
                                return None;
                            }
                        }
                    }
                    BinOp::Shl => lb.shl_by(&rb),
                    BinOp::Shr => {
                        if lty.is_signed() {
                            lb.ashr_by(&rb)
                        } else {
                            lb.lshr_by(&rb)
                        }
                    }
                    BinOp::And => lb.and(&rb),
                    BinOp::Or => lb.or(&rb),
                    BinOp::Xor => lb.xor(&rb),
                };
                Some(ConstVal::typed(expr.ty.clone(), out_bits))
            }
            HirExprKind::Pow { lhs, rhs } => {
                let lv = self.eval_expr(lhs, frame)?;
                let rv = self.eval_expr(rhs, frame)?;
                if let (
                    ConstVal::UnsizedInt { neg: an, mag: am },
                    ConstVal::UnsizedInt { neg: bn, mag: bm },
                ) = (&lv, &rv)
                {
                    if *bn && *bm != 0 {
                        self.err(expr.span, "constant exponent cannot be negative", None);
                        return None;
                    }
                    let Ok(exp) = u32::try_from(*bm) else {
                        self.err(expr.span, "constant expression overflows 128 bits", None);
                        return None;
                    };
                    let Some(mag) = am.checked_pow(exp) else {
                        self.err(expr.span, "constant expression overflows 128 bits", None);
                        return None;
                    };
                    return Some(ConstVal::UnsizedInt {
                        neg: *an && (exp % 2 == 1) && mag != 0,
                        mag,
                    });
                }
                let (_, lb) = self.realize_typed(&lv, lhs.span)?;
                let (_, rb) = self.realize_typed(&rv, rhs.span)?;
                let exp = rb.to_u128().and_then(|v| u32::try_from(v).ok()).unwrap_or(u32::MAX);
                let w = expr.ty.bit_width();
                let mut acc = BitVal::from_u128(1, w);
                let mut base = if lb.width() == w { lb } else if lb.width() < w { lb.zext(w) } else { lb.trunc(w) };
                let mut e = exp;
                while e > 0 {
                    if (e & 1) != 0 {
                        acc = acc.mul_full(&base, false, false).trunc(w);
                    }
                    e >>= 1;
                    if e > 0 {
                        base = base.mul_full(&base, false, false).trunc(w);
                    }
                }
                Some(ConstVal::typed(expr.ty.clone(), acc))
            }
            HirExprKind::Cmp { op, lhs, rhs } => {
                let lv = self.eval_expr(lhs, frame)?;
                let rv = self.eval_expr(rhs, frame)?;
                let (lty, lb) = self.realize_typed(&lv, lhs.span)?;
                let (rty, rb) = self.realize_typed(&rv, rhs.span)?;
                let common = comparison_operand_ty(&lty, &rty);
                let cw = common.bit_width();
                let l_ext = if lty.is_signed() { lb.sext(cw) } else { lb.zext(cw) };
                let r_ext = if rty.is_signed() { rb.sext(cw) } else { rb.zext(cw) };
                let ord = if common.is_signed() {
                    l_ext.scmp(&r_ext)
                } else {
                    l_ext.ucmp(&r_ext)
                };
                let b = match op {
                    CmpOp::Eq => ord == Ordering::Equal,
                    CmpOp::Ne => ord != Ordering::Equal,
                    CmpOp::Lt => ord == Ordering::Less,
                    CmpOp::Gt => ord == Ordering::Greater,
                    CmpOp::Le => ord != Ordering::Greater,
                    CmpOp::Ge => ord != Ordering::Less,
                };
                Some(ConstVal::bool(b))
            }
            HirExprKind::Slice { arg, hi, lo } => {
                let v = self.eval_expr(arg, frame)?;
                let (_, bits) = self.realize_typed(&v, arg.span)?;
                Some(ConstVal::typed(expr.ty.clone(), bits.slice(*hi, *lo)))
            }
            HirExprKind::DynSlice { arg, base, width } => {
                let av = self.eval_expr(arg, frame)?;
                let bv = self.eval_expr(base, frame)?;
                let (_, abits) = self.realize_typed(&av, arg.span)?;
                let (_, bbits) = self.realize_typed(&bv, base.span)?;
                let Some(lo_u128) = bbits.to_u128() else {
                    self.err(expr.span, "`@slice` base is out of bounds in constant expression", None);
                    return None;
                };
                if lo_u128.saturating_add(*width as u128) > abits.width() as u128 {
                    self.err(
                        expr.span,
                        format!(
                            "`@slice` at base {} with width {} runs past the end of {}-bit value",
                            lo_u128,
                            width,
                            abits.width()
                        ),
                        None,
                    );
                    return None;
                }
                let lo = lo_u128 as u32;
                Some(ConstVal::typed(expr.ty.clone(), abits.slice(lo + *width - 1, lo)))
            }
            HirExprKind::ArrayIndex { base, index, elem_ty, len } => {
                let bv = self.eval_expr(base, frame)?;
                let iv = self.eval_expr(index, frame)?;
                let (_, bbits) = self.realize_typed(&bv, base.span)?;
                let (_, ibits) = self.realize_typed(&iv, index.span)?;
                let Some(k) = ibits.to_u128() else {
                    self.err(expr.span, "array index is out of bounds in constant expression", None);
                    return None;
                };
                if k >= *len as u128 {
                    self.err(
                        expr.span,
                        format!("array index {} is out of bounds for length {}", k, len),
                        None,
                    );
                    return None;
                }
                let w = elem_ty.bit_width();
                let lo = (k as u32) * w;
                Some(ConstVal::typed(elem_ty.clone(), bbits.slice(lo + w - 1, lo)))
            }
            HirExprKind::Field { base, hi, lo } => {
                let bv = self.eval_expr(base, frame)?;
                let (_, bbits) = self.realize_typed(&bv, base.span)?;
                Some(ConstVal::typed(expr.ty.clone(), bbits.slice(*hi, *lo)))
            }
            HirExprKind::Concat(parts) => {
                let mut bit_parts = Vec::with_capacity(parts.len());
                for p in parts {
                    let pv = self.eval_expr(p, frame)?;
                    let (_, pb) = self.realize_typed(&pv, p.span)?;
                    bit_parts.push(pb);
                }
                Some(ConstVal::typed(expr.ty.clone(), BitVal::concat(&bit_parts)))
            }
            HirExprKind::Repeat { arg, times } => {
                let av = self.eval_expr(arg, frame)?;
                let (_, ab) = self.realize_typed(&av, arg.span)?;
                Some(ConstVal::typed(expr.ty.clone(), ab.repeat(*times)))
            }
            HirExprKind::ZExt { arg, to } => {
                let av = self.eval_expr(arg, frame)?;
                let (_, ab) = self.realize_typed(&av, arg.span)?;
                Some(ConstVal::typed(expr.ty.clone(), ab.zext(*to)))
            }
            HirExprKind::SExt { arg, to } => {
                let av = self.eval_expr(arg, frame)?;
                let (_, ab) = self.realize_typed(&av, arg.span)?;
                Some(ConstVal::typed(expr.ty.clone(), ab.sext(*to)))
            }
            HirExprKind::Trunc { arg, to } => {
                let av = self.eval_expr(arg, frame)?;
                let (_, ab) = self.realize_typed(&av, arg.span)?;
                Some(ConstVal::typed(expr.ty.clone(), ab.trunc(*to)))
            }
            HirExprKind::Cast { arg } => {
                let av = self.eval_expr(arg, frame)?;
                let (_, ab) = self.realize_typed(&av, arg.span)?;
                let w = expr.ty.bit_width();
                let bits = if ab.width() == w {
                    ab
                } else if ab.width() < w {
                    ab.zext(w)
                } else {
                    ab.trunc(w)
                };
                Some(ConstVal::typed(expr.ty.clone(), bits))
            }
            HirExprKind::Select { cond, then_val, else_val } => {
                // Lazy arm evaluation: only evaluate the selected branch so
                // guarded division or array indexing in the dead arm is safe.
                let cv = self.eval_expr(cond, frame)?;
                let (_, cb) = self.realize_typed(&cv, cond.span)?;
                if !cb.is_zero() {
                    self.eval_expr(then_val, frame)
                } else {
                    self.eval_expr(else_val, frame)
                }
            }
            HirExprKind::OneHotMux { mask, array } => {
                let mv = self.eval_expr(mask, frame)?;
                let av = self.eval_expr(array, frame)?;
                let (_, mb) = self.realize_typed(&mv, mask.span)?;
                let (_, ab) = self.realize_typed(&av, array.span)?;
                let elem_w = expr.ty.bit_width();
                let len = mb.width();
                let mut acc = BitVal::zero(elem_w);
                for i in 0..len {
                    if mb.bit(i) {
                        let lo = i * elem_w;
                        let elem = ab.slice(lo + elem_w - 1, lo);
                        acc = acc.or(&elem);
                    }
                }
                Some(ConstVal::typed(expr.ty.clone(), acc))
            }
            HirExprKind::Popcount { mask } => {
                let mv = self.eval_expr(mask, frame)?;
                let (_, mb) = self.realize_typed(&mv, mask.span)?;
                let cnt = mb.popcount() as u128;
                Some(ConstVal::typed(
                    expr.ty.clone(),
                    BitVal::from_u128(cnt, expr.ty.bit_width()),
                ))
            }
            HirExprKind::Call { fun, args } => {
                let mut evaluated = Vec::with_capacity(args.len());
                for a in args {
                    evaluated.push(self.eval_expr(a, frame)?);
                }
                let (_, outs) = self.eval_fun(*fun, evaluated, expr.span)?;
                outs.into_iter().next()
            }
        }
    }

    fn eval_fun(
        &mut self,
        fun_id: FunId,
        arg_vals: Vec<ConstVal>,
        call_span: Span,
    ) -> Option<(Vec<ConstVal>, Vec<ConstVal>)> {
        let fun = self.host.get_fun_hir(fun_id)?;
        if self.call_stack.iter().any(|(id, _, _)| *id == fun_id) {
            self.err(
                call_span,
                format!("`{}` calls itself", fun.name),
                Some("a recursive combinational function is a circuit that never settles".to_string()),
            );
            return None;
        }
        if self.call_stack.len() >= MAX_CONST_CALL_DEPTH {
            self.err(
                call_span,
                format!(
                    "compile-time call depth exceeded {} while calling `{}`",
                    MAX_CONST_CALL_DEPTH, fun.name
                ),
                None,
            );
            return None;
        }

        self.host.record_const_call(fun_id);
        self.call_stack.push((fun_id, fun.name.clone(), call_span));

        let mut callee = Frame::new();
        let mut arg_iter = arg_vals.into_iter();
        for &(local_id, dir) in &fun.params {
            if dir.takes_an_argument()
                && let Some(v) = arg_iter.next()
            {
                callee.locals.insert(local_id, v);
            }
        }

        let ok = self.eval_stmts(&fun.body, &mut callee);
        self.call_stack.pop();
        ok?;

        let mut inout_results = Vec::new();
        let mut out_results = Vec::new();
        if fun.return_ty.is_some() {
            match callee.ret_val {
                Some(rv) => out_results.push(rv),
                None => {
                    self.err(
                        call_span,
                        format!("`{}` did not return a value during constant evaluation", fun.name),
                        None,
                    );
                    return None;
                }
            }
        }
        for &(local_id, dir) in &fun.params {
            match dir {
                ParamDir::InOut => {
                    let Some(v) = callee.locals.get(&local_id).cloned() else {
                        self.err(call_span, "missing `inout` parameter value", None);
                        return None;
                    };
                    inout_results.push(v);
                }
                ParamDir::Out => {
                    let Some(v) = callee.locals.get(&local_id).cloned() else {
                        self.err(
                            call_span,
                            format!("`{}` never assigns its `out` parameter", fun.name),
                            None,
                        );
                        return None;
                    };
                    out_results.push(v);
                }
                ParamDir::In => {}
            }
        }
        Some((inout_results, out_results))
    }

    fn eval_stmts(&mut self, stmts: &[HirStmt], frame: &mut Frame) -> Option<()> {
        for stmt in stmts {
            if frame.returned {
                break;
            }
            self.eval_stmt(stmt, frame)?;
        }
        Some(())
    }

    fn eval_stmt(&mut self, stmt: &HirStmt, frame: &mut Frame) -> Option<()> {
        match stmt {
            HirStmt::Bind { local, init, span } => {
                self.tick(*span)?;
                let v = self.eval_expr(init, frame)?;
                frame.locals.insert(*local, v);
                Some(())
            }
            HirStmt::PriorityEnc { is_last, mask, idx, found, span } => {
                self.tick(*span)?;
                let mv = self.eval_expr(mask, frame)?;
                let (_, mb) = self.realize_typed(&mv, mask.span)?;
                let found_ix = if *is_last { mb.last_one() } else { mb.first_one() };
                let width = mb.width();
                let idx_w = if width <= 1 {
                    1
                } else {
                    (width - 1).ilog2() + 1
                };
                if let Some(id) = idx {
                    let v = found_ix.unwrap_or(0) as u128;
                    frame.locals.insert(
                        *id,
                        ConstVal::typed(Ty::UInt(idx_w), BitVal::from_u128(v, idx_w)),
                    );
                }
                if let Some(id) = found {
                    frame.locals.insert(*id, ConstVal::bool(found_ix.is_some()));
                }
                Some(())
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
                self.tick(*span)?;
                let av = self.eval_expr(arg, frame)?;
                let (_, ab) = self.realize_typed(&av, arg.span)?;
                let ok = if *all_covered {
                    true
                } else {
                    ab.to_u128()
                        .is_some_and(|tag| valid_discriminants.contains(&tag))
                };
                if let Some(id) = val {
                    frame
                        .locals
                        .insert(*id, ConstVal::typed(enum_ty.clone(), ab));
                }
                if let Some(id) = valid {
                    frame.locals.insert(*id, ConstVal::bool(ok));
                }
                Some(())
            }
            HirStmt::CallMulti { fun, args, dests, assign_dest, span } => {
                self.tick(*span)?;
                let mut arg_vals = Vec::with_capacity(args.len());
                let mut inout_targets = Vec::new();
                for a in args {
                    match a {
                        HirCallArg::In(e) => arg_vals.push(self.eval_expr(e, frame)?),
                        HirCallArg::InOut { read, target } => {
                            arg_vals.push(self.eval_expr(read, frame)?);
                            inout_targets.push(target);
                        }
                    }
                }
                let (inout_vals, out_vals) = self.eval_fun(*fun, arg_vals, *span)?;
                for (target, new_v) in inout_targets.into_iter().zip(inout_vals) {
                    self.write_lvalue(target, new_v, frame)?;
                }
                if let Some(lv) = assign_dest {
                    if let Some(v) = out_vals.into_iter().next() {
                        self.write_lvalue(lv, v, frame)?;
                    }
                } else {
                    for (dest, v) in dests.iter().zip(out_vals) {
                        if let Some(id) = dest {
                            frame.locals.insert(*id, v);
                        }
                    }
                }
                Some(())
            }
            HirStmt::Assign { lvalue, rvalue, span } => {
                self.tick(*span)?;
                let rv = self.eval_expr(rvalue, frame)?;
                self.write_lvalue(lvalue, rv, frame)
            }
            HirStmt::If { cond, then_body, else_body, span } => {
                self.tick(*span)?;
                let cv = self.eval_expr(cond, frame)?;
                let (_, cb) = self.realize_typed(&cv, cond.span)?;
                if !cb.is_zero() {
                    self.eval_stmts(then_body, frame)
                } else {
                    self.eval_stmts(else_body, frame)
                }
            }
            HirStmt::Match { scrutinee, tag_hi, tag_lo, arms, span, .. } => {
                self.tick(*span)?;
                let sv = self.eval_expr(scrutinee, frame)?;
                let (_, sb) = self.realize_typed(&sv, scrutinee.span)?;
                let tag = sb.slice(*tag_hi, *tag_lo).to_u128().unwrap_or(u128::MAX);
                let chosen = arms.iter().find(|arm| match &arm.labels {
                    Some(ls) => ls.contains(&tag),
                    None => true,
                });
                let Some(arm) = chosen else {
                    self.err(
                        *span,
                        format!("enum value with tag {} matched no arm during constant evaluation", tag),
                        None,
                    );
                    return None;
                };
                if arm.is_unreachable {
                    self.err(
                        arm.span,
                        "reached `@unreachable` arm during compile-time evaluation",
                        None,
                    );
                    return None;
                }
                if let Some((local, hi, lo, ref payload_ty)) = arm.payload_bind {
                    let bits = sb.slice(hi, lo);
                    frame
                        .locals
                        .insert(local, ConstVal::typed(payload_ty.clone(), bits));
                }
                self.eval_stmts(&arm.body, frame)
            }
            HirStmt::For { binding, lo, hi, body, span } => {
                self.tick(*span)?;
                let prev = frame.locals.get(binding).cloned();
                for i in *lo..*hi {
                    if frame.returned {
                        break;
                    }
                    self.tick(*span)?;
                    frame.locals.insert(*binding, ConstVal::unsized_uint(i));
                    self.eval_stmts(body, frame)?;
                }
                match prev {
                    Some(v) => {
                        frame.locals.insert(*binding, v);
                    }
                    None => {
                        frame.locals.remove(binding);
                    }
                }
                Some(())
            }
            HirStmt::Return { value, span } => {
                self.tick(*span)?;
                let val = match value {
                    Some(e) => Some(self.eval_expr(e, frame)?),
                    None => None,
                };
                frame.ret_val = val;
                frame.returned = true;
                Some(())
            }
            HirStmt::Assert { cond, message, is_fatal, span } => {
                self.tick(*span)?;
                let cv = self.eval_expr(cond, frame)?;
                let (_, cb) = self.realize_typed(&cv, cond.span)?;
                if cb.is_zero() {
                    let kind = if *is_fatal { "`@fatal`" } else { "`@assert`" };
                    self.err(
                        *span,
                        format!("compile-time {} failed: {}", kind, message),
                        None,
                    );
                    return None;
                }
                Some(())
            }
            HirStmt::BlockingRecv { span, .. }
            | HirStmt::BlockingSend { span, .. }
            | HirStmt::TryRecv { span, .. }
            | HirStmt::Peek { span, .. }
            | HirStmt::StateCallStmt { span, .. }
            | HirStmt::EffectExpr { span, .. }
            | HirStmt::Loop { span, .. }
            | HirStmt::Break { span } => {
                self.err(
                    *span,
                    "cannot execute hardware/stateful statement at compile time",
                    None,
                );
                None
            }
        }
    }

    fn write_lvalue(&mut self, lv: &HirLvalue, rval: ConstVal, frame: &mut Frame) -> Option<()> {
        let HirLvalueBase::Local(local_id) = lv.base else {
            self.err(
                lv.span,
                "cannot assign to hardware register or memory at compile time",
                None,
            );
            return None;
        };
        if lv.steps.is_empty() {
            frame.locals.insert(local_id, rval);
            return Some(());
        }
        let Some(cur_val) = frame.locals.get(&local_id).cloned() else {
            self.err(
                lv.span,
                "variable assigned a field/element before it has a value",
                None,
            );
            return None;
        };
        let (base_ty, base_bits) = self.realize_typed(&cur_val, lv.span)?;
        let (_, rhs_bits) = self.realize_typed(&rval, lv.span)?;

        let mut offset = 0u32;
        let mut target_w = base_bits.width();
        for step in &lv.steps {
            match step {
                HirLvalueStep::Field { hi, lo, .. } => {
                    offset += *lo;
                    target_w = *hi - *lo + 1;
                }
                HirLvalueStep::ConstIndex { index, elem_ty } => {
                    let ew = elem_ty.bit_width();
                    offset += *index * ew;
                    target_w = ew;
                }
                HirLvalueStep::DynIndex { index, elem_ty, len } => {
                    let iv = self.eval_expr(index, frame)?;
                    let (_, ib) = self.realize_typed(&iv, index.span)?;
                    let Some(k) = ib.to_u128() else {
                        self.err(lv.span, "array index is out of bounds in constant assignment", None);
                        return None;
                    };
                    if k >= *len as u128 {
                        self.err(
                            lv.span,
                            format!("array index {} is out of bounds for length {}", k, len),
                            None,
                        );
                        return None;
                    }
                    let ew = elem_ty.bit_width();
                    offset += (k as u32) * ew;
                    target_w = ew;
                }
            }
        }
        let updated = base_bits.splice(offset + target_w - 1, offset, &rhs_bits);
        frame.locals.insert(local_id, ConstVal::typed(base_ty, updated));
        Some(())
    }
}

/// Evaluates an arithmetic/bitwise operator on two unsized mathematical
/// integers (returns `None` when handled by hardware ops).
pub fn eval_unsized_binop(
    op: BinOp,
    a: (bool, u128),
    b: (bool, u128),
) -> Option<Result<ConstVal, &'static str>> {
    let (an, am) = a;
    let (bn, bm) = b;
    Some(match op {
        BinOp::Add => ConstVal::unsized_add(a, b),
        BinOp::Sub => ConstVal::unsized_add(a, if bm == 0 { (false, 0) } else { (!bn, bm) }),
        BinOp::Mul => match am.checked_mul(bm) {
            Some(mag) => Ok(ConstVal::UnsizedInt { neg: (an != bn) && mag != 0, mag }),
            None => Err("constant expression overflows 128 bits"),
        },
        BinOp::Div => match am.checked_div(bm) {
            Some(mag) => Ok(ConstVal::UnsizedInt { neg: (an != bn) && mag != 0, mag }),
            None => Err("constant expression divides by zero"),
        },
        BinOp::Mod => match am.checked_rem(bm) {
            Some(mag) => Ok(ConstVal::UnsizedInt { neg: an && mag != 0, mag }),
            None => Err("constant expression divides by zero"),
        },
        BinOp::Shl => {
            if bn && bm != 0 {
                Err("shift amount cannot be negative")
            } else if am == 0 {
                Ok(ConstVal::UnsizedInt { neg: false, mag: 0 })
            } else if bm > am.leading_zeros() as u128 {
                Err("constant shift overflows 128 bits")
            } else {
                Ok(ConstVal::UnsizedInt { neg: an, mag: am << (bm as u32) })
            }
        }
        BinOp::Shr => {
            if bn && bm != 0 {
                Err("shift amount cannot be negative")
            } else if !an {
                let mag = if bm >= 128 { 0 } else { am >> (bm as u32) };
                Ok(ConstVal::UnsizedInt { neg: false, mag })
            } else if bm >= 128 {
                Ok(ConstVal::UnsizedInt { neg: true, mag: 1 })
            } else {
                let shift = bm as u32;
                let q = am >> shift;
                let rem = if shift == 0 { 0 } else { am & ((1u128 << shift) - 1) };
                Ok(ConstVal::UnsizedInt { neg: true, mag: if rem != 0 { q + 1 } else { q } })
            }
        }
        BinOp::And | BinOp::Or | BinOp::Xor => {
            let a_bits = if an { 0u128.wrapping_sub(am) } else { am };
            let b_bits = if bn { 0u128.wrapping_sub(bm) } else { bm };
            let (r_bits, r_neg) = match op {
                BinOp::And => (a_bits & b_bits, an & bn),
                BinOp::Or => (a_bits | b_bits, an | bn),
                BinOp::Xor => (a_bits ^ b_bits, an ^ bn),
                _ => unreachable!(),
            };
            if !r_neg {
                Ok(ConstVal::UnsizedInt { neg: false, mag: r_bits })
            } else {
                match (!r_bits).checked_add(1) {
                    Some(mag) => Ok(ConstVal::UnsizedInt { neg: true, mag }),
                    None => Err("constant expression overflows 128 bits"),
                }
            }
        }
    })
}
