//! Expression typechecking, builtin rules, generic argument inference, and
//! pure-constant expression classification for `typeck.rs`.

use std::collections::HashMap;
use std::rc::Rc;

use crate::bitval::{BitVal, ConstVal};
use crate::const_eval;
use crate::diag::{Diag, Span};
use crate::hir::{
    FunId, HirCallArg, HirEnumDef, HirExpr, HirExprKind, HirFuncSig, HirStateFieldKind, ParamDir,
};
use crate::ir::{BinOp, CmpOp, UnOp};
use crate::lex::{AlphanumSpan, ArgTypeQualifier, SelfReceiver};
use crate::parse::{
    BuiltinOp, ImplItem, Literal, PrecGenericArg, PrecResExpr, PrecResInnerStmt, PrecTypeExpr,
    SubscriptAccess, anumspan_to_str,
};
use crate::sema::{FunKey, ImplTargetKey, MonoArg, MonoType, StateMethodKey, VariantLookup};
use crate::sema_kinds::{ParamKind, TargetKind, is_generic_param_name};
use crate::ty::{OpTyError, Ty, binop_result, bits_for, literal_fits};
use crate::typeck::{
    BodyMode, ScopeBinding, TypeckCtx, check_lvalue, expr_anchor, expr_span, single_output_ty,
    split_method_call,
};

pub(crate) type ResolvedCall = (FunId, Rc<HirFuncSig>, Vec<HirCallArg>);

// ---- Expression Entrypoints ----------------------------------------------

pub(crate) fn check_expr(ctx: &mut TypeckCtx, expr: &PrecResExpr) -> Option<HirExpr> {
    check_expr_expecting(ctx, expr, None)
}

pub(crate) fn check_expr_expecting(
    ctx: &mut TypeckCtx,
    expr: &PrecResExpr,
    want: Option<&Ty>,
) -> Option<HirExpr> {
    let sp = expr_anchor(expr)
        .map(|a| ctx.db.span_of(&a))
        .unwrap_or_else(|| ctx.here());

    // 1. Type-directed `.Variant`
    if let PrecResExpr::DotVariant(vspan) = expr {
        let vsp = ctx.db.span_of(vspan);
        let vname = anumspan_to_str(vspan);
        let Some(Ty::Enum { name: ename, .. }) = want else {
            ctx.db.push_diag(
                Diag::error(vsp, format!("`.{}` needs an expected enum type from its context", vname))
                    .with_note(format!(
                        "annotate the binding (`let x: MyEnum = .{}`) or qualify it (`MyEnum::{}`)",
                        vname, vname
                    )),
            );
            return None;
        };
        let def = ctx.db.lookup_enum_def_by_mangled(ename, vsp)?;
        return build_bare_enum_expr(ctx, &def, vspan);
    }

    // 2. Type-directed `.Variant(payload)`
    if let PrecResExpr::Call { base, args } = expr
        && let PrecResExpr::DotVariant(vspan) = &**base
    {
        let vsp = ctx.db.span_of(vspan);
        let vname = anumspan_to_str(vspan);
        let Some(Ty::Enum { name: ename, .. }) = want else {
            ctx.db.push_diag(
                Diag::error(vsp, format!("`.{}(..)` needs an expected enum type from its context", vname))
                    .with_note(format!(
                        "annotate the binding (`let x: MyEnum = .{}(..)`) or qualify it (`MyEnum::{}(..)`)",
                        vname, vname
                    )),
            );
            return None;
        };
        let def = ctx.db.lookup_enum_def_by_mangled(ename, vsp)?;
        return build_payload_enum_expr(ctx, &def, vspan, args);
    }

    // 3. Disambiguate bare variant name against expected enum type.
    if let PrecResExpr::Ref(rspan) = expr
        && ctx.lookup_scope(anumspan_to_str(rspan)).is_none()
        && let Some(Ty::Enum { name: ename, .. }) = want
    {
        let rsp = ctx.db.span_of(rspan);
        if let Some(def) = ctx.db.lookup_enum_def_by_mangled(ename, rsp)
            && def.discriminant_of(anumspan_to_str(rspan)).is_some()
        {
            return build_bare_enum_expr(ctx, &def, rspan);
        }
    }
    if let PrecResExpr::Call { base, args } = expr
        && let PrecResExpr::Ref(rspan) = &**base
        && let Some(Ty::Enum { name: ename, .. }) = want
    {
        let rsp = ctx.db.span_of(rspan);
        if let Some(def) = ctx.db.lookup_enum_def_by_mangled(ename, rsp)
            && def.discriminant_of(anumspan_to_str(rspan)).is_some()
        {
            return build_payload_enum_expr(ctx, &def, rspan, args);
        }
    }

    // 4. Propagate expected type into `if c then a else b` (inline or block-wrapped).
    if let PrecResExpr::Call { base, args } = expr
        && matches!(&**base, PrecResExpr::Builtin(BuiltinOp::Select))
        && args.len() == 3
    {
        return check_select_expr(ctx, &args[0], &args[1], &args[2], want, sp);
    }
    if let PrecResExpr::StmtBlock(b) = expr
        && let [PrecResInnerStmt::IfThenElse(ite)] = &b.components[..]
        && let Some(else_e) = &ite.else_case
    {
        return check_select_expr(ctx, &ite.condition, &ite.then_case, else_e, want, sp);
    }

    // 5. Type-directed `@zeroed()`, `@uninit_return()`, and `@cast(x)`.
    if let PrecResExpr::Call { base, args } = expr
        && let PrecResExpr::Builtin(b) = &**base
    {
        match b {
            BuiltinOp::Zeroed if args.is_empty() => {
                let Some(ty) = want else {
                    ctx.db.push_diag(
                        Diag::error(sp, "`@zeroed()` needs a type from its context")
                            .with_note("annotate the binding (`let x: T = @zeroed()`) or compare/assign it against a typed value"),
                    );
                    return None;
                };
                if let Some(ename) = ctx.db.first_enum_in_ty(ty, sp) {
                    let msg = if matches!(ty, Ty::Enum { .. }) {
                        format!("cannot construct enum `{}` with `@zeroed()`", ename)
                    } else {
                        format!(
                            "cannot construct `{}` with `@zeroed()` because it contains enum `{}`",
                            ty.display(),
                            ename
                        )
                    };
                    ctx.db.push_diag(
                        Diag::error(sp, msg)
                            .with_note("enums must be initialized with one of their declared variants"),
                    );
                    return None;
                }
                return Some(HirExpr::konst(
                    ty.clone(),
                    ConstVal::typed(ty.clone(), BitVal::zero(ty.bit_width())),
                    sp,
                ));
            }
            BuiltinOp::Cast if args.len() == 1 => {
                let Some(ty) = want else {
                    ctx.db.err_span(sp, "`@cast()` needs a type from its context");
                    return None;
                };
                if let Some(ename) = ctx.db.first_enum_in_ty(ty, sp) {
                    let msg = if matches!(ty, Ty::Enum { .. }) {
                        format!("cannot `@cast` into enum `{}`", ename)
                    } else {
                        format!(
                            "cannot `@cast` into `{}` because it contains enum `{}`",
                            ty.display(),
                            ename
                        )
                    };
                    ctx.db.push_diag(
                        Diag::error(sp, msg)
                            .with_note(format!(
                                "use `@try_cast({}, ...)` to validate raw bits into a unit enum, or construct the value from its variants",
                                ename
                            )),
                    );
                    return None;
                }
                let inner = check_expr(ctx, &args[0])?;
                if inner.ty.bit_width() != ty.bit_width() {
                    ctx.db.push_diag(
                        Diag::error(
                            sp,
                            format!(
                                "`@cast` cannot change width: `{}` is {} bits, `{}` is {}",
                                inner.ty.display(),
                                inner.ty.bit_width(),
                                ty.display(),
                                ty.bit_width()
                            ),
                        )
                        .with_note(crate::ir::cast_hint_pub(&inner.ty, ty)),
                    );
                    return None;
                }
                return Some(HirExpr::new(
                    ty.clone(),
                    sp,
                    HirExprKind::Cast { arg: Box::new(inner) },
                ));
            }
            _ => {}
        }
    }

    // 6. General expression cases.
    match expr {
        PrecResExpr::Literal(Literal::IntLiteral { value, width, overflow }) => {
            if *overflow {
                ctx.db.err_span(sp, "this literal does not fit in 128 bits");
                return None;
            }
            if *width == Some(0) {
                ctx.db.err_span(sp, "a sized literal cannot be zero bits wide");
                return None;
            }
            if let Some(w) = *width {
                let ty = Ty::UInt(w);
                if !literal_fits(*value, &ty) {
                    ctx.db.err_span(sp, format!("literal {} does not fit in {} bits", value, w));
                    return None;
                }
                Some(HirExpr::konst(
                    ty.clone(),
                    ConstVal::typed(ty, BitVal::from_u128(*value, w)),
                    sp,
                ))
            } else {
                let w = bits_for(*value);
                Some(HirExpr::konst(Ty::UInt(w), ConstVal::unsized_uint(*value), sp))
            }
        }

        PrecResExpr::Ref(rspan) => check_ref_expr(ctx, rspan),

        PrecResExpr::Path { base, member } => check_path_expr(ctx, base, member),

        PrecResExpr::FieldAccess { base, field_name } => check_field_expr(ctx, base, field_name),

        PrecResExpr::SubscriptAccess(sub) => check_subscript_expr(ctx, sub),

        PrecResExpr::Splice(parts) => {
            if parts.is_empty() {
                ctx.db.err_span(sp, "concatenation `{}` cannot be empty");
                return None;
            }
            let mut hir_parts = Vec::with_capacity(parts.len());
            let mut total = 0u32;
            for p in parts {
                let pe = check_expr(ctx, p)?;
                total = total.checked_add(pe.ty.bit_width()).or_else(|| {
                    ctx.db.err_span(sp, "concatenation width overflows 32 bits");
                    None
                })?;
                hir_parts.push(pe);
            }
            Some(HirExpr::new(Ty::UInt(total), sp, HirExprKind::Concat(hir_parts)))
        }

        PrecResExpr::WidthOf(ty_expr) => {
            let lconsts = ctx.local_consts_snapshot();
            let ty = ctx.db.resolve_value_ty(ty_expr, &ctx.genv, &lconsts, sp, false)?;
            let w = ty.bit_width() as u128;
            Some(HirExpr::konst(Ty::UInt(bits_for(w)), ConstVal::unsized_uint(w), sp))
        }

        PrecResExpr::TryCast { .. } => {
            ctx.db.push_diag(
                Diag::error(
                    sp,
                    "`@try_cast` produces two values `(value, valid)` and must be bound with a tuple `let`",
                )
                .with_note("write `let (val, valid) = @try_cast(EnumType, raw)`"),
            );
            None
        }

        PrecResExpr::Call { base, args } => check_call_expr(ctx, base, args, want, sp),

        PrecResExpr::Turbofish { base, .. } => {
            let bsp = expr_span(ctx.db.map, base);
            ctx.db.err_span(bsp, "unexpected `::<...>` outside a function, constructor, or type path");
            None
        }

        other => {
            ctx.db.err_span(sp, format!("cannot lower {:?} to hardware yet", other));
            None
        }
    }
}

// ---- Ref, Path, Field, Subscript -----------------------------------------

