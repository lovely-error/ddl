// The hardware SSA intermediate representation, and lowering into it from
// Typed HIR (`hir.rs`).
//
// Every value carries a `Ty`, so widths are decided here once and the backend
// never has to guess. That is the property that lets the Verilog emitter fold
// every width to a literal and never emit `$clog2` or a width cast, both of
// which make GowinSynthesis exit 1 with an empty log.
//
// Typechecking, generic instantiation, constant evaluation, and stateful
// container flattening have already run (`sema`, `typeck`, `const_eval`,
// `hir_state`). This pass translates Typed HIR directly into hardware SSA
// values, registers, memories, pipes, assertions, and (via `ir_fsm` /
// `ir_pipe`) state machines and pipelines.

use std::collections::{BTreeMap, BTreeSet};

use crate::bitval::{BitVal, ConstVal};
use crate::diag::{Diag, DiagSink, SourceMap, Span};
use crate::hir::{
    HirExpr, HirExprKind, HirFun, HirLocal, HirLvalue, HirLvalueBase, HirLvalueStep, HirMemRef,
    HirProcess, HirStmt, LocalId, ParamDir, PipeId, RegId,
};
use crate::ty::{MemKind, Ty, bits_for, comparison_operand_ty};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PortId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortDir {
    In,
    Out,
}

#[derive(Debug, Clone)]
pub struct Port {
    pub name: String,
    pub dir: PortDir,
    pub ty: Ty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Shl,
    /// Logical or arithmetic according to the left operand's signedness.
    Shr,
    And,
    Or,
    Xor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    /// `~x`
    BitNot,
    /// `-x`, wrapping at the operand's width.
    Neg,
    /// `!x`, u1 in and out.
    LogNot,
}

#[derive(Debug, Clone)]
pub enum Op {
    /// Reads an input port.
    Port(PortId),
    /// The value a register holds at the start of the cycle. The index is
    /// into `Module::regs`.
    RegRead(u32),
    Const(BitVal),
    Bin { op: BinOp, lhs: ValueId, rhs: ValueId },
    /// Operands are already extended to a common type by the lowering, so the
    /// backend can compare them directly.
    Cmp { op: CmpOp, lhs: ValueId, rhs: ValueId },
    Un { op: UnOp, arg: ValueId },
    /// Constant bit range, inclusive, `hi >= lo`.
    Slice { arg: ValueId, hi: u32, lo: u32 },
    /// `arg[base +: width]` -- the computed-base part-select.
    DynSlice { arg: ValueId, base: ValueId, width: u32 },
    /// High-to-low, matching Verilog's `{a, b, c}`.
    Concat(Vec<ValueId>),
    Repeat { arg: ValueId, times: u32 },
    ZExt { arg: ValueId, to: u32 },
    SExt { arg: ValueId, to: u32 },
    Trunc { arg: ValueId, to: u32 },
    /// Reinterprets the bits; width is unchanged.
    Cast { arg: ValueId },
    Mux { cond: ValueId, then_val: ValueId, else_val: ValueId },
    /// A `match`, kept whole rather than folded into a chain of `Mux`.
    Case {
        scrutinee: ValueId,
        arms: Vec<(Vec<u128>, ValueId)>,
        default: ValueId,
    },
    /// An asynchronous read of `Module::mems[mem]`.
    MemRead { mem: u32, addr: ValueId },
    /// The output register of a memory's synchronous read port.
    MemReadReg { mem: u32, port: u32 },
}

#[derive(Debug, Clone)]
pub struct ValueDef {
    pub id: ValueId,
    pub ty: Ty,
    pub op: Op,
    pub name: Option<String>,
    pub unsized_literal: bool,
}

#[derive(Debug, Clone)]
pub struct Reg {
    pub name: String,
    pub ty: Ty,
    pub reset: BitVal,
    pub next: ValueId,
}

#[derive(Debug, Clone)]
pub struct Memory {
    pub name: String,
    pub elem: Ty,
    pub len: u32,
    pub kind: MemKind,
    pub addr_width: u32,
    pub reset: Option<BitVal>,
    pub write: Vec<WritePort>,
    pub idle: WritePort,
    pub read: Vec<ReadPort>,
}

#[derive(Debug, Clone, Copy)]
pub struct WritePort {
    pub we: ValueId,
    pub addr: ValueId,
    pub data: ValueId,
}

#[derive(Debug, Clone)]
pub struct ReadPort {
    pub addr: ValueId,
    pub en: ValueId,
}

#[derive(Debug, Clone)]
pub struct Assertion {
    pub cond: ValueId,
    pub message: String,
    pub is_fatal: bool,
}

#[derive(Debug, Clone)]
pub struct Module {
    pub name: String,
    pub ports: Vec<Port>,
    pub values: Vec<ValueDef>,
    pub drivers: Vec<(PortId, ValueId)>,
    pub regs: Vec<Reg>,
    pub mems: Vec<Memory>,
    pub asserts: Vec<Assertion>,
    pub params: Vec<(String, Ty, BitVal)>,
    pub nets: Vec<Net>,
    pub instances: Vec<Instance>,
    pub calls: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Net {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug, Clone)]
pub struct Instance {
    pub module: String,
    pub name: String,
    pub conns: Vec<(String, String)>,
    pub produces: Vec<String>,
}

impl Module {
    pub fn is_clocked(&self) -> bool {
        !self.regs.is_empty() || !self.mems.is_empty() || !self.instances.is_empty()
    }

    pub fn value(&self, id: ValueId) -> &ValueDef {
        &self.values[id.0 as usize]
    }

    pub fn port(&self, id: PortId) -> &Port {
        &self.ports[id.0 as usize]
    }
}

pub fn render_module(m: &Module) -> String {
    let mut out = String::new();
    out.push_str(&format!("module {}\n", m.name));
    for (ix, p) in m.ports.iter().enumerate() {
        let dir = match p.dir {
            PortDir::In => "in ",
            PortDir::Out => "out",
        };
        out.push_str(&format!("  port  #{} {} {} : {}\n", ix, dir, p.name, p.ty.display()));
    }
    for net in &m.nets {
        out.push_str(&format!("  net   {} : {}\n", net.name, net.ty.display()));
    }
    for inst in &m.instances {
        out.push_str(&format!("  inst  {} : {}\n", inst.name, inst.module));
        for (formal, actual) in &inst.conns {
            out.push_str(&format!("          .{} = {}\n", formal, actual));
        }
    }
    for mem in &m.mems {
        let reset = match &mem.reset {
            Some(k) => format!("reset={}", k),
            None => "no reset".to_string(),
        };
        out.push_str(&format!(
            "  mem   {} : [{}; {}] {} addr:{}b {} we=%{} addr=%{} data=%{}\n",
            mem.name,
            mem.elem.display(),
            mem.len,
            mem.kind.display(),
            mem.addr_width,
            reset,
            mem.write.iter().map(|w| w.we.0.to_string()).collect::<Vec<_>>().join(","),
            mem.write.iter().map(|w| w.addr.0.to_string()).collect::<Vec<_>>().join(","),
            mem.write.iter().map(|w| w.data.0.to_string()).collect::<Vec<_>>().join(",")
        ));
    }
    for (ix, r) in m.regs.iter().enumerate() {
        out.push_str(&format!(
            "  reg   #{} {} : {} reset={} next=%{}\n",
            ix, r.name, r.ty.display(), r.reset, r.next.0
        ));
    }
    out.push('\n');
    for def in &m.values {
        let named = match &def.name {
            Some(n) => format!("  ; {}", n),
            None => String::new(),
        };
        out.push_str(&format!(
            "  %{} : {} = {}{}\n",
            def.id.0,
            def.ty.display(),
            render_op_ir(m, &def.op),
            named
        ));
    }
    if !m.drivers.is_empty() {
        out.push('\n');
    }
    for (port, value) in &m.drivers {
        out.push_str(&format!("  drive {} = %{}\n", m.port(*port).name, value.0));
    }
    for a in &m.asserts {
        let kind = if a.is_fatal { "fatal " } else { "assert" };
        out.push_str(&format!("  {} %{} {:?}\n", kind, a.cond.0, a.message));
    }
    out
}

fn render_op_ir(m: &Module, op: &Op) -> String {
    match op {
        Op::Port(p) => format!("port {}", m.port(*p).name),
        Op::RegRead(ix) => format!("reg {}", m.regs.get(*ix as usize).map_or("?", |r| &r.name)),
        Op::Const(k) => format!("const {}", k),
        Op::Bin { op, lhs, rhs } => format!("{:?} %{}, %{}", op, lhs.0, rhs.0),
        Op::Cmp { op, lhs, rhs } => format!("{:?} %{}, %{}", op, lhs.0, rhs.0),
        Op::Un { op, arg } => format!("{:?} %{}", op, arg.0),
        Op::Slice { arg, hi, lo } => format!("slice %{}[{}:{}]", arg.0, hi, lo),
        Op::DynSlice { arg, base, width } => {
            format!("dynslice %{}[%{} +: {}]", arg.0, base.0, width)
        }
        Op::Concat(parts) => {
            let items: Vec<String> = parts.iter().map(|p| format!("%{}", p.0)).collect();
            format!("concat {}", items.join(", "))
        }
        Op::Repeat { arg, times } => format!("repeat %{} x{}", arg.0, times),
        Op::ZExt { arg, to } => format!("zext %{} to {}", arg.0, to),
        Op::SExt { arg, to } => format!("sext %{} to {}", arg.0, to),
        Op::Trunc { arg, to } => format!("trunc %{} to {}", arg.0, to),
        Op::Cast { arg } => format!("cast %{}", arg.0),
        Op::Mux { cond, then_val, else_val } => {
            format!("mux %{} ? %{} : %{}", cond.0, then_val.0, else_val.0)
        }
        Op::Case { scrutinee, arms, default } => {
            let mut text = format!("case %{}", scrutinee.0);
            for (labels, v) in arms {
                let ls: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
                text.push_str(&format!(" [{} -> %{}]", ls.join("|"), v.0));
            }
            text.push_str(&format!(" [_ -> %{}]", default.0));
            text
        }
        Op::MemReadReg { mem, port } => format!("memq #{}.{}", mem, port),
        Op::MemRead { mem, addr } => {
            format!("memread {}[%{}]", m.mems[*mem as usize].name, addr.0)
        }
    }
}

// ---- Lowering State & Helpers --------------------------------------------

#[derive(Clone)]
pub struct Binding {
    pub value: Option<ValueId>,
    pub ty: Ty,
    pub is_output: bool,
    pub is_mutable: bool,
}

impl Binding {
    pub fn constant(value: ValueId, ty: Ty) -> Binding {
        Binding { value: Some(value), ty, is_output: false, is_mutable: false }
    }

    pub fn variable(value: ValueId, ty: Ty) -> Binding {
        Binding { value: Some(value), ty, is_output: false, is_mutable: true }
    }
}

/// Ordered map so SSA branch joins emit values in deterministic order.
pub type Env = BTreeMap<String, Binding>;

#[derive(Debug, Clone)]
pub struct PipeInfo {
    pub name: String,
    pub ty: Ty,
    pub is_input: bool,
    pub wsalt_port: PortId,
    pub rsalt_port: PortId,
    pub data_port: PortId,
    pub data_value: Option<ValueId>,
    pub item: Option<ValueId>,
    pub salt_reg: Option<usize>,
    pub idx: Option<ValueId>,
    pub movable: Option<ValueId>,
    pub used: bool,
    pub sent: Option<ValueId>,
    pub send_guard: Option<ValueId>,
    pub fired: Option<ValueId>,
    pub slot_reg: Option<usize>,
    pub waits: bool,
    pub wait_guard: Option<ValueId>,
    pub offers: bool,
}

pub(crate) const SALT: Ty = Ty::UInt(2);

#[derive(Debug, Clone)]
pub(crate) enum PathTerm {
    Cond { value: ValueId, taken: bool },
    Labels { scrutinee: ValueId, labels: Vec<u128>, taken: bool },
}

pub(crate) fn narrow_to_path(low: &mut Lowerer, fired: ValueId, path: Option<ValueId>) -> ValueId {
    match path {
        None => fired,
        Some(p) => low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: fired, rhs: p }),
    }
}

#[derive(Clone)]
pub struct ReturnCtx {
    pub fn_name: String,
    pub ret_ty: Option<Ty>,
    pub ret_var: Option<String>,
    pub done_var: String,
    pub done_true: Option<ValueId>,
    pub done_false: Option<ValueId>,
}

