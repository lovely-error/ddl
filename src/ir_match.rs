//! `match` lowering and inlining of user-defined `fun` calls from Typed HIR.
//!
//! Both live here rather than in `ir.rs` to keep that file readable; they are
//! part of the same hardware lowering pass and share its `Lowerer` and `Env`.

use crate::diag::{Diag, DiagSink, Span};
use crate::hir::{FunId, HirCallArg, HirExpr, HirLvalue, HirMatchArm, LocalId, ParamDir};
use crate::ir::{Binding, Env, Lowerer, Op, ValueId, lower_expr, lower_lvalue_write, lower_stmts};
use crate::ty::Ty;

/// Lowers a combinational `match` statement into parallel `Op::Case` nodes
/// (and parallel memory write-port `Case` merges).
#[allow(clippy::too_many_arguments)]
pub fn lower_match(
    low: &mut Lowerer,
    scrutinee_expr: &HirExpr,
    tag_hi: u32,
    tag_lo: u32,
    tag_width: u32,
    hir_arms: &[HirMatchArm],
    _span: Span,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let scrutinee = lower_expr(low, scrutinee_expr, env, sink)?;
    let scrutinee_ty = low.ty_of(scrutinee);

    // Extract the tag bits when the enum carries a payload; for a unit enum
    // the scrutinee itself IS the tag.
    let tag = if tag_lo == 0 && tag_width == scrutinee_ty.bit_width() {
        scrutinee
    } else {
        let t = low.emit(
            Ty::UInt(tag_width),
            Op::Slice { arg: scrutinee, hi: tag_hi, lo: tag_lo },
        );
        if let Ty::Enum { name, .. } = &scrutinee_ty {
            low.name_value_safe(t, format!("{}_tag", name));
        }
        t
    };

    struct Arm {
        labels: Vec<u128>,
        env: Env,
        mem_slots: Vec<usize>,
    }
    let base = low.mem_slot_counts();
    let mut arms: Vec<Arm> = Vec::new();

    for arm in hir_arms {
        if arm.is_unreachable {
            continue;
        }
        let mut arm_env = env.clone();
        low.set_mem_slot_counts(&base);

        // Payload binding (`.Variant x =>`): slice the payload bits below the tag.
        if let Some((lid, hi, lo, pty)) = &arm.payload_bind {
            let v = low.emit(pty.clone(), Op::Slice { arg: scrutinee, hi: *hi, lo: *lo });
            let rtl = low.local_rtl_name(*lid).to_string();
            low.name_value_safe(v, rtl.clone());
            arm_env.insert(rtl, Binding::constant(v, pty.clone()));
        }

        let labels = arm.labels.clone().unwrap_or_default();
        let depth = if arm.labels.is_none() {
            let claimed: Vec<u128> =
                arms.iter().flat_map(|a: &Arm| a.labels.iter().copied()).collect();
            low.push_labels(tag, claimed, false)
        } else {
            low.push_labels(tag, labels.clone(), true)
        };
        lower_stmts(low, &arm.body, &mut arm_env, sink)?;
        low.pop_path(depth);
        arms.push(Arm { labels, env: arm_env, mem_slots: low.mem_slot_counts() });
    }

    let default_arm = arms.last().expect("typechecked match has at least one reachable arm");
    let names: Vec<String> = env.keys().filter(|k| !k.contains('#')).cloned().collect();

    for name in names {
        let fallback = match default_arm.env.get(&name).and_then(|b| b.value) {
            Some(v) => v,
            None => continue,
        };

        let mut case_arms: Vec<(Vec<u128>, ValueId)> = Vec::new();
        for arm in arms.iter().take(arms.len() - 1) {
            let this = match arm.env.get(&name).and_then(|b| b.value) {
                Some(v) => v,
                None => continue,
            };
            if this == fallback {
                continue;
            }
            case_arms.push((arm.labels.clone(), this));
        }

        if case_arms.is_empty() {
            if let Some(b) = env.get_mut(&name) {
                b.value = Some(fallback);
            }
            continue;
        }

        let ty = low.ty_of(fallback);
        let joined = low.emit(
            ty,
            Op::Case { scrutinee: tag, arms: case_arms, default: fallback },
        );
        if let Some(b) = env.get_mut(&name) {
            b.value = Some(joined);
        }
    }

    let port_arms: Vec<(Vec<u128>, Env, Vec<usize>)> = arms
        .into_iter()
        .map(|a| (a.labels, a.env, a.mem_slots))
        .collect();
    low.join_write_slots_case(tag, &base, &port_arms, env);
    Some(())
}