fn check_ref_expr(ctx: &mut TypeckCtx, rspan: &AlphanumSpan) -> Option<HirExpr> {
    let name = anumspan_to_str(rspan);
    let sp = ctx.db.span_of(rspan);

    if let Some(binding) = ctx.lookup_scope(name).cloned() {
        return match binding {
            ScopeBinding::Local(lid) => {
                let ty = ctx.locals[lid.0 as usize].ty.clone();
                Some(HirExpr::new(ty, sp, HirExprKind::Local(lid)))
            }
            ScopeBinding::Const(cv) => const_val_to_hir_expr(ctx, cv, sp),
            ScopeBinding::ConstParam(ty, bits) => {
                Some(HirExpr::konst(ty.clone(), ConstVal::typed(ty, bits), sp))
            }
            ScopeBinding::Reg(rid) => {
                if ctx.is_const_mode() {
                    ctx.db.err_span(sp, format!("cannot read register `{}` in a constant expression", name));
                    return None;
                }
                let ty = ctx.regs[rid.0 as usize].ty.clone();
                Some(HirExpr::new(ty, sp, HirExprKind::Reg(rid)))
            }
            ScopeBinding::Mem(_) => {
                ctx.db.err_span(sp, format!("`{}` is a memory and must be indexed (`{}[i]`)", name, name));
                None
            }
            ScopeBinding::StateVar(_) | ScopeBinding::SelfState(..) => {
                ctx.db.err_span(sp, format!("`{}` is a `state` container and cannot be copied or passed as a value", name));
                None
            }
        };
    }

    // Backtick generic constant parameter (`N).
    if let Some(cv) = ctx.genv.consts.get(name).cloned() {
        return const_val_to_hir_expr(ctx, cv, sp);
    }

    // Unqualified associated const inside an `impl` block.
    if let Some((target, cname)) = ctx.genv.assoc_consts.get(name).cloned() {
        let cv = ctx.db.query_assoc_const(&target, &cname, sp)?;
        return const_val_to_hir_expr(ctx, cv, sp);
    }

    // Global `const`.
    if let Some(opt_cv) = ctx.db.query_const_by_name(name) {
        let cv = opt_cv?;
        return const_val_to_hir_expr(ctx, cv, sp);
    }

    // Unqualified unique enum variant.
    match ctx.db.lookup_unique_variant(name, sp) {
        VariantLookup::Unique { enum_ix, args, .. } => {
            let def = ctx.db.query_enum_def(enum_ix, &args, sp)?;
            return build_bare_enum_expr(ctx, &def, rspan);
        }
        VariantLookup::Ambiguous(owners) => {
            let list = owners.join("`, `");
            ctx.db.push_diag(
                Diag::error(sp, format!("`{}` is a variant of more than one enum (`{}`)", name, list))
                    .with_note(format!(
                        "qualify it as `{}::{}`, or write `.{}` where the enum type is known",
                        owners[0], name, name
                    )),
            );
            return None;
        }
        VariantLookup::NotFound => {}
    }

    // Built-in `clk` / `rst_n` in clocked bodies? (Not accessible as user exprs except error).
    if ctx.ever_declared_locals.contains(name) {
        ctx.db.err_span(sp, format!("`{}` is not in scope here", name));
    } else {
        ctx.db.err_span(sp, format!("`{}` is not defined", name));
    }
    None
}

fn check_path_expr(
    ctx: &mut TypeckCtx,
    base: &PrecResExpr,
    member: &AlphanumSpan,
) -> Option<HirExpr> {
    let mname = anumspan_to_str(member);
    let msp = ctx.db.span_of(member);
    let mt = resolve_expr_as_mono_type(ctx, base, msp)?;

    // Enum bare variant: `MyEnum::Variant` or `Option::<u8>::None`.
    if let MonoType::Enum(eix, ref eargs) = mt
        && ctx.db.is_enum_variant_of(eix, eargs, mname, msp)
    {
        let def = ctx.db.query_enum_def(eix, eargs, msp)?;
        return build_bare_enum_expr(ctx, &def, member);
    }

    // Associated const: `BitSet::<32>::CAPACITY`, `Counter::MAX`, `Cam::<u5, u32, 8>::CAPACITY`.
    let target: ImplTargetKey = match mt {
        MonoType::Struct(ix, args) => (TargetKind::Struct, ix, args),
        MonoType::Enum(ix, args) => (TargetKind::Enum, ix, args),
        MonoType::State(ix, args) => (TargetKind::State, ix, args),
        _ => {
            ctx.db.err_span(msp, format!("cannot resolve `::{}` on this type", mname));
            return None;
        }
    };
    if ctx.db.find_impl_const(&target, mname, msp).is_some() {
        let cv = ctx.db.query_assoc_const(&target, mname, msp)?;
        return const_val_to_hir_expr(ctx, cv, msp);
    }

    // Better error if targeting an enum with unknown variant.
    if let (TargetKind::Enum, eix, ref eargs) = target
        && let Some(def) = ctx.db.query_enum_def(eix, eargs, msp)
    {
        let known: Vec<&str> = def.variants.iter().map(|(n, _)| n.as_str()).collect();
        ctx.db.push_diag(
            Diag::error(msp, format!("`{}` is not a variant of `{}`", mname, def.name))
                .with_note(format!("expected one of: {}", known.join(", "))),
        );
        return None;
    }

    ctx.db.err_span(msp, format!("no associated item `{}` found on this type", mname));
    None
}

fn check_field_expr(
    ctx: &mut TypeckCtx,
    base: &PrecResExpr,
    field_name: &AlphanumSpan,
) -> Option<HirExpr> {
    let fname = anumspan_to_str(field_name);
    let fsp = ctx.db.span_of(field_name);

    // State leaf field read (`self.count`, `s.sub.head`).
    if let Some(recv) = ctx.resolve_state_ref(base) {
        if ctx.is_const_mode() {
            ctx.db.err_span(fsp, "cannot read a `state` field in a constant expression");
            return None;
        }
        let sdef = ctx.db.state_def(recv.state_id);
        let Some((fix, field)) = sdef.fields.iter().enumerate().find(|(_, f)| f.name == fname)
        else {
            let sname = sdef.name.clone();
            ctx.db.err_span(fsp, format!("`state {}` has no field `{}`", sname, fname));
            return None;
        };
        return match &field.kind {
            HirStateFieldKind::Reg { ty, .. } => Some(HirExpr::new(
                ty.clone(),
                fsp,
                HirExprKind::StateField { receiver: recv, field_ix: fix },
            )),
            HirStateFieldKind::SubState(_) => {
                ctx.db.err_span(
                    fsp,
                    format!("nested `state` field `{}` cannot be copied or passed as a value", fname),
                );
                None
            }
            HirStateFieldKind::Mem { .. } => {
                ctx.db.err_span(
                    fsp,
                    format!("`{}` is a memory and must be indexed (`{}[i]`)", fname, fname),
                );
                None
            }
        };
    }

    let base_hir = check_expr(ctx, base)?;
    let Ty::Struct { name: sname, .. } = &base_hir.ty else {
        ctx.db.err_span(fsp, format!("`{}` has no fields", base_hir.ty.display()));
        return None;
    };
    let def = ctx.db.lookup_struct_def_by_mangled(sname, fsp)?;
    let Some((hi, lo)) = def.field_range(fname) else {
        let known: Vec<&str> = def.fields.iter().map(|(n, _)| n.as_str()).collect();
        ctx.db.push_diag(
            Diag::error(fsp, format!("`{}` has no field `{}`", sname, fname))
                .with_note(format!("fields are: {}", known.join(", "))),
        );
        return None;
    };
    let fty = def.field_ty(fname).unwrap().clone();
    Some(HirExpr::new(
        fty,
        fsp,
        HirExprKind::Field { base: Box::new(base_hir), hi, lo },
    ))
}

fn check_subscript_expr(ctx: &mut TypeckCtx, sub: &SubscriptAccess) -> Option<HirExpr> {
    let sp = expr_span(ctx.db.map, &sub.base);

    // Memory read `m[i]` or `self.mem[i]`.
    if let Some((mref, elem, _len, _kind, addr_w)) = ctx.resolve_mem_ref(&sub.base) {
        if ctx.is_const_mode() {
            ctx.db.err_span(sp, "cannot read a memory in a constant expression");
            return None;
        }
        let idx = check_expr(ctx, &sub.index)?;
        if idx.ty.is_signed() {
            ctx.db.push_diag(
                Diag::error(idx.span, format!("an index must be unsigned, found `{}`", idx.ty.display()))
                    .with_note("convert with `@unsigned(x)`"),
            );
            return None;
        }
        let idx = fit_mem_addr_expr(ctx, idx, addr_w, sp)?;
        return Some(HirExpr::new(
            elem,
            sp,
            HirExprKind::MemRead { mem: mref, index: Box::new(idx) },
        ));
    }

    let base = check_expr(ctx, &sub.base)?;
    let base_ty = base.ty.clone();
    let base_w = base_ty.bit_width();

    // Packed array indexing `arr[i]` and element range `arr[hi..lo]`.
    if let Ty::Array(elem_box, len) = base_ty.clone() {
        let elem = *elem_box;
        if let PrecResExpr::Span(range) = &sub.index {
            let lconsts = ctx.local_consts_snapshot();
            let hi = ctx.db.eval_const_u128_labeled(
                &range.left,
                &ctx.genv,
                &lconsts,
                sp,
                "array range end",
            )?;
            let lo = ctx.db.eval_const_u128_labeled(
                &range.right,
                &ctx.genv,
                &lconsts,
                sp,
                "array range end",
            )?;
            if hi < lo || hi >= len as u128 {
                ctx.db.push_diag(
                    Diag::error(
                        sp,
                        format!(
                            "element range [{}..{}] is out of bounds for `{}`",
                            hi,
                            lo,
                            base_ty.display()
                        ),
                    )
                    .with_note(format!("it has {} element(s), indexed from 0", len)),
                );
                return None;
            }
            let (hi, lo) = (hi as u32, lo as u32);
            let w = elem.bit_width();
            let bit_lo = lo * w;
            let bit_hi = (hi + 1) * w - 1;
            let out_ty = Ty::Array(Box::new(elem), hi - lo + 1);
            return Some(HirExpr::new(
                out_ty,
                sp,
                HirExprKind::Slice { arg: Box::new(base), hi: bit_hi, lo: bit_lo },
            ));
        }
        if let Some(k) = try_eval_pure_index(ctx, &sub.index)? {
            if k >= len as u128 {
                ctx.db.push_diag(
                    Diag::error(sp, format!("element {} is out of bounds for `{}`", k, base_ty.display()))
                        .with_note(format!("it has {} element(s), indexed from 0", len)),
                );
                return None;
            }
            let w = elem.bit_width();
            let lo = (k as u32) * w;
            let hi = lo + w - 1;
            return Some(HirExpr::new(
                elem,
                sp,
                HirExprKind::Slice { arg: Box::new(base), hi, lo },
            ));
        }
        let idx = check_expr(ctx, &sub.index)?;
        if idx.ty.is_signed() {
            ctx.db.push_diag(
                Diag::error(idx.span, format!("an index must be unsigned, found `{}`", idx.ty.display()))
                    .with_note("convert with `@unsigned(x)`"),
            );
            return None;
        }
        return Some(HirExpr::new(
            elem.clone(),
            sp,
            HirExprKind::ArrayIndex {
                base: Box::new(base),
                index: Box::new(idx),
                elem_ty: elem,
                len,
            },
        ));
    }

    // Constant bit range `x[hi..lo]`.
    if let PrecResExpr::Span(range) = &sub.index {
        let lconsts = ctx.local_consts_snapshot();
        let hi = ctx.db.eval_const_u128_labeled(
            &range.left,
            &ctx.genv,
            &lconsts,
            sp,
            "bit range end",
        )?;
        let lo = ctx.db.eval_const_u128_labeled(
            &range.right,
            &ctx.genv,
            &lconsts,
            sp,
            "bit range end",
        )?;
        if hi < lo || hi >= base_w as u128 {
            ctx.db.err_span(
                sp,
                format!("bit range [{}..{}] is out of bounds for `{}`", hi, lo, base_ty.display()),
            );
            return None;
        }
        let (hi, lo) = (hi as u32, lo as u32);
        return Some(HirExpr::new(
            Ty::UInt(hi - lo + 1),
            sp,
            HirExprKind::Slice { arg: Box::new(base), hi, lo },
        ));
    }

    // Single bit select `x[k]` (constant folded when index is pure constant).
    if let Some(k) = try_eval_pure_index(ctx, &sub.index)? {
        if k >= base_w as u128 {
            ctx.db.err_span(
                sp,
                format!("bit {} is out of bounds for `{}`", k, base_ty.display()),
            );
            return None;
        }
        let k = k as u32;
        return Some(HirExpr::new(
            Ty::BOOL,
            sp,
            HirExprKind::Slice { arg: Box::new(base), hi: k, lo: k },
        ));
    }

    let idx = check_expr(ctx, &sub.index)?;
    if idx.ty.is_signed() {
        ctx.db.push_diag(
            Diag::error(idx.span, format!("an index must be unsigned, found `{}`", idx.ty.display()))
                .with_note("convert with `@unsigned(x)`"),
        );
        return None;
    }
    Some(HirExpr::new(
        Ty::BOOL,
        sp,
        HirExprKind::DynSlice { arg: Box::new(base), base: Box::new(idx), width: 1 },
    ))
}