pub struct Lowerer<'a> {
    pub map: &'a SourceMap,
    pub funcs: &'a [HirFun],
    pub call_stack: Vec<String>,
    pub calls: BTreeSet<String>,
    pub pipes: Vec<PipeInfo>,
    pub mems: Vec<Memory>,
    mem_slots: Vec<usize>,
    pub asserts: Vec<Assertion>,
    pub params: Vec<(String, Ty, BitVal)>,
    pub stop_writes: Option<ValueId>,
    pub in_pipeline: bool,
    path: Vec<PathTerm>,
    pub(crate) transfer_paths: BTreeMap<String, Vec<Vec<PathTerm>>>,
    pub anchors: Vec<Span>,
    pub return_stack: Vec<ReturnCtx>,
    locals_stack: Vec<std::borrow::Cow<'a, [HirLocal]>>,
    reg_names: Vec<String>,
    values: Vec<ValueDef>,
    ports: Vec<Port>,
}

impl<'a> Lowerer<'a> {
    pub fn new(map: &'a SourceMap, funcs: &'a [HirFun]) -> Self {
        Lowerer {
            map,
            funcs,
            call_stack: Vec::new(),
            calls: BTreeSet::new(),
            pipes: Vec::new(),
            mems: Vec::new(),
            mem_slots: Vec::new(),
            asserts: Vec::new(),
            params: Vec::new(),
            stop_writes: None,
            in_pipeline: false,
            path: Vec::new(),
            transfer_paths: BTreeMap::new(),
            anchors: Vec::new(),
            return_stack: Vec::new(),
            locals_stack: Vec::new(),
            reg_names: Vec::new(),
            values: Vec::new(),
            ports: Vec::new(),
        }
    }

    pub fn push_locals(&mut self, locals: &'a [HirLocal]) {
        self.locals_stack.push(std::borrow::Cow::Borrowed(locals));
    }

    pub fn push_owned_locals(&mut self, locals: Vec<HirLocal>) {
        self.locals_stack.push(std::borrow::Cow::Owned(locals));
    }

    pub fn pop_locals(&mut self) {
        self.locals_stack.pop();
    }

    pub fn local_meta(&self, id: LocalId) -> &HirLocal {
        let top = self.locals_stack.last().expect("active locals table");
        &top[id.0 as usize]
    }

    pub fn local_rtl_name(&self, id: LocalId) -> &str {
        &self.local_meta(id).rtl_name
    }

    pub fn local_name(&self, id: LocalId) -> &str {
        &self.local_meta(id).name
    }

    pub fn set_reg_names(&mut self, names: Vec<String>) {
        self.reg_names = names;
    }

    pub fn reg_name(&self, id: RegId) -> &str {
        &self.reg_names[id.0 as usize]
    }

    pub(crate) fn claim_transfer(
        &mut self,
        name: &str,
        occupied: bool,
        receive: bool,
        sink: &mut DiagSink,
    ) -> Option<()> {
        fn disjoint(a: &[PathTerm], b: &[PathTerm]) -> bool {
            a.iter().any(|x| {
                b.iter().any(|y| match (x, y) {
                    (PathTerm::Cond { value: x, taken: a }, PathTerm::Cond { value: y, taken: b }) => {
                        x == y && a != b
                    }
                    (
                        PathTerm::Labels { scrutinee: x, labels: a, taken: at },
                        PathTerm::Labels { scrutinee: y, labels: b, taken: bt },
                    ) if x == y => match (*at, *bt) {
                        (true, true) => a.iter().all(|v| !b.contains(v)),
                        (true, false) => a.iter().all(|v| b.contains(v)),
                        (false, true) => b.iter().all(|v| a.contains(v)),
                        _ => false,
                    },
                    _ => false,
                })
            })
        }
        let conflict = match self.transfer_paths.get(name) {
            Some(paths) => paths.iter().any(|p| !disjoint(p, &self.path)),
            None => occupied,
        };
        if conflict {
            let verb = if receive { "received from" } else { "sent to" };
            let when = if self.in_pipeline && !receive { "for one item" } else { "in one cycle" };
            sink.err_span(self.here(), format!("`{}` is {} more than once {}", name, verb, when));
            return None;
        }
        self.transfer_paths.entry(name.to_string()).or_default().push(self.path.clone());
        Some(())
    }

