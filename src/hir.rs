//! Typed High-Level Intermediate Representation (Typed HIR).
//!
//! Produced by `sema` + `typeck`, evaluated directly by `const_eval`, flattened
//! by `hir_state`, and lowered to hardware SSA/FSM/pipeline IR by `ir*`.
//!
//! Every `HirExpr` carries its concrete `Ty` and source `Span`. Every binding
//! has a unique `LocalId` / `RegId` / `MemId` / `PipeId`, every reset value,
//! constant parameter, `for` bound, slice width, and `@static_assert` is
//! already evaluated via `const_eval`, and every `match` is already
//! exhaustiveness-checked with resolved tag/payload bit ranges.

use std::collections::{BTreeSet, HashMap};

use crate::bitval::{BitVal, ConstVal};
use crate::diag::Span;
use crate::ir::{BinOp, CmpOp, UnOp};
use crate::ty::{MemKind, Ty};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RegId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MemId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PipeId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FunId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StateId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StateVarId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StateMethodId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamDir {
    In,
    Out,
    InOut,
}

impl ParamDir {
    pub fn takes_an_argument(self) -> bool {
        matches!(self, ParamDir::In | ParamDir::InOut)
    }

    pub fn produces_a_value(self) -> bool {
        matches!(self, ParamDir::Out | ParamDir::InOut)
    }
}

#[derive(Debug, Clone)]
pub struct HirStructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

impl HirStructDef {
    pub fn bit_width(&self) -> u32 {
        self.fields.iter().map(|(_, t)| t.bit_width()).sum()
    }

    pub fn checked_bit_width(&self) -> Option<u32> {
        self.fields
            .iter()
            .try_fold(0u32, |acc, (_, t)| acc.checked_add(t.checked_bit_width()?))
    }

    /// Inclusive `(hi, lo)` bit range of a field (first field occupies MSB).
    pub fn field_range(&self, field: &str) -> Option<(u32, u32)> {
        let mut hi = self.bit_width();
        for (name, ty) in &self.fields {
            let lo = hi - ty.bit_width();
            if name == field {
                return Some((hi - 1, lo));
            }
            hi = lo;
        }
        None
    }

    pub fn field_ty(&self, field: &str) -> Option<&Ty> {
        self.fields.iter().find(|(n, _)| n == field).map(|(_, t)| t)
    }

    pub fn ty(&self) -> Ty {
        Ty::Struct { name: self.name.clone(), width: self.bit_width() }
    }
}

#[derive(Debug, Clone)]
pub struct HirEnumShell {
    pub name: String,
    pub tag_width: u32,
    pub variants: Vec<(String, u128)>,
}

impl HirEnumShell {
    pub fn discriminant_of(&self, variant: &str) -> Option<u128> {
        self.variants
            .iter()
            .find(|(n, _)| n == variant)
            .map(|(_, d)| *d)
    }
}

#[derive(Debug, Clone)]
pub struct HirEnumDef {
    pub name: String,
    pub width: u32,
    pub tag_width: u32,
    pub payload_width: u32,
    pub variants: Vec<(String, u128)>,
    pub payloads: HashMap<String, Ty>,
}

impl HirEnumDef {
    pub fn is_tagged_union(&self) -> bool {
        self.payload_width > 0
    }

    pub fn payload_of(&self, variant: &str) -> Option<&Ty> {
        self.payloads.get(variant)
    }

    pub fn discriminant_of(&self, variant: &str) -> Option<u128> {
        self.variants
            .iter()
            .find(|(n, _)| n == variant)
            .map(|(_, d)| *d)
    }

    pub fn ty(&self) -> Ty {
        Ty::Enum { name: self.name.clone(), width: self.width }
    }

    /// Arbitrary-width bit pattern for a payload-free variant: `{tag, zero_payload}`.
    pub fn bare_bits(&self, discriminant: u128) -> BitVal {
        let tag = BitVal::from_u128(discriminant, self.tag_width);
        if self.payload_width == 0 {
            tag
        } else {
            BitVal::concat(&[tag, BitVal::zero(self.payload_width)])
        }
    }
}

#[derive(Debug, Clone)]
pub struct HirFuncSig {
    pub id: FunId,
    pub name: String,
    pub params: Vec<(String, ParamDir, Ty)>,
    pub return_ty: Option<Ty>,
}