pub(crate) fn fit_mem_addr_expr(
    ctx: &mut TypeckCtx,
    idx: HirExpr,
    want: u32,
    at: Span,
) -> Option<HirExpr> {
    let w = idx.ty.bit_width();
    if w == want {
        return Some(idx);
    }
    if w < want {
        if let HirExprKind::Const(cv) = &idx.kind
            && let Ok(val) = cv.to_nonneg_u128()
        {
            return Some(HirExpr::konst(
                Ty::UInt(want),
                ConstVal::typed(Ty::UInt(want), BitVal::from_u128(val, want)),
                idx.span,
            ));
        }
        return Some(HirExpr::new(
            Ty::UInt(want),
            idx.span,
            HirExprKind::ZExt { arg: Box::new(idx), to: want },
        ));
    }
    // Unsized literal that happens to fit in `want` bits? Check literal_fits.
    if let HirExprKind::Const(cv @ ConstVal::UnsizedInt { .. }) = &idx.kind
        && let Some(bits) = cv.coerce_unsized_to(&Ty::UInt(want))
    {
        return Some(HirExpr::konst(
            Ty::UInt(want),
            ConstVal::typed(Ty::UInt(want), bits),
            idx.span,
        ));
    }
    ctx.db.push_diag(
        Diag::error(
            at,
            format!("an index is {} bits wide, but this memory is addressed by {}", w, want),
        )
        .with_note(format!("narrow it with `@trunc(x, {})`", want)),
    );
    None
}

/// Returns `Some(Ok(val))` if `expr` is a pure compile-time constant expression
/// (no runtime locals/regs/mems/pipes) and folds to `val`; returns `Some(None)`
/// if it is NOT pure (so caller should lower dynamically); returns `None` if a
/// compile-time error was diagnosed (e.g. negative index or overflow).
pub(crate) fn try_eval_pure_index(ctx: &mut TypeckCtx, expr: &PrecResExpr) -> Option<Option<u128>> {
    if !is_pure_const_syntax(ctx, expr) {
        return Some(None);
    }
    let lconsts = ctx.local_consts_snapshot();
    let sp = expr_span(ctx.db.map, expr);
    let cv = ctx.db.eval_const_expr(expr, None, &ctx.genv, &lconsts, sp)?;
    match &cv {
        ConstVal::UnsizedInt { neg: true, .. } => {
            ctx.db.push_diag(
                Diag::error(sp, "an index must be unsigned, found a negative constant")
                    .with_note("indices start at 0"),
            );
            return None;
        }
        ConstVal::Typed { ty, .. } if ty.is_signed() => {
            ctx.db.push_diag(
                Diag::error(sp, format!("an index must be unsigned, found `{}`", ty.display()))
                    .with_note("convert with `@unsigned(x)`"),
            );
            return None;
        }
        _ => {}
    }
    match cv.to_nonneg_u128() {
        Ok(val) => Some(Some(val)),
        Err(msg) => {
            ctx.db.err_span(sp, msg);
            None
        }
    }
}

pub(crate) fn is_pure_const_syntax(ctx: &TypeckCtx, expr: &PrecResExpr) -> bool {
    match expr {
        PrecResExpr::Literal(Literal::IntLiteral { .. }) => true,
        PrecResExpr::WidthOf(_) => true,
        PrecResExpr::Ref(sp) => {
            let n = anumspan_to_str(sp);
            match ctx.lookup_scope(n) {
                Some(ScopeBinding::Const(_) | ScopeBinding::ConstParam(..)) => true,
                Some(_) => false,
                None => {
                    ctx.genv.consts.contains_key(n)
                        || ctx.genv.assoc_consts.contains_key(n)
                        || ctx.db.const_by_name.contains_key(n)
                }
            }
        }
        PrecResExpr::Path { .. } => true,
        PrecResExpr::FieldAccess { base, .. } => is_pure_const_syntax(ctx, base),
        PrecResExpr::SubscriptAccess(s) => {
            is_pure_const_syntax(ctx, &s.base) && is_pure_const_syntax(ctx, &s.index)
        }
        PrecResExpr::TryCast { arg, .. } => is_pure_const_syntax(ctx, arg),
        PrecResExpr::Call { base, args } => {
            let all_args_pure = args.iter().all(|a| is_pure_const_syntax(ctx, a));
            if !all_args_pure {
                return false;
            }
            match &**base {
                PrecResExpr::Builtin(b) => !matches!(
                    b,
                    BuiltinOp::BlockingRecieve
                        | BuiltinOp::BlockingSend
                        | BuiltinOp::TryRecieve
                        | BuiltinOp::TrySend
                        | BuiltinOp::Peek
                        | BuiltinOp::Drop
                ),
                PrecResExpr::Ref(sp) => {
                    let n = anumspan_to_str(sp);
                    ctx.db.func_by_name.contains_key(n)
                        || ctx.db.struct_by_name.contains_key(n)
                        || ctx.db.enum_by_name.contains_key(n)
                }
                PrecResExpr::Path { .. } => true,
                PrecResExpr::FieldAccess { base: recv, .. } => is_pure_const_syntax(ctx, recv),
                PrecResExpr::Turbofish { base: inner, .. } => match &**inner {
                    PrecResExpr::Ref(_) | PrecResExpr::Path { .. } => true,
                    PrecResExpr::FieldAccess { base: recv, .. } => {
                        is_pure_const_syntax(ctx, recv)
                    }
                    _ => false,
                },
                _ => false,
            }
        }
        PrecResExpr::Splice(ps) => ps.iter().all(|p| is_pure_const_syntax(ctx, p)),
        _ => false,
    }
}

// ---- Call Expression Dispatch --------------------------------------------