    fn union_transfer_guard(
        &mut self,
        occupied: bool,
        old: Option<ValueId>,
        new: Option<ValueId>,
    ) -> Option<ValueId> {
        if !occupied {
            return new;
        }
        match (old, new) {
            (Some(lhs), Some(rhs)) => {
                Some(self.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs, rhs }))
            }
            _ => None,
        }
    }

    pub(crate) fn request_pipe(&mut self, ix: usize, data: Option<ValueId>) -> ValueId {
        self.request_pipe_on_path(ix, data).0
    }

    pub(crate) fn request_pipe_on_path(
        &mut self,
        ix: usize,
        data: Option<ValueId>,
    ) -> (ValueId, Option<ValueId>) {
        let p = self.pipes[ix].clone();
        let path = self.materialise_path();
        let result = narrow_to_path(self, p.fired.expect("pipe eligibility"), path);
        if let Some(value) = data {
            self.pipes[ix].sent = Some(match (p.sent, path) {
                (Some(old), Some(cond)) => {
                    self.emit(p.ty, Op::Mux { cond, then_val: value, else_val: old })
                }
                _ => value,
            });
        }
        self.pipes[ix].send_guard = self.union_transfer_guard(p.used, p.send_guard, path);
        self.pipes[ix].used = true;
        (result, path)
    }

    pub(crate) fn pipe_transfer(&mut self, ix: usize) -> ValueId {
        if !self.pipes[ix].used {
            return self.emit_const(Ty::BOOL, 0);
        }
        let eligible = self.pipes[ix].fired.expect("eligibility established before lowering");
        narrow_to_path(self, eligible, self.pipes[ix].send_guard)
    }

    pub fn enter_return_ctx(
        &mut self,
        fn_name: String,
        ret_ty: Option<Ty>,
        env: &mut Env,
    ) -> ReturnCtx {
        let depth = self.return_stack.len();
        let done_var = format!("@ret_done_{}", depth);
        let (done_true, done_false, ret_var) = if let Some(ty) = &ret_ty {
            let dt = self.emit_const(Ty::BOOL, 1);
            let df = self.emit_const(Ty::BOOL, 0);
            env.insert(done_var.clone(), Binding::variable(df, Ty::BOOL));
            let v = format!("@ret_{}", depth);
            let zero = self.emit_bits(ty.clone(), BitVal::zero(ty.bit_width()));
            env.insert(v.clone(), Binding::variable(zero, ty.clone()));
            (Some(dt), Some(df), Some(v))
        } else {
            (None, None, None)
        };
        let ctx = ReturnCtx { fn_name, ret_ty, ret_var, done_var, done_true, done_false };
        self.return_stack.push(ctx.clone());
        ctx
    }

    pub fn ensure_return_done(&mut self, env: &mut Env) -> (ValueId, ValueId, String) {
        let top = self.return_stack.last_mut().expect("active return ctx");
        if let (Some(t), Some(f)) = (top.done_true, top.done_false) {
            return (t, f, top.done_var.clone());
        }
        let done_var = top.done_var.clone();
        let dt = self.emit_const(Ty::BOOL, 1);
        let df = self.emit_const(Ty::BOOL, 0);
        let top = self.return_stack.last_mut().expect("active return ctx");
        top.done_true = Some(dt);
        top.done_false = Some(df);
        env.entry(done_var.clone())
            .or_insert_with(|| Binding::variable(df, Ty::BOOL));
        (dt, df, done_var)
    }

    pub fn leave_return_ctx(&mut self) {
        self.return_stack.pop();
    }

    pub fn declare_clock(&mut self, env: &mut Env) {
        for implicit in ["clk", "rst_n"] {
            let port_id = PortId(self.ports.len() as u32);
            self.ports.push(Port {
                name: implicit.to_string(),
                dir: PortDir::In,
                ty: Ty::BOOL,
            });
            let v = self.emit(Ty::BOOL, Op::Port(port_id));
            self.values[v.0 as usize].name = Some(implicit.to_string());
            env.insert(implicit.to_string(), Binding::constant(v, Ty::BOOL));
        }
    }

    pub(crate) fn declare_raw_port(&mut self, name: String, dir: PortDir, ty: Ty) -> PortId {
        let id = PortId(self.ports.len() as u32);
        self.ports.push(Port { name, dir, ty });
        id
    }

    pub fn declare_pipe(&mut self, name: String, ty: Ty, is_input: bool) -> usize {
        let (vd, rd, dd) = if is_input {
            (PortDir::In, PortDir::Out, PortDir::In)
        } else {
            (PortDir::Out, PortDir::In, PortDir::Out)
        };
        let mk = |low: &mut Self, suffix: &str, dir: PortDir, t: Ty| {
            let id = PortId(low.ports.len() as u32);
            low.ports.push(Port { name: format!("{}_{}", name, suffix), dir, ty: t });
            id
        };
        let wsalt_port = mk(self, "wsalt", vd, SALT);
        let rsalt_port = mk(self, "rsalt", rd, SALT);
        let pair = Ty::Array(Box::new(ty.clone()), 2);
        let data_port = mk(self, "data", dd, pair.clone());
        let data_value = if is_input {
            let v = self.emit(pair, Op::Port(data_port));
            self.values[v.0 as usize].name = Some(format!("{}_data", name));
            Some(v)
        } else {
            None
        };
        self.pipes.push(PipeInfo {
            name,
            ty,
            is_input,
            wsalt_port,
            rsalt_port,
            data_port,
            data_value,
            item: None,
            salt_reg: None,
            idx: None,
            movable: None,
            used: false,
            sent: None,
            send_guard: None,
            fired: None,
            slot_reg: None,
            waits: false,
            wait_guard: None,
            offers: false,
        });
        self.pipes.len() - 1
    }

    pub fn take_values(self) -> (Vec<ValueDef>, Vec<Port>) {
        (self.values, self.ports)
    }

    pub fn add_port(&mut self, name: String, dir: PortDir, ty: Ty) -> PortId {
        let id = PortId(self.ports.len() as u32);
        self.ports.push(Port { name, dir, ty });
        id
    }

    pub fn mem_port_keys(name: &str, slot: usize) -> (String, String, String) {
        (
            format!("{}#{}#we", name, slot),
            format!("{}#{}#addr", name, slot),
            format!("{}#{}#data", name, slot),
        )
    }

    pub fn mem_slots(&self, ix: usize) -> usize {
        self.mem_slots[ix]
    }

    pub fn set_mem_slots(&mut self, ix: usize, n: usize) {
        self.mem_slots[ix] = n;
    }

    pub fn idle_write(&mut self, ix: usize) -> WritePort {
        self.mems[ix].idle
    }

    pub fn write_slot(&self, ix: usize, slot: usize, env: &Env) -> Option<WritePort> {
        let (we_key, addr_key, data_key) = Self::mem_port_keys(&self.mems[ix].name, slot);
        Some(WritePort {
            we: env.get(&we_key).and_then(|b| b.value)?,
            addr: env.get(&addr_key).and_then(|b| b.value)?,
            data: env.get(&data_key).and_then(|b| b.value)?,
        })
    }

    pub fn put_write_slot(&mut self, ix: usize, slot: usize, port: WritePort, env: &mut Env) {
        let (we_key, addr_key, data_key) = Self::mem_port_keys(&self.mems[ix].name, slot);
        let (aw, elem) = (self.mems[ix].addr_width, self.mems[ix].elem.clone());
        env.insert(we_key, Binding::constant(port.we, Ty::BOOL));
        env.insert(addr_key, Binding::constant(port.addr, Ty::UInt(aw)));
        env.insert(data_key, Binding::constant(port.data, elem));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn join_write_slots(
        &mut self,
        cond: ValueId,
        base: &[usize],
        then_env: &Env,
        then_n: &[usize],
        else_env: &Env,
        else_n: &[usize],
        env: &mut Env,
    ) {
        for ix in 0..self.mems.len() {
            let n = then_n[ix].max(else_n[ix]);
            for slot in base[ix]..n {
                let t = self.write_slot(ix, slot, then_env);
                let e = self.write_slot(ix, slot, else_env);
                let (t, e) = match (t, e) {
                    (None, None) => continue,
                    (Some(t), None) => (t, self.idle_write(ix)),
                    (None, Some(e)) => (self.idle_write(ix), e),
                    (Some(t), Some(e)) => (t, e),
                };
                let we = self.mux_or_same(cond, t.we, e.we, Ty::BOOL);
                let addr_ty = Ty::UInt(self.mems[ix].addr_width);
                let addr = self.mux_or_same(cond, t.addr, e.addr, addr_ty);
                let elem = self.mems[ix].elem.clone();
                let data = self.mux_or_same(cond, t.data, e.data, elem);
                self.put_write_slot(ix, slot, WritePort { we, addr, data }, env);
            }
            self.mem_slots[ix] = n;
        }
    }

    pub fn join_write_slots_case(
        &mut self,
        tag: ValueId,
        base: &[usize],
        arms: &[(Vec<u128>, Env, Vec<usize>)],
        env: &mut Env,
    ) {
        let Some((_, default_env, default_n)) = arms.last() else {
            return;
        };
        for ix in 0..self.mems.len() {
            let n = arms.iter().map(|(_, _, c)| c[ix]).max().unwrap_or(0);
            for slot in base[ix]..n {
                let idle = self.idle_write(ix);
                let default = if default_n[ix] > slot {
                    self.write_slot(ix, slot, default_env).unwrap_or(idle)
                } else {
                    idle
                };
                let mut we_arms = Vec::new();
                let mut addr_arms = Vec::new();
                let mut data_arms = Vec::new();
                for (labels, arm_env, counts) in arms.iter().take(arms.len() - 1) {
                    let p = if counts[ix] > slot {
                        self.write_slot(ix, slot, arm_env).unwrap_or(idle)
                    } else {
                        idle
                    };
                    if p.we != default.we {
                        we_arms.push((labels.clone(), p.we));
                    }
                    if p.addr != default.addr {
                        addr_arms.push((labels.clone(), p.addr));
                    }
                    if p.data != default.data {
                        data_arms.push((labels.clone(), p.data));
                    }
                }
                let addr_ty = Ty::UInt(self.mems[ix].addr_width);
                let elem = self.mems[ix].elem.clone();
                let we = self.case_or_same(tag, we_arms, default.we, Ty::BOOL);
                let addr = self.case_or_same(tag, addr_arms, default.addr, addr_ty);
                let data = self.case_or_same(tag, data_arms, default.data, elem);
                self.put_write_slot(ix, slot, WritePort { we, addr, data }, env);
            }
            self.mem_slots[ix] = n;
        }
    }

    fn case_or_same(
        &mut self,
        tag: ValueId,
        arms: Vec<(Vec<u128>, ValueId)>,
        default: ValueId,
        ty: Ty,
    ) -> ValueId {
        if arms.is_empty() {
            return default;
        }
        self.emit(ty, Op::Case { scrutinee: tag, arms, default })
    }

    fn mux_or_same(&mut self, cond: ValueId, a: ValueId, b: ValueId, ty: Ty) -> ValueId {
        if a == b {
            return a;
        }
        if let (Op::Const(x), Op::Const(y)) =
            (&self.values[a.0 as usize].op, &self.values[b.0 as usize].op)
            && x == y
        {
            return a;
        }
        self.emit(ty, Op::Mux { cond, then_val: a, else_val: b })
    }

    pub fn mem_slot_counts(&self) -> Vec<usize> {
        self.mem_slots.clone()
    }

    pub fn set_mem_slot_counts(&mut self, counts: &[usize]) {
        self.mem_slots.copy_from_slice(counts);
    }

    pub fn clear_write_slots(&mut self, env: &mut Env) {
        for ix in 0..self.mems.len() {
            for slot in 0..self.mem_slots[ix] {
                let (we, addr, data) = Self::mem_port_keys(&self.mems[ix].name, slot);
                env.remove(&we);
                env.remove(&addr);
                env.remove(&data);
            }
            self.mem_slots[ix] = 0;
        }
    }

    pub fn mem_index(&self, name: &str) -> Option<usize> {
        self.mems.iter().position(|m| m.name == name)
    }

    pub fn declare_memory(
        &mut self,
        name: String,
        elem: Ty,
        len: u32,
        kind: MemKind,
        reset: Option<BitVal>,
        env: &mut Env,
    ) -> usize {
        let addr_width = bits_for((len - 1) as u128);
        let idle = WritePort {
            we: self.emit_const(Ty::BOOL, 0),
            addr: self.emit_const(Ty::UInt(addr_width), 0),
            data: self.emit_bits(elem.clone(), BitVal::zero(elem.bit_width())),
        };
        let mem_ty = Ty::Mem { elem: Box::new(elem.clone()), len, kind };
        env.insert(
            name.clone(),
            Binding { value: None, ty: mem_ty, is_output: false, is_mutable: false },
        );
        let ix = self.mems.len();
        self.mems.push(Memory {
            name,
            elem,
            len,
            kind,
            addr_width,
            reset,
            write: Vec::new(),
            idle,
            read: Vec::new(),
        });
        self.mem_slots.push(0);
        ix
    }

    pub fn settle_memories(&mut self, env: &Env) {
        for ix in 0..self.mems.len() {
            let mut ports = Vec::with_capacity(self.mem_slots[ix]);
            for slot in 0..self.mem_slots[ix] {
                let Some(p) = self.write_slot(ix, slot, env) else {
                    continue;
                };
                let we = match self.stop_writes {
                    None => p.we,
                    Some(r) => self.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: p.we, rhs: r }),
                };
                ports.push(WritePort {
                    we,
                    addr: self.drop_gated_mux(p.addr, we),
                    data: self.drop_gated_mux(p.data, we),
                });
            }
            self.mems[ix].write = ports;
        }
    }

    pub fn drop_gated_mux(&self, mut value: ValueId, gate: ValueId) -> ValueId {
        loop {
            match &self.values[value.0 as usize].op {
                Op::Mux { cond, then_val, .. } if *cond == gate => value = *then_val,
                _ => return value,
            }
        }
    }

    pub fn address_in_bounds(&mut self, ix: usize, addr: ValueId) -> Option<ValueId> {
        let len = self.mems[ix].len as u128;
        let w = self.mems[ix].addr_width;
        let can_name_a_missing_element = w >= 128 || (1u128 << w) > len;
        if !can_name_a_missing_element {
            return None;
        }
        let ty = self.ty_of(addr);
        let limit = self.emit_const(ty, len);
        Some(self.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Lt, lhs: addr, rhs: limit }))
    }

    pub fn guarded_read(&mut self, ok: Option<ValueId>, value: ValueId, elem: &Ty) -> ValueId {
        match ok {
            None => value,
            Some(cond) => {
                let zero = self.emit_bits(elem.clone(), BitVal::zero(elem.bit_width()));
                self.emit(elem.clone(), Op::Mux { cond, then_val: value, else_val: zero })
            }
        }
    }

    pub fn push_cond(&mut self, value: ValueId, taken: bool) -> usize {
        self.path.push(PathTerm::Cond { value, taken });
        self.path.len() - 1
    }

    pub fn push_labels(&mut self, scrutinee: ValueId, labels: Vec<u128>, taken: bool) -> usize {
        self.path.push(PathTerm::Labels { scrutinee, labels, taken });
        self.path.len() - 1
    }

    pub fn pop_path(&mut self, depth: usize) {
        self.path.truncate(depth);
    }

    pub(crate) fn logical_not(&mut self, v: ValueId) -> ValueId {
        self.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: v })
    }

    fn any_equal(&mut self, v: ValueId, labels: &[u128]) -> ValueId {
        let ty = self.ty_of(v);
        let mut acc: Option<ValueId> = None;
        for k in labels {
            let konst = self.emit_const(ty.clone(), *k);
            let eq = self.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Eq, lhs: v, rhs: konst });
            acc = Some(match acc {
                None => eq,
                Some(prev) => self.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: prev, rhs: eq }),
            });
        }
        match acc {
            Some(v) => v,
            None => self.emit_const(Ty::BOOL, 0),
        }
    }

    pub fn materialise_path(&mut self) -> Option<ValueId> {
        let terms = self.path.clone();
        let mut acc: Option<ValueId> = None;
        for term in terms {
            let mut guard = match term {
                PathTerm::Cond { value, .. } => value,
                PathTerm::Labels { scrutinee, ref labels, .. } => {
                    self.any_equal(scrutinee, labels)
                }
            };
            let taken = match term {
                PathTerm::Cond { taken, .. } | PathTerm::Labels { taken, .. } => taken,
            };
            if !taken {
                guard = self.logical_not(guard);
            }
            acc = Some(match acc {
                None => guard,
                Some(outer) => {
                    self.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: outer, rhs: guard })
                }
            });
        }
        acc
    }

    pub fn add_assert(&mut self, cond: ValueId, message: String, is_fatal: bool) {
        let path = self.materialise_path();
        let guarded = match path {
            None => cond,
            Some(path) => {
                let off_path = self.logical_not(path);
                self.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: off_path, rhs: cond })
            }
        };
        self.asserts.push(Assertion { cond: guarded, message, is_fatal });
    }

    pub fn name_value_fresh(&mut self, v: ValueId, name: String) {
        if self.values[v.0 as usize].name.is_none() {
            self.name_value_safe(v, name);
        }
    }

    pub fn name_value_safe(&mut self, v: ValueId, name: String) {
        let is_already_a_signal = matches!(
            self.values[v.0 as usize].op,
            Op::Port(_) | Op::RegRead(_) | Op::Const(_)
        );
        if is_already_a_signal {
            return;
        }
        self.values[v.0 as usize].name = Some(name);
    }

    pub fn name_value(&mut self, v: ValueId, name: String) {
        self.values[v.0 as usize].name = Some(name);
    }

    pub fn emit(&mut self, ty: Ty, op: Op) -> ValueId {
        if let Op::Bin { op: bin, lhs, rhs } = &op {
            let (bin, lhs, rhs) = (*bin, *lhs, *rhs);
            let identity = match bin {
                BinOp::And => Some(1u128),
                BinOp::Or => Some(0u128),
                _ => None,
            };
            if let Some(k) = identity {
                let one_bit = ty == Ty::BOOL;
                if one_bit && self.is_const(rhs, k) {
                    return lhs;
                }
                if one_bit && self.is_const(lhs, k) {
                    return rhs;
                }
            }
        }
        if let Op::Mux { cond, then_val, else_val } = &op {
            let (cond, then_val, else_val) = (*cond, *then_val, *else_val);
            let picks_the_condition = ty == Ty::BOOL
                && self.is_const(then_val, 1)
                && self.is_const(else_val, 0)
                && self.ty_of(cond) == Ty::BOOL;
            if picks_the_condition {
                return cond;
            }
        }
        let id = ValueId(self.values.len() as u32);
        self.values.push(ValueDef { id, ty, op, name: None, unsized_literal: false });
        id
    }

    pub fn emit_const(&mut self, ty: Ty, val: u128) -> ValueId {
        let bits = BitVal::from_u128(val, ty.bit_width());
        self.emit(ty, Op::Const(bits))
    }

    pub fn emit_bits(&mut self, ty: Ty, bits: BitVal) -> ValueId {
        self.emit(ty, Op::Const(bits))
    }

    fn is_const(&self, v: ValueId, k: u128) -> bool {
        matches!(&self.values[v.0 as usize].op, Op::Const(c) if c.eq_u128(k))
    }

    pub fn ty_of(&self, id: ValueId) -> Ty {
        self.values[id.0 as usize].ty.clone()
    }

    pub fn here(&self) -> Span {
        self.anchors.last().copied().unwrap_or_else(crate::driver::nowhere)
    }

    pub fn push_anchor(&mut self, at: Span) -> usize {
        self.anchors.push(at);
        self.anchors.len() - 1
    }

    pub fn pop_anchor(&mut self, depth: usize) {
        self.anchors.truncate(depth);
    }

    // ---- Salt Protocol Helpers -------------------------------------------

    pub(crate) fn salt_from_other(&mut self, ix: usize) -> ValueId {
        let p = &self.pipes[ix];
        let port = if p.is_input { p.wsalt_port } else { p.rsalt_port };
        let name = format!("{}_{}", p.name, if p.is_input { "wsalt" } else { "rsalt" });
        let v = self.emit(SALT, Op::Port(port));
        self.name_value_safe(v, name);
        v
    }

    pub(crate) fn salt_idx(&mut self, salt: ValueId, name: String) -> ValueId {
        let b0 = self.emit(Ty::BOOL, Op::Slice { arg: salt, hi: 0, lo: 0 });
        let b1 = self.emit(Ty::BOOL, Op::Slice { arg: salt, hi: 1, lo: 1 });
        let v = self.emit(Ty::BOOL, Op::Bin { op: BinOp::Xor, lhs: b0, rhs: b1 });
        self.name_value_safe(v, name);
        v
    }

    pub(crate) fn pipe_empty(&mut self, ix: usize, rsalt_q: ValueId) -> ValueId {
        let wsalt = self.salt_from_other(ix);
        let v = self.emit_eq(wsalt, rsalt_q);
        let name = format!("{}_empty", self.pipes[ix].name);
        self.name_value_safe(v, name);
        v
    }

    pub(crate) fn pipe_full(&mut self, ix: usize, wsalt_q: ValueId) -> ValueId {
        let rsalt = self.salt_from_other(ix);
        let flipped = self.emit(SALT, Op::Un { op: UnOp::BitNot, arg: rsalt });
        let v = self.emit_eq(wsalt_q, flipped);
        let name = format!("{}_full", self.pipes[ix].name);
        self.name_value_safe(v, name);
        v
    }

    pub(crate) fn salt_next(&mut self, salt_q: ValueId, idx: ValueId, enable: ValueId) -> ValueId {
        let one = self.emit_const(SALT, 0b01);
        let two = self.emit_const(SALT, 0b10);
        let bit = self.emit(SALT, Op::Mux { cond: idx, then_val: two, else_val: one });
        let toggled = self.emit(SALT, Op::Bin { op: BinOp::Xor, lhs: salt_q, rhs: bit });
        self.emit(SALT, Op::Mux { cond: enable, then_val: toggled, else_val: salt_q })
    }

    pub(crate) fn entry_of(&mut self, pair: ValueId, idx: ValueId, ty: &Ty) -> ValueId {
        let w = ty.bit_width();
        let e0 = self.emit(ty.clone(), Op::Slice { arg: pair, hi: w - 1, lo: 0 });
        let e1 = self.emit(ty.clone(), Op::Slice { arg: pair, hi: 2 * w - 1, lo: w });
        self.emit(ty.clone(), Op::Mux { cond: idx, then_val: e1, else_val: e0 })
    }

    pub(crate) fn pipe_item_at(&mut self, ix: usize, rsalt_q: ValueId) -> ValueId {
        let name = self.pipes[ix].name.clone();
        let ty = self.pipes[ix].ty.clone();
        let pair = self.pipes[ix].data_value.expect("an input pipe has a data value");
        let ridx = self.salt_idx(rsalt_q, format!("{}_ridx", name));
        let item = self.entry_of(pair, ridx, &ty);
        self.name_value_safe(item, format!("{}_item", name));
        self.pipes[ix].idx = Some(ridx);
        item
    }

    pub(crate) fn pack_entries(&mut self, e0: ValueId, e1: ValueId, ty: &Ty) -> ValueId {
        let pair = Ty::Array(Box::new(ty.clone()), 2);
        self.emit(pair, Op::Concat(vec![e1, e0]))
    }

    pub fn const_bits_of(&self, v: ValueId) -> Option<BitVal> {
        let def = &self.values[v.0 as usize];
        let w = def.ty.bit_width();
        match &def.op {
            Op::Const(b) => Some(if b.width() == w {
                b.clone()
            } else if b.width() < w {
                b.zext(w)
            } else {
                b.trunc(w)
            }),
            Op::Cast { arg } => self.const_bits_of(*arg).map(|b| {
                if b.width() == w {
                    b
                } else if b.width() < w {
                    b.zext(w)
                } else {
                    b.trunc(w)
                }
            }),
            Op::Concat(parts) => {
                let mut resolved = Vec::with_capacity(parts.len());
                for &p in parts {
                    resolved.push(self.const_bits_of(p)?);
                }
                Some(BitVal::concat(&resolved))
            }
            Op::Repeat { arg, times } => Some(self.const_bits_of(*arg)?.repeat(*times)),
            _ => None,
        }
    }

    pub fn const_of(&self, v: ValueId) -> Option<u128> {
        self.const_bits_of(v)?.to_u128()
    }

    pub fn emit_eq(&mut self, lhs: ValueId, rhs: ValueId) -> ValueId {
        self.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Eq, lhs, rhs })
    }

    pub fn pending_write(
        &mut self,
        mem_ix: usize,
        addr: ValueId,
        env: &Env,
    ) -> Option<(ValueId, ValueId)> {
        let mut answer: Option<(ValueId, ValueId)> = None;
        for slot in 0..self.mem_slots[mem_ix] {
            let (we_key, addr_key, data_key) = Self::mem_port_keys(&self.mems[mem_ix].name, slot);
            let Some(we) = env.get(&we_key).and_then(|b| b.value) else {
                continue;
            };
            if matches!(&self.values[we.0 as usize].op, Op::Const(c) if c.is_zero()) {
                continue;
            }
            let Some(waddr) = env.get(&addr_key).and_then(|b| b.value) else {
                continue;
            };
            let Some(wdata) = env.get(&data_key).and_then(|b| b.value) else {
                continue;
            };
            let hit = if addr == waddr {
                we
            } else {
                let same = self.emit_eq(addr, waddr);
                self.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: we, rhs: same })
            };
            answer = Some(match answer {
                None => (hit, wdata),
                Some((prev_hit, prev_data)) => {
                    let ty = self.ty_of(prev_data);
                    let data = self.emit(
                        ty,
                        Op::Mux { cond: hit, then_val: wdata, else_val: prev_data },
                    );
                    let any = self.emit(
                        Ty::BOOL,
                        Op::Bin { op: BinOp::Or, lhs: prev_hit, rhs: hit },
                    );
                    (any, data)
                }
            });
        }
        answer
    }

    fn extend_for_compare(&mut self, lhs: ValueId, rhs: ValueId) -> (ValueId, ValueId) {
        let lt = self.ty_of(lhs);
        let rt = self.ty_of(rhs);
        let common = comparison_operand_ty(&lt, &rt);
        let lhs = self.extend_to(lhs, &common);
        let rhs = self.extend_to(rhs, &common);
        (lhs, rhs)
    }

    fn extend_to(&mut self, value: ValueId, want: &Ty) -> ValueId {
        let have = self.ty_of(value);
        if have == *want {
            return value;
        }
        if let Op::Const(bits) = &self.values[value.0 as usize].op {
            let bits = bits.clone();
            let resized = if have.is_signed() {
                bits.sext(want.bit_width())
            } else {
                bits.zext(want.bit_width())
            };
            return self.emit_bits(want.clone(), resized);
        }
        let to = want.bit_width();
        let widened = if have.bit_width() == to {
            value
        } else if have.is_signed() {
            self.emit(have.with_width(to), Op::SExt { arg: value, to })
        } else {
            self.emit(have.with_width(to), Op::ZExt { arg: value, to })
        };
        if self.ty_of(widened) == *want {
            widened
        } else {
            self.emit(want.clone(), Op::Cast { arg: widened })
        }
    }
}