/// Inlines a pure single-value `fun` call (`HirExprKind::Call`).
pub fn inline_call_expr(
    low: &mut Lowerer,
    fun_id: FunId,
    args: &[HirExpr],
    span: Span,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let arg_vals: Vec<ValueId> = args
        .iter()
        .map(|a| lower_expr(low, a, env, sink))
        .collect::<Option<Vec<_>>>()?;

    let (callee_env, ret_val) = inline_body(low, fun_id, &arg_vals, span, sink)?;
    if let Some(v) = ret_val {
        return Some(v);
    }

    let callee = &low.funcs[fun_id.0 as usize];
    let out_param = callee
        .params
        .iter()
        .find(|(_, d)| *d == ParamDir::Out)
        .copied();
    let Some((out_lid, _)) = out_param else {
        sink.err_span(span, format!("`{}` does not produce a value", callee.name));
        return None;
    };
    let out_rtl = &callee.locals[out_lid.0 as usize].rtl_name;
    match callee_env.get(out_rtl).and_then(|b| b.value) {
        Some(v) => Some(v),
        None => {
            sink.err_span(
                span,
                format!(
                    "`{}` never assigns its output `{}`",
                    callee.name, callee.locals[out_lid.0 as usize].name
                ),
            );
            None
        }
    }
}

/// Inlines a statement-position `fun` call (`HirStmt::CallMulti`): supports
/// multi-`out` tuple bindings, `-> T`, `inout` writebacks, and `lv = f(...)`.
#[allow(clippy::too_many_arguments)]
pub fn inline_call_multi(
    low: &mut Lowerer,
    fun_id: FunId,
    args: &[HirCallArg],
    dests: &[Option<LocalId>],
    assign_dest: Option<&HirLvalue>,
    span: Span,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    // Evaluate all argument reads in the caller's environment before running the callee.
    let mut arg_vals = Vec::with_capacity(args.len());
    for arg in args {
        let v = match arg {
            HirCallArg::In(e) | HirCallArg::InOut { read: e, .. } => {
                lower_expr(low, e, env, sink)?
            }
        };
        arg_vals.push(v);
    }

    let (callee_env, ret_val) = inline_body(low, fun_id, &arg_vals, span, sink)?;
    let callee = &low.funcs[fun_id.0 as usize];
    let callee_name = callee.name.clone();

    // Collect produced outputs (either `-> T` or all `ParamDir::Out` params).
    let mut outputs: Vec<ValueId> = Vec::new();
    if let Some(v) = ret_val {
        outputs.push(v);
    } else {
        for &(lid, dir) in &callee.params {
            if dir != ParamDir::Out {
                continue;
            }
            let rtl = &callee.locals[lid.0 as usize].rtl_name;
            let Some(v) = callee_env.get(rtl).and_then(|b| b.value) else {
                sink.err_span(
                    span,
                    format!(
                        "`{}` never assigns its output `{}`",
                        callee_name, callee.locals[lid.0 as usize].name
                    ),
                );
                return None;
            };
            outputs.push(v);
        }
    }

    // Bind tuple/single local destinations.
    for (dest, val) in dests.iter().zip(outputs.iter()) {
        if let Some(lid) = dest {
            let rtl = low.local_rtl_name(*lid).to_string();
            let is_mut = low.local_meta(*lid).is_mutable;
            let ty = low.ty_of(*val);
            low.name_value_safe(*val, rtl.clone());
            env.insert(
                rtl,
                Binding { value: Some(*val), ty, is_output: false, is_mutable: is_mut },
            );
        }
    }

    // Assign destination lvalue if `lv = f(...)`.
    if let Some(lv) = assign_dest {
        let Some(&val) = outputs.first() else {
            sink.err_span(span, format!("`{}` produces no value to assign", callee_name));
            return None;
        };
        lower_lvalue_write(low, lv, val, env, sink)?;
    }

    // Write back every `inout` parameter into its caller target lvalue.
    let inout_params: Vec<(usize, String, String)> = low.funcs[fun_id.0 as usize]
        .params
        .iter()
        .filter(|(_, d)| d.takes_an_argument())
        .enumerate()
        .filter(|(_, (_, d))| *d == ParamDir::InOut)
        .map(|(arg_ix, (lid, _))| {
            let loc = &low.funcs[fun_id.0 as usize].locals[lid.0 as usize];
            (arg_ix, loc.rtl_name.clone(), loc.name.clone())
        })
        .collect();

    for (arg_ix, param_rtl, param_name) in inout_params {
        let Some(produced) = callee_env.get(&param_rtl).and_then(|b| b.value) else {
            sink.err_span(span, format!("`{}` never assigns `{}`", callee_name, param_name));
            return None;
        };
        let Some(HirCallArg::InOut { target, .. }) = args.get(arg_ix) else {
            sink.err_span(
                span,
                format!("argument {} of `{}` is `inout` and requires an assignable target", arg_ix + 1, callee_name),
            );
            return None;
        };
        lower_lvalue_write(low, target, produced, env, sink)?;
    }

    Some(())
}