fn check_call_expr(
    ctx: &mut TypeckCtx,
    base: &PrecResExpr,
    args: &[PrecResExpr],
    want: Option<&Ty>,
    sp: Span,
) -> Option<HirExpr> {
    if let PrecResExpr::Builtin(op) = base {
        return check_builtin_expr(ctx, *op, args, want);
    }

    // 1. Method call `recv.method(...)` or `recv.method::<...>(...)`.
    if let Some((recv, mspan, m_gargs)) = split_method_call(ctx, base) {
        // State read-only `fun` method in expression position.
        if let Some(sref) = ctx.resolve_state_ref(recv) {
            if ctx.is_const_mode() {
                ctx.db.err_span(sp, "cannot call a `state` method in a constant expression");
                return None;
            }
            let mname = anumspan_to_str(mspan);
            let msp = ctx.db.span_of(mspan);
            let (state_ix, state_args) = ctx.db.state_origin_of(sref.state_id);
            let impl_target: ImplTargetKey = (TargetKind::State, state_ix, state_args);
            let Some((impl_ix, item_ix)) = ctx.db.find_impl_method(&impl_target, mname, msp) else {
                let sname = ctx.db.state_def(sref.state_id).name.clone();
                ctx.db.err_span(msp, format!("`state {}` has no method `{}`", sname, mname));
                return None;
            };
            let method_args =
                resolve_or_infer_method_generics(ctx, impl_ix, item_ix, m_gargs, args, want, msp)?;
            let sm_key = StateMethodKey {
                state_id: sref.state_id,
                impl_ix,
                item_ix,
                method_args,
            };
            let sig = ctx.db.query_state_method_sig(sm_key, msp)?;
            if sig.is_proc {
                ctx.db.push_diag(
                    Diag::error(msp, format!("`proc` method `{}` cannot be called inside an expression", mname))
                        .with_note("bind its result on its own statement line (`let r = ...`)"),
                );
                return None;
            }
            if sig.self_mut {
                ctx.db.push_diag(
                    Diag::error(msp, format!("`inout self` method `{}` cannot be called inside an expression", mname))
                        .with_note("call it as a statement (`let r = ...` or `s.m(...)`) so mutation order is explicit"),
                );
                return None;
            }
            let Some(ret_ty) = sig.return_ty else {
                ctx.db.err_span(msp, format!("method `{}` has no return value", mname));
                return None;
            };
            let hir_args = check_pure_call_args(ctx, &sig.params, args, &sig.name, msp)?;
            return Some(HirExpr::new(
                ret_ty,
                sp,
                HirExprKind::StateCall { receiver: sref, method: sig.id, args: hir_args },
            ));
        }

        // Value-type method call `v.method(...)`.
        let (fun_id, sig, call_args) =
            resolve_value_method_call(ctx, recv, mspan, m_gargs, args, want, false)?;
        let Some(ret_ty) = single_output_ty(&sig) else {
            ctx.db.err_span(sp, format!("`{}` does not return a single value", sig.name));
            return None;
        };
        let pure_args: Vec<HirExpr> = call_args
            .into_iter()
            .map(|a| match a {
                HirCallArg::In(e) => e,
                HirCallArg::InOut { read, .. } => read,
            })
            .collect();
        return Some(HirExpr::new(ret_ty, sp, HirExprKind::Call { fun: fun_id, args: pure_args }));
    }

    // 2. Path call: `Enum::Variant(payload)`, `Option::<u8>::Some(x)`, or associated `Type::fn(...)`.
    let path_call = match base {
        PrecResExpr::Path { base: ty_base, member } => Some((ty_base.as_ref(), member, &[][..])),
        PrecResExpr::Turbofish { base: inner, args: m_gargs } => match &**inner {
            PrecResExpr::Path { base: ty_base, member } => {
                Some((ty_base.as_ref(), member, m_gargs.as_slice()))
            }
            _ => None,
        },
        _ => None,
    };
    if let Some((ty_base, member, m_gargs)) = path_call {
        let mname = anumspan_to_str(member);
        let msp = ctx.db.span_of(member);
        let mt = resolve_expr_as_mono_type(ctx, ty_base, msp)?;
        if m_gargs.is_empty()
            && let MonoType::Enum(eix, ref eargs) = mt
            && ctx.db.is_enum_variant_of(eix, eargs, mname, msp)
        {
            let def = ctx.db.query_enum_def(eix, eargs, msp)?;
            return build_payload_enum_expr(ctx, &def, member, args);
        }
        let (fun_id, sig, call_args) =
            resolve_assoc_call_on_mono(ctx, mt, member, m_gargs, args, want, false)??;
        let Some(ret_ty) = single_output_ty(&sig) else {
            ctx.db.err_span(sp, format!("`{}` does not return a single value", sig.name));
            return None;
        };
        let pure_args: Vec<HirExpr> = call_args
            .into_iter()
            .map(|a| match a {
                HirCallArg::In(e) => e,
                HirCallArg::InOut { read, .. } => read,
            })
            .collect();
        return Some(HirExpr::new(ret_ty, sp, HirExprKind::Call { fun: fun_id, args: pure_args }));
    }

    // 3. Turbofish call: `Struct::<...>(fields)` or `fun::<...>(args)`.
    if let PrecResExpr::Turbofish { base: inner, args: gargs } = base
        && let PrecResExpr::Ref(nspan) = &**inner
    {
        let name = anumspan_to_str(nspan).to_string();
        let nsp = ctx.db.span_of(nspan);
        if let Some(&six) = ctx.db.struct_by_name.get(&name) {
            if ctx.db.prog.structs[six].generic_params.is_empty() {
                ctx.db.err_span(nsp, format!("`{}` is not generic and takes no `::<...>` arguments", name));
                return None;
            }
            let expected = ctx.db.kinds.by_name.get(&name).cloned().unwrap_or_default();
            let lconsts = ctx.local_consts_snapshot();
            let margs = ctx.db.resolve_mono_args(&name, &expected, gargs, &ctx.genv, &lconsts, nsp)?;
            return build_struct_expr(ctx, six, &margs, nspan, args);
        }
        if let Some((fun_id, sig, call_args)) =
            resolve_free_or_assoc_call(ctx, base, args, want, false)?
        {
            let Some(ret_ty) = single_output_ty(&sig) else {
                ctx.db.err_span(sp, format!("`{}` does not return a single value", sig.name));
                return None;
            };
            let pure_args: Vec<HirExpr> = call_args
                .into_iter()
                .map(|a| match a {
                    HirCallArg::In(e) => e,
                    HirCallArg::InOut { read, .. } => read,
                })
                .collect();
            return Some(HirExpr::new(ret_ty, sp, HirExprKind::Call { fun: fun_id, args: pure_args }));
        }
        ctx.db.err_span(nsp, format!("`{}` is not a generic function or struct", name));
        return None;
    }

    // 4. Bare `Ref(name)(args)`: unique enum variant ctor, struct ctor, or free `fun`.
    if let PrecResExpr::Ref(nspan) = base {
        let name = anumspan_to_str(nspan).to_string();
        let nsp = ctx.db.span_of(nspan);

        match ctx.db.lookup_unique_variant(&name, nsp) {
            VariantLookup::Unique { enum_ix, args: eargs, .. } => {
                let def = ctx.db.query_enum_def(enum_ix, &eargs, nsp)?;
                return build_payload_enum_expr(ctx, &def, nspan, args);
            }
            VariantLookup::Ambiguous(owners) => {
                let list = owners.join("`, `");
                ctx.db.push_diag(
                    Diag::error(nsp, format!("`{}` is a variant of more than one enum (`{}`)", name, list))
                        .with_note(format!(
                            "qualify it as `{}::{}(..)`, or write `.{}(..)` where the enum type is known",
                            owners[0], name, name
                        )),
                );
                return None;
            }
            VariantLookup::NotFound => {}
        }

        if let Some(&six) = ctx.db.struct_by_name.get(&name) {
            if !ctx.db.prog.structs[six].generic_params.is_empty() {
                ctx.db.push_diag(
                    Diag::error(nsp, format!("`{}` is a generic struct and needs explicit arguments here", name))
                        .with_note(format!("write `{}::<...>(..)`", name)),
                );
                return None;
            }
            return build_struct_expr(ctx, six, &[], nspan, args);
        }

        // Type alias pointing to a concrete struct (`type MyPair = Pair<u8, u16>; MyPair(a, b)`).
        if let Some(&aix) = ctx.db.alias_by_name.get(&name)
            && ctx.db.prog.type_aliases[aix].generic_params.is_empty()
            && let Some(MonoType::Struct(six, sargs)) = ctx.db.query_type_alias(aix, &[], nsp)
        {
            return build_struct_expr(ctx, six, &sargs, nspan, args);
        }

        if let Some((fun_id, sig, call_args)) =
            resolve_free_or_assoc_call(ctx, base, args, want, false)?
        {
            let Some(ret_ty) = single_output_ty(&sig) else {
                ctx.db.push_diag(
                    Diag::error(
                        sp,
                        format!("`{}` has multiple outputs and cannot be used as an expression", sig.name),
                    )
                    .with_note("a function used in an expression needs a `->` return type or one `out` parameter; bind several with `let (a, b) = f(..)`"),
                );
                return None;
            };
            let pure_args: Vec<HirExpr> = call_args
                .into_iter()
                .map(|a| match a {
                    HirCallArg::In(e) => e,
                    HirCallArg::InOut { read, .. } => read,
                })
                .collect();
            return Some(HirExpr::new(ret_ty, sp, HirExprKind::Call { fun: fun_id, args: pure_args }));
        }

        ctx.db.err_span(nsp, format!("`{}` is not a function", name));
        return None;
    }

    ctx.db.err_span(sp, "this is not something that can be called");
    None
}

// ---- Generic Function & Method Resolution / Inference --------------------

pub(crate) fn looks_like_inout_free_call(ctx: &TypeckCtx, base: &PrecResExpr) -> bool {
    let fname = match base {
        PrecResExpr::Ref(n) => Some(anumspan_to_str(n)),
        PrecResExpr::Turbofish { base: inner, .. } => match &**inner {
            PrecResExpr::Ref(n) => Some(anumspan_to_str(n)),
            _ => None,
        },
        _ => None,
    };
    if let Some(n) = fname
        && let Some(&fix) = ctx.db.func_by_name.get(n)
    {
        return ctx.db.prog.funcs[fix]
            .args
            .entries
            .iter()
            .any(|e| matches!(e.qualifier, ArgTypeQualifier::Inout));
    }
    false
}

pub(crate) fn resolve_value_method_call(
    ctx: &mut TypeckCtx,
    recv_expr: &PrecResExpr,
    mspan: &AlphanumSpan,
    m_gargs: &[PrecGenericArg],
    args: &[PrecResExpr],
    want: Option<&Ty>,
    allow_inout: bool,
) -> Option<(FunId, Rc<HirFuncSig>, Vec<HirCallArg>)> {
    let mname = anumspan_to_str(mspan);
    let msp = ctx.db.span_of(mspan);
    let recv_hir = check_expr(ctx, recv_expr)?;
    let Some(recv_mt) = ctx.db.ty_to_mono_type(&recv_hir.ty) else {
        ctx.db.err_span(msp, format!("cannot call method `{}` on `{}`", mname, recv_hir.ty.display()));
        return None;
    };
    let target: ImplTargetKey = match recv_mt {
        MonoType::Struct(ix, targs) => (TargetKind::Struct, ix, targs),
        MonoType::Enum(ix, targs) => (TargetKind::Enum, ix, targs),
        _ => {
            ctx.db.err_span(msp, format!("cannot call method `{}` on `{}`", mname, recv_hir.ty.display()));
            return None;
        }
    };
    let Some((impl_ix, item_ix)) = ctx.db.find_impl_method(&target, mname, msp) else {
        ctx.db.err_span(msp, format!("`{}` has no method `{}`", recv_hir.ty.display(), mname));
        return None;
    };
    let receiver_kind = match &ctx.db.prog.impls[impl_ix].items[item_ix] {
        ImplItem::Fun { receiver, .. } => receiver.clone(),
        _ => None,
    };
    let Some(recv_kind) = receiver_kind else {
        ctx.db.push_diag(
            Diag::error(msp, format!("`{}` is an associated function with no `self` receiver", mname))
                .with_note(format!("call it with `Type::{}(..)` instead of dot syntax", mname)),
        );
        return None;
    };
    let is_inout_self = matches!(recv_kind, SelfReceiver::Inout(_));
    if is_inout_self && !allow_inout {
        ctx.db.push_diag(
            Diag::error(
                msp,
                format!("`{}` takes `inout self` and must be called as a statement, not inside an expression", mname),
            )
            .with_note("bind its result first (`let r = ...`) so mutation order is explicit"),
        );
        return None;
    }

    let method_args =
        resolve_or_infer_method_generics(ctx, impl_ix, item_ix, m_gargs, args, want, msp)?;
    let key = FunKey::ImplMethod { target, impl_ix, item_ix, method_args };
    let sig = ctx.db.query_fun_sig(key, msp)?;
    if !allow_inout && sig.inouts().next().is_some() {
        ctx.db.push_diag(
            Diag::error(
                msp,
                format!("`{}` takes `inout` parameters and must be called as a statement, not inside an expression", sig.name),
            )
            .with_note("bind its result first so mutation order is explicit"),
        );
        return None;
    }

    let mut all_args = Vec::with_capacity(args.len() + 1);
    if is_inout_self {
        let lv = check_lvalue(ctx, recv_expr, false)?;
        all_args.push(HirCallArg::InOut { read: recv_hir, target: lv });
    } else {
        all_args.push(HirCallArg::In(recv_hir));
    }
    let rest = check_call_args(ctx, &sig.params[1..], args, &sig.name, msp)?;
    all_args.extend(rest);
    Some((sig.id, sig, all_args))
}