pub fn cast_hint_pub(have: &Ty, want: &Ty) -> String {
    cast_hint(have, want)
}

fn cast_hint(have: &Ty, want: &Ty) -> String {
    let hw = have.bit_width();
    let ww = want.bit_width();
    if hw < ww {
        if have.is_signed() {
            format!("widen with `@sext(x, {})` (or `@zext` for zero-extension)", ww)
        } else {
            format!("widen with `@zext(x, {})`", ww)
        }
    } else if hw > ww {
        format!("narrow with `@trunc(x, {})`", ww)
    } else if have.is_signed() != want.is_signed() {
        format!(
            "convert with `@{}(x)`",
            if want.is_signed() { "signed" } else { "unsigned" }
        )
    } else {
        format!("convert with `@cast(x)` to reach `{}`", want.display())
    }
}

// ---- Top-level Function & Process Lowering -------------------------------

pub fn lower_function(
    map: &SourceMap,
    funcs: &[HirFun],
    fun: &HirFun,
    sink: &mut DiagSink,
) -> Option<Module> {
    let errors_before = sink.error_mark();
    let mut low = Lowerer::new(map, funcs);
    low.push_locals(&fun.locals);
    let mut env: Env = Env::new();
    let mut out_ports: Vec<(PortId, String, String)> = Vec::new();

    for &(lid, dir) in &fun.params {
        let loc = &fun.locals[lid.0 as usize];
        let name = loc.name.clone();
        let rtl = loc.rtl_name.clone();
        let ty = loc.ty.clone();
        match dir {
            ParamDir::In => {
                let port_id = PortId(low.ports.len() as u32);
                low.ports.push(Port { name: name.clone(), dir: PortDir::In, ty: ty.clone() });
                let v = low.emit(ty.clone(), Op::Port(port_id));
                low.values[v.0 as usize].name = Some(name);
                env.insert(rtl, Binding::constant(v, ty));
            }
            ParamDir::Out => {
                let port_id = PortId(low.ports.len() as u32);
                low.ports.push(Port { name: name.clone(), dir: PortDir::Out, ty: ty.clone() });
                out_ports.push((port_id, rtl.clone(), name));
                env.insert(
                    rtl,
                    Binding { value: None, ty, is_output: true, is_mutable: false },
                );
            }
            ParamDir::InOut => {
                let in_port = PortId(low.ports.len() as u32);
                low.ports.push(Port { name: name.clone(), dir: PortDir::In, ty: ty.clone() });
                let back_port = PortId(low.ports.len() as u32);
                low.ports.push(Port {
                    name: format!("{}_out", name),
                    dir: PortDir::Out,
                    ty: ty.clone(),
                });
                let v = low.emit(ty.clone(), Op::Port(in_port));
                low.values[v.0 as usize].name = Some(name.clone());
                out_ports.push((back_port, rtl.clone(), name));
                env.insert(
                    rtl,
                    Binding { value: Some(v), ty, is_output: true, is_mutable: true },
                );
            }
        }
    }

    let ret_ctx = low.enter_return_ctx(fun.name.clone(), fun.return_ty.clone(), &mut env);
    if let (Some(ty), Some(ret_var)) = (&fun.return_ty, &ret_ctx.ret_var) {
        let port_name = if low.ports.iter().any(|p| p.name == "result") {
            "ret_out".to_string()
        } else {
            "result".to_string()
        };
        let port_id = PortId(low.ports.len() as u32);
        low.ports.push(Port { name: port_name, dir: PortDir::Out, ty: ty.clone() });
        out_ports.push((port_id, ret_var.clone(), "return value".to_string()));
    }

    if out_ports.is_empty() {
        sink.err_span(
            fun.span,
            "a function lowered to hardware needs at least one `out` parameter or `->` return type",
        );
        sink.push(
            Diag::error(fun.span, "no outputs")
                .with_note("write `-> u32` or `result: out u32` in the signature"),
        );
        low.leave_return_ctx();
        low.pop_locals();
        return None;
    }

    let lowered_ok = lower_stmts(&mut low, &fun.body, &mut env, sink);
    low.leave_return_ctx();
    low.pop_locals();
    lowered_ok?;

    if fun.return_ty.is_some() {
        let done_val = env.get(&ret_ctx.done_var).and_then(|b| b.value);
        if done_val != ret_ctx.done_true {
            sink.push(
                Diag::error(
                    fun.span,
                    format!("`{}` does not return a value on every path", fun.name),
                )
                .with_note("ensure every branch ends with `return <expr>`"),
            );
            return None;
        }
    }

    let mut drivers = Vec::new();
    for (port_id, key, display_name) in &out_ports {
        match env.get(key).and_then(|b| b.value) {
            Some(v) => drivers.push((*port_id, v)),
            None => {
                sink.err_span(fun.span, format!("output `{}` is never assigned", display_name));
                return None;
            }
        }
    }

    if sink.errored_since(errors_before) {
        return None;
    }

    Some(Module {
        calls: low.calls.into_iter().collect(),
        params: low.params,
        nets: Vec::new(),
        instances: Vec::new(),
        asserts: low.asserts,
        mems: Vec::new(),
        name: fun.name.clone(),
        ports: low.ports,
        values: low.values,
        drivers,
        regs: Vec::new(),
    })
}