impl HirFuncSig {
    pub fn inputs(&self) -> impl Iterator<Item = &(String, ParamDir, Ty)> {
        self.params.iter().filter(|(_, d, _)| d.takes_an_argument())
    }

    pub fn outputs(&self) -> impl Iterator<Item = &(String, ParamDir, Ty)> {
        self.params.iter().filter(|(_, d, _)| d.produces_a_value())
    }

    pub fn inouts(&self) -> impl Iterator<Item = &(String, ParamDir, Ty)> {
        self.params.iter().filter(|(_, d, _)| *d == ParamDir::InOut)
    }
}

#[derive(Debug, Clone)]
pub struct HirLocal {
    pub id: LocalId,
    /// Original user-facing identifier name.
    pub name: String,
    /// Unique RTL wire/variable name (`x` for first binding, `@localN_x` for
    /// shadowed bindings) preserving deterministic readability.
    pub rtl_name: String,
    pub ty: Ty,
    pub is_mutable: bool,
    pub is_output: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirReg {
    pub name: String,
    pub ty: Ty,
    pub reset: BitVal,
    /// True for flattened register fields of a `state` inside a `sequence`.
    pub is_persistent: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirMem {
    pub name: String,
    pub elem: Ty,
    pub len: u32,
    pub kind: MemKind,
    pub addr_width: u32,
    pub reset: Option<BitVal>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirPipe {
    pub name: String,
    pub ty: Ty,
    pub is_input: bool,
    pub span: Span,
}

/// Reference to a `state` container receiver inside an unflattened `process`,
/// `sequence`, or `state` method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirStateRoot {
    /// A leading `var s: SomeState` declared on the enclosing `process`/`sequence`.
    Var(StateVarId),
    /// `self` inside a `state` method (`fun` or `proc`).
    SelfParam,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirStateRef {
    pub root: HirStateRoot,
    /// Chain of nested sub-state field indices from `root` to the target `state`.
    pub sub_path: Vec<usize>,
    /// Concrete `StateId` of the target `state`.
    pub state_id: StateId,
    /// True when reached through a read-only `self` receiver.
    pub readonly: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirMemRef {
    /// Flattened memory on a `process`/`sequence`.
    Direct(MemId),
    /// Memory leaf field on an unflattened `state` container.
    StateField { receiver: HirStateRef, field_ix: usize },
}

#[derive(Debug, Clone)]
pub struct HirExpr {
    pub ty: Ty,
    pub span: Span,
    pub kind: HirExprKind,
}

impl HirExpr {
    pub fn new(ty: Ty, span: Span, kind: HirExprKind) -> Self {
        Self { ty, span, kind }
    }

    pub fn konst(ty: Ty, val: ConstVal, span: Span) -> Self {
        Self { ty, span, kind: HirExprKind::Const(val) }
    }
}

#[derive(Debug, Clone)]
pub enum HirExprKind {
    /// Concrete compile-time constant (`UnsizedInt` or typed `BitVal`).
    Const(ConstVal),
    /// Uninitialized zero-bit placeholder used ONLY by compiler-generated
    /// early-return slots in `hir_state` (permits enums).
    Uninit,
    /// Local variable, parameter, `for` index, or `match` payload binding.
    Local(LocalId),
    /// Process register or flattened persistent `state` register.
    Reg(RegId),
    /// Scalar/struct/array/enum leaf field of an unflattened `state` container.
    StateField { receiver: HirStateRef, field_ix: usize },
    /// Memory read `mem[index]` (`lutram` async or `bram` sync).
    MemRead { mem: HirMemRef, index: Box<HirExpr> },
    Bin { op: BinOp, lhs: Box<HirExpr>, rhs: Box<HirExpr> },
    /// Constant-only exponentiation `lhs ** rhs` (evaluated by `const_eval`,
    /// rejected if it survives to runtime hardware lowering).
    Pow { lhs: Box<HirExpr>, rhs: Box<HirExpr> },
    Cmp { op: CmpOp, lhs: Box<HirExpr>, rhs: Box<HirExpr> },
    Un { op: UnOp, arg: Box<HirExpr> },
    Slice { arg: Box<HirExpr>, hi: u32, lo: u32 },
    DynSlice { arg: Box<HirExpr>, base: Box<HirExpr>, width: u32 },
    ArrayIndex { base: Box<HirExpr>, index: Box<HirExpr>, elem_ty: Ty, len: u32 },
    Field { base: Box<HirExpr>, hi: u32, lo: u32 },
    Concat(Vec<HirExpr>),
    Repeat { arg: Box<HirExpr>, times: u32 },
    ZExt { arg: Box<HirExpr>, to: u32 },
    SExt { arg: Box<HirExpr>, to: u32 },
    Trunc { arg: Box<HirExpr>, to: u32 },
    Cast { arg: Box<HirExpr> },
    Select { cond: Box<HirExpr>, then_val: Box<HirExpr>, else_val: Box<HirExpr> },
    OneHotMux { mask: Box<HirExpr>, array: Box<HirExpr> },
    Popcount { mask: Box<HirExpr> },
    /// Pure single-value `fun` call (no `inout` params, single output/`-> T`).
    Call { fun: FunId, args: Vec<HirExpr> },
    /// Read-only `state` `fun` method call in expression position (inlined by `hir_state`).
    StateCall { receiver: HirStateRef, method: StateMethodId, args: Vec<HirExpr> },
    TrySend { pipe: PipeId, value: Box<HirExpr> },
    DropPipe { pipe: PipeId },
}

#[derive(Debug, Clone)]
pub enum HirLvalueBase {
    Local(LocalId),
    Reg(RegId),
    StateField { receiver: HirStateRef, field_ix: usize },
    Mem(HirMemRef),
}

#[derive(Debug, Clone)]
pub enum HirLvalueStep {
    Field { hi: u32, lo: u32, ty: Ty },
    ConstIndex { index: u32, elem_ty: Ty },
    DynIndex { index: HirExpr, elem_ty: Ty, len: u32 },
}

#[derive(Debug, Clone)]
pub struct HirLvalue {
    pub base: HirLvalueBase,
    pub base_ty: Ty,
    pub steps: Vec<HirLvalueStep>,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum HirCallArg {
    In(HirExpr),
    InOut { read: HirExpr, target: HirLvalue },
}

#[derive(Debug, Clone)]
pub enum HirStateCallDest {
    Void,
    Bind(Option<LocalId>),
    Assign(HirLvalue),
}

#[derive(Debug, Clone)]
pub struct HirMatchArm {
    /// Discriminants matched by this arm, or `None` for the catch-all `_ =>`.
    pub labels: Option<Vec<u128>>,
    /// Optional payload binding `(local, hi, lo, payload_ty)` for `.Variant x =>`.
    pub payload_bind: Option<(LocalId, u32, u32, Ty)>,
    pub is_unreachable: bool,
    pub body: Vec<HirStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum HirStmt {
    Bind { local: LocalId, init: HirExpr, span: Span },
    BlockingRecv { local: Option<LocalId>, pipe: PipeId, span: Span },
    BlockingSend { pipe: PipeId, value: HirExpr, span: Span },
    TryRecv { val: Option<LocalId>, ok: Option<LocalId>, pipe: PipeId, span: Span },
    Peek { val: Option<LocalId>, ok: Option<LocalId>, pipe: PipeId, span: Span },
    PriorityEnc {
        is_last: bool,
        mask: HirExpr,
        idx: Option<LocalId>,
        found: Option<LocalId>,
        span: Span,
    },
    TryCast {
        enum_ty: Ty,
        all_covered: bool,
        valid_discriminants: Vec<u128>,
        arg: HirExpr,
        val: Option<LocalId>,
        valid: Option<LocalId>,
        span: Span,
    },
    CallMulti {
        fun: FunId,
        args: Vec<HirCallArg>,
        dests: Vec<Option<LocalId>>,
        assign_dest: Option<HirLvalue>,
        span: Span,
    },
    StateCallStmt {
        receiver: HirStateRef,
        method: StateMethodId,
        args: Vec<HirCallArg>,
        dest: HirStateCallDest,
        span: Span,
    },
    Assign { lvalue: HirLvalue, rvalue: HirExpr, span: Span },
    EffectExpr { expr: HirExpr, span: Span },
    If {
        cond: HirExpr,
        then_body: Vec<HirStmt>,
        else_body: Vec<HirStmt>,
        span: Span,
    },
    Match {
        scrutinee: HirExpr,
        tag_hi: u32,
        tag_lo: u32,
        tag_width: u32,
        arms: Vec<HirMatchArm>,
        span: Span,
    },
    For {
        binding: LocalId,
        lo: u128,
        hi: u128,
        body: Vec<HirStmt>,
        span: Span,
    },
    Loop { body: Vec<HirStmt>, span: Span },
    Break { span: Span },
    Return { value: Option<HirExpr>, span: Span },
    Assert { cond: HirExpr, message: String, is_fatal: bool, span: Span },
}

#[derive(Debug, Clone)]
pub struct HirFun {
    pub id: FunId,
    pub name: String,
    pub params: Vec<(LocalId, ParamDir)>,
    pub return_ty: Option<Ty>,
    pub locals: Vec<HirLocal>,
    pub body: Vec<HirStmt>,
    /// True for concrete top-level `fun`s (not `impl` methods or generic
    /// specializations), which may act as standalone modules / export roots.
    pub is_root_decl: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum HirStateFieldKind {
    Reg { ty: Ty, reset: BitVal },
    Mem { elem: Ty, len: u32, kind: MemKind, addr_width: u32, reset: Option<BitVal> },
    SubState(StateId),
}

#[derive(Debug, Clone)]
pub struct HirStateField {
    pub name: String,
    pub kind: HirStateFieldKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirStateDef {
    pub id: StateId,
    pub name: String,
    pub fields: Vec<HirStateField>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirStateVar {
    pub name: String,
    pub state_id: StateId,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirStateMethod {
    pub id: StateMethodId,
    pub state_id: StateId,
    pub name: String,
    pub is_proc: bool,
    pub self_mut: bool,
    pub params: Vec<(LocalId, ParamDir)>,
    pub return_ty: Option<Ty>,
    pub locals: Vec<HirLocal>,
    pub body: Vec<HirStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirProcess {
    pub name: String,
    pub params: Vec<(String, Ty, BitVal)>,
    pub pipes: Vec<HirPipe>,
    pub regs: Vec<HirReg>,
    pub mems: Vec<HirMem>,
    pub state_vars: Vec<HirStateVar>,
    pub locals: Vec<HirLocal>,
    pub body: Vec<HirStmt>,
    pub repeats: bool,
    pub const_calls: BTreeSet<FunId>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirSequence {
    pub name: String,
    pub params: Vec<(String, Ty, BitVal)>,
    pub pipes: Vec<HirPipe>,
    pub regs: Vec<HirReg>,
    pub mems: Vec<HirMem>,
    pub state_vars: Vec<HirStateVar>,
    pub locals: Vec<HirLocal>,
    pub stages: Vec<Vec<HirStmt>>,
    pub const_calls: BTreeSet<FunId>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirGraphPortKind {
    Pipe { is_input: bool, ty: Ty },
    Wire { is_input: bool, ty: Ty },
}

#[derive(Debug, Clone)]
pub struct HirGraphPort {
    pub name: String,
    pub kind: HirGraphPortKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirExtern {
    pub name: String,
    pub ports: Vec<HirGraphPort>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirGraphPipe {
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirGraphInstance {
    /// Concrete instantiated module name (or `"@merge"` / `"@split"`).
    pub module: String,
    pub args: Vec<(String, Span)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct HirGraph {
    pub name: String,
    pub ports: Vec<HirGraphPort>,
    pub pipes: Vec<HirGraphPipe>,
    pub instances: Vec<HirGraphInstance>,
    pub span: Span,
}

/// Complete, fully typechecked, monomorphized, and const-evaluated program.
#[derive(Debug, Clone)]
pub struct HirProgram {
    pub structs: HashMap<String, HirStructDef>,
    pub enums: HashMap<String, HirEnumDef>,
    pub states: Vec<HirStateDef>,
    pub state_methods: Vec<HirStateMethod>,
    pub funcs: Vec<HirFun>,
    pub seqs: Vec<HirSequence>,
    pub procs: Vec<HirProcess>,
    pub externs: Vec<HirExtern>,
    pub graphs: Vec<HirGraph>,
    /// All `FunId`s evaluated at compile time anywhere in the program.
    pub const_calls: BTreeSet<FunId>,
}