pub(crate) fn resolve_free_or_assoc_call(
    ctx: &mut TypeckCtx,
    base: &PrecResExpr,
    args: &[PrecResExpr],
    want: Option<&Ty>,
    allow_inout: bool,
) -> Option<Option<ResolvedCall>> {
    // Associated path call (`Type::fn(...)`, `Type::<...>::fn(...)`, `Type::fn::<...>(...)`).
    let path_call = match base {
        PrecResExpr::Path { base: ty_base, member } => Some((ty_base.as_ref(), member, &[][..])),
        PrecResExpr::Turbofish { base: inner, args: m_gargs } => match &**inner {
            PrecResExpr::Path { base: ty_base, member } => {
                Some((ty_base.as_ref(), member, m_gargs.as_slice()))
            }
            _ => None,
        },
        _ => None,
    };
    if let Some((ty_base, member, m_gargs)) = path_call {
        let msp = ctx.db.span_of(member);
        let mt = resolve_expr_as_mono_type(ctx, ty_base, msp)?;
        return resolve_assoc_call_on_mono(ctx, mt, member, m_gargs, args, want, allow_inout);
    }

    // Free function call (`f(...)` or `f::<...>(...)`).
    let (nspan, explicit_gargs) = match base {
        PrecResExpr::Ref(n) => (n, None),
        PrecResExpr::Turbofish { base: inner, args: ga } => match &**inner {
            PrecResExpr::Ref(n) => (n, Some(ga.as_slice())),
            _ => return Some(None),
        },
        _ => return Some(None),
    };
    let name = anumspan_to_str(nspan).to_string();
    let nsp = ctx.db.span_of(nspan);
    let Some(&fix) = ctx.db.func_by_name.get(&name) else {
        return Some(None);
    };
    let is_generic = !ctx.db.prog.funcs[fix].generic_params.is_empty();
    let margs = if let Some(ga) = explicit_gargs {
        if !is_generic {
            ctx.db.err_span(nsp, format!("`{}` is not generic and takes no `::<...>` arguments", name));
            return None;
        }
        let expected = ctx.db.kinds.by_name.get(&name).cloned().unwrap_or_default();
        let lconsts = ctx.local_consts_snapshot();
        ctx.db.resolve_mono_args(&name, &expected, ga, &ctx.genv, &lconsts, nsp)?
    } else if is_generic {
        infer_generic_fun_args(ctx, fix, args, want, nsp)?
    } else {
        Vec::new()
    };

    let key = FunKey::Free(fix, margs);
    let sig = ctx.db.query_fun_sig(key, nsp)?;
    if !allow_inout && sig.inouts().next().is_some() {
        ctx.db.push_diag(
            Diag::error(
                nsp,
                format!("`{}` takes `inout` parameters and must be called as a statement, not inside an expression", sig.name),
            )
            .with_note(format!("bind its result first with `let r = {}(..)` so the `inout` mutation order is unambiguous", name)),
        );
        return None;
    }
    let hir_args = check_call_args(ctx, &sig.params, args, &sig.name, nsp)?;
    Some(Some((sig.id, sig, hir_args)))
}

fn resolve_assoc_call_on_mono(
    ctx: &mut TypeckCtx,
    mt: MonoType,
    member: &AlphanumSpan,
    m_gargs: &[PrecGenericArg],
    args: &[PrecResExpr],
    want: Option<&Ty>,
    allow_inout: bool,
) -> Option<Option<ResolvedCall>> {
    let mname = anumspan_to_str(member);
    let msp = ctx.db.span_of(member);
    let target: ImplTargetKey = match mt {
        MonoType::Struct(ix, targs) => (TargetKind::Struct, ix, targs),
        MonoType::Enum(ix, targs) => (TargetKind::Enum, ix, targs),
        MonoType::State(ix, targs) => (TargetKind::State, ix, targs),
        _ => {
            ctx.db.err_span(msp, format!("cannot call associated function `::{}` on this type", mname));
            return None;
        }
    };
    let Some((impl_ix, item_ix)) = ctx.db.find_impl_method(&target, mname, msp) else {
        ctx.db.err_span(msp, format!("no associated function `{}` found on this type", mname));
        return None;
    };
    let has_recv = match &ctx.db.prog.impls[impl_ix].items[item_ix] {
        ImplItem::Fun { receiver, .. } => receiver.is_some(),
        ImplItem::Proc { .. } => {
            ctx.db.err_span(msp, format!("`proc` method `{}` must be called on a `state` variable", mname));
            return None;
        }
        ImplItem::Const(_) => return Some(None),
    };
    // UFCS (`Type::method(recv, args...)`) skips `args[0]` for method-local generic inference.
    let infer_args = if has_recv && !args.is_empty() { &args[1..] } else { args };
    let method_args =
        resolve_or_infer_method_generics(ctx, impl_ix, item_ix, m_gargs, infer_args, want, msp)?;
    let key = FunKey::ImplMethod { target, impl_ix, item_ix, method_args };
    let sig = ctx.db.query_fun_sig(key, msp)?;
    if !allow_inout && sig.inouts().next().is_some() {
        ctx.db.push_diag(
            Diag::error(
                msp,
                format!("`{}` takes `inout` parameters and must be called as a statement, not inside an expression", sig.name),
            )
            .with_note("bind its result first so mutation order is explicit"),
        );
        return None;
    }
    let hir_args = check_call_args(ctx, &sig.params, args, &sig.name, msp)?;
    Some(Some((sig.id, sig, hir_args)))
}

pub(crate) fn resolve_or_infer_method_generics(
    ctx: &mut TypeckCtx,
    impl_ix: usize,
    item_ix: usize,
    m_gargs: &[PrecGenericArg],
    args: &[PrecResExpr],
    want: Option<&Ty>,
    at: Span,
) -> Option<Vec<MonoArg>> {
    let fdecl = match &ctx.db.prog.impls[impl_ix].items[item_ix] {
        ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => decl.clone(),
        ImplItem::Const(_) => return Some(Vec::new()),
    };
    let mname = anumspan_to_str(&fdecl.name).to_string();
    let expected = ctx.db.impl_method_param_kinds(impl_ix, item_ix);
    if fdecl.generic_params.is_empty() {
        if !m_gargs.is_empty() {
            ctx.db.err_span(at, format!("method `{}` is not generic and takes no `::<...>` arguments", mname));
            return None;
        }
        return Some(Vec::new());
    }
    if !m_gargs.is_empty() {
        let lconsts = ctx.local_consts_snapshot();
        return ctx.db.resolve_mono_args(&mname, &expected, m_gargs, &ctx.genv, &lconsts, at);
    }
    infer_generic_params_from_sig(ctx, &mname, &expected, &fdecl, args, want, at)
}

fn infer_generic_fun_args(
    ctx: &mut TypeckCtx,
    fix: usize,
    args: &[PrecResExpr],
    want: Option<&Ty>,
    at: Span,
) -> Option<Vec<MonoArg>> {
    let fdecl = ctx.db.prog.funcs[fix].clone();
    let fname = anumspan_to_str(&fdecl.name).to_string();
    let expected = ctx.db.kinds.by_name.get(&fname).cloned().unwrap_or_default();
    infer_generic_params_from_sig(ctx, &fname, &expected, &fdecl, args, want, at)
}

fn infer_generic_params_from_sig(
    ctx: &mut TypeckCtx,
    owner: &str,
    expected: &[(String, ParamKind)],
    fdecl: &crate::parse::FunctionDecl,
    args: &[PrecResExpr],
    want: Option<&Ty>,
    at: Span,
) -> Option<Vec<MonoArg>> {
    let mut bindings: HashMap<String, MonoArg> = HashMap::new();
    let formal_inputs: Vec<&crate::parse::PrecArgTupleEntry> = fdecl
        .args
        .entries
        .iter()
        .filter(|e| matches!(e.qualifier, ArgTypeQualifier::In | ArgTypeQualifier::Inout))
        .collect();

    // Unify against each non-unsized-literal argument's real type!
    for (formal, actual_expr) in formal_inputs.iter().zip(args.iter()) {
        if is_unsized_or_context_dependent(actual_expr) {
            continue;
        }
        // Check argument type quietly when possible; real errors will be checked
        // again when binding arguments against the concrete signature.
        if let Some(arg_hir) = check_expr(ctx, actual_expr)
            && !matches!(arg_hir.kind, HirExprKind::Const(ConstVal::UnsizedInt { .. }))
            && let Some(actual_mt) = ctx.db.ty_to_mono_type(&arg_hir.ty)
        {
            unify_pattern(ctx, &formal.type_expr, &actual_mt, &mut bindings);
        }
    }

    // Unify return type against expected type `want` (if provided).
    if let (Some(rt_pat), Some(want_ty)) = (&fdecl.return_type, want)
        && let Some(want_mt) = ctx.db.ty_to_mono_type(want_ty)
    {
        unify_pattern(ctx, rt_pat, &want_mt, &mut bindings);
    }

    let mut out = Vec::with_capacity(expected.len());
    for (pname, _) in expected {
        match bindings.get(pname) {
            Some(arg) => out.push(arg.clone()),
            None => {
                ctx.db.push_diag(
                    Diag::error(
                        at,
                        format!("cannot infer generic parameter `{}` for `{}`", pname, owner),
                    )
                    .with_note(format!("specify it explicitly with `{}::<...>(..)`", owner)),
                );
                return None;
            }
        }
    }
    Some(out)
}

fn is_unsized_or_context_dependent(e: &PrecResExpr) -> bool {
    match e {
        PrecResExpr::Literal(Literal::IntLiteral { width: None, .. }) => true,
        PrecResExpr::DotVariant(_) => true,
        PrecResExpr::Call { base, .. } => matches!(
            &**base,
            PrecResExpr::DotVariant(_)
                | PrecResExpr::Builtin(BuiltinOp::Zeroed | BuiltinOp::Cast)
        ),
        _ => false,
    }
}

fn unify_pattern(
    ctx: &TypeckCtx,
    pat: &PrecTypeExpr,
    actual: &MonoType,
    bindings: &mut HashMap<String, MonoArg>,
) {
    match pat {
        PrecTypeExpr::Ident(sp) => {
            let n = anumspan_to_str(sp);
            if is_generic_param_name(n) {
                bindings
                    .entry(n.to_string())
                    .or_insert_with(|| MonoArg::Type(actual.clone()));
            }
        }
        PrecTypeExpr::IntWidth { signed, width } => {
            if let PrecResExpr::Ref(sp) = &**width {
                let n = anumspan_to_str(sp);
                if is_generic_param_name(n) {
                    let w = match (signed, actual) {
                        (false, MonoType::UInt(w)) | (true, MonoType::SInt(w)) => Some(*w),
                        _ => None,
                    };
                    if let Some(w) = w {
                        bindings
                            .entry(n.to_string())
                            .or_insert(MonoArg::Const(w as u128));
                    }
                }
            }
        }
        PrecTypeExpr::Array(elem_pat, len_pat) => {
            if let MonoType::Array(actual_elem, actual_len) = actual {
                unify_pattern(ctx, elem_pat, actual_elem, bindings);
                if let PrecResExpr::Ref(sp) = len_pat {
                    let n = anumspan_to_str(sp);
                    if is_generic_param_name(n) {
                        bindings
                            .entry(n.to_string())
                            .or_insert(MonoArg::Const(*actual_len as u128));
                    }
                }
            }
        }
        PrecTypeExpr::Generic { name, args: pat_args } => {
            let gname = anumspan_to_str(name);
            let actual_args = match actual {
                MonoType::Struct(ix, a)
                    if ctx.db.struct_by_name.get(gname) == Some(ix) =>
                {
                    Some(a)
                }
                MonoType::Enum(ix, a) if ctx.db.enum_by_name.get(gname) == Some(ix) => Some(a),
                MonoType::State(ix, a) if ctx.db.state_by_name.get(gname) == Some(ix) => Some(a),
                _ => None,
            };
            if let Some(actual_args) = actual_args {
                for (parg, aarg) in pat_args.iter().zip(actual_args.iter()) {
                    match (parg, aarg) {
                        (PrecGenericArg::Ident(sp), _)
                            if is_generic_param_name(anumspan_to_str(sp)) =>
                        {
                            bindings
                                .entry(anumspan_to_str(sp).to_string())
                                .or_insert_with(|| aarg.clone());
                        }
                        (PrecGenericArg::Type(tp), MonoArg::Type(at)) => {
                            unify_pattern(ctx, tp, at, bindings);
                        }
                        _ => {}
                    }
                }
            }
        }
        PrecTypeExpr::MemArray { .. } => {}
    }
}