pub fn lower_process(
    map: &SourceMap,
    funcs: &[HirFun],
    proc: &HirProcess,
    sink: &mut DiagSink,
) -> Option<Module> {
    let errors_before = sink.error_mark();
    let mut low = Lowerer::new(map, funcs);
    low.push_locals(&proc.locals);
    let mut env: Env = Env::new();
    low.declare_clock(&mut env);

    // Constant parameters (already evaluated by `sema`).
    low.params = proc.params.clone();

    // Pipe ports.
    for p in &proc.pipes {
        low.declare_pipe(p.name.clone(), p.ty.clone(), p.is_input);
    }

    let blocks = proc.body.iter().any(crate::ir_fsm::contains_barrier);

    // Memories (both direct and flattened from `state` containers).
    for m in &proc.mems {
        if m.kind == MemKind::BlockRam && !blocks {
            sink.push(
                Diag::error(
                    m.span,
                    "a `bram` read takes a cycle, and this process has no state to put it in",
                )
                .with_note(
                    "a `bram` belongs in a process that blocks, where `let x = mem[i]` is a state of its own; use `lutram` for an asynchronous read",
                ),
            );
            return None;
        }
        low.declare_memory(
            m.name.clone(),
            m.elem.clone(),
            m.len,
            m.kind,
            m.reset.clone(),
            &mut env,
        );
    }

    // Registers (both direct and flattened from `state` containers).
    let mut reg_names = Vec::with_capacity(proc.regs.len());
    let mut reg_tys = Vec::with_capacity(proc.regs.len());
    let mut reg_resets = Vec::with_capacity(proc.regs.len());
    for (ix, r) in proc.regs.iter().enumerate() {
        let held = low.emit(r.ty.clone(), Op::RegRead(ix as u32));
        low.values[held.0 as usize].name = Some(r.name.clone());
        env.insert(r.name.clone(), Binding::variable(held, r.ty.clone()));
        reg_names.push(r.name.clone());
        reg_tys.push(r.ty.clone());
        reg_resets.push(r.reset.clone());
    }
    low.set_reg_names(reg_names.clone());

    if blocks {
        return crate::ir_fsm::lower_blocking(
            proc, low, env, reg_names, reg_tys, reg_resets, sink,
        );
    }

    // ---- Nonblocking Elastic Process -------------------------------------
    let mut generated: Vec<Reg> = Vec::new();
    let done: Option<ValueId> = if proc.repeats {
        None
    } else {
        let ix = reg_names.len() + generated.len();
        let d = low.emit(Ty::BOOL, Op::RegRead(ix as u32));
        low.values[d.0 as usize].name = Some("done".to_string());
        let one = low.emit_const(Ty::BOOL, 1);
        generated.push(Reg {
            name: "done".to_string(),
            ty: Ty::BOOL,
            reset: BitVal::zero(1),
            next: one,
        });
        Some(d)
    };
    let running: Option<ValueId> = done.map(|d| low.logical_not(d));

    for ix in 0..low.pipes.len() {
        if !low.pipes[ix].is_input {
            continue;
        }
        let ty = low.pipes[ix].ty.clone();
        let pname = low.pipes[ix].name.clone();
        let slot = reg_names.len() + generated.len();
        let rsalt_q = low.emit(SALT, Op::RegRead(slot as u32));
        low.name_value_safe(rsalt_q, format!("{}_rsalt_q", pname));
        generated.push(Reg {
            name: format!("{}_rsalt_q", pname),
            ty: SALT,
            reset: BitVal::zero(SALT.bit_width()),
            next: rsalt_q,
        });
        low.pipes[ix].salt_reg = Some(slot);

        let ridx = low.salt_idx(rsalt_q, format!("{}_ridx", pname));
        let pair = low.pipes[ix].data_value.expect("input pipe data");
        let item = low.entry_of(pair, ridx, &ty);
        low.name_value_safe(item, format!("{}_item", pname));
        low.pipes[ix].item = Some(item);
        low.pipes[ix].idx = Some(ridx);
    }

    for ix in 0..low.pipes.len() {
        if low.pipes[ix].is_input {
            continue;
        }
        let ty = low.pipes[ix].ty.clone();
        let pname = low.pipes[ix].name.clone();
        let base = reg_names.len() + generated.len();
        let e0 = low.emit(ty.clone(), Op::RegRead(base as u32));
        low.name_value_safe(e0, format!("{}_e0", pname));
        let e1 = low.emit(ty.clone(), Op::RegRead((base + 1) as u32));
        low.name_value_safe(e1, format!("{}_e1", pname));
        let wsalt_q = low.emit(SALT, Op::RegRead((base + 2) as u32));
        low.name_value_safe(wsalt_q, format!("{}_wsalt_q", pname));
        generated.push(Reg {
            name: format!("{}_e0", pname),
            ty: ty.clone(),
            reset: BitVal::zero(ty.bit_width()),
            next: e0,
        });
        generated.push(Reg {
            name: format!("{}_e1", pname),
            ty: ty.clone(),
            reset: BitVal::zero(ty.bit_width()),
            next: e1,
        });
        generated.push(Reg {
            name: format!("{}_wsalt_q", pname),
            ty: SALT,
            reset: BitVal::zero(SALT.bit_width()),
            next: wsalt_q,
        });
        let full = low.pipe_full(ix, wsalt_q);
        let accept = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: full });
        low.name_value_safe(accept, format!("{}_room", pname));
        low.pipes[ix].fired = Some(narrow_to_path(&mut low, accept, running));
        low.pipes[ix].slot_reg = Some(base);
    }

    for ix in 0..low.pipes.len() {
        if !low.pipes[ix].is_input {
            continue;
        }
        let slot = low.pipes[ix].salt_reg.expect("input pipe rsalt");
        let rsalt_q = low.emit(SALT, Op::RegRead(slot as u32));
        let empty = low.pipe_empty(ix, rsalt_q);
        let offered = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: empty });
        let fired = narrow_to_path(&mut low, offered, running);
        low.values[fired.0 as usize].name = Some(format!("{}_xfer", low.pipes[ix].name));
        low.pipes[ix].fired = Some(fired);
    }

    lower_stmts(&mut low, &proc.body, &mut env, sink)?;
    if let Some(r) = running {
        for ix in 0..low.asserts.len() {
            let cond = low.asserts[ix].cond;
            let stopped = low.logical_not(r);
            low.asserts[ix].cond =
                low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: stopped, rhs: cond });
        }
    }
    low.stop_writes = running;
    low.settle_memories(&env);

    let mut drivers = Vec::new();
    for ix in 0..low.pipes.len() {
        let pipe = low.pipes[ix].clone();
        if pipe.is_input {
            let claimed = low.pipe_transfer(ix);
            low.name_value_safe(claimed, format!("{}_take", pipe.name));
            let slot = pipe.salt_reg.expect("input pipe rsalt");
            let rsalt_q = low.emit(SALT, Op::RegRead(slot as u32));
            let ridx = pipe.idx.expect("input pipe ridx");
            let next = low.salt_next(rsalt_q, ridx, claimed);
            generated[slot - reg_names.len()].next = next;
            drivers.push((pipe.rsalt_port, rsalt_q));
            continue;
        }
        let base = pipe.slot_reg.expect("output pipe slot");
        let e0 = low.emit(pipe.ty.clone(), Op::RegRead(base as u32));
        let e1 = low.emit(pipe.ty.clone(), Op::RegRead((base + 1) as u32));
        let wsalt_q = low.emit(SALT, Op::RegRead((base + 2) as u32));
        let sent = pipe.sent.unwrap_or(e0);
        let push = low.pipe_transfer(ix);
        low.name_value_safe(push, format!("{}_push", pipe.name));

        let widx = low.salt_idx(wsalt_q, format!("{}_widx", pipe.name));
        let not_widx = low.logical_not(widx);
        let to_e0 = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: push, rhs: not_widx });
        let to_e1 = low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: push, rhs: widx });
        let e0_next =
            low.emit(pipe.ty.clone(), Op::Mux { cond: to_e0, then_val: sent, else_val: e0 });
        let e1_next =
            low.emit(pipe.ty.clone(), Op::Mux { cond: to_e1, then_val: sent, else_val: e1 });
        let wsalt_next = low.salt_next(wsalt_q, widx, push);

        let idx = base - reg_names.len();
        generated[idx].next = e0_next;
        generated[idx + 1].next = e1_next;
        generated[idx + 2].next = wsalt_next;

        let pair = low.pack_entries(e0, e1, &pipe.ty);
        drivers.push((pipe.wsalt_port, wsalt_q));
        drivers.push((pipe.data_port, pair));
    }

    let mut regs = Vec::new();
    for (ix, name) in reg_names.iter().enumerate() {
        let next = env
            .get(name)
            .and_then(|b| b.value)
            .expect("register is bound at declaration");
        let next = match done {
            None => next,
            Some(d) => {
                let held = low.emit(reg_tys[ix].clone(), Op::RegRead(ix as u32));
                low.emit(
                    reg_tys[ix].clone(),
                    Op::Mux { cond: d, then_val: held, else_val: next },
                )
            }
        };
        regs.push(Reg {
            name: name.clone(),
            ty: reg_tys[ix].clone(),
            reset: reg_resets[ix].clone(),
            next,
        });
    }
    regs.extend(generated);
    low.pop_locals();

    if sink.errored_since(errors_before) {
        return None;
    }

    Some(Module {
        calls: low.calls.into_iter().collect(),
        params: low.params,
        nets: Vec::new(),
        instances: Vec::new(),
        asserts: low.asserts,
        mems: low.mems,
        name: proc.name.clone(),
        ports: low.ports,
        values: low.values,
        drivers,
        regs,
    })
}

// ---- Statement Lowering --------------------------------------------------

pub fn lower_stmt_pub(
    low: &mut Lowerer,
    stmt: &HirStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    lower_stmt(low, stmt, env, sink)
}

fn lower_guarded_by_return(
    low: &mut Lowerer,
    done_val: ValueId,
    ctx: &ReturnCtx,
    env: &mut Env,
    sink: &mut DiagSink,
    run_rest: impl FnOnce(&mut Lowerer, &mut Env, &mut DiagSink) -> Option<()>,
) -> Option<()> {
    let done_true = ctx.done_true.expect("guarded return has done_true");
    let done_false = ctx.done_false.expect("guarded return has done_false");
    let base = low.mem_slot_counts();
    let returned_env = env.clone();
    let mut cont_env = env.clone();
    if let Some(b) = cont_env.get_mut(&ctx.done_var) {
        b.value = Some(done_false);
    }

    let depth = low.push_cond(done_val, false);
    let ok = run_rest(low, &mut cont_env, sink);
    low.pop_path(depth);
    let cont_n = low.mem_slot_counts();

    let names: Vec<String> = env.keys().filter(|k| !k.contains('#')).cloned().collect();
    for name in names {
        if name == ctx.done_var {
            let cont_done = cont_env.get(&name).and_then(|b| b.value);
            let merged_done = if cont_done == Some(done_true) {
                done_true
            } else if cont_done == Some(done_false) || cont_done.is_none() {
                done_val
            } else {
                low.emit(
                    Ty::BOOL,
                    Op::Bin { op: BinOp::Or, lhs: done_val, rhs: cont_done.unwrap() },
                )
            };
            if let Some(b) = env.get_mut(&name) {
                b.value = Some(merged_done);
            }
            continue;
        }
        let old = returned_env.get(&name).and_then(|b| b.value);
        let new = cont_env.get(&name).and_then(|b| b.value);
        match (old, new) {
            (Some(o), Some(n)) if o == n => {}
            (Some(o), Some(n)) => {
                let effective_old = match low.values[o.0 as usize].op {
                    Op::Mux { cond, then_val, .. } if cond == done_val => then_val,
                    _ => o,
                };
                let ty = low.ty_of(effective_old);
                let merged = if effective_old == n {
                    effective_old
                } else {
                    low.emit(
                        ty,
                        Op::Mux { cond: done_val, then_val: effective_old, else_val: n },
                    )
                };
                if let Some(b) = env.get_mut(&name) {
                    b.value = Some(merged);
                }
            }
            (None, Some(n)) => {
                if let Some(b) = env.get_mut(&name) {
                    b.value = Some(n);
                }
            }
            _ => {}
        }
    }
    low.join_write_slots(done_val, &base, &returned_env, &base, &cont_env, &cont_n, env);
    ok
}