fn inline_body(
    low: &mut Lowerer,
    fun_id: FunId,
    arg_vals: &[ValueId],
    call_span: Span,
    sink: &mut DiagSink,
) -> Option<(Env, Option<ValueId>)> {
    let callee = &low.funcs[fun_id.0 as usize];
    let name = callee.name.clone();

    if low.call_stack.contains(&name) {
        sink.push(
            Diag::error(call_span, format!("`{}` calls itself", name))
                .with_note("a recursive combinational function is a circuit that never settles"),
        );
        return None;
    }

    let mut callee_env: Env = Env::new();
    let mut arg_iter = arg_vals.iter();
    for &(lid, dir) in &callee.params {
        let loc = &callee.locals[lid.0 as usize];
        match dir {
            ParamDir::In => {
                let v = *arg_iter.next().expect("checked arity");
                callee_env.insert(loc.rtl_name.clone(), Binding::constant(v, loc.ty.clone()));
            }
            ParamDir::InOut => {
                let v = *arg_iter.next().expect("checked arity");
                callee_env.insert(
                    loc.rtl_name.clone(),
                    Binding { value: Some(v), ty: loc.ty.clone(), is_output: true, is_mutable: true },
                );
            }
            ParamDir::Out => {
                callee_env.insert(
                    loc.rtl_name.clone(),
                    Binding { value: None, ty: loc.ty.clone(), is_output: true, is_mutable: false },
                );
            }
        }
    }

    let ret_ty = callee.return_ty.clone();
    let ret_ctx = low.enter_return_ctx(name.clone(), ret_ty, &mut callee_env);

    low.calls.insert(name.clone());
    low.call_stack.push(name.clone());
    low.push_locals(&callee.locals);
    let lowered = lower_stmts(low, &callee.body, &mut callee_env, sink);
    low.pop_locals();
    low.call_stack.pop();
    low.leave_return_ctx();
    lowered?;

    let ret_val = if let Some(ret_var) = &ret_ctx.ret_var {
        let done = callee_env.get(&ret_ctx.done_var).and_then(|b| b.value);
        if done != ret_ctx.done_true {
            sink.push(
                Diag::error(call_span, format!("`{}` does not return a value on every path", name))
                    .with_note("ensure every branch ends with `return <expr>`"),
            );
            return None;
        }
        callee_env.get(ret_var).and_then(|b| b.value)
    } else {
        None
    };

    Some((callee_env, ret_val))
}