pub(crate) fn check_call_args(
    ctx: &mut TypeckCtx,
    params: &[(String, ParamDir, Ty)],
    args: &[PrecResExpr],
    callee_name: &str,
    at: Span,
) -> Option<Vec<HirCallArg>> {
    let inputs: Vec<&(String, ParamDir, Ty)> = params
        .iter()
        .filter(|(_, d, _)| d.takes_an_argument())
        .collect();
    if args.len() != inputs.len() {
        ctx.db.err_span(
            at,
            format!(
                "`{}` takes {} argument(s), found {}",
                callee_name,
                inputs.len(),
                args.len()
            ),
        );
        return None;
    }
    let mut out = Vec::with_capacity(args.len());
    for (arg_expr, (pname, dir, pty)) in args.iter().zip(inputs.iter()) {
        match dir {
            ParamDir::In => {
                let v = check_expr_expecting(ctx, arg_expr, Some(pty))?;
                let v = if &v.ty == pty {
                    v
                } else if let Some(coerced) = coerce_unsized_expr(&v, pty) {
                    coerced
                } else {
                    ctx.db.push_diag(
                        Diag::error(
                            at,
                            format!(
                                "argument `{}` of `{}` is `{}` but `{}` was given",
                                pname,
                                callee_name,
                                pty.display(),
                                v.ty.display()
                            ),
                        )
                        .with_note(crate::ir::cast_hint_pub(&v.ty, pty)),
                    );
                    return None;
                };
                out.push(HirCallArg::In(v));
            }
            ParamDir::InOut => {
                if !looks_like_lvalue(arg_expr) {
                    ctx.db.err_span(
                        at,
                        format!(
                            "parameter `{}` of `{}` is `inout`, so it has to be a variable",
                            pname, callee_name
                        ),
                    );
                    return None;
                }
                let lv = check_lvalue(ctx, arg_expr, false)?;
                if lv.ty != *pty {
                    ctx.db.push_diag(
                        Diag::error(
                            at,
                            format!(
                                "argument `{}` of `{}` is `{}` but `{}` was given",
                                pname,
                                callee_name,
                                pty.display(),
                                lv.ty.display()
                            ),
                        )
                        .with_note(crate::ir::cast_hint_pub(&lv.ty, pty)),
                    );
                    return None;
                }
                let read = check_expr_expecting(ctx, arg_expr, Some(pty))?;
                out.push(HirCallArg::InOut { read, target: lv });
            }
            ParamDir::Out => unreachable!(),
        }
    }
    Some(out)
}

fn check_pure_call_args(
    ctx: &mut TypeckCtx,
    params: &[(String, ParamDir, Ty)],
    args: &[PrecResExpr],
    callee_name: &str,
    at: Span,
) -> Option<Vec<HirExpr>> {
    let call_args = check_call_args(ctx, params, args, callee_name, at)?;
    let mut out = Vec::with_capacity(call_args.len());
    for a in call_args {
        match a {
            HirCallArg::In(e) => out.push(e),
            HirCallArg::InOut { .. } => {
                ctx.db.err_span(
                    at,
                    format!("`{}` takes `inout` parameters and cannot be called inside an expression", callee_name),
                );
                return None;
            }
        }
    }
    Some(out)
}

// ---- Struct & Enum Constructors ------------------------------------------

fn build_bare_enum_expr(
    ctx: &mut TypeckCtx,
    def: &HirEnumDef,
    vspan: &AlphanumSpan,
) -> Option<HirExpr> {
    let vname = anumspan_to_str(vspan);
    let vsp = ctx.db.span_of(vspan);
    let Some(disc) = def.discriminant_of(vname) else {
        let known: Vec<&str> = def.variants.iter().map(|(n, _)| n.as_str()).collect();
        ctx.db.push_diag(
            Diag::error(vsp, format!("`{}` is not a variant of `{}`", vname, def.name))
                .with_note(format!("expected one of: {}", known.join(", "))),
        );
        return None;
    };
    if let Some(pty) = def.payload_of(vname) {
        ctx.db.push_diag(
            Diag::error(vsp, format!("`{}` carries a `{}`, so it needs one", vname, pty.display()))
                .with_note(format!(
                    "write `{}(<{}>)`; a bare `{}` would leave the payload undefined and `{}` gives no way to say it is",
                    vname,
                    pty.display(),
                    vname,
                    def.name
                )),
        );
        return None;
    }
    let ty = def.ty();
    let bits = def.bare_bits(disc);
    Some(HirExpr::konst(ty.clone(), ConstVal::typed(ty, bits), vsp))
}

fn build_payload_enum_expr(
    ctx: &mut TypeckCtx,
    def: &HirEnumDef,
    vspan: &AlphanumSpan,
    args: &[PrecResExpr],
) -> Option<HirExpr> {
    let vname = anumspan_to_str(vspan);
    let vsp = ctx.db.span_of(vspan);
    let Some(disc) = def.discriminant_of(vname) else {
        let known: Vec<&str> = def.variants.iter().map(|(n, _)| n.as_str()).collect();
        ctx.db.push_diag(
            Diag::error(vsp, format!("`{}` is not a variant of `{}`", vname, def.name))
                .with_note(format!("expected one of: {}", known.join(", "))),
        );
        return None;
    };
    let Some(want) = def.payload_of(vname).cloned() else {
        ctx.db.push_diag(
            Diag::error(vsp, format!("`{}` carries no payload, so it takes no arguments", vname))
                .with_note(format!("write `{}` on its own", vname)),
        );
        return None;
    };
    if args.len() != 1 {
        ctx.db.push_diag(
            Diag::error(
                vsp,
                format!("`{}` carries one `{}`, but {} arguments were given", vname, want.display(), args.len()),
            )
            .with_note("a variant carries at most one value; group several in a struct"),
        );
        return None;
    }
    let val = check_expr_expecting(ctx, &args[0], Some(&want))?;
    let val = if val.ty == want {
        val
    } else if let Some(coerced) = coerce_unsized_expr(&val, &want) {
        coerced
    } else {
        ctx.db.push_diag(
            Diag::error(
                vsp,
                format!(
                    "`{}` carries a `{}` but a `{}` was given",
                    vname,
                    want.display(),
                    val.ty.display()
                ),
            )
            .with_note(crate::ir::cast_hint_pub(&val.ty, &want)),
        );
        return None;
    };

    let tag_ty = Ty::UInt(def.tag_width);
    let tag = HirExpr::konst(
        tag_ty.clone(),
        ConstVal::typed(tag_ty, BitVal::from_u128(disc, def.tag_width)),
        vsp,
    );
    let bits_w = want.bit_width();
    let payload_bits = HirExpr::new(Ty::UInt(bits_w), vsp, HirExprKind::Cast { arg: Box::new(val) });
    let mut parts = vec![tag, payload_bits];
    if bits_w < def.payload_width {
        let pad_w = def.payload_width - bits_w;
        let pad_ty = Ty::UInt(pad_w);
        parts.push(HirExpr::konst(
            pad_ty.clone(),
            ConstVal::typed(pad_ty, BitVal::zero(pad_w)),
            vsp,
        ));
    }
    let packed = HirExpr::new(
        Ty::UInt(def.width),
        vsp,
        HirExprKind::Concat(parts),
    );
    Some(HirExpr::new(def.ty(), vsp, HirExprKind::Cast { arg: Box::new(packed) }))
}

fn build_struct_expr(
    ctx: &mut TypeckCtx,
    six: usize,
    sargs: &[MonoArg],
    nspan: &AlphanumSpan,
    args: &[PrecResExpr],
) -> Option<HirExpr> {
    let nsp = ctx.db.span_of(nspan);
    let def = ctx.db.query_struct_def(six, sargs, nsp)?;
    if args.len() != def.fields.len() {
        ctx.db.err_span(
            nsp,
            format!(
                "`{}` has {} field(s), found {}",
                def.name,
                def.fields.len(),
                args.len()
            ),
        );
        return None;
    }
    let mut parts = Vec::with_capacity(args.len());
    for (arg_e, (fname, fty)) in args.iter().zip(def.fields.iter()) {
        let v = check_expr_expecting(ctx, arg_e, Some(fty))?;
        let v = expect_ty(
            ctx,
            v,
            fty,
            nsp,
            &format!("field `{}` of `{}`", fname, def.name),
        )?;
        parts.push(v);
    }
    Some(HirExpr::new(def.ty(), nsp, HirExprKind::Concat(parts)))
}

// ---- Builtins, Comparisons & Operators -----------------------------------