pub fn lower_stmts(
    low: &mut Lowerer,
    stmts: &[HirStmt],
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let mut all_ok = true;
    for (ix, stmt) in stmts.iter().enumerate() {
        if let Some(ctx) = low.return_stack.last().cloned()
            && let (Some(done_true), Some(done_false)) = (ctx.done_true, ctx.done_false)
        {
            let cur_done = env.get(&ctx.done_var).and_then(|b| b.value);
            if cur_done == Some(done_true) {
                break;
            }
            if let Some(done_val) = cur_done
                && done_val != done_false
            {
                let rest_ok = lower_guarded_by_return(
                    low,
                    done_val,
                    &ctx,
                    env,
                    sink,
                    |low, env, sink| lower_stmts(low, &stmts[ix..], env, sink),
                )
                .is_some();
                all_ok = all_ok && rest_ok;
                break;
            }
        }
        let ok = lower_stmt(low, stmt, env, sink).is_some();
        all_ok = all_ok && ok;
    }
    if all_ok { Some(()) } else { None }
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

fn lower_stmt(
    low: &mut Lowerer,
    stmt: &HirStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let depth = low.push_anchor(stmt_span(stmt));
    let res = lower_stmt_at(low, stmt, env, sink);
    low.pop_anchor(depth);
    res
}

fn lower_stmt_at(
    low: &mut Lowerer,
    stmt: &HirStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    match stmt {
        HirStmt::Bind { local, init, .. } => {
            let val = lower_expr(low, init, env, sink)?;
            let rtl = low.local_rtl_name(*local).to_string();
            let is_mut = low.local_meta(*local).is_mutable;
            let ty = low.ty_of(val);
            low.name_value_fresh(val, rtl.clone());
            env.insert(
                rtl,
                Binding { value: Some(val), ty, is_output: false, is_mutable: is_mut },
            );
            Some(())
        }

        HirStmt::TryRecv { val, ok, pipe, .. } => {
            lower_pipe_read_pair(low, *pipe, false, *val, *ok, env, sink)
        }

        HirStmt::Peek { val, ok, pipe, .. } => {
            lower_pipe_read_pair(low, *pipe, true, *val, *ok, env, sink)
        }

        HirStmt::BlockingSend { pipe, value, .. } => {
            if !low.in_pipeline {
                sink.err_span(
                    low.here(),
                    "blocking `@send` reached combinational lowering without a state",
                );
                return None;
            }
            let ix = pipe.0 as usize;
            let pname = low.pipes[ix].name.clone();
            low.claim_transfer(&pname, low.pipes[ix].used, false, sink)?;
            let v = lower_expr(low, value, env, sink)?;
            let (_, path) = low.request_pipe_on_path(ix, Some(v));
            let waited = low.pipes[ix].waits;
            let before = low.pipes[ix].wait_guard;
            low.pipes[ix].wait_guard = low.union_transfer_guard(waited, before, path);
            low.pipes[ix].waits = true;
            Some(())
        }

        HirStmt::BlockingRecv { .. } => {
            sink.err_span(
                low.here(),
                "blocking `@rcv` reached combinational lowering without a state",
            );
            None
        }

        HirStmt::PriorityEnc { is_last, mask, idx, found, .. } => {
            lower_priority_enc(low, *is_last, mask, *idx, *found, env, sink)
        }

        HirStmt::TryCast {
            enum_ty,
            all_covered,
            valid_discriminants,
            arg,
            val,
            valid,
            ..
        } => {
            let arg_id = lower_expr(low, arg, env, sink)?;
            let valid_val = if *all_covered {
                low.emit_const(Ty::BOOL, 1)
            } else {
                let one = low.emit_const(Ty::BOOL, 1);
                let zero = low.emit_const(Ty::BOOL, 0);
                low.emit(
                    Ty::BOOL,
                    Op::Case {
                        scrutinee: arg_id,
                        arms: vec![(valid_discriminants.clone(), one)],
                        default: zero,
                    },
                )
            };
            let enum_val = low.emit(enum_ty.clone(), Op::Cast { arg: arg_id });
            if let Some(lid) = val {
                let rtl = low.local_rtl_name(*lid).to_string();
                let is_mut = low.local_meta(*lid).is_mutable;
                low.name_value_safe(enum_val, rtl.clone());
                env.insert(
                    rtl,
                    Binding {
                        value: Some(enum_val),
                        ty: enum_ty.clone(),
                        is_output: false,
                        is_mutable: is_mut,
                    },
                );
            }
            if let Some(lid) = valid {
                let rtl = low.local_rtl_name(*lid).to_string();
                let is_mut = low.local_meta(*lid).is_mutable;
                low.name_value_safe(valid_val, rtl.clone());
                env.insert(
                    rtl,
                    Binding {
                        value: Some(valid_val),
                        ty: Ty::BOOL,
                        is_output: false,
                        is_mutable: is_mut,
                    },
                );
            }
            Some(())
        }

        HirStmt::CallMulti { fun, args, dests, assign_dest, span } => {
            crate::ir_match::inline_call_multi(
                low,
                *fun,
                args,
                dests,
                assign_dest.as_ref(),
                *span,
                env,
                sink,
            )
        }

        HirStmt::StateCallStmt { .. } => {
            sink.push(
                Diag::error(
                    low.here(),
                    "internal error: unflattened `state` method call reached IR lowering",
                )
                .as_internal(),
            );
            None
        }

        HirStmt::Assign { lvalue, rvalue, .. } => {
            let val = lower_expr(low, rvalue, env, sink)?;
            lower_lvalue_write(low, lvalue, val, env, sink)
        }

        HirStmt::EffectExpr { expr, .. } => {
            lower_expr(low, expr, env, sink)?;
            Some(())
        }

        HirStmt::If { cond, then_body, else_body, .. } => {
            let cond_id = lower_expr(low, cond, env, sink)?;
            let base = low.mem_slot_counts();

            let mut then_env = env.clone();
            let depth = low.push_cond(cond_id, true);
            lower_stmts(low, then_body, &mut then_env, sink)?;
            low.pop_path(depth);
            let then_n = low.mem_slot_counts();

            low.set_mem_slot_counts(&base);
            let mut else_env = env.clone();
            if !else_body.is_empty() {
                let depth = low.push_cond(cond_id, false);
                lower_stmts(low, else_body, &mut else_env, sink)?;
                low.pop_path(depth);
            }
            let else_n = low.mem_slot_counts();

            let names: Vec<String> = env.keys().filter(|k| !k.contains('#')).cloned().collect();
            for name in names {
                let t = then_env.get(&name).and_then(|b| b.value);
                let e = else_env.get(&name).and_then(|b| b.value);
                let merged = match (t, e) {
                    (Some(t), Some(e)) if t == e => Some(t),
                    (Some(t), Some(e)) => {
                        let tt = low.ty_of(t);
                        if tt == Ty::BOOL
                            && low.const_of(t) == Some(1)
                            && low.const_of(e) == Some(0)
                        {
                            Some(cond_id)
                        } else if tt == Ty::BOOL
                            && low.const_of(t) == Some(0)
                            && low.const_of(e) == Some(1)
                        {
                            Some(low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: cond_id }))
                        } else {
                            Some(low.emit(
                                tt,
                                Op::Mux { cond: cond_id, then_val: t, else_val: e },
                            ))
                        }
                    }
                    (Some(_), None) | (None, Some(_)) => {
                        sink.err_span(
                            low.here(),
                            format!("`{}` is assigned on only one branch of this `if`", name),
                        );
                        sink.push(
                            Diag::error(low.here(), "incomplete assignment").with_note(
                                "combinational logic has no memory, so every branch must assign it; add an `else`",
                            ),
                        );
                        return None;
                    }
                    (None, None) => None,
                };
                if let Some(v) = merged
                    && let Some(b) = env.get_mut(&name)
                {
                    b.value = Some(v);
                }
            }
            low.join_write_slots(cond_id, &base, &then_env, &then_n, &else_env, &else_n, env);
            Some(())
        }

        HirStmt::Match { scrutinee, tag_hi, tag_lo, tag_width, arms, span } => {
            crate::ir_match::lower_match(
                low, scrutinee, *tag_hi, *tag_lo, *tag_width, arms, *span, env, sink,
            )
        }

        HirStmt::For { binding, lo, hi, body, .. } => {
            let rtl = low.local_rtl_name(*binding).to_string();
            for i in *lo..*hi {
                let mut iter_env = env.clone();
                let w = bits_for(i);
                let v = low.emit_const(Ty::UInt(w), i);
                iter_env.insert(rtl.clone(), Binding::constant(v, Ty::UInt(w)));
                lower_stmts(low, body, &mut iter_env, sink)?;
                for (k, b) in iter_env {
                    if k != rtl && env.contains_key(&k) {
                        env.insert(k, b);
                    }
                }
            }
            Some(())
        }

        HirStmt::Return { value, .. } => {
            let Some(ctx) = low.return_stack.last().cloned() else {
                return Some(());
            };
            match (&ctx.ret_ty, value) {
                (Some(_), Some(e)) => {
                    let ret_var = ctx.ret_var.as_ref().expect("ret_var");
                    let val = lower_expr(low, e, env, sink)?;
                    if let Some(b) = env.get_mut(ret_var) {
                        b.value = Some(val);
                    }
                    if let Some(b) = env.get_mut(&ctx.done_var) {
                        b.value = ctx.done_true;
                    }
                    Some(())
                }
                (None, None) => {
                    let (dt, _, done_var) = low.ensure_return_done(env);
                    if let Some(b) = env.get_mut(&done_var) {
                        b.value = Some(dt);
                    }
                    Some(())
                }
                _ => Some(()),
            }
        }

        HirStmt::Assert { cond, message, is_fatal, .. } => {
            let c = lower_expr(low, cond, env, sink)?;
            low.add_assert(c, message.clone(), *is_fatal);
            Some(())
        }

        HirStmt::Break { .. } => {
            sink.push(
                Diag::error(low.here(), "there is nothing here to `break` out of").with_note(
                    "`break` stops a `loop` that blocks, by leaving its state machine. A loop with no `@rcv` or `@send` is the per-cycle form and has no states; a linear body already runs once and stops",
                ),
            );
            None
        }

        HirStmt::Loop { .. } => {
            sink.push(
                Diag::error(
                    low.here(),
                    "a `loop` needs a `process` that blocks, so its repetition has a cycle to spend",
                )
                .with_note(
                    "a `fun` and a `sequence` settle once; a process with no `@rcv`/`@send` has no states to come back to",
                ),
            );
            None
        }
    }
}

fn lower_pipe_read_pair(
    low: &mut Lowerer,
    pipe: PipeId,
    is_peek: bool,
    val_lid: Option<LocalId>,
    ok_lid: Option<LocalId>,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let ix = pipe.0 as usize;
    let pname = low.pipes[ix].name.clone();
    let ty = low.pipes[ix].ty.clone();
    let item = low.pipes[ix].item.expect("input pipe item");
    let got = if is_peek {
        if low.in_pipeline {
            low.pipes[ix]
                .fired
                .expect("a sequence's nonblocking input has its `present`")
        } else {
            let slot = low.pipes[ix]
                .salt_reg
                .expect("an input pipe has an rsalt register");
            let rsalt_q = low.emit(SALT, Op::RegRead(slot as u32));
            let empty = low.pipe_empty(ix, rsalt_q);
            let v = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: empty });
            low.name_value_safe(v, format!("{}_present", pname));
            v
        }
    } else {
        low.claim_transfer(&pname, low.pipes[ix].used, true, sink)?;
        low.request_pipe(ix, None)
    };
    if let Some(lid) = val_lid {
        let rtl = low.local_rtl_name(lid).to_string();
        let is_mut = low.local_meta(lid).is_mutable;
        env.insert(
            rtl,
            Binding { value: Some(item), ty, is_output: false, is_mutable: is_mut },
        );
    }
    if let Some(lid) = ok_lid {
        let rtl = low.local_rtl_name(lid).to_string();
        let is_mut = low.local_meta(lid).is_mutable;
        env.insert(
            rtl,
            Binding { value: Some(got), ty: Ty::BOOL, is_output: false, is_mutable: is_mut },
        );
    }
    Some(())
}

// ---- Lvalue Write & Memory Access ----------------------------------------

pub fn lower_lvalue_write(
    low: &mut Lowerer,
    lv: &HirLvalue,
    rval: ValueId,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    match &lv.base {
        HirLvalueBase::Mem(HirMemRef::Direct(mid)) => {
            let ix = mid.0 as usize;
            let Some((first, rest)) = lv.steps.split_first() else {
                sink.err_span(lv.span, "storage is written one element at a time");
                return None;
            };
            let addr = match first {
                HirLvalueStep::DynIndex { index, .. } => lower_expr(low, index, env, sink)?,
                HirLvalueStep::ConstIndex { index, .. } => {
                    low.emit_const(Ty::UInt(low.mems[ix].addr_width), *index as u128)
                }
                HirLvalueStep::Field { .. } => {
                    sink.err_span(lv.span, "storage has no fields");
                    return None;
                }
            };
            if rest.is_empty() {
                put_mem_write(low, ix, addr, rval, env);
                return Some(());
            }
            let elem = low.mems[ix].elem.clone();
            let old = lower_mem_read_at(low, ix, addr, env);
            let merged = splice_hir_steps(low, &elem, Some(old), rest, rval, lv.span, env, sink)?;
            put_mem_write(low, ix, addr, merged, env);
            Some(())
        }
        HirLvalueBase::Local(lid) => {
            let key = low.local_rtl_name(*lid).to_string();
            let current = env.get(&key).and_then(|b| b.value);
            let new_val = splice_hir_steps(
                low,
                &lv.base_ty,
                current,
                &lv.steps,
                rval,
                lv.span,
                env,
                sink,
            )?;
            if let Some(b) = env.get_mut(&key) {
                b.value = Some(new_val);
            }
            Some(())
        }
        HirLvalueBase::Reg(rid) => {
            let key = low.reg_name(*rid).to_string();
            let current = env.get(&key).and_then(|b| b.value);
            let new_val = splice_hir_steps(
                low,
                &lv.base_ty,
                current,
                &lv.steps,
                rval,
                lv.span,
                env,
                sink,
            )?;
            if let Some(b) = env.get_mut(&key) {
                b.value = Some(new_val);
            }
            Some(())
        }
        HirLvalueBase::StateField { .. } | HirLvalueBase::Mem(HirMemRef::StateField { .. }) => {
            sink.push(
                Diag::error(lv.span, "internal error: unflattened `state` lvalue reached IR lowering")
                    .as_internal(),
            );
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn splice_hir_steps(
    low: &mut Lowerer,
    base_ty: &Ty,
    current: Option<ValueId>,
    steps: &[HirLvalueStep],
    mut value: ValueId,
    span: Span,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let mut offset = 0u32;
    let mut range: Option<(u32, u32)> = None;
    let mut dynamic: Option<(ValueId, Ty, u32)> = None;

    for step in steps {
        match step {
            HirLvalueStep::Field { hi, lo, .. } => {
                range = Some((offset + hi, offset + lo));
                offset += lo;
            }
            HirLvalueStep::ConstIndex { index, elem_ty } => {
                let w = elem_ty.bit_width();
                range = Some((offset + (index + 1) * w - 1, offset + index * w));
                offset += index * w;
            }
            HirLvalueStep::DynIndex { index, elem_ty, len } => {
                let idx = lower_expr(low, index, env, sink)?;
                if let Some(k) = low.const_of(idx) {
                    if k >= *len as u128 {
                        sink.push(
                            Diag::error(
                                span,
                                format!("element {} is out of bounds for array of length {}", k, len),
                            )
                            .with_note(format!("it has {} element(s), indexed from 0", len)),
                        );
                        return None;
                    }
                    let w = elem_ty.bit_width();
                    let k = k as u32;
                    range = Some((offset + (k + 1) * w - 1, offset + k * w));
                    offset += k * w;
                } else {
                    dynamic = Some((idx, elem_ty.clone(), *len));
                }
            }
        }
    }

    if let Some((idx, elem, n)) = dynamic {
        let array_ty = Ty::Array(Box::new(elem.clone()), n);
        let w = elem.bit_width();
        let Some(cur) = current else {
            sink.err_span(span, "assigned an element before this variable has a value");
            return None;
        };
        let whole = match range {
            None => cur,
            Some((hi, lo)) => low.emit(array_ty.clone(), Op::Slice { arg: cur, hi, lo }),
        };
        let cmp_ty =
            Ty::UInt(low.ty_of(idx).bit_width().max(bits_for(n.saturating_sub(1) as u128)));
        let idx = low.extend_to(idx, &cmp_ty);
        let mut parts = Vec::with_capacity(n as usize);
        for k in (0..n).rev() {
            let old_k =
                low.emit(elem.clone(), Op::Slice { arg: whole, hi: (k + 1) * w - 1, lo: k * w });
            let konst = low.emit_const(cmp_ty.clone(), k as u128);
            let hit = low.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Eq, lhs: idx, rhs: konst });
            parts.push(low.emit(
                elem.clone(),
                Op::Mux { cond: hit, then_val: value, else_val: old_k },
            ));
        }
        value = low.emit(array_ty, Op::Concat(parts));
    }

    let new_base = match range {
        None => value,
        Some((hi, lo)) => {
            let Some(cur) = current else {
                sink.err_span(span, "assigned a field before this variable has a value");
                return None;
            };
            let total = base_ty.bit_width();
            let mut parts = Vec::new();
            if hi + 1 < total {
                parts.push(low.emit(
                    Ty::UInt(total - hi - 1),
                    Op::Slice { arg: cur, hi: total - 1, lo: hi + 1 },
                ));
            }
            parts.push(value);
            if lo > 0 {
                parts.push(low.emit(Ty::UInt(lo), Op::Slice { arg: cur, hi: lo - 1, lo: 0 }));
            }
            low.emit(base_ty.clone(), Op::Concat(parts))
        }
    };
    Some(new_base)
}

pub fn lower_mem_read_at(low: &mut Lowerer, ix: usize, addr: ValueId, env: &Env) -> ValueId {
    let elem = low.mems[ix].elem.clone();
    let in_range = low.address_in_bounds(ix, addr);
    let array = low.emit(elem.clone(), Op::MemRead { mem: ix as u32, addr });
    let answer = match low.pending_write(ix, addr, env) {
        None => array,
        Some((hit, wdata))
            if matches!(&low.values[hit.0 as usize].op, Op::Const(c) if c.is_one()) =>
        {
            wdata
        }
        Some((hit, wdata)) => {
            low.emit(elem.clone(), Op::Mux { cond: hit, then_val: wdata, else_val: array })
        }
    };
    low.guarded_read(in_range, answer, &elem)
}

pub fn put_mem_write(low: &mut Lowerer, ix: usize, addr: ValueId, value: ValueId, env: &mut Env) {
    let (name, addr_width) = (low.mems[ix].name.clone(), low.mems[ix].addr_width);
    let elem = low.mems[ix].elem.clone();
    let one = low.emit_const(Ty::BOOL, 1);
    let slot = low.mem_slots(ix);
    low.set_mem_slots(ix, slot + 1);
    let (we_key, addr_key, data_key) = Lowerer::mem_port_keys(&name, slot);
    env.insert(we_key, Binding::constant(one, Ty::BOOL));
    env.insert(addr_key, Binding::constant(addr, Ty::UInt(addr_width)));
    env.insert(data_key, Binding::constant(value, elem));
}

// ---- Expression Lowering -------------------------------------------------

pub fn lower_expr(
    low: &mut Lowerer,
    expr: &HirExpr,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let depth = low.push_anchor(expr.span);
    let res = lower_expr_at(low, expr, env, sink);
    low.pop_anchor(depth);
    res
}

fn lower_expr_at(
    low: &mut Lowerer,
    expr: &HirExpr,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    match &expr.kind {
        HirExprKind::Const(cv) => match cv {
            ConstVal::Typed { ty, bits } => Some(low.emit_bits(ty.clone(), bits.clone())),
            ConstVal::UnsizedInt { .. } => {
                let bits = match cv.coerce_unsized_to(&expr.ty) {
                    Some(b) => b,
                    None => match cv.provisional_typed() {
                        Ok((_, b)) => b,
                        Err(msg) => {
                            sink.err_span(expr.span, msg);
                            return None;
                        }
                    },
                };
                Some(low.emit_bits(expr.ty.clone(), bits))
            }
        },

        HirExprKind::Uninit => Some(low.emit_bits(expr.ty.clone(), BitVal::zero(expr.ty.bit_width()))),

        HirExprKind::Local(lid) => {
            let rtl = low.local_rtl_name(*lid);
            match env.get(rtl).and_then(|b| b.value) {
                Some(v) => Some(v),
                None => {
                    sink.err_span(
                        expr.span,
                        format!("`{}` is read before it has been assigned", low.local_name(*lid)),
                    );
                    None
                }
            }
        }

        HirExprKind::Reg(rid) => {
            let rname = low.reg_name(*rid);
            match env.get(rname).and_then(|b| b.value) {
                Some(v) => Some(v),
                None => {
                    sink.err_span(expr.span, format!("register `{}` is not in scope", rname));
                    None
                }
            }
        }

        HirExprKind::MemRead { mem: HirMemRef::Direct(mid), index } => {
            let ix = mid.0 as usize;
            if !low.mems[ix].kind.reads_async() {
                let where_it_goes = if low.in_pipeline {
                    "bind it on its own line (`let x = mem[i]`) and put a `|||` after it so the read finishes across the stage cut"
                } else {
                    "bind `let x = mem[i]` as a statement of its own so the scheduler can give it a state"
                };
                sink.push(
                    Diag::error(
                        expr.span,
                        format!(
                            "a read of `bram` `{}` takes a cycle, so it cannot sit inside an expression",
                            low.mems[ix].name
                        ),
                    )
                    .with_note(where_it_goes),
                );
                return None;
            }
            let addr = lower_expr(low, index, env, sink)?;
            Some(lower_mem_read_at(low, ix, addr, env))
        }

        HirExprKind::Bin { op, lhs, rhs } => {
            let mut l = lower_expr(low, lhs, env, sink)?;
            let mut r = lower_expr(low, rhs, env, sink)?;
            if *op == BinOp::Mul {
                let w = expr.ty.bit_width();
                let lt = low.ty_of(l);
                let rt = low.ty_of(r);
                l = low.extend_to(l, &lt.with_width(w));
                r = low.extend_to(r, &rt.with_width(w));
            }
            Some(low.emit(expr.ty.clone(), Op::Bin { op: *op, lhs: l, rhs: r }))
        }

        HirExprKind::Pow { .. } => {
            sink.push(
                Diag::error(
                    expr.span,
                    "exponentiation `**` is only supported for compile-time constants",
                )
                .with_note("hardware has no general `**` operator; compute power-of-two shifts with `1 << n` or evaluate in a `const`"),
            );
            None
        }

        HirExprKind::Cmp { op, lhs, rhs } => {
            let l = lower_expr(low, lhs, env, sink)?;
            let r = lower_expr(low, rhs, env, sink)?;
            let (l, r) = low.extend_for_compare(l, r);
            Some(low.emit(Ty::BOOL, Op::Cmp { op: *op, lhs: l, rhs: r }))
        }

        HirExprKind::Un { op, arg } => {
            let a = lower_expr(low, arg, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::Un { op: *op, arg: a }))
        }

        HirExprKind::Slice { arg, hi, lo } => {
            let a = lower_expr(low, arg, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::Slice { arg: a, hi: *hi, lo: *lo }))
        }

        HirExprKind::Field { base, hi, lo } => {
            let b = lower_expr(low, base, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::Slice { arg: b, hi: *hi, lo: *lo }))
        }

        HirExprKind::DynSlice { arg, base, width } => {
            let a = lower_expr(low, arg, env, sink)?;
            let b = lower_expr(low, base, env, sink)?;
            let arg_w = low.ty_of(a).bit_width();
            if let Some(lo) = low.const_of(b) {
                if lo + (*width as u128) > arg_w as u128 {
                    sink.err_span(
                        expr.span,
                        format!(
                            "`@slice` at base {} with width {} runs past the end of {}-bit value",
                            lo, width, arg_w
                        ),
                    );
                    return None;
                }
                let lo = lo as u32;
                return Some(low.emit(
                    expr.ty.clone(),
                    Op::Slice { arg: a, hi: lo + *width - 1, lo },
                ));
            }
            Some(low.emit(expr.ty.clone(), Op::DynSlice { arg: a, base: b, width: *width }))
        }

        HirExprKind::ArrayIndex { base, index, elem_ty, len } => {
            let b = lower_expr(low, base, env, sink)?;
            let idx = lower_expr(low, index, env, sink)?;
            let w = elem_ty.bit_width();
            if let Some(k) = low.const_of(idx) {
                if k >= *len as u128 {
                    sink.push(
                        Diag::error(
                            expr.span,
                            format!(
                                "element {} is out of bounds for `{}`",
                                k,
                                low.ty_of(b).display()
                            ),
                        )
                        .with_note(format!("it has {} element(s), indexed from 0", len)),
                    );
                    return None;
                }
                let k = k as u32;
                return Some(low.emit(
                    elem_ty.clone(),
                    Op::Slice { arg: b, hi: (k + 1) * w - 1, lo: k * w },
                ));
            }

            let idx_ty = low.ty_of(idx);
            let idx_w = idx_ty.bit_width();
            let addr_w = u32::BITS - ((*len) * w - 1).leading_zeros();
            let index_can_leave = idx_w >= 128 || (1u128 << idx_w) > *len as u128;
            let in_bounds = index_can_leave.then(|| {
                let limit = low.emit_const(idx_ty.clone(), *len as u128);
                let (lhs, rhs) = low.extend_for_compare(idx, limit);
                low.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Lt, lhs, rhs })
            });
            let wide = match idx_w.cmp(&addr_w) {
                std::cmp::Ordering::Equal => idx,
                std::cmp::Ordering::Less => low.emit(Ty::UInt(addr_w), Op::ZExt { arg: idx, to: addr_w }),
                std::cmp::Ordering::Greater => {
                    low.emit(Ty::UInt(addr_w), Op::Trunc { arg: idx, to: addr_w })
                }
            };
            let scaled = if w.is_power_of_two() {
                let shift = low.emit_const(Ty::UInt(addr_w), w.trailing_zeros() as u128);
                low.emit(Ty::UInt(addr_w), Op::Bin { op: BinOp::Shl, lhs: wide, rhs: shift })
            } else {
                let width = low.emit_const(Ty::UInt(addr_w), w as u128);
                low.emit(Ty::UInt(addr_w), Op::Bin { op: BinOp::Mul, lhs: wide, rhs: width })
            };
            let picked = low.emit(elem_ty.clone(), Op::DynSlice { arg: b, base: scaled, width: w });
            Some(match in_bounds {
                None => picked,
                Some(ok) => {
                    let zero = low.emit_bits(elem_ty.clone(), BitVal::zero(w));
                    low.emit(elem_ty.clone(), Op::Mux { cond: ok, then_val: picked, else_val: zero })
                }
            })
        }

        HirExprKind::Concat(parts) => {
            let mut vals = Vec::with_capacity(parts.len());
            for p in parts {
                vals.push(lower_expr(low, p, env, sink)?);
            }
            Some(low.emit(expr.ty.clone(), Op::Concat(vals)))
        }

        HirExprKind::Repeat { arg, times } => {
            let a = lower_expr(low, arg, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::Repeat { arg: a, times: *times }))
        }

        HirExprKind::ZExt { arg, to } => {
            let a = lower_expr(low, arg, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::ZExt { arg: a, to: *to }))
        }

        HirExprKind::SExt { arg, to } => {
            let a = lower_expr(low, arg, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::SExt { arg: a, to: *to }))
        }

        HirExprKind::Trunc { arg, to } => {
            let a = lower_expr(low, arg, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::Trunc { arg: a, to: *to }))
        }

        HirExprKind::Cast { arg } => {
            let a = lower_expr(low, arg, env, sink)?;
            Some(low.emit(expr.ty.clone(), Op::Cast { arg: a }))
        }

        HirExprKind::Select { cond, then_val, else_val } => {
            let c = lower_expr(low, cond, env, sink)?;
            let d1 = low.push_cond(c, true);
            let t = lower_expr(low, then_val, env, sink);
            low.pop_path(d1);
            let t = t?;
            let d2 = low.push_cond(c, false);
            let e = lower_expr(low, else_val, env, sink);
            low.pop_path(d2);
            let e = e?;
            Some(low.emit(expr.ty.clone(), Op::Mux { cond: c, then_val: t, else_val: e }))
        }

        HirExprKind::OneHotMux { mask, array } => {
            let mask_id = lower_expr(low, mask, env, sink)?;
            let arr_id = lower_expr(low, array, env, sink)?;
            let (bits, _) = extract_mask_bits(low, mask_id);
            let elem_ty = expr.ty.clone();
            let elem_w = elem_ty.bit_width();
            let zero = low.emit_bits(Ty::UInt(elem_w), BitVal::zero(elem_w));
            let mut masked = Vec::with_capacity(bits.len());
            for (i, &bit) in bits.iter().enumerate() {
                let lo = (i as u32) * elem_w;
                let hi = lo + elem_w - 1;
                let elem_bits = low.emit(Ty::UInt(elem_w), Op::Slice { arg: arr_id, hi, lo });
                masked.push(low.emit(
                    Ty::UInt(elem_w),
                    Op::Mux { cond: bit, then_val: elem_bits, else_val: zero },
                ));
            }
            fn or_tree(low: &mut Lowerer, vals: &[ValueId], elem_w: u32) -> ValueId {
                if vals.len() == 1 {
                    return vals[0];
                }
                let mid = vals.len() / 2;
                let l = or_tree(low, &vals[..mid], elem_w);
                let r = or_tree(low, &vals[mid..], elem_w);
                low.emit(Ty::UInt(elem_w), Op::Bin { op: BinOp::Or, lhs: l, rhs: r })
            }
            let reduced = or_tree(low, &masked, elem_w);
            if elem_ty == Ty::UInt(elem_w) {
                Some(reduced)
            } else {
                Some(low.emit(elem_ty, Op::Cast { arg: reduced }))
            }
        }

        HirExprKind::Popcount { mask } => {
            let mask_id = lower_expr(low, mask, env, sink)?;
            let (bits, _) = extract_mask_bits(low, mask_id);
            fn add_tree(low: &mut Lowerer, bits: &[ValueId]) -> ValueId {
                if bits.len() == 1 {
                    return bits[0];
                }
                let mid = bits.len() / 2;
                let l = add_tree(low, &bits[..mid]);
                let r = add_tree(low, &bits[mid..]);
                let out_w = bits_for(bits.len() as u128);
                let l_ext = if low.ty_of(l).bit_width() < out_w {
                    low.emit(Ty::UInt(out_w), Op::ZExt { arg: l, to: out_w })
                } else {
                    l
                };
                let r_ext = if low.ty_of(r).bit_width() < out_w {
                    low.emit(Ty::UInt(out_w), Op::ZExt { arg: r, to: out_w })
                } else {
                    r
                };
                low.emit(Ty::UInt(out_w), Op::Bin { op: BinOp::Add, lhs: l_ext, rhs: r_ext })
            }
            Some(add_tree(low, &bits))
        }

        HirExprKind::Call { fun, args } => {
            crate::ir_match::inline_call_expr(low, *fun, args, expr.span, env, sink)
        }

        HirExprKind::TrySend { pipe, value } => {
            let ix = pipe.0 as usize;
            let pname = low.pipes[ix].name.clone();
            low.claim_transfer(&pname, low.pipes[ix].used, false, sink)?;
            let v = lower_expr(low, value, env, sink)?;
            let (answer, _) = low.request_pipe_on_path(ix, Some(v));
            low.pipes[ix].offers = true;
            Some(answer)
        }

        HirExprKind::DropPipe { pipe } => {
            let ix = pipe.0 as usize;
            let pname = low.pipes[ix].name.clone();
            low.claim_transfer(&pname, low.pipes[ix].used, true, sink)?;
            Some(low.request_pipe(ix, None))
        }

        HirExprKind::StateField { .. }
        | HirExprKind::StateCall { .. }
        | HirExprKind::MemRead { mem: HirMemRef::StateField { .. }, .. } => {
            sink.push(
                Diag::error(
                    expr.span,
                    "internal error: unflattened `state` expression reached IR lowering",
                )
                .as_internal(),
            );
            None
        }
    }
}