pub(crate) fn check_builtin_expr(
    ctx: &mut TypeckCtx,
    op: BuiltinOp,
    args: &[PrecResExpr],
    want: Option<&Ty>,
) -> Option<HirExpr> {
    use BuiltinOp::*;
    let sp = ctx.here();

    match op {
        BlockingRecieve => {
            let at = args.iter().find_map(expr_anchor).map(|a| ctx.db.span_of(&a)).unwrap_or(sp);
            ctx.db.push_diag(
                Diag::error(at, "a blocking `@rcv` has to be a statement of its own, not part of a larger expression")
                    .with_note("bind it first -- `let v = @rcv(p)` on its own line -- then use the name here; a blocking transfer costs a cycle, and only a statement can be given one"),
            );
            return None;
        }
        BlockingSend => {
            let at = args.iter().find_map(expr_anchor).map(|a| ctx.db.span_of(&a)).unwrap_or(sp);
            ctx.db.push_diag(
                Diag::error(at, "a blocking `@send` has to be a statement of its own, not part of a larger expression")
                    .with_note("give it a line of its own; a `@send` is a statement rather than a value, and a blocking transfer costs a cycle that only a statement can be given"),
            );
            return None;
        }
        Drop => {
            if ctx.is_const_mode() || matches!(ctx.mode, BodyMode::Fun { .. }) {
                ctx.db.err_span(sp, "`@drop` is not allowed here");
                return None;
            }
            if args.len() != 1 {
                ctx.db.err_span(sp, "`@drop` takes one pipe");
                return None;
            }
            let PrecResExpr::Ref(n) = &args[0] else {
                ctx.db.err_span(sp, "`@drop` needs a pipe name");
                return None;
            };
            let pname = anumspan_to_str(n);
            let Some(pid) = ctx.pipe_index(pname) else {
                ctx.db.err_span(sp, format!("`{}` is not a pipe of this {}", pname, ctx.decl_kind_label()));
                return None;
            };
            if !ctx.pipes[pid.0 as usize].is_input {
                ctx.db.err_span(sp, format!("`{}` is an `out` pipe; there is nothing on it to drop", pname));
                return None;
            }
            return Some(HirExpr::new(Ty::BOOL, sp, HirExprKind::DropPipe { pipe: pid }));
        }
        TrySend => {
            if ctx.is_const_mode() || matches!(ctx.mode, BodyMode::Fun { .. }) {
                ctx.db.err_span(sp, "`@try_send` is not allowed here");
                return None;
            }
            if args.len() != 2 {
                ctx.db.err_span(sp, "`@try_send` takes a pipe and a value");
                return None;
            }
            let PrecResExpr::Ref(n) = &args[0] else {
                ctx.db.err_span(sp, "`@try_send` needs a pipe name");
                return None;
            };
            let pname = anumspan_to_str(n);
            let Some(pid) = ctx.pipe_index(pname) else {
                ctx.db.err_span(sp, format!("`{}` is not a pipe of this {}", pname, ctx.decl_kind_label()));
                return None;
            };
            if ctx.pipes[pid.0 as usize].is_input {
                ctx.db.err_span(sp, format!("`{}` is an `in` pipe; it cannot be sent to", pname));
                return None;
            }
            let pty = ctx.pipes[pid.0 as usize].ty.clone();
            let val = check_expr_expecting(ctx, &args[1], Some(&pty))?;
            let val = expect_pipe_send_ty(ctx, val, &pty, sp, pname)?;
            return Some(HirExpr::new(
                Ty::BOOL,
                sp,
                HirExprKind::TrySend { pipe: pid, value: Box::new(val) },
            ));
        }
        Select => {
            if args.len() != 3 {
                ctx.db.err_span(sp, "`if ... then ... else` takes three operands");
                return None;
            }
            return check_select_expr(ctx, &args[0], &args[1], &args[2], want, sp);
        }
        Zeroed => {
            ctx.db.push_diag(
                Diag::error(sp, "`@zeroed()` needs a type from its context")
                    .with_note("annotate the binding (`let x: T = @zeroed()`) or compare/assign it against a typed value"),
            );
            return None;
        }
        FirstOne | LastOne => {
            let name = if op == LastOne { "@last_one" } else { "@first_one" };
            ctx.db.push_diag(
                Diag::error(sp, format!("`{}` produces two values `(index, found)` and must be bound with a tuple", name))
                    .with_note(format!("write `let (idx, found) = {}(mask)`", name)),
            );
            return None;
        }
        OneHotMux => {
            if args.len() != 2 {
                ctx.db.err_span(sp, "`@onehot_mux` takes two arguments: `(mask, array)`");
                return None;
            }
            let mask = check_expr(ctx, &args[0])?;
            let arr = check_expr(ctx, &args[1])?;
            let mask_w = match &mask.ty {
                Ty::UInt(w) => *w,
                Ty::Array(e, n) if **e == Ty::UInt(1) => *n,
                other => {
                    ctx.db.err_span(
                        sp,
                        format!("`@onehot_mux` expects a bitmask `u<W>` or `[u1; W]`, found `{}`", other.display()),
                    );
                    return None;
                }
            };
            let (elem_ty, arr_len) = match &arr.ty {
                Ty::Array(e, n) => ((**e).clone(), *n),
                Ty::Mem { .. } => {
                    ctx.db.err_span(sp, "`@onehot_mux` requires a packed array `[T; N]`, not a memory");
                    return None;
                }
                other => {
                    ctx.db.err_span(
                        sp,
                        format!("`@onehot_mux` expects a packed array `[T; N]` as its second argument, found `{}`", other.display()),
                    );
                    return None;
                }
            };
            if mask_w != arr_len {
                ctx.db.err_span(
                    sp,
                    format!("`@onehot_mux` mask width ({}) does not match array length ({})", mask_w, arr_len),
                );
                return None;
            }
            return Some(HirExpr::new(
                elem_ty,
                sp,
                HirExprKind::OneHotMux { mask: Box::new(mask), array: Box::new(arr) },
            ));
        }
        Popcount => {
            if args.len() != 1 {
                ctx.db.err_span(sp, "`@popcount` takes one argument: `(mask)`");
                return None;
            }
            let mask = check_expr(ctx, &args[0])?;
            let width = match &mask.ty {
                Ty::UInt(w) => *w,
                Ty::Array(e, n) if **e == Ty::UInt(1) => *n,
                other => {
                    ctx.db.err_span(
                        sp,
                        format!("`@popcount` expects a bitmask `u<W>` or `[u1; W]`, found `{}`", other.display()),
                    );
                    return None;
                }
            };
            let out_w = bits_for(width as u128);
            return Some(HirExpr::new(
                Ty::UInt(out_w),
                sp,
                HirExprKind::Popcount { mask: Box::new(mask) },
            ));
        }
        Zext | Sext | Trunc => {
            let (arg, want_w) = check_cast_args(ctx, args, sp)?;
            let have_w = arg.ty.bit_width();
            return match op {
                Zext => {
                    if want_w < have_w {
                        ctx.db.err_span(sp, "`@zext` cannot narrow; use `@trunc`");
                        return None;
                    }
                    Some(HirExpr::new(Ty::UInt(want_w), sp, HirExprKind::ZExt { arg: Box::new(arg), to: want_w }))
                }
                Sext => {
                    if want_w < have_w {
                        ctx.db.err_span(sp, "`@sext` cannot narrow; use `@trunc`");
                        return None;
                    }
                    Some(HirExpr::new(Ty::SInt(want_w), sp, HirExprKind::SExt { arg: Box::new(arg), to: want_w }))
                }
                Trunc => {
                    if want_w > have_w {
                        ctx.db.err_span(sp, "`@trunc` cannot widen; use `@zext` or `@sext`");
                        return None;
                    }
                    let out_ty = arg.ty.with_width(want_w);
                    Some(HirExpr::new(out_ty, sp, HirExprKind::Trunc { arg: Box::new(arg), to: want_w }))
                }
                _ => unreachable!(),
            };
        }
        Signed | Unsigned => {
            if args.len() != 1 {
                ctx.db.err_span(sp, "this cast takes exactly one argument");
                return None;
            }
            let arg = check_expr(ctx, &args[0])?;
            let w = arg.ty.bit_width();
            let ty = if op == Signed { Ty::SInt(w) } else { Ty::UInt(w) };
            return Some(HirExpr::new(ty, sp, HirExprKind::Cast { arg: Box::new(arg) }));
        }
        Slice => {
            if args.len() != 3 {
                ctx.db.err_span(sp, "`@slice` takes three arguments: a value, a base and a constant width");
                return None;
            }
            let arg = check_expr(ctx, &args[0])?;
            let total = arg.ty.bit_width();
            let lconsts = ctx.local_consts_snapshot();
            let width = ctx.db.eval_const_u128_labeled(
                &args[2],
                &ctx.genv,
                &lconsts,
                sp,
                "slice width",
            )?;
            if width == 0 || width > total as u128 {
                ctx.db.err_span(
                    sp,
                    format!("a `@slice` of {} bits does not fit in `{}`", width, arg.ty.display()),
                );
                return None;
            }
            let width = width as u32;
            if let Some(k) = try_eval_pure_index(ctx, &args[1])? {
                if k + width as u128 > total as u128 {
                    ctx.db.err_span(
                        sp,
                        format!("`@slice({}, {})` runs past the end of `{}`", k, width, arg.ty.display()),
                    );
                    return None;
                }
                let lo = k as u32;
                return Some(HirExpr::new(
                    Ty::UInt(width),
                    sp,
                    HirExprKind::Slice { arg: Box::new(arg), hi: lo + width - 1, lo },
                ));
            }
            let base = check_expr(ctx, &args[1])?;
            if base.ty.is_signed() {
                ctx.db.push_diag(
                    Diag::error(sp, format!("a `@slice` base must be unsigned, found `{}`", base.ty.display()))
                        .with_note("convert with `@unsigned(x)`"),
                );
                return None;
            }
            return Some(HirExpr::new(
                Ty::UInt(width),
                sp,
                HirExprKind::DynSlice { arg: Box::new(arg), base: Box::new(base), width },
            ));
        }
        Rep => {
            let (arg, times) = check_cast_args(ctx, args, sp)?;
            if times == 0 {
                ctx.db.err_span(sp, "`@rep` count must be at least 1");
                return None;
            }
            let Some(w) = arg.ty.bit_width().checked_mul(times) else {
                ctx.db.err_span(sp, "width out of range");
                return None;
            };
            return Some(HirExpr::new(
                Ty::UInt(w),
                sp,
                HirExprKind::Repeat { arg: Box::new(arg), times },
            ));
        }
        Clog2 | Bits | IsPow2 => {
            if args.len() != 1 {
                ctx.db.err_span(sp, "this compile-time builtin takes exactly one argument");
                return None;
            }
            let lconsts = ctx.local_consts_snapshot();
            let val = ctx.db.eval_const_u128(&args[0], &ctx.genv, &lconsts, sp)?;
            return match op {
                Clog2 => {
                    if val == 0 {
                        ctx.db.err_span(sp, "`@clog2(0)` is undefined; argument must be at least 1");
                        return None;
                    }
                    let res = if val == 1 { 0 } else { bits_for(val - 1) as u128 };
                    Some(HirExpr::konst(Ty::UInt(bits_for(res)), ConstVal::unsized_uint(res), sp))
                }
                Bits => {
                    let res = bits_for(val) as u128;
                    Some(HirExpr::konst(Ty::UInt(bits_for(res)), ConstVal::unsized_uint(res), sp))
                }
                IsPow2 => {
                    let b = val > 0 && (val & (val - 1)) == 0;
                    Some(HirExpr::konst(Ty::BOOL, ConstVal::bool(b), sp))
                }
                _ => unreachable!(),
            };
        }
        BitInvert | Neg | LogNot => {
            if args.len() != 1 {
                ctx.db.err_span(sp, "this operator takes one operand");
                return None;
            }
            let arg = check_expr(ctx, &args[0])?;
            if op == Neg
                && let HirExprKind::Const(ConstVal::UnsizedInt { neg, mag }) = arg.kind
            {
                let negated = ConstVal::unsized_neg(neg, mag);
                return const_val_to_hir_expr(ctx, negated, sp);
            }
            let (un, out_ty) = match op {
                BitInvert => (UnOp::BitNot, arg.ty.clone()),
                Neg => (UnOp::Neg, arg.ty.clone()),
                LogNot => {
                    if arg.ty != Ty::BOOL {
                        ctx.db.err_span(sp, format!("`!` needs `u1`, found `{}`", arg.ty.display()));
                        return None;
                    }
                    (UnOp::LogNot, Ty::BOOL)
                }
                _ => unreachable!(),
            };
            return Some(HirExpr::new(out_ty, sp, HirExprKind::Un { op: un, arg: Box::new(arg) }));
        }
        _ => {}
    }

    // Binary operators.
    if args.len() != 2 {
        ctx.db.err_span(sp, "this operator takes two operands");
        return None;
    }

    let cmp = match op {
        Eq => Some(CmpOp::Eq),
        Ne => Some(CmpOp::Ne),
        Lt => Some(CmpOp::Lt),
        Gt => Some(CmpOp::Gt),
        Le => Some(CmpOp::Le),
        Ge => Some(CmpOp::Ge),
        _ => None,
    };

    let needs_hint = |e: &PrecResExpr| match e {
        PrecResExpr::DotVariant(_) => true,
        PrecResExpr::Call { base, args } => {
            args.is_empty() && matches!(&**base, PrecResExpr::Builtin(BuiltinOp::Zeroed))
        }
        _ => false,
    };
    let (mut lhs, mut rhs) = if cmp.is_some() {
        let ln = needs_hint(&args[0]);
        let rn = needs_hint(&args[1]);
        if rn && !ln {
            let l = check_expr(ctx, &args[0])?;
            let r = check_expr_expecting(ctx, &args[1], Some(&l.ty))?;
            (l, r)
        } else if ln && !rn {
            let r = check_expr(ctx, &args[1])?;
            let l = check_expr_expecting(ctx, &args[0], Some(&r.ty))?;
            (l, r)
        } else {
            (check_expr(ctx, &args[0])?, check_expr(ctx, &args[1])?)
        }
    } else {
        (check_expr(ctx, &args[0])?, check_expr(ctx, &args[1])?)
    };

    if let Some(cmp_op) = cmp {
        for side in [&lhs, &rhs] {
            if let Ty::Enum { name, .. } = &side.ty
                && let Some(def) = ctx.db.lookup_enum_def_by_mangled(name, sp)
                && def.is_tagged_union()
            {
                ctx.db.push_diag(
                    Diag::error(sp, format!("`{}` carries payloads, so comparing it compares those too", name))
                        .with_note("use `match`, which reads the tag; a comparison would also have to agree on bits that mean nothing for the variant it is not"),
                );
                return None;
            }
        }
        if lhs.ty != rhs.ty && lhs.ty.is_enum() && rhs.ty.is_enum() {
            let e = OpTyError::EnumMismatch { lhs: lhs.ty.clone(), rhs: rhs.ty.clone() };
            let mut d = Diag::error(sp, e.message());
            if let Some(note) = e.note() {
                d = d.with_note(note);
            }
            ctx.db.push_diag(d);
            return None;
        }
        return Some(HirExpr::new(
            Ty::BOOL,
            sp,
            HirExprKind::Cmp { op: cmp_op, lhs: Box::new(lhs), rhs: Box::new(rhs) },
        ));
    }

    // Two unsized mathematical integers fold directly (preserving `4 * 64 = 256` and `2 ** 8 = 256`).
    if let (
        HirExprKind::Const(ConstVal::UnsizedInt { neg: an, mag: am }),
        HirExprKind::Const(ConstVal::UnsizedInt { neg: bn, mag: bm }),
    ) = (&lhs.kind, &rhs.kind)
    {
        if op == Pow {
            if *bn && *bm != 0 {
                ctx.db.err_span(sp, "constant exponent cannot be negative");
                return None;
            }
            let Ok(exp) = u32::try_from(*bm) else {
                ctx.db.err_span(sp, "constant expression overflows 128 bits");
                return None;
            };
            let Some(mag) = am.checked_pow(exp) else {
                ctx.db.err_span(sp, "constant expression overflows 128 bits");
                return None;
            };
            return const_val_to_hir_expr(
                ctx,
                ConstVal::UnsizedInt { neg: *an && (exp % 2 == 1) && mag != 0, mag },
                sp,
            );
        }
        if let Some(bin) = builtin_to_binop(op)
            && !matches!(op, LogAnd | LogOr)
            && let Some(res) = const_eval::eval_unsized_binop(bin, (*an, *am), (*bn, *bm))
        {
            return match res {
                Ok(cv) => const_val_to_hir_expr(ctx, cv, sp),
                Err(msg) => {
                    ctx.db.err_span(sp, msg);
                    return None;
                }
            };
        }
    }

    // Coerce unsized literal operand to partner's width (except shifts/pow where RHS is independent).
    if !matches!(op, Shl | Shr | Pow) && lhs.ty != rhs.ty {
        if let Some(v) = coerce_unsized_expr(&rhs, &lhs.ty) {
            rhs = v;
        } else if let Some(v) = coerce_unsized_expr(&lhs, &rhs.ty) {
            lhs = v;
        }
    }

    if op == Pow {
        let out_ty = lhs.ty.clone();
        if !out_ty.is_scalar() || !rhs.ty.is_scalar() {
            ctx.db.err_span(sp, "`**` requires scalar integer operands");
            return None;
        }
        return Some(HirExpr::new(
            out_ty,
            sp,
            HirExprKind::Pow { lhs: Box::new(lhs), rhs: Box::new(rhs) },
        ));
    }

    let out_ty = match binop_result(op, &lhs.ty, &rhs.ty) {
        Ok(t) => t,
        Err(e) => {
            let mut d = Diag::error(sp, e.message());
            if let Some(note) = e.note() {
                d = d.with_note(note);
            }
            ctx.db.push_diag(d);
            return None;
        }
    };

    let Some(bin) = builtin_to_binop(op) else {
        ctx.db.err_span(sp, format!("`{:?}` is not available in combinational logic", op));
        return None;
    };
    Some(HirExpr::new(
        out_ty,
        sp,
        HirExprKind::Bin { op: bin, lhs: Box::new(lhs), rhs: Box::new(rhs) },
    ))
}