fn extract_mask_bits(low: &mut Lowerer, mask_id: ValueId) -> (Vec<ValueId>, u32) {
    let ty = low.ty_of(mask_id);
    let width = match &ty {
        Ty::UInt(w) => *w,
        Ty::Array(_, len) => *len,
        _ => ty.bit_width(),
    };
    let mut bits = Vec::with_capacity(width as usize);
    for i in 0..width {
        bits.push(low.emit(Ty::BOOL, Op::Slice { arg: mask_id, hi: i, lo: i }));
    }
    (bits, width)
}

fn lower_priority_enc(
    low: &mut Lowerer,
    is_last: bool,
    mask: &HirExpr,
    idx_lid: Option<LocalId>,
    found_lid: Option<LocalId>,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let mask_id = lower_expr(low, mask, env, sink)?;
    let (bits, width) = extract_mask_bits(low, mask_id);
    let (idx_val, found_val) = if width == 1 {
        let zero = low.emit_const(Ty::UInt(1), 0);
        (zero, bits[0])
    } else {
        fn build_tree(
            low: &mut Lowerer,
            bits: &[ValueId],
            lo: usize,
            size: usize,
            is_last: bool,
        ) -> Option<(ValueId, Option<ValueId>)> {
            if lo >= bits.len() {
                return None;
            }
            if size == 1 {
                return Some((bits[lo], None));
            }
            let half = size / 2;
            let child_w = half.trailing_zeros();
            let left = build_tree(low, bits, lo, half, is_last);
            let right = build_tree(low, bits, lo + half, half, is_last);
            match (left, right) {
                (None, None) => None,
                (Some((lf, lidx)), None) => {
                    let zero1 = low.emit_const(Ty::BOOL, 0);
                    let idx = match lidx {
                        None => zero1,
                        Some(li) => {
                            low.emit(Ty::UInt(child_w + 1), Op::Concat(vec![zero1, li]))
                        }
                    };
                    Some((lf, Some(idx)))
                }
                (Some((lf, lidx)), Some((rf, ridx))) => {
                    let found = low.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: lf, rhs: rf });
                    let idx = if !is_last {
                        let not_lf = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: lf });
                        let hi_bit =
                            low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: not_lf, rhs: rf });
                        match (lidx, ridx) {
                            (None, None) => hi_bit,
                            (Some(li), Some(ri)) => {
                                let lo_bits = low.emit(
                                    Ty::UInt(child_w),
                                    Op::Mux { cond: lf, then_val: li, else_val: ri },
                                );
                                low.emit(Ty::UInt(child_w + 1), Op::Concat(vec![hi_bit, lo_bits]))
                            }
                            _ => unreachable!("sibling subtrees have equal width"),
                        }
                    } else {
                        let hi_bit = rf;
                        match (lidx, ridx) {
                            (None, None) => hi_bit,
                            (Some(li), Some(ri)) => {
                                let lo_bits = low.emit(
                                    Ty::UInt(child_w),
                                    Op::Mux { cond: rf, then_val: ri, else_val: li },
                                );
                                low.emit(Ty::UInt(child_w + 1), Op::Concat(vec![hi_bit, lo_bits]))
                            }
                            _ => unreachable!("sibling subtrees have equal width"),
                        }
                    };
                    Some((found, Some(idx)))
                }
                (None, Some(_)) => unreachable!("mask bits are contiguous from 0"),
            }
        }
        let pow2 = (width as usize).next_power_of_two();
        let (found, idx) = build_tree(low, &bits, 0, pow2, is_last).expect("width >= 2");
        (idx.expect("pow2 >= 2 produces an index"), found)
    };

    let idx_ty = low.ty_of(idx_val);
    if let Some(lid) = idx_lid {
        let rtl = low.local_rtl_name(lid).to_string();
        let is_mut = low.local_meta(lid).is_mutable;
        low.name_value_safe(idx_val, rtl.clone());
        env.insert(
            rtl,
            Binding { value: Some(idx_val), ty: idx_ty, is_output: false, is_mutable: is_mut },
        );
    }
    if let Some(lid) = found_lid {
        let rtl = low.local_rtl_name(lid).to_string();
        let is_mut = low.local_meta(lid).is_mutable;
        low.name_value_safe(found_val, rtl.clone());
        env.insert(
            rtl,
            Binding { value: Some(found_val), ty: Ty::BOOL, is_output: false, is_mutable: is_mut },
        );
    }
    Some(())
}