fn check_select_expr(
    ctx: &mut TypeckCtx,
    cond_e: &PrecResExpr,
    then_e: &PrecResExpr,
    else_e: &PrecResExpr,
    want: Option<&Ty>,
    sp: Span,
) -> Option<HirExpr> {
    let cond = check_expr(ctx, cond_e)?;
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
    let needs_hint = |e: &PrecResExpr| {
        matches!(e, PrecResExpr::DotVariant(_))
            || matches!(
                e,
                PrecResExpr::Call { base, .. }
                    if matches!(&**base, PrecResExpr::DotVariant(_) | PrecResExpr::Builtin(BuiltinOp::Zeroed | BuiltinOp::Cast))
            )
    };
    let (mut then_v, mut else_v) = if want.is_none() && needs_hint(then_e) && !needs_hint(else_e) {
        let e = check_expr(ctx, else_e)?;
        let t = check_expr_expecting(ctx, then_e, Some(&e.ty))?;
        (t, e)
    } else {
        let t = check_expr_expecting(ctx, then_e, want)?;
        let arm_want = want.cloned().or_else(|| Some(t.ty.clone()));
        let e = check_expr_expecting(
            ctx,
            else_e,
            if needs_hint(else_e) { arm_want.as_ref() } else { want },
        )?;
        (t, e)
    };

    if then_v.ty != else_v.ty {
        if let Some(v) = coerce_unsized_expr(&else_v, &then_v.ty) {
            else_v = v;
        } else if let Some(v) = coerce_unsized_expr(&then_v, &else_v.ty) {
            then_v = v;
        } else {
            ctx.db.push_diag(
                Diag::error(
                    sp,
                    format!(
                        "the two arms of this `if` are `{}` and `{}`",
                        then_v.ty.display(),
                        else_v.ty.display()
                    ),
                )
                .with_note(crate::ir::cast_hint_pub(&else_v.ty, &then_v.ty)),
            );
            return None;
        }
    }

    let ty = then_v.ty.clone();
    Some(HirExpr::new(
        ty,
        sp,
        HirExprKind::Select {
            cond: Box::new(cond),
            then_val: Box::new(then_v),
            else_val: Box::new(else_v),
        },
    ))
}

fn check_cast_args(
    ctx: &mut TypeckCtx,
    args: &[PrecResExpr],
    sp: Span,
) -> Option<(HirExpr, u32)> {
    if args.len() != 2 {
        ctx.db.err_span(sp, "expected two arguments: a value and a constant width");
        return None;
    }
    let val = check_expr(ctx, &args[0])?;
    let lconsts = ctx.local_consts_snapshot();
    let k = ctx.db.eval_const_u128(&args[1], &ctx.genv, &lconsts, sp)?;
    if k == 0 || k > 65536 {
        ctx.db.err_span(sp, "width out of range");
        return None;
    }
    Some((val, k as u32))
}

// ---- Coercion & Conversion Helpers ---------------------------------------

pub(crate) fn expect_assign_ty(
    ctx: &mut TypeckCtx,
    expr: HirExpr,
    want: &Ty,
    at: Span,
) -> Option<HirExpr> {
    if &expr.ty == want {
        return Some(expr);
    }
    if let Some(coerced) = coerce_unsized_expr(&expr, want) {
        return Some(coerced);
    }
    ctx.db.push_diag(
        Diag::error(
            at,
            format!("cannot assign `{}` to `{}`", expr.ty.display(), want.display()),
        )
        .with_note(crate::ir::cast_hint_pub(&expr.ty, want)),
    );
    None
}

pub(crate) fn expect_pipe_send_ty(
    ctx: &mut TypeckCtx,
    expr: HirExpr,
    want: &Ty,
    at: Span,
    pipe_name: &str,
) -> Option<HirExpr> {
    if &expr.ty == want {
        return Some(expr);
    }
    if let Some(coerced) = coerce_unsized_expr(&expr, want) {
        return Some(coerced);
    }
    ctx.db.push_diag(
        Diag::error(
            at,
            format!(
                "`{}` carries `{}` but `{}` was sent",
                pipe_name,
                want.display(),
                expr.ty.display()
            ),
        )
        .with_note(crate::ir::cast_hint_pub(&expr.ty, want)),
    );
    None
}

fn looks_like_lvalue(e: &PrecResExpr) -> bool {
    match e {
        PrecResExpr::Ref(_) => true,
        PrecResExpr::FieldAccess { base, .. } => looks_like_lvalue(base),
        PrecResExpr::SubscriptAccess(s) => looks_like_lvalue(&s.base),
        _ => false,
    }
}

pub(crate) fn expect_ty(
    ctx: &mut TypeckCtx,
    expr: HirExpr,
    want: &Ty,
    at: Span,
    what: &str,
) -> Option<HirExpr> {
    if &expr.ty == want {
        return Some(expr);
    }
    if let Some(coerced) = coerce_unsized_expr(&expr, want) {
        return Some(coerced);
    }
    ctx.db.push_diag(
        Diag::error(
            at,
            format!(
                "{} expects `{}` but `{}` was given",
                what,
                want.display(),
                expr.ty.display()
            ),
        )
        .with_note(crate::ir::cast_hint_pub(&expr.ty, want)),
    );
    None
}

pub(crate) fn coerce_unsized_expr(expr: &HirExpr, want: &Ty) -> Option<HirExpr> {
    let HirExprKind::Const(cv @ ConstVal::UnsizedInt { .. }) = &expr.kind else {
        return None;
    };
    let bits = cv.coerce_unsized_to(want)?;
    Some(HirExpr::konst(
        want.clone(),
        ConstVal::typed(want.clone(), bits),
        expr.span,
    ))
}

fn const_val_to_hir_expr(ctx: &mut TypeckCtx, cv: ConstVal, sp: Span) -> Option<HirExpr> {
    match cv {
        ConstVal::Typed { ty, bits } => Some(HirExpr::konst(ty.clone(), ConstVal::Typed { ty, bits }, sp)),
        ConstVal::UnsizedInt { neg, mag } => match (ConstVal::UnsizedInt { neg, mag }).provisional_typed() {
            Ok((ty, _)) => Some(HirExpr::konst(ty, ConstVal::UnsizedInt { neg, mag }, sp)),
            Err(msg) => {
                ctx.db.err_span(sp, msg);
                None
            }
        },
    }
}

fn resolve_expr_as_mono_type(
    ctx: &mut TypeckCtx,
    expr: &PrecResExpr,
    at: Span,
) -> Option<MonoType> {
    let lconsts = ctx.local_consts_snapshot();
    match expr {
        PrecResExpr::Ref(n) => ctx.db.resolve_mono_type(&PrecTypeExpr::Ident(n.clone()), &ctx.genv, &lconsts),
        PrecResExpr::Turbofish { base, args } => match &**base {
            PrecResExpr::Ref(n) => ctx.db.resolve_mono_type(
                &PrecTypeExpr::Generic { name: n.clone(), args: args.clone() },
                &ctx.genv,
                &lconsts,
            ),
            _ => {
                ctx.db.err_span(at, "expected a type name before `::`");
                None
            }
        },
        _ => {
            ctx.db.err_span(at, "expected a type name before `::`");
            None
        }
    }
}

fn builtin_to_binop(op: BuiltinOp) -> Option<BinOp> {
    use BuiltinOp::*;
    Some(match op {
        Add => BinOp::Add,
        Sub => BinOp::Sub,
        Mul => BinOp::Mul,
        Div => BinOp::Div,
        Mod => BinOp::Mod,
        Shl => BinOp::Shl,
        Shr => BinOp::Shr,
        And | LogAnd => BinOp::And,
        Or | LogOr => BinOp::Or,
        Xor => BinOp::Xor,
        _ => return None,
    })
}
