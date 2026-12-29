// The combinational intermediate representation, and lowering into it.
//
// Every value carries a `Ty`, so widths are decided here once and the backend
// never has to guess. That is the property that lets the Verilog emitter fold
// every width to a literal and never emit `$clog2` or a width cast, both of
// which make GowinSynthesis exit 1 with an empty log.
//
// Scope: purely combinational functions. Values are in definition order, which
// is a valid topological order because nothing here can refer forwards. There
// are no registers, no clocks and no control-flow graph -- `process` and
// `sequence` need a real CFG with basic blocks and phi nodes, and that lands
// with the FSM scheduler rather than being bolted onto this.
//
// `if`/`else` IS supported, because nothing real can be written without it. It
// lowers by evaluating both arms into separate environments and emitting a
// `Mux` for every binding whose value differs -- an SSA join without needing
// blocks, which works precisely because there are no loops.

use std::collections::{BTreeMap, HashMap};

use crate::diag::{Diag, DiagSink, SourceMap, Span};
use crate::lex::{AlphanumSpan, ArgTypeQualifier};
use crate::parse::{
    BuiltinOp, FunctionDecl, Literal, PrecResExpr, PrecResInnerStmt, ProcessDecl,
    anumspan_to_str,
};
use crate::symbols::Symbols;
use crate::ty::{
    self, ConstError, MemKind, OpTyError, Ty, binop_result, bits_for, comparison_operand_ty,
    const_eval_folded_with, const_eval_with, literal_fits, resolve_type_expr,
};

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
    Const(u128),
    Bin { op: BinOp, lhs: ValueId, rhs: ValueId },
    /// Operands are already extended to a common type by the lowering, so the
    /// backend can compare them directly.
    Cmp { op: CmpOp, lhs: ValueId, rhs: ValueId },
    Un { op: UnOp, arg: ValueId },
    /// Constant bit range, inclusive, `hi >= lo`.
    Slice { arg: ValueId, hi: u32, lo: u32 },
    /// `arg[base +: width]` -- the computed-base part-select that
    /// k2g_decode.sv:89 and k2g_mon.sv:304 depend on.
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
    ///
    /// This exists for one measured reason: on the GW1NR-9C the same 20-way
    /// selection costs 536 cells as nested ternaries and 210 as a `case`.
    /// A ternary chain is a PRIORITY structure, and synthesis has to honour
    /// the priority; a case statement says the arms are parallel.
    ///
    /// Each arm carries every discriminant that selects it, so an or-pattern
    /// becomes several labels on one arm -- exactly `LB_ADD, LB_SUB, LB_MUL,
    /// LB_DIV:` in the SystemVerilog this replaces.
    Case {
        scrutinee: ValueId,
        arms: Vec<(Vec<u128>, ValueId)>,
        default: ValueId,
    },
    /// An asynchronous read of `Module::mems[mem]`.
    ///
    /// Reads see the memory as of the start of the cycle: the write lands at
    /// the clock edge, so a read and a write of the same address in one cycle
    /// give the OLD value. That is read-before-write, it is what the SSRAM
    /// primitive does anyway, and k2g_regfile.sv:118 records why it must not
    /// be bypassed -- a write-first bypass there closes a combinational loop
    /// through the register file and hangs simulation.
    MemRead { mem: u32, addr: ValueId },
    /// The output register of a memory's synchronous read port.
    ///
    /// A leaf: it is driven by the memory's own clocked block, not by anything
    /// in the value graph, so nothing here computes it.
    MemReadReg { mem: u32, port: u32 },
}

#[derive(Debug, Clone)]
pub struct ValueDef {
    pub id: ValueId,
    pub ty: Ty,
    pub op: Op,
    /// Set when the value came from a named `let`, so the backend can emit a
    /// readable wire name instead of a numbered temporary.
    pub name: Option<String>,
    /// This constant was written WITHOUT a width (`1`, not `8'd1`).
    ///
    /// The strict-width rule has exactly one exception: an unsized literal
    /// takes the width of what it is used with, because it never claimed one.
    /// A sized literal did claim one, so silently re-materialising `16'd1` as
    /// `8'd1` is the truncation the rule exists to forbid -- and that is what
    /// happened, because after lowering both are just `Op::Const` and the
    /// distinction had been thrown away.
    pub unsized_literal: bool,
}

/// A register: state that survives the clock edge.
///
/// `reset` is the value on synchronous reset, `next` the value the body left
/// behind at the end of the cycle. Both are ordinary values in the same graph,
/// so nothing downstream needs a second evaluation order.
#[derive(Debug, Clone)]
pub struct Reg {
    pub name: String,
    pub ty: Ty,
    pub reset: u128,
    pub next: ValueId,
}

/// An array with a backing store, and as many ports as the source asked for.
///
/// ONE WRITE PORT IS WHAT AN FPGA CAN INFER, and K2G paid for learning it: a
/// second write port on the 32x32 value array inferred no RAM at all and the
/// array collapsed to 1120 flip-flops and ~3700 LUTs of read muxing, against
/// 32 SSRAM primitives and ~100 LUTs for the single-port version
/// (k2g_regfile.sv:18-24).
///
/// That is a cost on one target, though, not a rule about what a design may
/// say. A memory compiler on an ASIC flow emits a real multi-write cell, and
/// capping the language at one port would put an FPGA's limit in the way of
/// every other target. So the count follows the source -- one port per write
/// that can happen in a cycle -- and the two answers to what that costs are
/// both available: emit the ports and let the target's compiler build the
/// cell, or `--lvt-bram` to build one out of one-write blocks and a live
/// value table, which is what gets a block RAM back on an FPGA.
///
/// Writes that CANNOT happen together still share a port, which is the case
/// the measurement above is really about: the arms of an `if` both write slot
/// 0 and the SSA join muxes them, so the ordinary conditional write is one
/// port as it always was.
#[derive(Debug, Clone)]
pub struct Memory {
    pub name: String,
    pub elem: Ty,
    pub len: u32,
    pub kind: MemKind,
    /// Folded to a literal here so the backend never emits `$clog2`, which
    /// makes GowinSynthesis exit 1 with an empty log.
    pub addr_width: u32,
    /// What every element takes on reset, or `None` for a memory that powers
    /// up undefined. The reset loop costs area -- roughly 85 LUTs on the K2G
    /// value array -- so it is a choice the source makes, not a default.
    pub reset: Option<u128>,
    /// The write ports, as ordinary values in the same graph, in source
    /// order: a later one overrides an earlier one at the same address.
    ///
    /// A LIST because two writes that can happen in the same cycle are two
    /// ports and there is nothing to mux them onto. Writes that CANNOT --
    /// the two arms of an `if` -- share one, and the SSA join is what proves
    /// it: both arms write slot 0, and the join muxes them together.
    pub write: Vec<WritePort>,
    /// A port that never fires, emitted once with the memory.
    ///
    /// Every join needs one for the arm that wrote fewer times, and every
    /// mux chain needs one to start from. Kept here rather than emitted where
    /// it is wanted, so a memory contributes three constants to the value
    /// graph and not three per question asked about it.
    pub idle: WritePort,
    /// The synchronous read ports, in the order the source asked for them.
    ///
    /// Empty for a `lutram`, whose reads are combinational and need no port --
    /// that is the whole difference between the two kinds, and it is the
    /// difference the backend has to emit for a synthesizer to infer the right
    /// primitive.
    ///
    /// A LIST because a pipeline's stages are concurrent: two reads in one
    /// stage are two addresses in the same cycle and there is nothing to mux
    /// them onto. A `process` still settles its reads onto one port, because
    /// one state is current and the mux is free -- so the length here is what
    /// the lowering decided it needed, not a property of the kind.
    pub read: Vec<ReadPort>,
}

/// One write port: when, where, and what.
#[derive(Debug, Clone, Copy)]
pub struct WritePort {
    pub we: ValueId,
    pub addr: ValueId,
    pub data: ValueId,
}

/// A synchronous read: an address, an enable, and the register the value
/// lands in.
///
/// The register belongs to the MEMORY and is driven from inside the memory's
/// own clocked block, because that is the shape block RAM is inferred from. A
/// read written as `wire q = mem[addr];` with the flop somewhere else is a
/// combinational array read plus a register, and infers distributed RAM --
/// which is what `lutram` already gives you, with a wasted flop on top.
#[derive(Debug, Clone)]
pub struct ReadPort {
    pub addr: ValueId,
    /// When to capture. Held rather than free-running: the value has to
    /// survive however long the state that consumes it waits.
    pub en: ValueId,
}

/// An immediate assertion: a condition that must hold, checked in simulation.
///
/// `cond` is already guarded by the path it was written on, so an assertion
/// inside an `if` reads as an implication and is vacuously true elsewhere.
/// Nothing about it reaches synthesis -- the emitted block sits inside
/// `ifdef SIMULATION`, which is the guard the target toolchain needs because
/// GowinSynthesis does not define `SYNTHESIS`.
#[derive(Debug, Clone)]
pub struct Assertion {
    pub cond: ValueId,
    pub message: String,
    /// `$fatal` rather than `$error`: stop, do not carry on producing output
    /// that is already known to be wrong.
    pub is_fatal: bool,
}

#[derive(Debug, Clone)]
pub struct Module {
    pub name: String,
    pub ports: Vec<Port>,
    pub values: Vec<ValueDef>,
    /// Final driver of each output port, in port order.
    pub drivers: Vec<(PortId, ValueId)>,
    /// Empty for a combinational `fun`; a `process` has clk/rst_n and these.
    pub regs: Vec<Reg>,
    pub mems: Vec<Memory>,
    pub asserts: Vec<Assertion>,
    /// Constant parameters, folded away before the backend runs. Kept only so
    /// the emitted file can say what they were: a module whose shape depends
    /// on a number that appears nowhere in it is hard to read.
    pub params: Vec<(String, Ty, u128)>,
    /// Wires between instances. A `graph` has these and nothing else -- no
    /// values, no registers -- because a graph computes nothing.
    pub nets: Vec<Net>,
    /// Submodules, in source order. Empty for everything but a `graph`: a
    /// `fun` call is inlined, so this is the only place hierarchy comes from.
    pub instances: Vec<Instance>,
    /// Every `fun` this module's body called. The other half of the use
    /// graph: `instances` records the hierarchy a `graph` builds, and this
    /// records the calls a body inlined, which leave no instance behind.
    /// Together they say which modules nothing uses, and so what an
    /// invocation is for.
    pub calls: Vec<String>,
}

/// One wire in a `graph`, carrying one leg of an internal pipe.
#[derive(Debug, Clone)]
pub struct Net {
    pub name: String,
    pub ty: Ty,
}

/// One instantiated `process` or `sequence`.
#[derive(Debug, Clone)]
pub struct Instance {
    /// The module being instantiated.
    pub module: String,
    /// The instance's own name, unique within the graph.
    pub name: String,
    /// `(formal, actual)`, connected by name. By name rather than by position
    /// because the port order of a process is an implementation detail of the
    /// lowering -- three ports per pipe, in an order this file chose.
    pub conns: Vec<(String, String)>,
    /// The pipes this instance drives, by the graph's name for them.
    ///
    /// Kept rather than re-derived from the connection list, because which end
    /// an instance is on is decided by the CALLEE's parameter direction, and
    /// that is known here and nowhere downstream. It is also the same fact
    /// `check_endpoints` counts, so a picture drawn from it cannot disagree
    /// with the design that was checked.
    pub produces: Vec<String>,
}

impl Module {
    /// Whether the module needs `clk` and `rst_n`.
    ///
    /// A graph has no registers of its own and still needs both: every
    /// instance in it does.
    pub fn is_clocked(&self) -> bool {
        !self.regs.is_empty() || !self.mems.is_empty() || !self.instances.is_empty()
    }
}

impl Module {
    pub fn value(&self, id: ValueId) -> &ValueDef {
        &self.values[id.0 as usize]
    }

    pub fn port(&self, id: PortId) -> &Port {
        &self.ports[id.0 as usize]
    }
}

/// The IR of one module, as text.
///
/// For `--emit=ir`. The point is to be able to see what the compiler decided
/// BEFORE the backend folds expressions together: which values became
/// registers, where the pipeline cut, what the write port of each memory ended
/// up carrying. Reading that out of the emitted Verilog means reading it
/// through one more transformation.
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
        let reset = match mem.reset {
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

// ---- lowering ------------------------------------------------------------

/// What a name is bound to while lowering.
#[derive(Clone)]
pub struct Binding {
    pub value: Option<ValueId>,
    pub ty: Ty,
    /// Output parameters are assigned rather than read; reading one before it
    /// has been written is an error rather than an undefined wire.
    pub is_output: bool,
    /// Declared `var`. `let` is a constant, and assigning to one is an error
    /// rather than a redefinition -- the distinction existed only in the
    /// reader's head until this field, because nothing consulted `is_mutable`
    /// outside the scan that picks registers out of a process body.
    pub is_mutable: bool,
}

impl Binding {
    /// A `let`: bound once, never assigned.
    pub fn constant(value: ValueId, ty: Ty) -> Binding {
        Binding { value: Some(value), ty, is_output: false, is_mutable: false }
    }

    /// A `var`: state, or a mutable local.
    pub fn variable(value: ValueId, ty: Ty) -> Binding {
        Binding { value: Some(value), ty, is_output: false, is_mutable: true }
    }
}

/// Ordered, and that is load-bearing rather than tidy.
///
/// The SSA joins walk `env.keys()` to decide which bindings a branch disagreed
/// about, so the iteration order decides the order values are emitted in. With
/// a `HashMap` that order is randomised per process, and the same source
/// compiled three times produced three different files -- which makes the
/// `--check` staleness gate impossible to pass and every regeneration a diff.
pub type Env = BTreeMap<String, Binding>;

/// A pipe parameter, and what the body did with it.
///
/// The compiler writes the protocol, not the user, and the protocol is two
/// entries with a salt bit pair on each side -- `docs/attic/pipe.sv`'s
/// `PipeCDC` in KAMASUTRA2G, which that repo kept for exactly this idea.
///
/// Each side reads only the other's REGISTERED bits, so there is no
/// combinational path across a module boundary in either direction. Channel
/// rule 3 -- `valid` must not depend combinationally on `ready` -- stops being
/// a rule to keep and becomes a shape that cannot be written. k2g_chan.sv
/// records the bug it existed to prevent: routing a stall back into `cp_valid`
/// closed a loop through stall -> decode -> CSP request -> stall.
///
/// The salt pair is a gray-coded pointer, which is why the vector compares
/// below are exact rather than approximate: `wsalt` runs 00, 01, 11, 10, the
/// 2-bit gray code of 0..3, so it is `k2g_cdc_fifo`'s `wgray` at DEPTH 2.
#[derive(Debug, Clone)]
pub struct PipeInfo {
    pub name: String,
    /// The PAYLOAD type. `data_port` is two of these; everything that
    /// type-checks a send or a receive reads this one.
    pub ty: Ty,
    pub is_input: bool,
    /// `<name>_wsalt` (2 bits, producer's), `<name>_rsalt` (2 bits,
    /// consumer's), `<name>_data` (two entries, entry 0 in the low half).
    pub wsalt_port: PortId,
    pub rsalt_port: PortId,
    pub data_port: PortId,
    /// The raw two-entry read of the data port; inputs only.
    pub data_value: Option<ValueId>,
    /// `data[ridx]` -- the entry this side is owed. Inputs only, and set by
    /// each lowering once its `rsalt` register exists, which is why it cannot
    /// be `data_value`.
    pub item: Option<ValueId>,
    /// Inputs: the `rsalt` register. Outputs: unused (see `slot_reg`).
    pub salt_reg: Option<usize>,
    /// The entry index this side is at, emitted once and reused.
    pub idx: Option<ValueId>,
    /// Can an item move: `!empty` at a consumer, `!full` at a producer.
    /// Emitted once, from registers on both sides.
    pub movable: Option<ValueId>,
    /// Set once the body has done a `@try_rcv` / `@try_send` on this pipe.
    pub used: bool,
    /// What `@try_send` offered; outputs only.
    pub sent: Option<ValueId>,
    /// The branch this pipe's operation sat on, if not at the top level.
    ///
    /// A decoder does not produce a micro-op every cycle. Without this an
    /// offer written inside an `if` would leak out of it -- `sent` lives on
    /// the lowerer rather than in the environment, so the SSA join that muxes
    /// everything else never sees it.
    pub send_guard: Option<ValueId>,
    /// Inputs: this pipe transferred this cycle. Outputs: the slot can take a
    /// new item. Both are computed before the body, from this side's registers
    /// and the other side's salt -- which is also a register.
    pub fired: Option<ValueId>,
    /// Outputs only: the first of the three registers backing the slot --
    /// entry 0, entry 1, then the `wsalt` register.
    pub slot_reg: Option<usize>,
    /// Outputs of a sequence only: whether a BLOCKING `@send` names this
    /// pipe, and the union of the paths it does so on -- `None` with `waits`
    /// set is unconditionally. `send_guard` is every send, offers included;
    /// this is the part of it the stage has to wait for.
    pub waits: bool,
    pub wait_guard: Option<ValueId>,
    /// Outputs of a sequence only: whether a `@try_send` names this pipe.
    /// An offer does not wait for room, so its push has to ask for it.
    pub offers: bool,
}

/// A salt: two bits, gray-coded, counting 0..3 over a buffer that holds two.
pub(crate) const SALT: Ty = Ty::UInt(2);

/// One narrowing of the path an assertion sits on.
#[derive(Debug, Clone)]
pub(crate) enum PathTerm {
    Cond { value: ValueId, taken: bool },
    Labels { scrutinee: ValueId, labels: Vec<u128>, taken: bool },
}

/// What a parameter of a `process` or a `sequence` is.
///
/// Data crosses the boundary through pipes and through nothing else. A plain
/// parameter is a CONSTANT: folded at elaboration, never a port. That is what
/// separates DDL from a nicer Verilog -- a process cannot present a raw wire
/// and hand-roll a protocol over it, because the protocol is the compiler's
/// job and hand-rolling it is the thing this language exists to stop.
pub enum ParamKind {
    Pipe { is_input: bool },
    Constant,
}

/// `got`, narrowed to the branch the operation sat on.
///
/// The pipe is only CLAIMED on that branch, so on any other one no transfer
/// happened and the answer has to say so. Without this a `@try_rcv` inside an
/// `if` reports a transfer the handshake never performed.
fn narrow_to_path(low: &mut Lowerer, fired: ValueId, path: Option<ValueId>) -> ValueId {
    match path {
        None => fired,
        Some(p) => low.emit(Ty::BOOL, Op::Bin { op: BinOp::And, lhs: fired, rhs: p }),
    }
}

/// Classifies one parameter, or reports why it cannot be one.
pub fn classify_param(
    low: &Lowerer,
    arg: &crate::parse::PrecArgTupleEntry,
    sink: &mut DiagSink,
) -> Option<ParamKind> {
    match arg.qualifier {
        ArgTypeQualifier::BufferIn => Some(ParamKind::Pipe { is_input: true }),
        ArgTypeQualifier::BufferOut => Some(ParamKind::Pipe { is_input: false }),
        // desc.md:29 draws the line this sits on -- "compute only logic in
        // ddl, io in verilog". A `wire` is the far side of it: a pin, a PLL,
        // a bus whose master does not take `ready` for an answer. A body has
        // nothing to wait on there, so a `wire` reaches the program only
        // through the two declarations that do no computing.
        ArgTypeQualifier::WireIn | ArgTypeQualifier::WireOut => {
            sink.push(
                Diag::error(
                    low.span_of(&arg.arg_name),
                    format!(
                        "`{}` is a `wire`, which this declaration cannot take",
                        anumspan_to_str(&arg.arg_name)
                    ),
                )
                .with_note("only an `extern` or a `graph` takes a `wire`; a body reads a `buffer`"),
            );
            None
        }
        ArgTypeQualifier::Inout => {
            sink.err_at(&arg.arg_name, "`inout` parameters are not supported");
            None
        }
        ArgTypeQualifier::Out => {
            sink.push(
                Diag::error(
                    low.span_of(&arg.arg_name),
                    format!(
                        "`{}` is an `out` parameter, and a process has no plain outputs",
                        anumspan_to_str(&arg.arg_name)
                    ),
                )
                .with_note("results leave through a `buffer out` pipe"),
            );
            None
        }
        ArgTypeQualifier::In => Some(ParamKind::Constant),
    }
}

/// Active return context for the `fun` currently being lowered (top-level or
/// inlined). Tracks the return value and a 1-bit `done` flag so early `return`
/// statements inside `if`, `match`, and unrolled `for` loops guard subsequent
/// statements, `inout` mutations, memory writes, and assertions.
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
    map: &'a SourceMap,
    pub syms: &'a Symbols,
    /// Resolved bodies of every function in the file, so a call can be inlined.
    pub bodies: &'a HashMap<String, &'a FunctionDecl>,
    /// Names currently being inlined. A repeat is a combinational loop, which
    /// is not a stack overflow in hardware -- it is a circuit that does not
    /// settle -- so it is rejected rather than expanded.
    pub call_stack: Vec<String>,
    /// Every `fun` this body called, at any depth. A call is inlined and
    /// leaves no `Instance`, so this is the only record that the callee is
    /// used -- which is what decides whether it is an export root.
    pub calls: std::collections::BTreeSet<String>,
    /// Pipe parameters in declaration order.
    pub pipes: Vec<PipeInfo>,
    /// `port in` parameters in declaration order.
    /// `port out` parameters in declaration order.
    /// Memories in declaration order. Reads name one by index.
    pub mems: Vec<Memory>,
    /// How many write ports each memory has taken on the path being lowered.
    ///
    /// Beside the environment rather than in it, because it is a count the
    /// compiler keeps and not a value the hardware holds -- a branch join
    /// takes the LARGER of its two arms' counts, which is not something a mux
    /// could express.
    mem_slots: Vec<usize>,
    /// Immediate assertions, in source order.
    pub asserts: Vec<Assertion>,
    /// Source locations of compiler-owned lexical identifiers.
    pub(crate) synthetic_spans: HashMap<usize, Span>,
    /// Constant parameters, in declaration order.
    pub params: Vec<(String, Ty, u128)>,
    /// `!done` for a process that stops, so its memories stop being written
    /// when it does. `None` for one that repeats.
    pub stop_writes: Option<ValueId>,
    /// Set while lowering a `sequence`.
    ///
    /// Read only by diagnostics, which have to name the place a cycle can be
    /// spent, and the two kinds of declaration spell it differently: a state
    /// in a process, a `|||` cut in a pipeline.
    pub in_pipeline: bool,
    /// The conditions under which the statements being lowered right now run,
    /// outermost first. Empty means unconditionally.
    ///
    /// Kept as a DESCRIPTION rather than as emitted values, because only
    /// assertions ever consult it. Materialising each branch guard eagerly
    /// would put a comparison and an `and` into the graph for every `if` and
    /// every match arm in the program -- dead, stripped by the backend, and
    /// still enough to renumber every generated wire in every module.
    path: Vec<PathTerm>,
    pub(crate) transfer_paths: HashMap<String, Vec<Vec<PathTerm>>>,
    /// Where the statement being lowered right now is, innermost last.
    ///
    /// Lowering has no other idea where it is. The AST carries a span on every
    /// identifier and on nothing else -- there is no statement node to hang
    /// one on -- so a diagnostic raised from the middle of a lowering pass had
    /// no location at all and rendered at line 1 of the file, whichever line
    /// it was actually about.
    pub anchors: Vec<Span>,
    pub return_stack: Vec<ReturnCtx>,
    values: Vec<ValueDef>,
    ports: Vec<Port>,
}

impl<'a> Lowerer<'a> {
    /// What the source calls the declaration being lowered.
    pub(crate) fn declaration_kind(&self) -> &'static str {
        if self.in_pipeline { "sequence" } else { "process" }
    }

    pub(crate) fn claim_transfer(&mut self, name: &str, occupied: bool, receive: bool, sink: &mut DiagSink) -> Option<()> {
        fn disjoint(a: &[PathTerm], b: &[PathTerm]) -> bool {
            a.iter().any(|x| b.iter().any(|y| match (x, y) {
                (PathTerm::Cond { value: x, taken: a }, PathTerm::Cond { value: y, taken: b }) => x == y && a != b,
                (PathTerm::Labels { scrutinee: x, labels: a, taken: at }, PathTerm::Labels { scrutinee: y, labels: b, taken: bt }) if x == y => {
                    match (*at, *bt) {
                        (true, true) => a.iter().all(|v| !b.contains(v)),
                        (true, false) => a.iter().all(|v| b.contains(v)),
                        (false, true) => b.iter().all(|v| a.contains(v)),
                        _ => false,
                    }
                }
                _ => false,
            }))
        }
        let conflict = match self.transfer_paths.get(name) {
            Some(paths) => paths.iter().any(|p| !disjoint(p, &self.path)),
            None => occupied,
        };
        if conflict {
            let verb = if receive { "received from" } else { "sent to" };
            // A sequence's stage is not a cycle -- it may hold one item for
            // several -- and what a pipe gets once of is an item's worth.
            let when = if self.in_pipeline && !receive { "for one item" } else { "in one cycle" };
            sink.err_span(self.here(), format!("`{}` is {} more than once {}", name, verb, when));
            return None;
        }
        self.transfer_paths.entry(name.to_string()).or_default().push(self.path.clone());
        Some(())
    }

    fn union_transfer_guard(&mut self, occupied: bool, old: Option<ValueId>, new: Option<ValueId>) -> Option<ValueId> {
        if !occupied { return new; }
        match (old, new) {
            (Some(lhs), Some(rhs)) => Some(self.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs, rhs })),
            _ => None,
        }
    }

    fn request_pipe(&mut self, ix: usize, data: Option<ValueId>) -> ValueId {
        self.request_pipe_on_path(ix, data).0
    }

    /// `request_pipe`, and the path it was made on, for a caller that has to
    /// record that path somewhere else too -- materialising it twice would be
    /// the same guard emitted twice.
    fn request_pipe_on_path(&mut self, ix: usize, data: Option<ValueId>) -> (ValueId, Option<ValueId>) {
        let p = self.pipes[ix].clone();
        let path = self.materialise_path();
        let result = narrow_to_path(self, p.fired.expect("pipe eligibility"), path);
        if let Some(value) = data {
            self.pipes[ix].sent = Some(match (p.sent, path) {
                (Some(old), Some(cond)) => self.emit(p.ty, Op::Mux { cond, then_val: value, else_val: old }),
                _ => value,
            });
        }
        self.pipes[ix].send_guard = self.union_transfer_guard(p.used, p.send_guard, path);
        self.pipes[ix].used = true;
        (result, path)
    }

    /// One definition of a nonblocking transfer, shared by its success result
    /// and the emitted pointer/data updates. `fired` contains execution and
    /// availability; the operation additionally requires an actual request
    /// on its source path. Merely observing a pipe never requests a transfer.
    pub(crate) fn pipe_transfer(&mut self, ix: usize) -> ValueId {
        if !self.pipes[ix].used {
            return self.emit(Ty::BOOL, Op::Const(0));
        }
        let eligible = self.pipes[ix]
            .fired
            .expect("eligibility established before lowering");
        narrow_to_path(self, eligible, self.pipes[ix].send_guard)
    }

    pub fn new(
        map: &'a SourceMap,
        syms: &'a Symbols,
        bodies: &'a HashMap<String, &'a FunctionDecl>,
    ) -> Self {
        Lowerer {
            map,
            syms,
            bodies,
            call_stack: Vec::new(),
            calls: std::collections::BTreeSet::new(),
            pipes: Vec::new(),
            mems: Vec::new(),
            mem_slots: Vec::new(),
            asserts: Vec::new(),
            synthetic_spans: HashMap::new(),
            params: Vec::new(),
            stop_writes: None,
            in_pipeline: false,
            path: Vec::new(),
            transfer_paths: HashMap::new(),
            anchors: Vec::new(),
            return_stack: Vec::new(),
            values: Vec::new(),
            ports: Vec::new(),
        }
    }

    pub fn enter_return_ctx(
        &mut self,
        fn_name: String,
        ret_ty: Option<Ty>,
        env: &mut Env,
    ) -> ReturnCtx {
        let depth = self.return_stack.len();
        let done_var = format!("@ret_done_{}", depth);
        // Lazy for legacy `out`-only functions: emit no IR values unless the
        // function declares `-> T` or actually executes a `return`, so every
        // existing module keeps byte-for-byte identical wire numbering.
        let (done_true, done_false, ret_var) = if let Some(ty) = &ret_ty {
            let dt = self.emit(Ty::BOOL, Op::Const(1));
            let df = self.emit(Ty::BOOL, Op::Const(0));
            env.insert(done_var.clone(), Binding::variable(df, Ty::BOOL));
            let v = format!("@ret_{}", depth);
            let zero = self.emit(ty.clone(), Op::Const(0));
            env.insert(v.clone(), Binding::variable(zero, ty.clone()));
            (Some(dt), Some(df), Some(v))
        } else {
            (None, None, None)
        };
        let ctx = ReturnCtx {
            fn_name,
            ret_ty,
            ret_var,
            done_var,
            done_true,
            done_false,
        };
        self.return_stack.push(ctx.clone());
        ctx
    }

    /// Ensures the active `ReturnCtx` has materialized `done_true`/`done_false`
    /// constants in `env` (used when a void `fun` hits a bare `return`).
    pub fn ensure_return_done(&mut self, env: &mut Env) -> (ValueId, ValueId, String) {
        let top = self.return_stack.last_mut().expect("active return ctx");
        if let (Some(t), Some(f)) = (top.done_true, top.done_false) {
            return (t, f, top.done_var.clone());
        }
        let done_var = top.done_var.clone();
        let dt = self.emit(Ty::BOOL, Op::Const(1));
        let df = self.emit(Ty::BOOL, Op::Const(0));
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


    /// A pipe becomes three flat ports, which is the flattening k3g_chan.sv:60
    /// already pre-commits to for the yosys-slang risk.
    pub fn declare_pipes(
        &mut self,
        args: &crate::parse::PrecArgDefTuple,
        env: &mut Env,
        sink: &mut DiagSink,
    ) -> Option<()> {
        for arg in &args.entries {
            let name = anumspan_to_str(&arg.arg_name).to_string();
            let kind = classify_param(self, arg, sink)?;
            let is_input = match kind {
                ParamKind::Constant => {
                    self.declare_constant(arg, env, sink)?;
                    continue;
                }
                ParamKind::Pipe { is_input } => is_input,
            };
            let ty = match resolve_type_expr(&arg.type_expr, self.syms) {
                Ok(t) => t,
                Err(e) => {
                    sink.err_at(&arg.arg_name, e.message());
                    return None;
                }
            };
            self.declare_pipe(name, ty, is_input);
        }
        Some(())
    }

    /// `clk` and `rst_n`, which every clocked module has and none declares.
    ///
    /// "A process has channel ports and clock/reset. Nothing else."
    /// -- k3g_chan.sv:31.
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



    /// One port of the declared width, with nothing attached to it.
    ///
    /// For the modules the compiler writes at a boundary: an adapter's FIFO
    /// face is a handshake in plain signals, not a pipe, so it cannot come
    /// from `declare_pipe`.
    pub(crate) fn declare_raw_port(&mut self, name: String, dir: PortDir, ty: Ty) -> PortId {
        let id = PortId(self.ports.len() as u32);
        self.ports.push(Port { name, dir, ty });
        id
    }

    /// One pipe: three flat ports, and the bookkeeping that goes with them.
    ///
    /// Factored out of the parameter walk so a module the compiler writes --
    /// a `@merge` or a `@split` -- gets the same interface as one a program
    /// declares. Two spellings of the port list is how the two would drift.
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

    /// Binds a constant parameter, folding its value at elaboration.
    ///
    /// No port is emitted. A parameter with no value is the error the whole
    /// rule exists to produce: it means the source expected per-cycle data
    /// there, and per-cycle data arrives through a pipe.
    pub fn declare_constant(
        &mut self,
        arg: &crate::parse::PrecArgTupleEntry,
        env: &mut Env,
        sink: &mut DiagSink,
    ) -> Option<()> {
        let name = anumspan_to_str(&arg.arg_name).to_string();
        let ty = match resolve_type_expr(&arg.type_expr, self.syms) {
            Ok(t) => t,
            Err(e) => {
                sink.err_at(&arg.arg_name, e.message());
                return None;
            }
        };
        if ty.is_memory() {
            sink.push(
                Diag::error(
                    self.span_of(&arg.arg_name),
                    format!("`{}` is a memory, which cannot be a parameter", name),
                )
                .with_note("declare it inside the process with `var`"),
            );
            return None;
        }
        let init = match &arg.default {
            Some(e) => e,
            None => {
                sink.push(
                    Diag::error(
                        self.span_of(&arg.arg_name),
                        format!("`{}` has no value", name),
                    )
                    .with_note(
                        "a plain parameter is a compile-time constant and needs `= <value>`; data arrives through a `buffer in` pipe",
                    ),
                );
                return None;
            }
        };
        let empty: Env = Env::new();
        let value = lower_expr_expecting(self, init, Some(&ty), &empty, sink)?;
        let konst = match &self.values[value.0 as usize].op {
            Op::Const(k) => *k,
            _ => {
                sink.err_at(&arg.arg_name, format!("`{}` must be a compile-time constant", name));
                return None;
            }
        };
        let have = self.ty_of(value);
        if have != ty {
            match self.coerce_const(value, &ty) {
                Some(_) => {}
                None => {
                    sink.push(
                        Diag::error(
                            self.span_of(&arg.arg_name),
                            format!(
                                "`{}` is declared `{}` but its value is `{}`",
                                name,
                                ty.display(),
                                have.display()
                            ),
                        )
                        .with_note(cast_hint(&have, &ty)),
                    );
                    return None;
                }
            }
        }
        let folded = self.emit(ty.clone(), Op::Const(konst));
        env.insert(name.clone(), Binding::constant(folded, ty.clone()));
        self.params.push((name, ty, konst));
        Some(())
    }

    pub fn take_values(self) -> (Vec<ValueDef>, Vec<Port>) {
        (self.values, self.ports)
    }

    pub fn add_port(&mut self, name: String, dir: PortDir, ty: Ty) -> PortId {
        let id = PortId(self.ports.len() as u32);
        self.ports.push(Port { name, dir, ty });
        id
    }

    /// Env keys holding one of a memory's write ports while the body runs.
    ///
    /// `#` cannot appear in an identifier, so these cannot collide with a name
    /// the source chose. Keeping them in the ordinary environment is what
    /// makes a write inside an `if` work with no extra machinery: the SSA join
    /// muxes them exactly as it muxes any other binding, so
    /// `if we_value: values[w_addr] = w_value` becomes a write enable.
    ///
    /// The slot is which port. They are created ON DEMAND, one per write the
    /// path has performed, so a memory nothing writes has none at all and a
    /// branch that writes once more than the other is a slot only one arm
    /// filled -- which the join finishes with an idle port.
    pub fn mem_port_keys(name: &str, slot: usize) -> (String, String, String) {
        (
            format!("{}#{}#we", name, slot),
            format!("{}#{}#addr", name, slot),
            format!("{}#{}#data", name, slot),
        )
    }

    /// How many write ports `mems[ix]` has taken on the path being lowered.
    pub fn mem_slots(&self, ix: usize) -> usize {
        self.mem_slots[ix]
    }

    /// Sets that count, for a join that reconciles two arms or a state that
    /// starts over.
    pub fn set_mem_slots(&mut self, ix: usize, n: usize) {
        self.mem_slots[ix] = n;
    }

    /// A port that never fires: enabled never, addressing nothing, zero data.
    pub fn idle_write(&mut self, ix: usize) -> WritePort {
        self.mems[ix].idle
    }

    /// Reads slot `slot` of `mems[ix]` out of `env`, if it has one.
    ///
    /// Emits nothing, so probing a slot an arm never filled costs no values --
    /// the caller supplies `idle_write` only where it turns out to need one.
    pub fn write_slot(&self, ix: usize, slot: usize, env: &Env) -> Option<WritePort> {
        let (we_key, addr_key, data_key) = Self::mem_port_keys(&self.mems[ix].name, slot);
        Some(WritePort {
            we: env.get(&we_key).and_then(|b| b.value)?,
            addr: env.get(&addr_key).and_then(|b| b.value)?,
            data: env.get(&data_key).and_then(|b| b.value)?,
        })
    }

    /// Writes one slot back into `env`.
    pub fn put_write_slot(&mut self, ix: usize, slot: usize, port: WritePort, env: &mut Env) {
        let (we_key, addr_key, data_key) = Self::mem_port_keys(&self.mems[ix].name, slot);
        let (aw, elem) = (self.mems[ix].addr_width, self.mems[ix].elem.clone());
        env.insert(we_key, Binding::constant(port.we, Ty::BOOL));
        env.insert(addr_key, Binding::constant(port.addr, Ty::UInt(aw)));
        env.insert(data_key, Binding::constant(port.data, elem));
    }

    /// Joins the write ports two arms of a branch created.
    ///
    /// Slots below `base` existed before the branch and neither arm touched
    /// them -- a write appends, it never overwrites -- so only the ones the
    /// arms added need reconciling. An arm that added fewer gets an idle port
    /// for the difference, which is what makes `if c then m[a] = v` with no
    /// else come out as a write enable of `c` rather than as a second port.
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
                    (Some(t), None) => {
                        let idle = self.idle_write(ix);
                        (t, idle)
                    }
                    (None, Some(e)) => {
                        let idle = self.idle_write(ix);
                        (idle, e)
                    }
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

    /// Joins the write ports a `match`'s arms created.
    ///
    /// The `if` join with more than two ways to go: `arms` is every arm's
    /// environment and slot count in order, the LAST being the default, and
    /// each field becomes a `Case` on the tag rather than a mux.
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
                // Only arms that differ from the default earn a label, the
                // same rule the value join uses -- otherwise every arm would
                // contribute an entry for every port of every memory.
                let mut we_arms = Vec::new();
                let mut addr_arms = Vec::new();
                let mut data_arms = Vec::new();
                for (labels, arm_env, counts) in arms.iter().take(arms.len() - 1) {
                    let p = if counts[ix] > slot {
                        match self.write_slot(ix, slot, arm_env) {
                            Some(p) => p,
                            None => idle,
                        }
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

    /// A `Case`, or the default alone when no arm disagreed with it.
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

    /// `cond ? a : b`, or `a` when the two cannot differ.
    ///
    /// The constant case is not an optimisation for its own sake. Both arms of
    /// `if c then m[i] = x else m[j] = y` write with an enable of literal 1,
    /// emitted separately, so without this the shared port's enable comes out
    /// as `c ? 1'b1 : 1'b1`.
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

    /// What each memory's write-port count is right now, for a branch to
    /// restore between its arms and reconcile after them.
    pub fn mem_slot_counts(&self) -> Vec<usize> {
        self.mem_slots.clone()
    }

    /// Restores those counts.
    pub fn set_mem_slot_counts(&mut self, counts: &[usize]) {
        self.mem_slots.copy_from_slice(counts);
    }

    /// Forgets every write port, for a state that starts its own.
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

    /// Declares a memory, its write port and the binding a subscript reaches.
    pub fn declare_memory(
        &mut self,
        name: String,
        elem: Ty,
        len: u32,
        kind: MemKind,
        reset: Option<u128>,
        env: &mut Env,
    ) -> usize {
        // `len - 1` rather than `len`: 32 entries are addressed by 5 bits, and
        // `bits_for(32)` would say 6.
        let addr_width = bits_for((len - 1) as u128);
        let idle = WritePort {
            we: self.emit(Ty::BOOL, Op::Const(0)),
            addr: self.emit(Ty::UInt(addr_width), Op::Const(0)),
            data: self.emit(elem.clone(), Op::Const(0)),
        };

        let mem_ty = Ty::Mem { elem: Box::new(elem.clone()), len, kind };
        // A memory is reached by subscript, never assigned as a whole.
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

    /// Reads back the write port each memory was left with at the end of the
    /// body, so what the source did decides what the write port carries.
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

    /// Strips `gate ? x : <idle>` from a value the write enable already gates.
    ///
    /// The SSA join gives the address and the data the same mux it gives the
    /// write enable, because it does not know the three belong together. When
    /// the enable is false the write does not happen, so the address and the
    /// data are don't-cares -- but only when the mux is selected by exactly
    /// that enable, which is why this compares value ids rather than trying to
    /// prove an implication.
    pub fn drop_gated_mux(&self, mut value: ValueId, gate: ValueId) -> ValueId {
        loop {
            match &self.values[value.0 as usize].op {
                Op::Mux { cond, then_val, .. } if *cond == gate => value = *then_val,
                _ => return value,
            }
        }
    }

    /// Adapts an index expression to a memory's address width.
    ///
    /// A narrower index is zero-extended, because an address that cannot reach
    /// the whole array is not an error. A wider one is refused: dropping high
    /// address bits silently would turn an out-of-range access into a
    /// different in-range one.
    pub fn fit_address(
        &mut self,
        idx: ValueId,
        want: u32,
        at: &AlphanumSpan,
        sink: &mut DiagSink,
    ) -> Option<ValueId> {
        let have = self.ty_of(idx);
        if have.is_signed() {
            sink.err_at(at, format!("an address must be unsigned, found `{}`", have.display()));
            return None;
        }
        let w = have.bit_width();
        if w == want {
            return Some(idx);
        }
        if w < want {
            // A constant address is re-materialised at the address width, so
            // an unrolled `for` reads `mem[2'd1]` rather than
            // `mem[{{1{1'b0}}, 1'b1}]`.
            if let Op::Const(k) = self.values[idx.0 as usize].op {
                return Some(self.emit(Ty::UInt(want), Op::Const(k)));
            }
            return Some(self.emit(Ty::UInt(want), Op::ZExt { arg: idx, to: want }));
        }
        sink.push(
            Diag::error(
                self.span_of(at),
                format!(
                    "an index of `{}` is {} bits wide, but this memory is addressed by {}",
                    anumspan_to_str(at),
                    w,
                    want
                ),
            )
            .with_note(format!("narrow it with `@trunc(x, {})`", want)),
        );
        None
    }

    /// `addr < len`, or `None` when the address cannot name an element this
    /// memory does not have.
    ///
    /// A packed array's dynamic index has had this since the review that found
    /// it aliasing onto a real element; storage never did. `fit_address`
    /// widens and diagnoses but does not range-check, so a `[u16; 12]` read at
    /// index 12 was `t[12]` on a `reg [15:0] t [0:11]` -- `x` in simulation
    /// and unconstrained in synthesis, where the packed-array contract in
    /// docs/overview.md says zero.
    ///
    /// `None` for a power-of-two depth, so the common case costs no logic --
    /// the same rule, and the same reason, as the array guard.
    pub fn address_in_bounds(&mut self, ix: usize, addr: ValueId) -> Option<ValueId> {
        let len = self.mems[ix].len as u128;
        let w = self.mems[ix].addr_width;
        let can_name_a_missing_element = w >= 128 || (1u128 << w) > len;
        if !can_name_a_missing_element {
            return None;
        }
        let ty = self.ty_of(addr);
        let limit = self.emit(ty, Op::Const(len));
        Some(self.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Lt, lhs: addr, rhs: limit }))
    }

    /// Answers `value` when `ok`, and zero otherwise.
    pub fn guarded_read(&mut self, ok: Option<ValueId>, value: ValueId, elem: &Ty) -> ValueId {
        match ok {
            None => value,
            Some(cond) => {
                let zero = self.emit(elem.clone(), Op::Const(0));
                self.emit(elem.clone(), Op::Mux { cond, then_val: value, else_val: zero })
            }
        }
    }

    /// Enters the `then` (or `else`) side of an `if`. The answer is the depth
    /// to hand back to `pop_path`.
    pub fn push_cond(&mut self, value: ValueId, taken: bool) -> usize {
        self.path.push(PathTerm::Cond { value, taken });
        self.path.len() - 1
    }

    /// Enters a match arm: the scrutinee carries one of `labels`, or -- for
    /// the catch-all -- none of the labels the earlier arms claimed.
    pub fn push_labels(&mut self, scrutinee: ValueId, labels: Vec<u128>, taken: bool) -> usize {
        self.path.push(PathTerm::Labels { scrutinee, labels, taken });
        self.path.len() - 1
    }

    pub fn pop_path(&mut self, depth: usize) {
        self.path.truncate(depth);
    }

    fn logical_not(&mut self, v: ValueId) -> ValueId {
        self.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: v })
    }

    /// `v == labels[0] | v == labels[1] | ...`, and `0` for no labels.
    fn any_equal(&mut self, v: ValueId, labels: &[u128]) -> ValueId {
        let ty = self.ty_of(v);
        let mut acc: Option<ValueId> = None;
        for k in labels {
            let konst = self.emit(ty.clone(), Op::Const(*k));
            let eq = self.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Eq, lhs: v, rhs: konst });
            acc = Some(match acc {
                None => eq,
                Some(prev) => self.emit(Ty::BOOL, Op::Bin { op: BinOp::Or, lhs: prev, rhs: eq }),
            });
        }
        match acc {
            Some(v) => v,
            None => self.emit(Ty::BOOL, Op::Const(0)),
        }
    }

    /// Builds the value of the current path, emitting for the first time.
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

    /// Records an assertion, weakened by the path it sits on.
    ///
    /// `path -> cond` is `!path | cond`, so an assertion inside an `if` says
    /// nothing about the cycles the `if` did not take. Writing it as a plain
    /// `cond` would make every conditional assertion fire on the other branch.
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

    /// Names a value unless it is already a signal in its own right.
    ///
    /// A port or a register read has a name the backend depends on, and a
    /// constant is folded rather than declared -- renaming any of them would
    /// produce a reference to a wire that is never emitted.
    /// Name a value only if it does not already have one.
    ///
    /// A single-barrier state's `fire_sN` and that pipe's `<p>_take` are the
    /// same wire, and `fire_sN` is the better name: it is what the state
    /// transition is written in terms of. Naming over it loses that vocabulary
    /// for a synonym.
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
        // `c ? 1'b1 : 1'b0` is `c`. Not cosmetic: an SSA join produces exactly
        // this for a flag set on one branch of an `if`, and a memory write
        // enable is that flag, so without this every conditional write carries
        // a redundant mux into synthesis.
        // `x & 1'b1` and `x | 1'b0` are `x`. The generated handshake produces
        // both -- an input's readiness is an AND over output slots, and with a
        // single output pipe that identity is all there is.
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

    fn is_const(&self, v: ValueId, k: u128) -> bool {
        matches!(&self.values[v.0 as usize].op, Op::Const(c) if *c == k)
    }

    pub fn ty_of(&self, id: ValueId) -> Ty {
        self.values[id.0 as usize].ty.clone()
    }

    fn span(&self, at: &AlphanumSpan) -> Span {
        self.span_of(at)
    }

    pub fn span_of(&self, at: &AlphanumSpan) -> Span {
        self.synthetic_spans.get(&(at.byte_ptr as usize)).copied()
            .unwrap_or_else(|| self.map.span_of(at))
    }

    /// Where the diagnostic being raised right now belongs.
    ///
    /// The innermost statement being lowered, or nowhere if lowering has not
    /// entered one yet -- a parameter list, say, where the caller has a better
    /// span of its own and passes it.
    pub fn here(&self) -> Span {
        match self.anchors.last() {
            Some(s) => *s,
            None => crate::driver::nowhere(),
        }
    }

    /// Enters a statement. The answer is the depth to hand back to
    /// `pop_anchor`, matching how `push_cond` and `pop_path` pair up.
    pub fn push_anchor(&mut self, at: Span) -> usize {
        self.anchors.push(at);
        self.anchors.len() - 1
    }

    pub fn pop_anchor(&mut self, depth: usize) {
        self.anchors.truncate(depth);
    }


    /// Variant list of a named enum, or a diagnostic-free `None` if the table
    /// does not have it (which the caller has already reported).
    pub fn enum_variants(&self, name: &str) -> Option<Vec<(String, u128)>> {
        self.syms.enums.get(name).map(|d| d.variants.clone())
    }

    // ---- the salt protocol -------------------------------------------------
    //
    // Written once, here, and never inline. `pipe_full` and `pipe_empty` read
    // their own port rather than taking a salt argument, because passing the
    // wrong side's salt is the one mistake that compiles, synthesizes, and
    // deadlocks only under back-pressure.

    /// The salt the OTHER side publishes: `wsalt` at a consumer, `rsalt` at a
    /// producer.
    pub(crate) fn salt_from_other(&mut self, ix: usize) -> ValueId {
        let p = &self.pipes[ix];
        let port = if p.is_input { p.wsalt_port } else { p.rsalt_port };
        let name = format!("{}_{}", p.name, if p.is_input { "wsalt" } else { "rsalt" });
        let v = self.emit(SALT, Op::Port(port));
        self.name_value_safe(v, name);
        v
    }

    /// Which entry a salt points at: `salt[0] ^ salt[1]`.
    ///
    /// The gray sequence is 00, 01, 11, 10, so the parity of the two bits is
    /// the low bit of the binary position -- which for two entries is the
    /// index.
    pub(crate) fn salt_idx(&mut self, salt: ValueId, name: String) -> ValueId {
        let b0 = self.emit(Ty::BOOL, Op::Slice { arg: salt, hi: 0, lo: 0 });
        let b1 = self.emit(Ty::BOOL, Op::Slice { arg: salt, hi: 1, lo: 1 });
        let v = self.emit(Ty::BOOL, Op::Bin { op: BinOp::Xor, lhs: b0, rhs: b1 });
        self.name_value_safe(v, name);
        v
    }

    /// Nothing to take: the two salts agree.
    pub(crate) fn pipe_empty(&mut self, ix: usize, rsalt_q: ValueId) -> ValueId {
        let wsalt = self.salt_from_other(ix);
        let v = self.emit_eq(wsalt, rsalt_q);
        let name = format!("{}_empty", self.pipes[ix].name);
        self.name_value_safe(v, name);
        v
    }

    /// Nowhere to put one: the salts differ in BOTH bits, which in gray code
    /// is one lap ahead -- two entries, for a buffer that holds two.
    pub(crate) fn pipe_full(&mut self, ix: usize, wsalt_q: ValueId) -> ValueId {
        let rsalt = self.salt_from_other(ix);
        // BitNot, not LogNot: a one-bit answer here would widen in the compare
        // and `full` would be false almost always.
        let flipped = self.emit(SALT, Op::Un { op: UnOp::BitNot, arg: rsalt });
        let v = self.emit_eq(wsalt_q, flipped);
        let name = format!("{}_full", self.pipes[ix].name);
        self.name_value_safe(v, name);
        v
    }

    /// The salt after a transfer: toggle the bit the index names, or hold.
    pub(crate) fn salt_next(&mut self, salt_q: ValueId, idx: ValueId, enable: ValueId) -> ValueId {
        let one = self.emit(SALT, Op::Const(0b01));
        let two = self.emit(SALT, Op::Const(0b10));
        let bit = self.emit(SALT, Op::Mux { cond: idx, then_val: two, else_val: one });
        let toggled = self.emit(SALT, Op::Bin { op: BinOp::Xor, lhs: salt_q, rhs: bit });
        self.emit(SALT, Op::Mux { cond: enable, then_val: toggled, else_val: salt_q })
    }

    /// One entry out of the pair on the wire.
    ///
    /// A `Mux` over two constant-bounds slices rather than a `DynSlice`: the
    /// latter scales the index to a bit offset, and for a payload whose width
    /// is not a power of two that is a multiplier in front of a 2-way select.
    pub(crate) fn entry_of(&mut self, pair: ValueId, idx: ValueId, ty: &Ty) -> ValueId {
        let w = ty.bit_width();
        let e0 = self.emit(ty.clone(), Op::Slice { arg: pair, hi: w - 1, lo: 0 });
        let e1 = self.emit(ty.clone(), Op::Slice { arg: pair, hi: 2 * w - 1, lo: w });
        self.emit(ty.clone(), Op::Mux { cond: idx, then_val: e1, else_val: e0 })
    }

    /// The entry this side is owed, given its own `rsalt` register.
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

    /// Both entries as one value, entry 0 in the low half.
    pub(crate) fn pack_entries(&mut self, e0: ValueId, e1: ValueId, ty: &Ty) -> ValueId {
        let pair = Ty::Array(Box::new(ty.clone()), 2);
        self.emit(pair, Op::Concat(vec![e1, e0]))
    }

    /// The literal bit pattern a value folds to, if it is a compile-time
    /// constant (handling `Const`, `Cast`, `Concat`, and `Repeat` up to 128
    /// bits so struct constructors like `uop_t(K_NOP, 5'd0, 8'd0)` and tagged
    /// variants like `.Some(8'd5)` work as register and memory reset values).
    pub fn const_of(&self, v: ValueId) -> Option<u128> {
        let def = &self.values[v.0 as usize];
        let w = def.ty.bit_width();
        let mask = |val: u128, bits: u32| -> u128 {
            if bits >= 128 {
                val
            } else if bits == 0 {
                0
            } else {
                val & ((1u128 << bits) - 1)
            }
        };
        match &def.op {
            // Direct `Op::Const(k)` is valid at any width (e.g. `@zeroed()`
            // on a 256-bit `[u32; 8]` array register resets to `256'd0`).
            Op::Const(k) => Some(*k),
            Op::Cast { arg } => {
                self.const_of(*arg)
                    .map(|k| if w > 128 { k } else { mask(k, w) })
            }
            Op::Concat(parts) if w <= 128 => {
                let mut acc: u128 = 0;
                for &p in parts {
                    let pw = self.values[p.0 as usize].ty.bit_width();
                    let pv = self.const_of(p)?;
                    if pw >= 128 {
                        acc = pv;
                    } else {
                        acc = (acc << pw) | mask(pv, pw);
                    }
                }
                Some(mask(acc, w))
            }
            Op::Repeat { arg, times } if w <= 128 => {
                let aw = self.values[arg.0 as usize].ty.bit_width();
                let av = mask(self.const_of(*arg)?, aw);
                let mut acc: u128 = 0;
                for _ in 0..*times {
                    if aw >= 128 {
                        acc = av;
                    } else {
                        acc = (acc << aw) | av;
                    }
                }
                Some(mask(acc, w))
            }
            _ => None,
        }
    }

    /// An equality test between two already-matching operands.
    pub fn emit_eq(&mut self, lhs: ValueId, rhs: ValueId) -> ValueId {
        self.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Eq, lhs, rhs })
    }

    /// Whether a read of `mem` at `addr` collides with the write the source has
    /// offered so far, and what that write would put there.
    ///
    /// `None` when nothing has written the memory yet on this path -- the
    /// common case, and worth answering separately rather than as a mux on a
    /// constant-false: a memory that is only read should emit exactly what it
    /// emitted before this existed.
    ///
    /// "So far" is the whole trick. `lower_mem_write` leaves the write port in
    /// the environment, and every branch join muxes it like any other binding,
    /// so at the moment a read is lowered these three values ARE the writes
    /// that precede it in source order -- already collapsed onto the one port
    /// the memory has, guards and all. Nothing has to walk the statements
    /// again to work out which writes came first.
    pub fn pending_write(
        &mut self,
        mem_ix: usize,
        addr: ValueId,
        env: &Env,
    ) -> Option<(ValueId, ValueId)> {
        let mut answer: Option<(ValueId, ValueId)> = None;
        // Earliest first, each later one layered over the top: two writes to
        // one address in a cycle are resolved by source order, and the port
        // logic resolves them the same way, so what a read sees and what the
        // array ends up holding cannot disagree.
        for slot in 0..self.mem_slots[mem_ix] {
            let (we_key, addr_key, data_key) = Self::mem_port_keys(&self.mems[mem_ix].name, slot);
            let Some(we) = env.get(&we_key).and_then(|b| b.value) else {
                continue;
            };
            if matches!(self.values[we.0 as usize].op, Op::Const(0)) {
                continue;
            }
            let Some(waddr) = env.get(&addr_key).and_then(|b| b.value) else {
                continue;
            };
            let Some(wdata) = env.get(&data_key).and_then(|b| b.value) else {
                continue;
            };
            // `m[i] = v` then `m[i]` is the shape this exists for, and both
            // lines lower `i` to the same value. Emitting `(i == i)` would put
            // a comparator in the netlist that is true by construction, so the
            // identity is worth spotting here rather than hoping a synthesizer
            // spots it later.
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

    pub fn coerce_const_pub(&mut self, value: ValueId, want: &Ty) -> Option<ValueId> {
        self.coerce_const(value, want)
    }

    /// The bit pattern a literal takes at another type, or `None` if it has
    /// no honest one there.
    ///
    /// A NEGATIVE literal is the reason this is not just a copy. `-4` is a
    /// three-bit signed `0b100`, and copying that into eight bits reads as
    /// `+4`: the sign has to be extended with the value. It also has no
    /// unsigned form at all, so `let k: u8 = -1` is refused rather than
    /// silently becoming 1.
    fn retype_literal(konst: u128, have: &Ty, want: &Ty) -> Option<u128> {
        let hw = have.bit_width();
        let is_negative =
            have.is_signed() && hw > 0 && hw <= 128 && (konst >> (hw - 1)) & 1 == 1;
        if !is_negative {
            return literal_fits(konst, want).then_some(konst);
        }
        if !want.is_signed() {
            return None;
        }
        let ww = want.bit_width();
        if ww < hw {
            return None;
        }
        let sign_bits = if hw >= 128 { 0 } else { !((1u128 << hw) - 1) };
        Some(if ww >= 128 {
            konst | sign_bits
        } else {
            (konst | sign_bits) & ((1u128 << ww) - 1)
        })
    }

    /// Coerces `value` to `want`, inserting an extension or truncation only
    /// when the value is a constant that provably fits. Anything else is the
    /// user's decision and must be written explicitly.
    fn coerce_const(&mut self, value: ValueId, want: &Ty) -> Option<ValueId> {
        let have = self.ty_of(value);
        if have == *want {
            return Some(value);
        }
        // Only a literal that never named a width may take one from context.
        // `a + 16'd1` on a `u8` used to compile, emitting `a + 8'd1`: the
        // literal said sixteen bits and got eight, which is precisely the
        // silent truncation the strict-width rule promises never happens.
        if !self.values[value.0 as usize].unsized_literal {
            return None;
        }
        let konst = match &self.values[value.0 as usize].op {
            Op::Const(k) => *k,
            _ => return None,
        };
        let have = self.ty_of(value);
        let konst = Self::retype_literal(konst, &have, want)?;
        let id = self.emit(want.clone(), Op::Const(konst));
        // Still unsized: it may be adapted again further up the expression.
        self.mark_unsized_literal(id);
        Some(id)
    }

    /// Records that a value is an unsized literal, so it may take its width
    /// from context.
    fn mark_unsized_literal(&mut self, id: ValueId) {
        self.values[id.0 as usize].unsized_literal = true;
    }

    /// Extends both operands of a comparison to a common type wide enough that
    /// the comparison cannot misorder.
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

        // A constant is re-materialised at the wanted width rather than
        // concatenated with zeros. Both are correct; only one is readable.
        // `mem[i]` inside an unrolled `for` is the case that made it worth
        // doing -- the index is a constant whose natural width is one bit, and
        // the address port wants two, so without this the output reads
        // `mem[{{1{1'b0}}, 1'b1}]` where it should read `mem[2'd1]`.
        if let Op::Const(k) = self.values[value.0 as usize].op
            && let Some(v) = Self::retype_literal(k, &have, want) {
                return self.emit(want.clone(), Op::Const(v));
            }

        let to = want.bit_width();
        let width_already_matches = have.bit_width() == to;
        let widened = if width_already_matches {
            value
        } else if have.is_signed() {
            self.emit(have.with_width(to), Op::SExt { arg: value, to })
        } else {
            self.emit(have.with_width(to), Op::ZExt { arg: value, to })
        };

        // Only the signedness can still differ, and that is a reinterpretation.
        let signedness_already_matches = self.ty_of(widened) == *want;
        if signedness_already_matches {
            widened
        } else {
            self.emit(want.clone(), Op::Cast { arg: widened })
        }
    }
}

/// Lowers a combinational `fun` into a `Module`.
///
/// Output parameters (`out T`) become output ports, which is how a function
/// expresses a module with more than one result -- k2g_shift.sv has three.
pub fn lower_function(
    map: &SourceMap,
    syms: &Symbols,
    bodies: &HashMap<String, &FunctionDecl>,
    decl: &FunctionDecl,
    sink: &mut DiagSink,
) -> Option<Module> {
    // Errors from EARLIER declarations are not this one's failure: the sink
    // is shared by the whole compilation, so `has_errors` would make every
    // declaration after the first bad one return `None` without a reason.
    let errors_before = sink.error_mark();
    let mut low = Lowerer::new(map, syms, bodies);
    let mut env: Env = Env::new();
    let mut out_ports: Vec<(PortId, String)> = Vec::new();

    for arg in &decl.args.entries {
        let name = anumspan_to_str(&arg.arg_name).to_string();
        let ty = match resolve_type_expr(&arg.type_expr, syms) {
            Ok(t) => t,
            Err(e) => {
                sink.err_at(&arg.arg_name, e.message());
                return None;
            }
        };
        // `inout` is by reference and readable, so at a module boundary it is
        // two ports: the value that came in, and the value going back. Named
        // `x` and `x_out` rather than a Verilog `inout`, which is a tri-state
        // and not what this means. Inside a call it is neither -- the call is
        // inlined and the caller's own variable is updated in place.
        let is_inout = matches!(arg.qualifier, ArgTypeQualifier::Inout);
        let dir = match arg.qualifier {
            ArgTypeQualifier::In => PortDir::In,
            ArgTypeQualifier::Out => PortDir::Out,
            ArgTypeQualifier::Inout => PortDir::In,
            _ => {
                sink.err_at(
                    &arg.arg_name,
                    "pipe parameters need a `process` or `sequence`, not a `fun`",
                );
                return None;
            }
        };

        let port_id = PortId(low.ports.len() as u32);
        low.ports.push(Port { name: name.clone(), dir, ty: ty.clone() });

        if is_inout {
            let back = PortId(low.ports.len() as u32);
            low.ports.push(Port {
                name: format!("{}_out", name),
                dir: PortDir::Out,
                ty: ty.clone(),
            });
            let v = low.emit(ty.clone(), Op::Port(port_id));
            low.values[v.0 as usize].name = Some(name.clone());
            out_ports.push((back, name.clone()));
            // Readable because it arrived with a value, assignable because the
            // caller sees what it leaves.
            env.insert(
                name,
                Binding { value: Some(v), ty, is_output: true, is_mutable: false },
            );
            continue;
        }

        match dir {
            PortDir::In => {
                let v = low.emit(ty.clone(), Op::Port(port_id));
                low.values[v.0 as usize].name = Some(name.clone());
                env.insert(name, Binding::constant(v, ty));
            }
            PortDir::Out => {
                out_ports.push((port_id, name.clone()));
                // An `out` parameter is assignable through `is_output`, not through
                // `is_mutable`: it is written once and read back by the caller.
                env.insert(
                    name,
                    Binding { value: None, ty, is_output: true, is_mutable: false },
                );
            }
        }
    }

    let fn_name = anumspan_to_str(&decl.name).to_string();
    let ret_ty = match &decl.return_type {
        Some(t) => match resolve_type_expr(t, syms) {
            Ok(ty) => Some(ty),
            Err(e) => {
                sink.err_at(&decl.name, e.message());
                return None;
            }
        },
        None => None,
    };

    let ret_ctx = low.enter_return_ctx(fn_name.clone(), ret_ty.clone(), &mut env);
    if let (Some(ty), Some(ret_var)) = (&ret_ty, &ret_ctx.ret_var) {
        let port_name = if low.ports.iter().any(|p| p.name == "result") {
            "ret_out".to_string()
        } else {
            "result".to_string()
        };
        let port_id = PortId(low.ports.len() as u32);
        low.ports.push(Port { name: port_name, dir: PortDir::Out, ty: ty.clone() });
        out_ports.push((port_id, ret_var.clone()));
    }

    if out_ports.is_empty() {
        let span = map.span_of(&decl.name);
        sink.err_span(
            span,
            "a function lowered to hardware needs at least one `out` parameter or `->` return type",
        );
        sink.push(
            Diag::error(span, "no outputs")
                .with_note("write `-> u32` or `result: out u32` in the signature"),
        );
        low.leave_return_ctx();
        return None;
    }

    let lowered_ok = lower_stmts(&mut low, &decl.body, &mut env, sink);
    low.leave_return_ctx();
    lowered_ok?;

    if ret_ty.is_some() {
        let done_val = env.get(&ret_ctx.done_var).and_then(|b| b.value);
        if done_val != ret_ctx.done_true {
            sink.push(
                Diag::error(
                    map.span_of(&decl.name),
                    format!("`{}` does not return a value on every path", fn_name),
                )
                .with_note("ensure every branch ends with `return <expr>`"),
            );
            return None;
        }
    }

    let mut drivers = Vec::new();
    for (port_id, name) in &out_ports {
        match env.get(name).and_then(|b| b.value) {
            Some(v) => drivers.push((*port_id, v)),
            None => {
                sink.err_span(
                    map.span_of(&decl.name),
                    format!("output `{}` is never assigned", name),
                );
                return None;
            }
        }
    }

    if sink.errored_since(errors_before) {
        return None;
    }

    Some(Module {
        calls: low.calls.iter().cloned().collect(),
        params: low.params,
        nets: Vec::new(),
        instances: Vec::new(),
        asserts: low.asserts,
        mems: Vec::new(),
        name: anumspan_to_str(&decl.name).to_string(),
        ports: low.ports,
        values: low.values,
        drivers,
        regs: Vec::new(),
    })
}

/// Lowers a `process` into a clocked module.
///
/// The body is what happens on every cycle. A `var` is a register: reads see
/// the value at the start of the cycle plus whatever the body has already
/// assigned, and the value left at the end is what gets clocked in. That is
/// the SystemVerilog `_next` shadow idiom with the shadow removed -- the first
/// line of k2g_decode's next-state block is literally `pfx_next = pfx;`.
///
/// A conditional assignment therefore becomes a clock enable for free: an
/// unassigned register keeps its value, so `if go then c = c + 1` lowers to
/// `c <= go ? c + 1 : c`, which is what synthesis wants to see.
/// Whether a process body contains a blocking operation, looking through the
/// `loop` that usually wraps it.
///
/// Needed before the body is lowered, because whether a `bram` has anywhere to
/// put its read cycle is decided by whether there are states at all.
fn blocks_somewhere(body: &[PrecResInnerStmt]) -> bool {
    body.iter().any(|stmt| match stmt {
        PrecResInnerStmt::Loop(l) => match &l.repeat_expr {
            PrecResExpr::StmtBlock(b) => b.components.iter().any(crate::ir_fsm::contains_barrier),
            other => crate::ir_fsm::contains_barrier(&PrecResInnerStmt::TailVal(other.clone())),
        },
        other => crate::ir_fsm::contains_barrier(other),
    })
}

/// The half-open range a `for` runs over.
///
/// Two spellings, from desc.md:94. `0..n` is the range itself. `for k in arr`
/// iterates a memory, and means `0..len` -- the binding is the INDEX, because
/// a memory element is reached by subscript and handing back a copy would hide
/// that every read is a port.
fn for_bounds(
    low: &mut Lowerer,
    target: &PrecResExpr,
    at: &crate::lex::AlphanumSpan,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<(u128, u128)> {
    if let PrecResExpr::Span(span) = target {
        let lo = const_operand(low, &span.left, at, "the start of this range", env, sink)?;
        let hi = const_operand(low, &span.right, at, "the end of this range", env, sink)?;
        if hi < lo {
            sink.push(
                Diag::error(
                    low.span(at),
                    format!("this range runs backwards: `{}..{}`", lo, hi),
                )
                .with_note("a `for` range is half-open and counts up"),
            );
            return None;
        }
        return Some((lo, hi));
    }

    if let PrecResExpr::Ref(n) = target {
        let name = anumspan_to_str(n);
        if let Some(Ty::Mem { len, .. }) = env.get(name).map(|b| b.ty.clone()) {
            return Some((0, len as u128));
        }
    }

    sink.push(
        Diag::error(low.span(at), "a `for` iterates a range or an array")
            .with_note("write `for i in 0..n`, or name an array to walk its indices"),
    );
    None
}

/// An expression that has to be known at compile time.
///
/// Lowered rather than folded syntactically, so a constant parameter counts:
/// by the time a body is lowered, `n: u8 = 4` is already an `Op::Const` in the
/// environment, and refusing it would make every parameterised design write
/// its sizes twice.
fn const_operand(
    low: &mut Lowerer,
    expr: &PrecResExpr,
    at: &crate::lex::AlphanumSpan,
    what: &str,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<u128> {
    // Two paths reach a compile-time constant and they used to accept
    // different things: `const_eval` reads the syntax and folds literal
    // arithmetic, while this lowered first and demanded the result BE a
    // literal. Lowering does not fold `2 * 2`, so `[u8; 2 * 2]` and
    // `@slice(x, b, 2 * 2)` were fine and `for i in 0..(2 * 2)` was not --
    // the same expression, constant in one place and not in another.
    //
    // Syntax first because it is pure: it raises no diagnostics and emits no
    // values for an expression that was never going to be used at runtime.
    // Lowering still gets its turn, and is the one that can see a constant
    // parameter, which the syntax cannot.
    if let Ok(k) = const_eval_with(expr, low.syms) {
        return Some(k);
    }
    let v = lower_expr(low, expr, env, sink)?;
    match low.values[v.0 as usize].op {
        Op::Const(k) => {
            let ty = low.ty_of(v);
            let w = ty.bit_width();
            if ty.is_signed() && w > 0 && w <= 128 && ((k >> (w - 1)) & 1) == 1 {
                sink.err_span(low.span(at), format!("{} cannot be negative", what));
                return None;
            }
            Some(k)
        }
        _ => {
            sink.push(
                Diag::error(
                    low.span(at),
                    format!("{} is not known at compile time", what),
                )
                .with_note(
                    "a `for` is unrolled, so its trip count has to be a literal or a constant \
                     parameter",
                ),
            );
            None
        }
    }
}

/// The binary operator behind a compound assignment.
///
/// `~=` is absent on purpose: `~` is unary inversion, so `x ~= y` has no
/// reading that is not a guess between "invert" and "not equal". The lexer
/// accepts it, and lowering says it is not supported rather than picking one.
fn compound_op(kind: crate::lex::AssignStmtKind) -> Option<BuiltinOp> {
    use crate::lex::AssignStmtKind as K;
    Some(match kind {
        K::AddAssign => BuiltinOp::Add,
        K::SubAssign => BuiltinOp::Sub,
        K::MulAssign => BuiltinOp::Mul,
        K::DivAssign => BuiltinOp::Div,
        K::ModAssign => BuiltinOp::Mod,
        K::ShlAssign => BuiltinOp::Shl,
        K::ShrAssign => BuiltinOp::Shr,
        K::AndAssign => BuiltinOp::And,
        K::OrAssign => BuiltinOp::Or,
        K::XorAssign => BuiltinOp::Xor,
        K::PlainAssign | K::InvertAssign => return None,
    })
}

/// How the author wrote it, for the diagnostic.
fn compound_spelling(kind: crate::lex::AssignStmtKind) -> &'static str {
    use crate::lex::AssignStmtKind as K;
    match kind {
        K::AddAssign => "+=",
        K::SubAssign => "-=",
        K::MulAssign => "*=",
        K::DivAssign => "/=",
        K::ModAssign => "%=",
        K::ShlAssign => "<<=",
        K::ShrAssign => ">>=",
        K::AndAssign => "&=",
        K::OrAssign => "|=",
        K::XorAssign => "^=",
        K::InvertAssign => "~=",
        K::PlainAssign => "=",
    }
}

pub fn lower_process(
    map: &SourceMap,
    syms: &Symbols,
    bodies: &HashMap<String, &FunctionDecl>,
    decl: &ProcessDecl,
    sink: &mut DiagSink,
) -> Option<Module> {
    // Errors from EARLIER declarations are not this one's failure: the sink
    // is shared by the whole compilation, so `has_errors` would make every
    // declaration after the first bad one return `None` without a reason.
    let errors_before = sink.error_mark();
    let mut low = Lowerer::new(map, syms, bodies);
    let mut env: Env = Env::new();

    // Clock and reset are implicit.
    low.declare_clock(&mut env);

    for arg in &decl.args.entries {
        let name = anumspan_to_str(&arg.arg_name).to_string();
        if name == "clk" || name == "rst_n" {
            sink.err_at(&arg.arg_name, format!("`{}` is implicit on a process", name));
            return None;
        }
        let kind = classify_param(&low, arg, sink)?;
        // A plain parameter is configuration, folded here and gone. Everything
        // that changes cycle to cycle is a pipe.
        let is_input = match kind {
            ParamKind::Constant => {
                low.declare_constant(arg, &mut env, sink)?;
                continue;
            }
            ParamKind::Pipe { is_input } => is_input,
        };
        let ty = match resolve_type_expr(&arg.type_expr, syms) {
            Ok(t) => t,
            Err(e) => {
                sink.err_at(&arg.arg_name, e.message());
                return None;
            }
        };
        if ty.is_memory() {
            sink.push(
                Diag::error(
                    map.span_of(&arg.arg_name),
                    format!("`{}` is a memory, which cannot be a parameter", name),
                )
                .with_note("declare it inside the process with `var`"),
            );
            return None;
        }
        // A pipe becomes three flat ports. That is the flattening
        // k3g_chan.sv:60 already pre-commits to for the yosys-slang risk --
        // "every process port list flattens to ... triples and the rules stay
        // exactly as written". The triple is a salt each way and the pair of
        // entries; the flattening is what was being promised, not the names.
        let mk = |low: &mut Lowerer, suffix: &str, dir: PortDir, ty: Ty| {
            let id = PortId(low.ports.len() as u32);
            low.ports.push(Port { name: format!("{}_{}", name, suffix), dir, ty });
            id
        };
        let (vdir, rdir, ddir) = if is_input {
            (PortDir::In, PortDir::Out, PortDir::In)
        } else {
            (PortDir::Out, PortDir::In, PortDir::Out)
        };
        let wsalt_port = mk(&mut low, "wsalt", vdir, SALT);
        let rsalt_port = mk(&mut low, "rsalt", rdir, SALT);
        let pair = Ty::Array(Box::new(ty.clone()), 2);
        let data_port = mk(&mut low, "data", ddir, pair.clone());

        let data_value = if is_input {
            let v = low.emit(pair, Op::Port(data_port));
            low.values[v.0 as usize].name = Some(format!("{}_data", name));
            Some(v)
        } else {
            None
        };
        low.pipes.push(PipeInfo {
            name: name.clone(),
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
    }

    // Registers are the leading `var` declarations. Taking them before the
    // body runs is what makes them readable from anywhere in it.
    let mut reg_names: Vec<String> = Vec::new();
    let mut reg_resets: Vec<u128> = Vec::new();
    let mut reg_tys: Vec<Ty> = Vec::new();
    let mut body_start = 0usize;

    for stmt in &decl.body {
        let var_decl = match stmt {
            PrecResInnerStmt::VarDecl(d) if d.is_mutable => d,
            _ => break,
        };
        let name = anumspan_to_str(&var_decl.head_name()).to_string();
        let ty = match &var_decl.ty_expr {
            Some(t) => match resolve_type_expr(t, syms) {
                Ok(t) => t,
                Err(e) => {
                    sink.err_at(&var_decl.head_name(), e.message());
                    return None;
                }
            },
            None => {
                sink.err_at(&var_decl.head_name(), "a register needs a declared type");
                return None;
            }
        };
        // A memory is storage rather than a value, so it takes neither a
        // register slot nor a reset value of its own -- the reset, if there is
        // one, applies to every element.
        if let Ty::Mem { elem, len, kind } = ty.clone() {
            // A block RAM reads SYNCHRONOUSLY: the value arrives a cycle
            // after the address. That cycle has to go somewhere the source can
            // point at, and the only place in this language that can hold one
            // is a state of a blocking `process` -- so a `bram` read is a
            // statement of its own, `let x = mem[i]`, and costs a state. Where
            // there are no states there is nowhere to put it.
            //
            // `bkram` is a different thing again: banked, with conflict
            // minimisation, which is a placement problem rather than a
            // scheduling one.
            if kind == MemKind::BankedRam {
                sink.push(
                    Diag::error(
                        map.span_of(&var_decl.head_name()),
                        "`#[impl(bkram)]` is not supported yet",
                    )
                    .with_note(
                        "banking needs a conflict model; `lutram` and `bram` are available",
                    ),
                );
                return None;
            }
            if kind == MemKind::BlockRam && !blocks_somewhere(&decl.body) {
                sink.push(
                    Diag::error(
                        map.span_of(&var_decl.head_name()),
                        "a `bram` read takes a cycle, and this process has no state to put it in",
                    )
                    .with_note(
                        "a `bram` belongs in a process that blocks, where `let x = mem[i]` is a state of its own; use `lutram` for an asynchronous read",
                    ),
                );
                return None;
            }
            let reset = match &var_decl.assign_val {
                None => None,
                Some(e) => {
                    let anchor = low.push_anchor(map.span_of(&var_decl.head_name()));
                    let v = lower_expr_expecting(&mut low, e, Some(&elem), &env, sink);
                    low.pop_anchor(anchor);
                    let v = v?;
                    match low.const_of(v) {
                        Some(k) => Some(k),
                        None => {
                            sink.push(
                                Diag::error(
                                    map.span_of(&var_decl.head_name()),
                                    "a memory resets every element to the same constant",
                                )
                                .with_note(
                                    "write a constant reset value (such as `@zeroed()` or an enum variant), or leave the initialiser off for a memory that powers up undefined",
                                ),
                            );
                            return None;
                        }
                    }
                }
            };
            // A block RAM has no reset. The reset a `lutram` gets is a loop
            // over every element in the clocked block, which for distributed
            // RAM is what it already is -- but a block RAM that is written on
            // reset is not a block RAM at all: the synthesizer cannot infer
            // one, and what comes out is 8192 flip-flops for a 256x32 table.
            // Refusing beats silently producing that.
            if kind == MemKind::BlockRam && reset.is_some() {
                sink.push(
                    Diag::error(
                        map.span_of(&var_decl.head_name()),
                        format!("`{}` is a block RAM, which cannot be reset", name),
                    )
                    .with_note(
                        "leave the initialiser off; a block RAM powers up from the bitstream, and resetting one costs a flip-flop per bit",
                    ),
                );
                return None;
            }
            low.declare_memory(name, *elem, len, kind, reset, &mut env);
            body_start += 1;
            continue;
        }

        let init = match &var_decl.assign_val {
            Some(e) => e,
            None => {
                sink.err_at(&var_decl.head_name(), "a register needs a reset value");
                return None;
            }
        };
        let anchor = low.push_anchor(map.span_of(&var_decl.head_name()));
        let reset_value = lower_expr_expecting(&mut low, init, Some(&ty), &env, sink);
        low.pop_anchor(anchor);
        let reset_value = reset_value?;
        let reset = match low.const_of(reset_value) {
            Some(k) => k,
            None => {
                sink.err_at(
                    &var_decl.head_name(),
                    "a register's reset value must be a constant",
                );
                return None;
            }
        };

        let held = low.emit(ty.clone(), Op::RegRead(reg_names.len() as u32));
        low.values[held.0 as usize].name = Some(name.clone());
        env.insert(name.clone(), Binding::variable(held, ty.clone()));
        reg_names.push(name);
        reg_resets.push(reset);
        reg_tys.push(ty);
        body_start += 1;
    }

    // What the check is really asking is whether the process is observable.
    // A `port` is a way to be observed -- fewer guarantees than a pipe, and
    // still a wire leaving the module -- so a process made only of them is a
    // boundary block rather than a mistake.
    let has_ports = low
        .ports
        .iter()
        .any(|p| p.name != "clk" && p.name != "rst_n");
    if !has_ports {
        sink.push(
            Diag::error(
                map.span_of(&decl.name),
                "a process needs at least one pipe or `port`",
            )
            .with_note(
                "a process with no channels and no ports computes nothing anything else can see; a plain parameter is folded at compile time and is not one",
            ),
        );
        return None;
    }

    // What the body MEANS, and it is the `loop` that decides.
    //
    // A process body is a program: it runs once and then the process stops
    // (desc.md:37, "may stop (reach terminal state)"). `loop` is what makes it
    // repeat. So there are three shapes, not two:
    //
    //   * a `loop` with blocking `@rcv`/`@send` -- a state machine, one state
    //     per barrier, wrapping back to the first;
    //   * a `loop` with none -- one pass per cycle, forever, which is the
    //     elastic form below;
    //   * a linear body -- one pass, then the terminal state.
    //
    // The middle one used to be spelled by leaving the `loop` out, which gave
    // a linear body the meaning of an infinite one and left the terminal state
    // with no way to be written at all.
    let rest = &decl.body[body_start..];
    let loop_body: Option<Vec<PrecResInnerStmt>> = match rest {
        [PrecResInnerStmt::Loop(l)] => match &l.repeat_expr {
            PrecResExpr::StmtBlock(b) => Some(b.components.clone()),
            _ => {
                sink.err_span(
                    map.span_of(&decl.name),
                    "a `loop` in a process needs an indented body",
                );
                return None;
            }
        },
        _ => None,
    };
    let repeats = loop_body.is_some();
    let body_stmts: Vec<PrecResInnerStmt> = match &loop_body {
        Some(b) => b.clone(),
        None => rest.to_vec(),
    };
    let blocks = body_stmts.iter().any(crate::ir_fsm::contains_barrier);

    if blocks {
        let loop_body = body_stmts.clone();
        return crate::ir_fsm::lower_blocking(
            map, decl, low, env, Vec::new(), reg_names, reg_tys, reg_resets, &loop_body,
            repeats, sink,
        );
    }

    // The nonblocking path has lexical scopes too. Resolve declarations
    // before combinational branch lowering joins the outer environment.
    let globals = env.keys().cloned()
        .chain(low.pipes.iter().map(|p| p.name.clone()))
        .chain(syms.funcs.keys().cloned())
        .chain(syms.structs.keys().cloned())
        .chain(syms.enums.keys().cloned())
        .chain(syms.enums.values().flat_map(|e| e.variants.iter().map(|(n, _)| n.clone())))
        .collect();
    let scoped = crate::ir_scope::resolve(&body_stmts, globals, sink)?;
    low.synthetic_spans = scoped.origins.clone();
    sink.set_synthetic_spans(scoped.origins);
    let body_stmts = scoped.stmts;

    // ---- the generated handshake ------------------------------------------
    //
    // One registered entry per output pipe, which is the shape k3g_expand.sv
    // hand-writes: `uops.valid = busy; iops.ready = !busy || uops.ready`.
    // `valid` is a register output and nothing else can drive it, so channel
    // rule 3 -- `valid` must not depend combinationally on `ready` -- holds by
    // construction rather than by review.
    let mut generated: Vec<Reg> = Vec::new();

    // A linear body runs ONCE. `done` is what makes the process stop: it is
    // low for the first cycle after reset and high forever after, and while it
    // is high nothing transfers and no register moves. With a `loop` there is
    // no such register and the body simply repeats.
    let done: Option<ValueId> = if repeats {
        None
    } else {
        let ix = reg_names.len() + generated.len();
        let d = low.emit(Ty::BOOL, Op::RegRead(ix as u32));
        low.values[d.0 as usize].name = Some("done".to_string());
        let one = low.emit(Ty::BOOL, Op::Const(1));
        generated.push(Reg { name: "done".to_string(), ty: Ty::BOOL, reset: 0, next: one });
        Some(d)
    };
    let running: Option<ValueId> = done.map(|d| low.logical_not(d));

    // A CONSUMER holds two bits and nothing else. `rsalt` is the whole of what
    // it publishes: toggling it IS saying "I took that one", and the producer
    // learns at the next edge rather than through a wire it drives this one.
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
            reset: 0,
            next: rsalt_q,
        });
        low.pipes[ix].salt_reg = Some(slot);

        let ridx = low.salt_idx(rsalt_q, format!("{}_ridx", pname));
        let pair = low.pipes[ix].data_value.expect("an input pipe has a data value");
        let item = low.entry_of(pair, ridx, &ty);
        low.name_value_safe(item, format!("{}_item", pname));
        low.pipes[ix].item = Some(item);
        low.pipes[ix].idx = Some(ridx);
    }

    // A PRODUCER holds the two entries and two bits. It only ever pushes --
    // there is no pop, because taking is the consumer's business and it does
    // not need this side's help to do it.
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
        // `_q`, because a register named `<p>_wsalt` would collide with the
        // port of that name in the emitted Verilog.
        let wsalt_q = low.emit(SALT, Op::RegRead((base + 2) as u32));
        low.name_value_safe(wsalt_q, format!("{}_wsalt_q", pname));
        generated.push(Reg { name: format!("{}_e0", pname), ty: ty.clone(), reset: 0, next: e0 });
        generated.push(Reg { name: format!("{}_e1", pname), ty: ty.clone(), reset: 0, next: e1 });
        generated.push(Reg {
            name: format!("{}_wsalt_q", pname),
            ty: SALT,
            reset: 0,
            next: wsalt_q,
        });

        // Room is "not full", and full is a comparison of two registers: ours
        // and the consumer's. Neither side's answer passes through the other's
        // combinational logic, which is the property the whole protocol is for.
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
        let rsalt_q = {
            let slot = low.pipes[ix].salt_reg.expect("an input pipe has an rsalt register");
            low.emit(SALT, Op::RegRead(slot as u32))
        };
        let empty = low.pipe_empty(ix, rsalt_q);
        let offered = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: empty });
        // Only this input's availability and process execution matter.
        // Dependencies on other transfers must be explicit in source paths.
        let fired = narrow_to_path(&mut low, offered, running);
        low.values[fired.0 as usize].name = Some(format!("{}_xfer", low.pipes[ix].name));
        low.pipes[ix].fired = Some(fired);
    }

    lower_stmts(&mut low, &body_stmts, &mut env, sink)?;
    if let Some(r) = running {
        for ix in 0..low.asserts.len() {
            let cond = low.asserts[ix].cond;
            let stopped = low.logical_not(r);
            low.asserts[ix].cond = low.emit(
                Ty::BOOL,
                Op::Bin {
                    op: BinOp::Or,
                    lhs: stopped,
                    rhs: cond,
                },
            );
        }
    }
    low.stop_writes = running;
    low.settle_memories(&env);

    let mut drivers = Vec::new();

    // One pass per cycle, so what the body offered IS what the port carries
    // this cycle. A `port` has no handshake to register against.
    //


    for ix in 0..low.pipes.len() {
        let pipe = low.pipes[ix].clone();
        if pipe.is_input {
            // A request is necessary: a pipe only observed with @peek, or
            // never referenced, must retain its item. The path further
            // narrows the request to the branch that actually executes it.
            // Taking IS toggling, so the enable has to be the TRANSFER and not
            // merely this side's willingness. `fired` already carries the
            // "something is offered" half; under valid/ready that half lived at
            // the producer, which is why `ready` alone used to be enough here.
            // It is not enough now: a toggle with nothing to take walks the
            // read index past an entry that was never written.
            //
            // This is literally the value `got` is bound to, which is what
            // makes the claim rule hold by construction rather than by review.
            let claimed = low.pipe_transfer(ix);
            low.name_value_safe(claimed, format!("{}_take", pipe.name));

            let slot = pipe.salt_reg.expect("an input pipe has an rsalt register");
            let rsalt_q = low.emit(SALT, Op::RegRead(slot as u32));
            let ridx = pipe.idx.expect("an input pipe has its index computed");
            let next = low.salt_next(rsalt_q, ridx, claimed);
            generated[slot - reg_names.len()].next = next;
            drivers.push((pipe.rsalt_port, rsalt_q));
            continue;
        }
        let base = pipe.slot_reg.expect("an output pipe has a slot");
        let e0 = low.emit(pipe.ty.clone(), Op::RegRead(base as u32));
        let e1 = low.emit(pipe.ty.clone(), Op::RegRead((base + 1) as u32));
        let wsalt_q = low.emit(SALT, Op::RegRead((base + 2) as u32));

        let sent = match pipe.sent {
            Some(v) => v,
            None => e0,
        };

        // THE OFFER IS ITS OWN PATH, and nothing else. One rule, the same one
        // a process with states follows: a pipe is claimed where the program
        // asks for it, under the condition it asks.
        // ...and there has to be somewhere to put it. `@try_send` answers
        // whether there was, and a body that ignores the answer must not
        // overwrite an entry the consumer has not taken.
        let push = low.pipe_transfer(ix);
        low.name_value_safe(push, format!("{}_push", pipe.name));

        // ONE entry is written and it is the one `widx` names. There is no
        // pop, no skid-to-head move and no second copy of the payload: a
        // producer that only ever pushes cannot get those cases wrong.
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

        // Both are register outputs. Nothing the consumer drives reaches them.
        let pair = low.pack_entries(e0, e1, &pipe.ty);
        drivers.push((pipe.wsalt_port, wsalt_q));
        drivers.push((pipe.data_port, pair));
    }

    let mut regs = Vec::new();
    for (ix, name) in reg_names.iter().enumerate() {
        let next = env
            .get(name)
            .and_then(|b| b.value)
            .expect("a register is bound when it is declared");
        // The terminal state holds whatever the single pass left behind.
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
            reset: reg_resets[ix],
            next,
        });
    }

    regs.extend(generated);

    if sink.errored_since(errors_before) {
        return None;
    }

    Some(Module {
        calls: low.calls.iter().cloned().collect(),
        params: low.params,
        nets: Vec::new(),
        instances: Vec::new(),
        asserts: low.asserts,
        mems: low.mems,
        name: anumspan_to_str(&decl.name).to_string(),
        ports: low.ports,
        values: low.values,
        drivers,
        regs,
    })
}


/// `let (item, got) = @try_rcv(p)` and `let (item, present) = @peek(p)`.
///
/// The only tuple-producing forms in the language, so this is deliberately
/// narrow rather than a general tuple type.
///
/// They differ in one thing and it is the whole difference: `@try_rcv`
/// completes a transfer and `@peek` does not. A peek reads `valid` and `data`
/// and asks for nothing, so it does not spend the pipe's one operation for the
/// cycle and the item is still there afterwards.
fn lower_try_rcv_binding(
    low: &mut Lowerer,
    decl: &crate::parse::VarDeclStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let takes_two = decl.names().len() == 2;
    if !takes_two {
        sink.err_at(&decl.head_name(), "a tuple binding takes exactly two names here");
        return None;
    }
    let init = match &decl.assign_val {
        Some(e) => e,
        None => {
            sink.err_at(&decl.head_name(), "a tuple binding needs an initialiser");
            return None;
        }
    };
    let (pipe_expr, kind) = match init {
        PrecResExpr::Call { base, args } => match &**base {
            PrecResExpr::Builtin(BuiltinOp::TryRecieve) if args.len() == 1 => {
                (&args[0], Some(BuiltinOp::TryRecieve))
            }
            PrecResExpr::Builtin(BuiltinOp::Peek) if args.len() == 1 => {
                (&args[0], Some(BuiltinOp::Peek))
            }
            _ => (init, None),
        },
        _ => (init, None),
    };
    let Some(kind) = kind else {
        sink.err_at(&decl.head_name(), "only `@try_rcv(p)` and `@peek(p)` produce a pair");
        return None;
    };
    let takes = kind == BuiltinOp::TryRecieve;
    let what = if takes { "@try_rcv" } else { "@peek" };
    let pipe_name = match pipe_expr {
        PrecResExpr::Ref(n) => anumspan_to_str(n).to_string(),
        _ => {
            sink.err_at(&decl.head_name(), format!("`{}` needs a pipe name", what));
            return None;
        }
    };
    // A `port in` answers both questions at once and spends nothing doing it.

    let ix = match low.pipes.iter().position(|p| p.name == pipe_name) {
        Some(i) => i,
        None => {
            sink.err_at(&decl.head_name(), format!("`{}` is not a pipe of this {}", pipe_name, low.declaration_kind()));
            return None;
        }
    };
    if !low.pipes[ix].is_input {
        let verb = if takes { "received from" } else { "peeked at" };
        sink.err_at(
            &decl.head_name(),
            format!("`{}` is an `out` pipe; it cannot be {}", pipe_name, verb),
        );
        return None;
    }
    if takes {
        low.claim_transfer(&pipe_name, low.pipes[ix].used, true, sink)?;
    }
    let ty = low.pipes[ix].ty.clone();
    // The entry this side is owed, not the pair on the wire.
    let data = low.pipes[ix].item.expect("an input pipe has an item");
    // A peek answers "is one being offered", which is the two salts disagreeing
    // and nothing else. A `@try_rcv` answers "did one transfer", which also
    // needs this side to have taken it -- so on a cycle the process is not
    // accepting, the two disagree, and that disagreement is what a peek is for.
    let answer = if takes {
        low.request_pipe(ix, None)
    } else if low.in_pipeline {
        // A sequence's eligibility for a nonblocking input IS `present` --
        // whether the stage moves is applied to the take, not to the answers
        // (ir_pipe.rs) -- so it is already in hand, and a second compare would
        // be the same wire twice.
        low.pipes[ix].fired.expect("a sequence's nonblocking input has its `present`")
    } else {
        let rsalt_q = {
            let slot = low.pipes[ix].salt_reg.expect("an input pipe has an rsalt register");
            low.emit(SALT, Op::RegRead(slot as u32))
        };
        let empty = low.pipe_empty(ix, rsalt_q);
        let v = low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: empty });
        low.name_value_safe(v, format!("{}_present", pipe_name));
        v
    };

    let item = anumspan_to_str(&decl.head_name()).to_string();
    let got = anumspan_to_str(&decl.names()[1]).to_string();
    env.insert(item, Binding::constant(data, ty));
    env.insert(got, Binding::constant(answer, Ty::BOOL));
    Some(())
}

/// `@try_send(p, v)` anywhere, and `@send(p, v)` in a sequence.
///
/// The value is offered; the answer is whether the slot can take it. Only the
/// offer is recorded here -- the handshake itself is generated after the body,
/// so it cannot be got wrong per call site. A process with no states computes
/// it once before the body; a state machine computes one per state, because a
/// pipe can be offered to in one state and sampled in another.
///
/// A sequence's `@send` is the same offer with one more fact attached: its
/// stage must WAIT for it. That is recorded as `waits` and `wait_guard`, which
/// the pipeline folds into the stage's room once every stage is lowered. It is
/// a statement, so its answer is dropped.
fn lower_offer(
    low: &mut Lowerer,
    args: &[PrecResExpr],
    blocking: bool,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let what = if blocking { "@send" } else { "@try_send" };
    let arity_is_right = args.len() == 2;
    if !arity_is_right {
        sink.err_span(low.here(), format!("`{}` takes a pipe and a value", what));
        return None;
    }
    let pipe_name = match &args[0] {
        PrecResExpr::Ref(n) => anumspan_to_str(n).to_string(),
        _ => {
            sink.err_span(low.here(), format!("`{}` needs a pipe name", what));
            return None;
        }
    };

    let ix = match low.pipes.iter().position(|p| p.name == pipe_name) {
        Some(i) => i,
        None => {
            sink.err_span(
                low.here(),
                format!("`{}` is not a pipe of this {}", pipe_name, low.declaration_kind()),
            );
            return None;
        }
    };
    if low.pipes[ix].is_input {
        sink.err_span(
            low.here(),
            format!("`{}` is an `in` pipe; it cannot be sent to", pipe_name),
        );
        return None;
    }
    low.claim_transfer(&pipe_name, low.pipes[ix].used, false, sink)?;
    let want = low.pipes[ix].ty.clone();
    let mut value = lower_expr_expecting(low, &args[1], Some(&want), env, sink)?;
    let have = low.ty_of(value);
    if have != want {
        match low.coerce_const(value, &want) {
            Some(v) => value = v,
            None => {
                sink.push(
                    Diag::error(
                        low.here(),
                        format!(
                            "`{}` carries `{}` but `{}` was sent",
                            pipe_name,
                            want.display(),
                            have.display()
                        ),
                    )
                    .with_note(cast_hint(&have, &want)),
                );
                return None;
            }
        }
    }
    let (answer, path) = low.request_pipe_on_path(ix, Some(value));
    if blocking {
        let waited = low.pipes[ix].waits;
        let before = low.pipes[ix].wait_guard;
        low.pipes[ix].wait_guard = low.union_transfer_guard(waited, before, path);
        low.pipes[ix].waits = true;
    } else {
        low.pipes[ix].offers = true;
    }
    Some(answer)
}

/// One statement, for the FSM scheduler, which lowers segment by segment.
pub fn lower_stmt_pub(
    low: &mut Lowerer,
    stmt: &PrecResInnerStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    lower_stmt(low, stmt, env, sink)
}

/// Runs `run_rest` only when `done_val == 0` (i.e. no earlier `return` fired),
/// then muxes every changed variable, return register, and memory write slot
/// back into `env`.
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
                // Peephole: `Mux(done, Mux(done, a, _), n)` simplifies to
                // `Mux(done, a, n)` so early-return tails emit clean muxes.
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
    stmts: &[PrecResInnerStmt],
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    // One bad statement does not stop the rest being checked. A file with
    // three unhandled matches should report three, not the first and nothing
    // else -- the sink already collects them, and the caller only looks at
    // whether it holds any errors.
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

/// The identifier a statement should be blamed on.
///
/// There is no span on a statement node, so this picks the one that reads as
/// the subject: the name being declared, the target being assigned, the
/// function being called. Failing that, the first identifier anywhere inside
/// it -- which is not always the ideal column but is reliably the right LINE,
/// and the line is what a reader needs to find the statement.
pub fn stmt_anchor(stmt: &PrecResInnerStmt) -> Option<AlphanumSpan> {
    match stmt {
        PrecResInnerStmt::VarDecl(d) => Some(d.head_name()),
        PrecResInnerStmt::ConstDecl(c) => Some(c.name.clone()),
        PrecResInnerStmt::AssignStmt(a) => expr_anchor(&a.lvalue).or_else(|| expr_anchor(&a.rvalue)),
        PrecResInnerStmt::CallStmt(c) => {
            expr_anchor(&c.base).or_else(|| c.args.iter().find_map(expr_anchor))
        }
        PrecResInnerStmt::IfThenElse(i) => expr_anchor(&i.condition),
        PrecResInnerStmt::MatchStmt(m) => m.scrutinees.iter().find_map(expr_anchor),
        PrecResInnerStmt::ForLoop(f) => Some(f.binding.clone()),
        PrecResInnerStmt::TailVal(e) => expr_anchor(e),
        PrecResInnerStmt::ReturnStmt(e) => e.as_ref().and_then(expr_anchor),
        PrecResInnerStmt::Loop(l) => expr_anchor(&l.repeat_expr),
        // `break` is one keyword and no identifier. The enclosing statement's
        // anchor is still on the stack, so this keeps that rather than
        // replacing it with nothing.
        PrecResInnerStmt::Break => None,
    }
}

/// The first identifier in an expression, left to right.
///
/// A builtin is skipped when it has arguments: `@zext(x, 32)` should point at
/// `x`, not at a `@zext` that has no span of its own anyway.
pub fn expr_anchor(expr: &PrecResExpr) -> Option<AlphanumSpan> {
    match expr {
        PrecResExpr::Ref(n) => Some(n.clone()),
        PrecResExpr::FieldAccess { base, field_name } => {
            expr_anchor(base).or(Some(field_name.clone()))
        }
        PrecResExpr::SubscriptAccess(s) => expr_anchor(&s.base).or_else(|| expr_anchor(&s.index)),
        PrecResExpr::Call { base, args } => {
            expr_anchor(base).or_else(|| args.iter().find_map(expr_anchor))
        }
        PrecResExpr::Splice(parts) => parts.iter().find_map(expr_anchor),
        PrecResExpr::Span(sp) => expr_anchor(&sp.left).or_else(|| expr_anchor(&sp.right)),
        PrecResExpr::StmtBlock(b) => b.components.iter().find_map(stmt_anchor),
        PrecResExpr::DotVariant(n) => Some(n.clone()),
        PrecResExpr::Path { base, member } => expr_anchor(base).or(Some(member.clone())),
        PrecResExpr::Turbofish { base, .. } => expr_anchor(base),
        PrecResExpr::WidthOf(_) | PrecResExpr::Literal(_) | PrecResExpr::Builtin(_) => None,
        PrecResExpr::TryCast { arg, .. } => expr_anchor(arg),
    }
}

/// Lowers one statement, with its location on the anchor stack for the whole
/// of it.
///
/// A wrapper rather than a push and a pop inside the body: the body returns
/// early from about forty places, and every one of them would have to remember
/// to pop.
fn lower_stmt(
    low: &mut Lowerer,
    stmt: &PrecResInnerStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let depth = stmt_anchor(stmt).map(|at| low.push_anchor(low.span_of(&at)));
    let result = lower_stmt_at(low, stmt, env, sink);
    if let Some(depth) = depth {
        low.pop_anchor(depth);
    }
    result
}

fn lower_stmt_at(
    low: &mut Lowerer,
    stmt: &PrecResInnerStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    match stmt {
        PrecResInnerStmt::VarDecl(decl) => {
            let name = anumspan_to_str(&decl.head_name()).to_string();

            if let Some(PrecResExpr::TryCast { ty, arg }) = &decl.assign_val {
                return lower_try_cast_binding(low, decl, ty, arg, env, sink);
            }

            // A tuple binding takes one name per result: `@first_one` /
            // `@last_one`, a `fun` with several `out` parameters, or
            // `@try_rcv` / `@peek`.
            if decl.names().len() > 1 {
                if let Some(PrecResExpr::Call { base, args }) = &decl.assign_val {
                    match &**base {
                        PrecResExpr::Builtin(BuiltinOp::FirstOne) => {
                            return lower_priority_enc_binding(low, decl, false, args, env, sink);
                        }
                        PrecResExpr::Builtin(BuiltinOp::LastOne) => {
                            return lower_priority_enc_binding(low, decl, true, args, env, sink);
                        }
                        PrecResExpr::Ref(callee) => {
                            let callee = callee.clone();
                            let args = args.clone();
                            let names = decl.names().to_vec();
                            return crate::ir_match::inline_call_multi(
                                low, &callee, &args, &names, env, sink,
                            );
                        }
                        _ => {}
                    }
                }
                return lower_try_rcv_binding(low, decl, env, sink);
            }

            // A single-name binding of a call that also has `inout`
            // parameters needs the statement form: the expression form has no
            // way to write the argument back, because it never sees the
            // caller's environment mutably.
            let declared = match &decl.ty_expr {
                Some(t) => match resolve_type_expr(t, low.syms) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        sink.err_at(&decl.head_name(), e.message());
                        return None;
                    }
                },
                None => None,
            };
            if let Some(PrecResExpr::Call { base, args }) = &decl.assign_val
                && let PrecResExpr::Ref(callee) = &**base
            {
                let has_inouts = low
                    .syms
                    .funcs
                    .get(anumspan_to_str(callee))
                    .is_some_and(|sig| sig.inouts().next().is_some());
                if has_inouts {
                    return crate::ir_match::inline_call_single_with_inouts(
                        low,
                        callee,
                        args,
                        &decl.head_name(),
                        declared.as_ref(),
                        decl.is_mutable,
                        env,
                        sink,
                    );
                }
            }

            if declared.as_ref().is_some_and(|t| t.is_memory()) {
                sink.push(
                    Diag::error(
                        low.span(&decl.head_name()),
                        format!("`{}` is a memory, which is storage rather than a value", name),
                    )
                    .with_note(
                        "declare it as a `var` at the top of the body, where a `process` and a `sequence` both put one; a `fun` is combinational and has nowhere to keep it",
                    ),
                );
                return None;
            }
            let init = match &decl.assign_val {
                Some(e) => e,
                None => {
                    sink.err_at(
                        &decl.head_name(),
                        "a binding in combinational logic must have an initialiser",
                    );
                    return None;
                }
            };
            let mut value = lower_expr_expecting(low, init, declared.as_ref(), env, sink)?;
            if let Some(want) = &declared {
                let have = low.ty_of(value);
                if have != *want {
                    match low.coerce_const(value, want) {
                        Some(v) => value = v,
                        None => {
                            sink.push(
                                Diag::error(
                                    low.span(&decl.head_name()),
                                    format!(
                                        "`{}` is declared `{}` but its initialiser is `{}`",
                                        name,
                                        want.display(),
                                        have.display()
                                    ),
                                )
                                .with_note(cast_hint(&have, want)),
                            );
                            return None;
                        }
                    }
                }
            }
            let ty = low.ty_of(value);
            if name != "_" {
                low.values[value.0 as usize].name.get_or_insert(name.clone());
                env.insert(
                    name,
                    Binding { value: Some(value), ty, is_output: false, is_mutable: decl.is_mutable },
                );
            }
            Some(())
        }

        PrecResInnerStmt::ConstDecl(c) => {
            let name = anumspan_to_str(&c.name).to_string();
            let (val, width) = match const_eval_folded_with(&c.value, low.syms) {
                Ok(folded) => folded,
                Err(_) => {
                    let v = lower_expr(low, &c.value, env, sink)?;
                    match low.values[v.0 as usize].op {
                        Op::Const(k) => {
                            let w = if low.values[v.0 as usize].unsized_literal {
                                None
                            } else {
                                Some(low.ty_of(v).bit_width())
                            };
                            (k, w)
                        }
                        _ => {
                            sink.err_at(
                                &c.name,
                                format!("const `{}` must be a compile-time constant", name),
                            );
                            return None;
                        }
                    }
                }
            };
            let ty = Ty::UInt(width.unwrap_or_else(|| bits_for(val)));
            let id = low.emit(ty.clone(), Op::Const(val));
            if width.is_none() {
                low.mark_unsized_literal(id);
            }
            env.insert(name, Binding::constant(id, ty));
            Some(())
        }

        PrecResInnerStmt::AssignStmt(assign) => {
            // An assignment target is a path: a name, optionally followed by
            // field accesses. `uop.cond_reg = arg1` is how k2g_decode builds a
            // 28-field struct, so a bare name is not enough.
            let path = match lvalue_path(&assign.lvalue) {
                Some(p) => p,
                None => {
                    sink.err_span(
                        low.here(),
                        "only a name or a field of one can be assigned",
                    );
                    return None;
                }
            };
            let target = path.base;
            let name = anumspan_to_str(&target).to_string();
            let binding = match env.get(&name) {
                Some(b) => b.clone(),
                None => {
                    sink.err_at(&target, format!("`{}` is not declared", name));
                    return None;
                }
            };
            let base_ty = binding.ty.clone();

            // `m[addr] = v` reaches the one write port, and `m[addr][k] = v`
            // reaches it with the rest of the element carried along. Storage is
            // not a variable and the mutability gate below does not apply to
            // it: `declare_memory` binds every memory `is_mutable: false`,
            // because a memory is never assigned as a whole.
            if base_ty.is_memory() {
                return lower_memory_assign(low, &target, &path.steps, assign, env, sink);
            }

            // `let` is a constant. An `out` parameter is assignable without
            // being a variable: it is written once and read back by the
            // caller, which is a different thing from state that changes.
            let assignable = binding.is_mutable || binding.is_output;
            if !assignable {
                let is_constant_parameter = low.params.iter().any(|(n, _, _)| *n == name);
                let diag = if is_constant_parameter {
                    Diag::error(
                        low.span_of(&target),
                        format!("`{}` is a constant parameter and cannot be assigned", name),
                    )
                    .with_note(
                        "a plain parameter is folded at compile time; per-cycle data arrives through a `buffer in` pipe",
                    )
                } else {
                    Diag::error(
                        low.span_of(&target),
                        format!("`{}` is a `let` binding and cannot be assigned", name),
                    )
                    .with_note("declare it `var` if it has to change")
                };
                sink.push(diag);
                return None;
            }
            // `x += y` is `x = x + y`, and desc.md's own `fun` example writes
            // `arg2[0] += arg1`.
            //
            // Desugared here rather than in the parser for two reasons: the
            // read of `x` then goes through the same field-path lowering as
            // the write, so `uop.cond_reg += 1` splices bits exactly the way
            // the plain form does; and an operator with no support yet can
            // still be named in the diagnostic as the author spelled it.
            let desugared;
            let rvalue = if assign.kind == crate::lex::AssignStmtKind::PlainAssign {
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
                        sink.err_at(
                            &target,
                            format!(
                                "`{}` is not supported yet",
                                compound_spelling(assign.kind)
                            ),
                        );
                        return None;
                    }
                }
            };

            // Plain assignment `target = f(inout_arg, ...)` where `f` also has
            // `inout` parameters: run the call in statement position so the
            // `inout` arguments write back to `env`, then assign its result.
            if assign.kind == crate::lex::AssignStmtKind::PlainAssign
                && path.steps.is_empty()
                && let PrecResExpr::Call { base, args } = &assign.rvalue
                && let PrecResExpr::Ref(callee) = &**base
                && low
                    .syms
                    .funcs
                    .get(anumspan_to_str(callee))
                    .is_some_and(|sig| sig.inouts().next().is_some())
            {
                let mut value = crate::ir_match::inline_call_value_with_inouts(
                    low, callee, args, env, sink,
                )?;
                let have = low.ty_of(value);
                if have != base_ty {
                    match low.coerce_const(value, &base_ty) {
                        Some(v) => value = v,
                        None => {
                            sink.push(
                                Diag::error(
                                    low.span(&target),
                                    format!(
                                        "cannot assign `{}` to `{}`, which is `{}`",
                                        have.display(),
                                        name,
                                        base_ty.display()
                                    ),
                                )
                                .with_note(cast_hint(&have, &base_ty)),
                            );
                            return None;
                        }
                    }
                }
                if let Some(b) = env.get_mut(&name) {
                    b.value = Some(value);
                }
                return Some(());
            }

            let current = env.get(&name).and_then(|b| b.value);
            let new_base = splice_path(
                low,
                &base_ty,
                current,
                &path.steps,
                SpliceRhs::Expr(rvalue),
                &target,
                env,
                sink,
            )?;

            if let Some(b) = env.get_mut(&name) {
                b.value = Some(new_base);
            }
            Some(())
        }

        PrecResInnerStmt::IfThenElse(ite) => {
            let cond = lower_expr(low, &ite.condition, env, sink)?;
            let cond_ty = low.ty_of(cond);
            if cond_ty != Ty::BOOL {
                sink.err_span(
                    low.here(),
                    format!(
                        "an `if` condition must be `u1`, found `{}`",
                        cond_ty.display()
                    ),
                );
                return None;
            }

            // Both arms start from the same write-port count, which is what
            // makes them share a slot and so share a port.
            let base = low.mem_slot_counts();

            let mut then_env = env.clone();
            let depth = low.push_cond(cond, true);
            lower_branch(low, &ite.then_case, &mut then_env, sink)?;
            low.pop_path(depth);
            let then_n = low.mem_slot_counts();

            low.set_mem_slot_counts(&base);
            let mut else_env = env.clone();
            if let Some(else_case) = &ite.else_case {
                let depth = low.push_cond(cond, false);
                lower_branch(low, else_case, &mut else_env, sink)?;
                low.pop_path(depth);
            }
            let else_n = low.mem_slot_counts();

            // SSA join: any binding the two arms disagree about becomes a mux.
            //
            // Write ports are joined separately, below: they are created as
            // the arms run, so the keys an arm added are not in `env` here to
            // be walked, and the two arms can have added different numbers.
            let names: Vec<String> = env.keys().filter(|k| !k.contains('#')).cloned().collect();
            for name in names {
                let t = then_env.get(&name).and_then(|b| b.value);
                let e = else_env.get(&name).and_then(|b| b.value);
                let merged = match (t, e) {
                    (Some(t), Some(e)) if t == e => Some(t),
                    (Some(t), Some(e)) => {
                        let tt = low.ty_of(t);
                        let et = low.ty_of(e);
                        if tt != et {
                            sink.err_span(
                                low.here(),
                                format!(
                                    "`{}` is `{}` on one branch and `{}` on the other",
                                    name,
                                    tt.display(),
                                    et.display()
                                ),
                            );
                            return None;
                        }
                        if tt == Ty::BOOL && low.const_of(t) == Some(1) && low.const_of(e) == Some(0) {
                            Some(cond)
                        } else if tt == Ty::BOOL
                            && low.const_of(t) == Some(0)
                            && low.const_of(e) == Some(1)
                        {
                            Some(low.emit(Ty::BOOL, Op::Un { op: UnOp::LogNot, arg: cond }))
                        } else {
                            Some(low.emit(
                                tt,
                                Op::Mux { cond, then_val: t, else_val: e },
                            ))
                        }
                    }
                    // Assigned on only one arm. For an output that is a latch,
                    // which combinational hardware cannot express.
                    (Some(_), None) | (None, Some(_)) => {
                        sink.err_span(
                            low.here(),
                            format!(
                                "`{}` is assigned on only one branch of this `if`",
                                name
                            ),
                        );
                        sink.push(Diag::error(low.here(), "incomplete assignment")
                            .with_note(
                                "combinational logic has no memory, so every branch must assign it; add an `else`",
                            ));
                        return None;
                    }
                    (None, None) => None,
                };
                if let Some(v) = merged
                    && let Some(b) = env.get_mut(&name) {
                        b.value = Some(v);
                    }
            }
            low.join_write_slots(cond, &base, &then_env, &then_n, &else_env, &else_n, env);
            Some(())
        }

        PrecResInnerStmt::CallStmt(call) => {
            // A bare `@try_send(p, v)` discards the answer. Binding it would be
            // the only way to write one inside an `if`, and a binding made on
            // one branch and not the other is rejected by the SSA join.
            if let PrecResExpr::Builtin(BuiltinOp::TrySend) = &call.base {
                lower_builtin(low, BuiltinOp::TrySend, &call.args, env, sink)?;
                return Some(());
            }
            // A sequence's `@send`, wherever it sits in a stage. A process
            // never gets here with one: its scheduler takes blocking sends
            // apart into states before the body is lowered.
            let is_a_stage_send = low.in_pipeline
                && matches!(&call.base, PrecResExpr::Builtin(BuiltinOp::BlockingSend));
            if is_a_stage_send {
                lower_offer(low, &call.args, true, env, sink)?;
                return Some(());
            }
            // A bare `@drop(p)` discards the answer as well as the item.
            if let PrecResExpr::Builtin(BuiltinOp::Drop) = &call.base {
                lower_builtin(low, BuiltinOp::Drop, &call.args, env, sink)?;
                return Some(());
            }
            if let PrecResExpr::Builtin(BuiltinOp::StaticAssert) = &call.base {
                return lower_static_assert(low, &call.args, env, sink);
            }
            let checking = match &call.base {
                PrecResExpr::Builtin(BuiltinOp::Assert) => Some(false),
                PrecResExpr::Builtin(BuiltinOp::Fatal) => Some(true),
                _ => None,
            };
            if let Some(is_fatal) = checking {
                return lower_assert(low, &call.args, is_fatal, env, sink);
            }
            // `f(a, acc)` where `acc` is `inout`: the call has no result to
            // bind because its result went back into its argument.
            if let PrecResExpr::Ref(callee) = &call.base {
                return crate::ir_match::inline_call_effect(low, callee, &call.args, env, sink);
            }
            sink.err_span(
                low.here(),
                "this statement has no effect in combinational logic",
            );
            None
        }

        PrecResInnerStmt::TailVal(_) => {
            sink.err_span(
                low.here(),
                "this statement has no effect in combinational logic",
            );
            None
        }

        PrecResInnerStmt::ReturnStmt(expr) => {
            let Some(ctx) = low.return_stack.last().cloned() else {
                // Outside a `fun` (e.g. a bare `return` in a process/sequence).
                if expr.is_some() {
                    sink.err_span(
                        low.here(),
                        "`return <expr>` is only valid inside a `fun` with a `->` return type",
                    );
                    return None;
                }
                return Some(());
            };
            match (&ctx.ret_ty, expr) {
                (Some(want_ty), Some(e)) => {
                    let ret_var = ctx.ret_var.as_ref().expect("ret_var exists when ret_ty is Some");
                    let mut val = lower_expr_expecting(low, e, Some(want_ty), env, sink)?;
                    let have = low.ty_of(val);
                    if have != *want_ty {
                        match low.coerce_const(val, want_ty) {
                            Some(v) => val = v,
                            None => {
                                sink.push(
                                    Diag::error(
                                        low.here(),
                                        format!(
                                            "`{}` returns `{}` but `return` produced `{}`",
                                            ctx.fn_name,
                                            want_ty.display(),
                                            have.display()
                                        ),
                                    )
                                    .with_note(cast_hint(&have, want_ty)),
                                );
                                return None;
                            }
                        }
                    }
                    if let Some(b) = env.get_mut(ret_var) {
                        b.value = Some(val);
                    }
                    if let Some(b) = env.get_mut(&ctx.done_var) {
                        b.value = ctx.done_true;
                    }
                    Some(())
                }
                (Some(want_ty), None) => {
                    sink.err_span(
                        low.here(),
                        format!(
                            "`{}` returns `{}` and needs a value after `return`",
                            ctx.fn_name,
                            want_ty.display()
                        ),
                    );
                    None
                }
                (None, Some(_)) => {
                    sink.push(
                        Diag::error(
                            low.here(),
                            format!(
                                "`{}` has no `->` return type, so `return` cannot take a value",
                                ctx.fn_name
                            ),
                        )
                        .with_note("add `-> <Type>` to the function signature, or assign an `out` parameter"),
                    );
                    None
                }
                (None, None) => {
                    let (dt, _, done_var) = low.ensure_return_done(env);
                    if let Some(b) = env.get_mut(&done_var) {
                        b.value = Some(dt);
                    }
                    Some(())
                }
            }
        }

        PrecResInnerStmt::MatchStmt(m) => crate::ir_match::lower_match(low, m, env, sink),

        // Reached only where there are no states to break out of. A `break`
        // in a blocking `loop` never gets here: the scheduler turns it into an
        // edge to the terminal state.
        PrecResInnerStmt::Break => {
            sink.push(
                Diag::error(low.here(), "there is nothing here to `break` out of")
                    .with_note(
                        "`break` stops a `loop` that blocks, by leaving its state machine. A loop with no `@rcv` or `@send` is the per-cycle form and has no states; a linear body already runs once and stops",
                    ),
            );
            None
        }

        PrecResInnerStmt::Loop(_) => {
            // A `loop` nested inside another one is scheduled -- its back edge
            // is a state graph, and `ir_fsm` builds those. Reaching HERE means
            // there is no state graph to put it in: a `fun`, a `sequence`, or a
            // process whose body never blocks and is therefore one pass per
            // cycle.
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

        // `for i in 0..n` unrolls. There is no loop counter in hardware unless
        // something asks for one, and a `for` with a static trip count is not
        // asking -- it is a way to write the same wiring n times without
        // writing it n times.
        //
        // The bound is folded rather than parsed, so `0..N` with `N` a
        // constant parameter works: a constant parameter is already an
        // `Op::Const` by the time a body is lowered.
        PrecResInnerStmt::ForLoop(f) => {
            let sync_mem = |name: &str| low.mem_index(name).filter(|ix| low.mems[*ix].kind != ty::MemKind::LutRam);
            if crate::ir_fsm::needs_states(stmt, &sync_mem) {
                sink.err_at(&f.binding, "a `for` body must be combinational; blocking transfers, synchronous reads, `loop`, and `break` require an explicit process loop");
                return None;
            }
            let name = anumspan_to_str(&f.binding).to_string();
            let body = match &f.body {
                PrecResExpr::StmtBlock(b) => &b.components,
                _ => {
                    sink.err_at(&f.binding, "expected an indented body after this `for`");
                    return None;
                }
            };

            let (lo, hi) = for_bounds(low, &f.target, &f.binding, env, sink)?;

            // A trip count that is a mistake rather than a design: unrolling
            // it would build the logic before anyone noticed, and the report
            // would be a compiler that stopped responding.
            const MAX_TRIP: u128 = 4096;
            if hi.saturating_sub(lo) > MAX_TRIP {
                sink.push(
                    Diag::error(
                        low.span(&f.binding),
                        format!("this `for` would unroll {} times", hi - lo),
                    )
                    .with_note(format!(
                        "a `for` is unrolled, so every iteration is its own logic; the limit is {}",
                        MAX_TRIP
                    )),
                );
                return None;
            }

            let shadowed = env.get(&name).cloned();
            fn lower_for_range(
                low: &mut Lowerer,
                name: &str,
                lo: u128,
                hi: u128,
                body: &[PrecResInnerStmt],
                env: &mut Env,
                sink: &mut DiagSink,
            ) -> Option<()> {
                for i in lo..hi {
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
                            return lower_guarded_by_return(
                                low,
                                done_val,
                                &ctx,
                                env,
                                sink,
                                |low, env, sink| lower_for_range(low, name, i, hi, body, env, sink),
                            );
                        }
                    }
                    let ty = Ty::UInt(ty::bits_for(i));
                    let v = low.emit(ty.clone(), Op::Const(i));
                    low.mark_unsized_literal(v);
                    env.insert(name.to_string(), Binding::constant(v, ty));
                    lower_stmts(low, body, env, sink)?;
                }
                Some(())
            }
            let res = lower_for_range(low, &name, lo, hi, body, env, sink);
            match shadowed {
                Some(b) => {
                    env.insert(name, b);
                }
                None => {
                    env.remove(&name);
                }
            }
            res
        }
    }
}

/// A branch arm is either an inline statement or an indented block.
pub fn lower_branch(
    low: &mut Lowerer,
    arm: &PrecResExpr,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    match arm {
        PrecResExpr::StmtBlock(block) => lower_stmts(low, &block.components, env, sink),
        other => {
            sink.err_span(
                low.here(),
                format!("expected assignments in this branch, found {:?}", other),
            );
            None
        }
    }
}

pub fn cast_hint_pub(have: &Ty, want: &Ty) -> String {
    cast_hint(have, want)
}

fn cast_hint(have: &Ty, want: &Ty) -> String {
    let only_signedness_differs = have.bit_width() == want.bit_width();
    if only_signedness_differs {
        return format!(
            "convert with `@signed(x)` or `@unsigned(x)` to reach `{}`",
            want.display()
        );
    }
    let needs_widening = have.bit_width() < want.bit_width();
    if needs_widening {
        let cast = if have.is_signed() { "@sext" } else { "@zext" };
        format!("widen with `{}(x, {})`", cast, want.bit_width())
    } else {
        format!("narrow with `@trunc(x, {})`", want.bit_width())
    }
}


/// A name, plus the chain of fields written after it.
/// One step of an assignment target, as written.
///
/// `uop.cond_reg` is one `Field`; `line.words[1]` is a `Field` then an
/// `Index`. Both resolve to a bit range of the same base name, which is what
/// makes a write to either a splice rather than a separate storage location.
pub(crate) enum LvalueStep {
    Field(AlphanumSpan),
    Index(PrecResExpr),
}

pub(crate) struct LvaluePath {
    pub(crate) base: AlphanumSpan,
    /// As written, outermost first: `u.a.b` gives `[a, b]`.
    pub(crate) steps: Vec<LvalueStep>,
}

/// Walks an assignment target's step chain and splices the new value into the
/// base it names, returning the base's new whole value.
///
/// Shared by the two things that have a step chain. A variable starts from the
/// value the name already holds and the result goes back into `env`; an element
/// of storage starts from a read of the memory and the result goes to the write
/// port. Everything between those two ends -- which steps are legal, where the
/// bits are, what a computed index costs -- is one decision, so it is one
/// walker. Two of them drift: `docs/codebase-review-2026-09-09.md` records that
/// as the failure mode of this file.
///
/// `current` is the base's present value, and `None` says it has none yet. That
/// is an error exactly when a step narrows the write to part of the base, since
/// the bits outside it have to come from somewhere; a whole-base assignment does
/// not read it and does not care.
enum SpliceRhs<'a> {
    Expr(&'a PrecResExpr),
    Value(ValueId),
}

#[allow(clippy::too_many_arguments)]
fn splice_path(
    low: &mut Lowerer,
    base_ty: &Ty,
    current: Option<ValueId>,
    steps: &[LvalueStep],
    rvalue: SpliceRhs<'_>,
    target: &AlphanumSpan,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let name = anumspan_to_str(target).to_string();
    // Resolve the step chain to one absolute bit range.
    //
    // Every step is static except possibly the last, which may be an
    // array index this cycle computes. A dynamic step has no bit range
    // to be part of, so nothing may follow it: the whole point of the
    // range is that the steps after it know where they are.
    let mut want = base_ty.clone();
    let mut offset = 0u32;
    let mut span: Option<(u32, u32)> = None;
    let mut dynamic: Option<(ValueId, Ty, u32)> = None;
    for (step_ix, step) in steps.iter().enumerate() {
        let field = match step {
            LvalueStep::Field(f) => f,
            LvalueStep::Index(index) => {
                let (elem, n) = match &want {
                    Ty::Array(elem, n) => ((**elem).clone(), *n),
                    other => {
                        sink.push(
                            Diag::error(
                                low.here(),
                                format!("`{}` is not an array", other.display()),
                            )
                            .with_note(
                                "only an `[T; n]` can have an element assigned; a bit of an `uN` is not an lvalue",
                            ),
                        );
                        return None;
                    }
                };
                let w = elem.bit_width();
                let last = step_ix + 1 == steps.len();
                // A constant index is an ordinary bit range and stays
                // one wherever it sits: `a[1].f = x` knows exactly
                // where it is writing.
                //
                // `const_eval` reads the syntax, so it misses a
                // constant parameter and misses the induction variable
                // of an unrolled `for`. Both arrive as an `Op::Const`
                // and must not cost a mux tree, so the fallback lowers
                // once and asks.
                let konst = match const_eval_with(index, low.syms) {
                    Ok(k) => Some(k),
                    Err(_) => {
                        let idx = lower_expr(low, index, env, sink)?;
                        let idx_ty = low.ty_of(idx);
                        if idx_ty.is_signed() {
                            sink.push(
                                Diag::error(
                                    low.here(),
                                    format!(
                                        "an index must be unsigned, found `{}`",
                                        idx_ty.display()
                                    ),
                                )
                                .with_note("convert with `@unsigned(x)`"),
                            );
                            return None;
                        }
                        match low.values[idx.0 as usize].op {
                            Op::Const(k) => Some(k),
                            _ => {
                                if !last {
                                    sink.push(
                                        Diag::error(
                                            low.here(),
                                            "a computed index must be the last step of an assignment target",
                                        )
                                        .with_note(
                                            "bind the element first -- `let e = a[i]` -- then assign its parts and write `a[i] = e` back",
                                        ),
                                    );
                                    return None;
                                }
                                dynamic = Some((idx, elem.clone(), n));
                                want = elem;
                                continue;
                            }
                        }
                    }
                };
                let k = konst.expect("the dynamic path continued above");
                if k >= n as u128 {
                    sink.push(
                        Diag::error(
                            low.here(),
                            format!(
                                "element {} is out of bounds for `{}`",
                                k,
                                want.display()
                            ),
                        )
                        .with_note(format!("it has {} element(s), indexed from 0", n)),
                    );
                    return None;
                }
                let k = k as u32;
                span = Some((offset + (k + 1) * w - 1, offset + k * w));
                offset += k * w;
                want = elem;
                continue;
            }
        };
        let struct_name = match &want {
            Ty::Struct { name, .. } => name.clone(),
            other => {
                sink.err_at(
                    field,
                    format!("`{}` has no fields", other.display()),
                );
                return None;
            }
        };
        let def = low.syms.structs.get(&struct_name)?.clone();
        let fname = anumspan_to_str(field);
        let (hi, lo) = match def.field_range(fname) {
            Some(r) => r,
            None => {
                let known: Vec<&str> =
                    def.fields.iter().map(|(n, _)| n.as_str()).collect();
                sink.push(
                    Diag::error(
                        low.span(field),
                        format!("`{}` has no field `{}`", struct_name, fname),
                    )
                    .with_note(format!("fields are: {}", known.join(", "))),
                );
                return None;
            }
        };
        want = def.field_ty(fname).expect("range implies a type");
        span = Some((offset + hi, offset + lo));
        offset += lo;
    }

    let mut value = match rvalue {
        SpliceRhs::Expr(e) => lower_expr_expecting(low, e, Some(&want), env, sink)?,
        SpliceRhs::Value(v) => v,
    };
    let have = low.ty_of(value);
    if have != want {
        match low.coerce_const(value, &want) {
            Some(v) => value = v,
            None => {
                sink.push(
                    Diag::error(
                        low.span(target),
                        format!(
                            "cannot assign `{}` to `{}`, which is `{}`",
                            have.display(),
                            name,
                            want.display()
                        ),
                    )
                    .with_note(cast_hint(&have, &want)),
                );
                return None;
            }
        }
    }

    // A computed index has no bit range, so the read-modify-write
    // below cannot place it. It becomes a whole-array value instead:
    // every element muxed against the index, which is the same shape
    // the synthesizer would build from a `case` and does not need a
    // procedural block to express.
    //
    // `+:` is what a computed READ lowers to (`lower_array_index`),
    // and there is no `+:` on the left of an assignment in a pure
    // value graph -- the array is a wire here, not a variable.
    if let Some((idx, elem, n)) = dynamic {
        let array_ty = Ty::Array(Box::new(elem.clone()), n);
        let w = elem.bit_width();
        let current = match current {
            Some(v) => v,
            None => {
                sink.err_at(
                    target,
                    format!("`{}` is assigned an element before it has a value", name),
                );
                return None;
            }
        };
        let whole = match span {
            None => current,
            Some((hi, lo)) => low.emit(array_ty.clone(), Op::Slice { arg: current, hi, lo }),
        };
        // Element numbers are compared against the index, so the
        // comparison type has to hold BOTH of them. Giving the element
        // numbers the index's own type truncates every one that does
        // not fit it: with a one-bit index, elements 2 and 3 become 0
        // and 1, and each in-range index then matches two elements --
        // a wrong write on a valid index, not an out-of-bounds case.
        // The index is known unsigned here; a signed one is rejected
        // where `dynamic` is set.
        let cmp_ty = Ty::UInt(
            low.ty_of(idx).bit_width().max(ty::bits_for(n.saturating_sub(1) as u128)),
        );
        let idx = low.extend_to(idx, &cmp_ty);
        // High-to-low, matching `Op::Concat` and the packed layout the
        // reads use: element k is bits [(k+1)*w-1 : k*w].
        let mut parts = Vec::with_capacity(n as usize);
        for k in (0..n).rev() {
            let old_k =
                low.emit(elem.clone(), Op::Slice { arg: whole, hi: (k + 1) * w - 1, lo: k * w });
            let konst = low.emit(cmp_ty.clone(), Op::Const(k as u128));
            let hit = low.emit(
                Ty::BOOL,
                Op::Cmp { op: CmpOp::Eq, lhs: idx, rhs: konst },
            );
            parts.push(low.emit(
                elem.clone(),
                Op::Mux { cond: hit, then_val: value, else_val: old_k },
            ));
        }
        value = low.emit(array_ty, Op::Concat(parts));
    }

    // Writing a field is a read-modify-write on the whole value: keep
    // the bits above and below, splice the new ones in between.
    let new_base = match span {
        None => value,
        Some((hi, lo)) => {
            let current = match current {
                Some(v) => v,
                None => {
                    sink.err_at(
                        target,
                        format!("`{}` is assigned a field before it has a value", name),
                    );
                    return None;
                }
            };
            let total = base_ty.bit_width();
            let mut parts = Vec::new();
            let has_bits_above = hi + 1 < total;
            if has_bits_above {
                parts.push(low.emit(
                    Ty::UInt(total - hi - 1),
                    Op::Slice { arg: current, hi: total - 1, lo: hi + 1 },
                ));
            }
            parts.push(value);
            let has_bits_below = lo > 0;
            if has_bits_below {
                parts.push(low.emit(
                    Ty::UInt(lo),
                    Op::Slice { arg: current, hi: lo - 1, lo: 0 },
                ));
            }
            low.emit(base_ty.clone(), Op::Concat(parts))
        }
    };

    Some(new_base)
}


pub(crate) fn lvalue_path(expr: &PrecResExpr) -> Option<LvaluePath> {
    match expr {
        PrecResExpr::Ref(base) => Some(LvaluePath { base: base.clone(), steps: Vec::new() }),
        PrecResExpr::FieldAccess { base, field_name } => {
            let mut path = lvalue_path(base)?;
            path.steps.push(LvalueStep::Field(field_name.clone()));
            Some(path)
        }
        // `a[k] = v`. A memory write is caught before this and never arrives
        // here: `m[i] = v` reaches the one write port, where `a[i] = v` on an
        // array VALUE is a splice of the value the name already holds.
        PrecResExpr::SubscriptAccess(sub) => {
            let mut path = lvalue_path(&sub.base)?;
            path.steps.push(LvalueStep::Index(sub.index.clone()));
            Some(path)
        }
        _ => None,
    }
}

/// Lowers an expression that has a known expected type.
///
/// Only `@zeroed()` needs this: it has no type of its own and takes the one
/// the context wants, exactly as SystemVerilog's `'0` does. Everything else
/// ignores the hint, so the ordinary path stays untouched.
pub fn lower_expr_expecting(
    low: &mut Lowerer,
    expr: &PrecResExpr,
    want: Option<&Ty>,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    // `.Variant` -- type-directed bare enum variant shorthand.
    if let PrecResExpr::DotVariant(vspan) = expr {
        let Some(Ty::Enum { name: enum_name, .. }) = want else {
            let vname = anumspan_to_str(vspan);
            sink.push(
                Diag::error(
                    low.span_of(vspan),
                    format!("`.{}` needs an expected enum type from its context", vname),
                )
                .with_note(format!(
                    "annotate the binding (`let x: MyEnum = .{}`) or qualify it (`MyEnum::{}`)",
                    vname, vname
                )),
            );
            return None;
        };
        let vname = anumspan_to_str(vspan);
        let Some((def, discriminant)) = low.syms.lookup_variant_in(enum_name, vname) else {
            let known: Vec<&str> = low
                .syms
                .enums
                .get(enum_name)
                .map(|d| d.variants.iter().map(|(n, _)| n.as_str()).collect())
                .unwrap_or_default();
            sink.push(
                Diag::error(
                    low.span_of(vspan),
                    format!("`{}` is not a variant of `{}`", vname, enum_name),
                )
                .with_note(format!("expected one of: {}", known.join(", "))),
            );
            return None;
        };
        let def = def.clone();
        return build_bare_enum_value_for(low, &def, vspan, discriminant, sink);
    }

    // `.Variant(payload)` -- type-directed enum variant constructor shorthand.
    if let PrecResExpr::Call { base, args } = expr
        && let PrecResExpr::DotVariant(vspan) = &**base
    {
        let Some(Ty::Enum { name: enum_name, .. }) = want else {
            let vname = anumspan_to_str(vspan);
            sink.push(
                Diag::error(
                    low.span_of(vspan),
                    format!("`.{}(..)` needs an expected enum type from its context", vname),
                )
                .with_note(format!(
                    "annotate the binding (`let x: MyEnum = .{}(..)`) or qualify it (`MyEnum::{}(..)`)",
                    vname, vname
                )),
            );
            return None;
        };
        let vname = anumspan_to_str(vspan);
        let Some((def, discriminant)) = low.syms.lookup_variant_in(enum_name, vname) else {
            let known: Vec<&str> = low
                .syms
                .enums
                .get(enum_name)
                .map(|d| d.variants.iter().map(|(n, _)| n.as_str()).collect())
                .unwrap_or_default();
            sink.push(
                Diag::error(
                    low.span_of(vspan),
                    format!("`{}` is not a variant of `{}`", vname, enum_name),
                )
                .with_note(format!("expected one of: {}", known.join(", "))),
            );
            return None;
        };
        let def = def.clone();
        return build_enum_value_for(low, &def, vspan, discriminant, args, env, sink);
    }

    // Disambiguate a shared bare variant name (`None` / `Some(x)`) when the
    // expected enum type identifies which enum owns it.
    if let PrecResExpr::Ref(span) = expr
        && !env.contains_key(anumspan_to_str(span))
        && let Some(Ty::Enum { name: enum_name, .. }) = want
        && let Some((def, discriminant)) = low.syms.lookup_variant_in(enum_name, anumspan_to_str(span))
    {
        let def = def.clone();
        return build_bare_enum_value_for(low, &def, span, discriminant, sink);
    }
    if let PrecResExpr::Call { base, args } = expr
        && let PrecResExpr::Ref(span) = &**base
        && let Some(Ty::Enum { name: enum_name, .. }) = want
        && let Some((def, discriminant)) = low.syms.lookup_variant_in(enum_name, anumspan_to_str(span))
    {
        let def = def.clone();
        return build_enum_value_for(low, &def, span, discriminant, args, env, sink);
    }

    // Propagate expected type into ternary `if c then a else b` (and multiline
    // block-wrapped `if`), so `let x: Opt = if ok then .Some(v) else .None`
    // works directly.
    if let PrecResExpr::Call { base, args } = expr
        && let PrecResExpr::Builtin(BuiltinOp::Select) = &**base
        && args.len() == 3
    {
        return lower_select(low, &args[0], &args[1], &args[2], want, env, sink);
    }
    if let PrecResExpr::StmtBlock(block) = expr
        && let [PrecResInnerStmt::IfThenElse(ite)] = &block.components[..]
        && let Some(else_case) = &ite.else_case
    {
        return lower_select(low, &ite.condition, &ite.then_case, else_case, want, env, sink);
    }

    if let PrecResExpr::Call { base, args } = expr
        && let PrecResExpr::Builtin(b) = &**base {
            match b {
                BuiltinOp::Zeroed if args.is_empty() => {
                    return match want {
                        Some(ty) => {
                            if let Some(ename) = first_enum_in_ty(ty, low.syms) {
                                let msg = if matches!(ty, Ty::Enum { .. }) {
                                    format!("cannot construct enum `{}` with `@zeroed()`", ename)
                                } else {
                                    format!(
                                        "cannot construct `{}` with `@zeroed()` because it contains enum `{}`",
                                        ty.display(),
                                        ename
                                    )
                                };
                                sink.push(
                                    Diag::error(low.here(), msg).with_note(
                                        "enums must be initialized with one of their declared variants",
                                    ),
                                );
                                return None;
                            }
                            Some(low.emit(ty.clone(), Op::Const(0)))
                        }
                        None => {
                            sink.err_span(
                                low.here(),
                                "`@zeroed()` needs a type from its context",
                            );
                            None
                        }
                    };
                }
                BuiltinOp::UninitReturn if args.is_empty() => {
                    return want.map(|ty| low.emit(ty.clone(), Op::Const(0)));
                }
                // `@cast(x)` reinterprets the bits as the type the context
                // wants. The width has to match exactly -- changing it is what
                // @zext/@sext/@trunc are for, and doing it silently here is
                // the coercion this type system exists to prevent.
                BuiltinOp::Cast if args.len() == 1 => {
                    let ty = match want {
                        Some(t) => t.clone(),
                        None => {
                            sink.err_span(
                                low.here(),
                                "`@cast()` needs a type from its context",
                            );
                            return None;
                        }
                    };
                    let arg = lower_expr(low, &args[0], env, sink)?;
                    let have = low.ty_of(arg);
                    if let Some(ename) = first_enum_in_ty(&ty, low.syms) {
                        let is_tagged = low
                            .syms
                            .enums
                            .get(&ename)
                            .is_some_and(|d| d.is_tagged_union());
                        let msg = if matches!(&ty, Ty::Enum { .. }) {
                            format!("cannot `@cast` into enum `{}`", ename)
                        } else {
                            format!(
                                "cannot `@cast` into `{}` because it contains enum `{}`",
                                ty.display(),
                                ename
                            )
                        };
                        let note = if is_tagged {
                            format!(
                                "`{}` carries payloads; construct one of its variants explicitly",
                                ename
                            )
                        } else if matches!(&ty, Ty::Enum { .. }) {
                            format!(
                                "use `let (v, ok) = @try_cast({}, ...)` to validate raw bits into `{}`",
                                ename, ename
                            )
                        } else {
                            format!(
                                "validate enum `{}` with `@try_cast({}, ...)` and construct `{}` explicitly",
                                ename,
                                ename,
                                ty.display()
                            )
                        };
                        sink.push(Diag::error(low.here(), msg).with_note(note));
                        return None;
                    }
                    let widths_agree = have.bit_width() == ty.bit_width();
                    if !widths_agree {
                        sink.push(
                            Diag::error(
                                low.here(),
                                format!(
                                    "`@cast` cannot change width: `{}` is {} bits, `{}` is {}",
                                    have.display(),
                                    have.bit_width(),
                                    ty.display(),
                                    ty.bit_width()
                                ),
                            )
                            .with_note("use `@zext`, `@sext` or `@trunc` to change the width"),
                        );
                        return None;
                    }
                    return Some(low.emit(ty, Op::Cast { arg }));
                }
                _ => {}
            }
        }
    lower_expr(low, expr, env, sink)
}

pub fn lower_expr(
    low: &mut Lowerer,
    expr: &PrecResExpr,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    match expr {
        PrecResExpr::Ref(span) => {
            let name = anumspan_to_str(span);
            // A local shadows a variant or global const, so `env` is checked first.
            let is_local = env.contains_key(name);
            if !is_local {
                if let Some((def, discriminant)) = low.syms.lookup_variant(name) {
                    let def = def.clone();
                    return build_bare_enum_value_for(low, &def, span, discriminant, sink);
                }
                if let Some(owners) = low.syms.variant_owners_of(name)
                    && owners.len() > 1
                {
                    let list = owners.join("`, `");
                    sink.push(
                        Diag::error(
                            low.span_of(span),
                            format!("`{}` is a variant of more than one enum (`{}`)", name, list),
                        )
                        .with_note(format!(
                            "qualify it as `{}::{}`, or write `.{}` where the enum type is known",
                            owners[0], name, name
                        )),
                    );
                    return None;
                }
                if let Some(&(val, width)) = low.syms.consts.get(name) {
                    let ty = Ty::UInt(width.unwrap_or_else(|| bits_for(val)));
                    let id = low.emit(ty, Op::Const(val));
                    if width.is_none() {
                        low.mark_unsized_literal(id);
                    }
                    return Some(id);
                }
            }
            match env.get(name) {
                Some(Binding { value: Some(v), .. }) => Some(*v),
                Some(Binding { is_output: true, .. }) => {
                    sink.err_at(span, format!("`{}` is an output and has not been assigned yet", name));
                    None
                }
                Some(_) => {
                    sink.err_at(span, format!("`{}` is used before it is assigned", name));
                    None
                }
                None => {
                    sink.err_at(span, format!("`{}` is not defined", name));
                    None
                }
            }
        }

        PrecResExpr::Literal(Literal::IntLiteral { value, width, overflow }) => {
            // Reported here rather than in the lexer, which has no sink and no
            // span to point at. Before this, the digits wrapped silently: the
            // decimal for 2^128 became `0`, and `o = <2^128>` on a `u8` output
            // compiled to `8'd0` under both profiles. The width-fit check
            // below cannot see it -- by then the number IS zero.
            if *overflow {
                sink.err_span(
                    low.here(),
                    "this literal does not fit in 128 bits".to_string(),
                );
                return None;
            }
            // Scalar type NAMES reject a zero width (`u0` is not a type), but
            // the literal path built `Ty::UInt(w)` straight from the digits
            // before the tick, so `0'd0` made a zero-bit type that nothing
            // else in the compiler expects. It reached the backend and came
            // out as `0'd0`, which `vlog` rejects outright: a file that
            // compiled with exit code 0 and was not valid Verilog.
            if *width == Some(0) {
                sink.err_span(
                    low.here(),
                    "a sized literal cannot be zero bits wide".to_string(),
                );
                return None;
            }
            let ty = match width {
                Some(w) => Ty::UInt(*w),
                // Unsized: provisionally as narrow as possible. The operand
                // rules re-materialise it at the width of its partner.
                None => Ty::UInt(ty::bits_for(*value)),
            };
            let is_unsized = width.is_none();
            if let Some(w) = width
                && !literal_fits(*value, &Ty::UInt(*w)) {
                    sink.err_span(
                        low.here(),
                        format!("literal {} does not fit in {} bits", value, w),
                    );
                    return None;
                }
            let id = low.emit(ty, Op::Const(*value));
            if is_unsized {
                low.mark_unsized_literal(id);
            }
            Some(id)
        }

        // `{a, b, c}` -- the operands laid down high-to-low, which is the
        // order they are written in and the order `Op::Concat` emits.
        //
        // The result is `uN` however the parts were typed. A concatenation has
        // no sign: the top bit of the leftmost operand is just a bit once
        // something is below it, and an `iN` that wanted to keep its sign
        // wanted `@sext`, not this. Width is the sum, so an operand of the
        // wrong width is a width error at the USE, naming a number the reader
        // can check against the braces.
        PrecResExpr::Splice(parts) => {
            let mut values = Vec::with_capacity(parts.len());
            let mut total = 0u32;
            for p in parts {
                let v = lower_expr(low, p, env, sink)?;
                total += low.ty_of(v).bit_width();
                values.push(v);
            }
            Some(low.emit(Ty::UInt(total), Op::Concat(values)))
        }

        PrecResExpr::Literal(other) => {
            sink.err_span(
                low.here(),
                format!("{:?} cannot be lowered to hardware", other),
            );
            None
        }

        PrecResExpr::SubscriptAccess(sub) => lower_subscript(low, sub, env, sink),

        PrecResExpr::FieldAccess { base, field_name } => {
            let value = lower_expr(low, base, env, sink)?;
            let base_ty = low.ty_of(value);
            let struct_name = match &base_ty {
                Ty::Struct { name, .. } => name.clone(),
                other => {
                    sink.err_at(
                        field_name,
                        format!("`{}` has no fields", other.display()),
                    );
                    return None;
                }
            };
            let field = anumspan_to_str(field_name);
            let def = low.syms.structs.get(&struct_name)?.clone();
            let (hi, lo) = match def.field_range(field) {
                Some(r) => r,
                None => {
                    let known: Vec<&str> =
                        def.fields.iter().map(|(n, _)| n.as_str()).collect();
                    sink.push(
                        Diag::error(
                            low.span_of(field_name),
                            format!("`{}` has no field `{}`", struct_name, field),
                        )
                        .with_note(format!("fields are: {}", known.join(", "))),
                    );
                    return None;
                }
            };
            let field_ty = def.field_ty(field).expect("range implies a type");
            let bits = low.emit(Ty::UInt(hi - lo + 1), Op::Slice { arg: value, hi, lo });
            // The slice is a bag of bits; give it back the field's own type so
            // an enum field stays matchable and a signed field stays signed.
            let needs_retype = field_ty != low.ty_of(bits);
            if needs_retype {
                Some(low.emit(field_ty, Op::Cast { arg: bits }))
            } else {
                Some(bits)
            }
        }

        PrecResExpr::DotVariant(vspan) => {
            let vname = anumspan_to_str(vspan);
            sink.push(
                Diag::error(
                    low.span_of(vspan),
                    format!("`.{}` needs an expected enum type from its context", vname),
                )
                .with_note(format!(
                    "annotate the binding (`let x: MyEnum = .{}`) or qualify it (`MyEnum::{}`)",
                    vname, vname
                )),
            );
            None
        }

        PrecResExpr::Path { base, member } => {
            let enum_span = match &**base {
                PrecResExpr::Ref(n) => n,
                _ => {
                    sink.err_at(member, "expected an enum name before `::`");
                    return None;
                }
            };
            let enum_name = anumspan_to_str(enum_span);
            let vname = anumspan_to_str(member);
            // Resolve type aliases too (`type MyOpt = OptU8; MyOpt::None`).
            let resolved_enum = match low.syms.lookup_type(enum_name) {
                Some(Ty::Enum { name, .. }) => name,
                _ => {
                    sink.err_at(enum_span, format!("`{}` is not an enum", enum_name));
                    return None;
                }
            };
            let Some((def, discriminant)) = low.syms.lookup_variant_in(&resolved_enum, vname) else {
                let known: Vec<&str> = low
                    .syms
                    .enums
                    .get(&resolved_enum)
                    .map(|d| d.variants.iter().map(|(n, _)| n.as_str()).collect())
                    .unwrap_or_default();
                sink.push(
                    Diag::error(
                        low.span_of(member),
                        format!("`{}` is not a variant of `{}`", vname, resolved_enum),
                    )
                    .with_note(format!("expected one of: {}", known.join(", "))),
                );
                return None;
            };
            let def = def.clone();
            build_bare_enum_value_for(low, &def, member, discriminant, sink)
        }

        PrecResExpr::Turbofish { base, .. } => {
            let sp = expr_anchor(base)
                .map(|a| low.span_of(&a))
                .unwrap_or_else(|| low.here());
            sink.err_span(sp, "unresolved generic arguments `::<...>`");
            None
        }

        PrecResExpr::WidthOf(ty_expr) => match resolve_type_expr(ty_expr, low.syms) {
            Ok(ty) => {
                let w = ty.bit_width() as u128;
                let id = low.emit(Ty::UInt(bits_for(w)), Op::Const(w));
                low.mark_unsized_literal(id);
                Some(id)
            }
            Err(e) => {
                sink.err_span(low.here(), e.message());
                None
            }
        },

        PrecResExpr::TryCast { .. } => {
            sink.push(
                Diag::error(
                    low.here(),
                    "`@try_cast` produces two values `(value, valid)` and must be bound with a tuple `let`",
                )
                .with_note("write `let (val, valid) = @try_cast(EnumType, raw)`"),
            );
            None
        }

        PrecResExpr::Call { base, args } => {
            match &**base {
                PrecResExpr::Builtin(op) => lower_builtin(low, *op, args, env, sink),
                PrecResExpr::Path { base: enum_base, member } => {
                    let enum_span = match &**enum_base {
                        PrecResExpr::Ref(n) => n,
                        _ => {
                            sink.err_at(member, "expected an enum name before `::`");
                            return None;
                        }
                    };
                    let enum_name = anumspan_to_str(enum_span);
                    let vname = anumspan_to_str(member);
                    let resolved_enum = match low.syms.lookup_type(enum_name) {
                        Some(Ty::Enum { name, .. }) => name,
                        _ => {
                            sink.err_at(enum_span, format!("`{}` is not an enum", enum_name));
                            return None;
                        }
                    };
                    let Some((def, discriminant)) = low.syms.lookup_variant_in(&resolved_enum, vname) else {
                        let known: Vec<&str> = low
                            .syms
                            .enums
                            .get(&resolved_enum)
                            .map(|d| d.variants.iter().map(|(n, _)| n.as_str()).collect())
                            .unwrap_or_default();
                        sink.push(
                            Diag::error(
                                low.span_of(member),
                                format!("`{}` is not a variant of `{}`", vname, resolved_enum),
                            )
                            .with_note(format!("expected one of: {}", known.join(", "))),
                        );
                        return None;
                    };
                    let def = def.clone();
                    build_enum_value_for(low, &def, member, discriminant, args, env, sink)
                }
                PrecResExpr::DotVariant(vspan) => {
                    let vname = anumspan_to_str(vspan);
                    sink.push(
                        Diag::error(
                            low.span_of(vspan),
                            format!("`.{}(..)` needs an expected enum type from its context", vname),
                        )
                        .with_note(format!(
                            "annotate the binding (`let x: MyEnum = .{}(..)`) or qualify it (`MyEnum::{}(..)`)",
                            vname, vname
                        )),
                    );
                    None
                }
                PrecResExpr::Ref(name) => {
                    let n = anumspan_to_str(name);
                    if let Some((def, discriminant)) = low.syms.lookup_variant(n) {
                        let def = def.clone();
                        return build_enum_value_for(low, &def, name, discriminant, args, env, sink);
                    }
                    if let Some(owners) = low.syms.variant_owners_of(n)
                        && owners.len() > 1
                    {
                        let list = owners.join("`, `");
                        sink.push(
                            Diag::error(
                                low.span_of(name),
                                format!("`{}` is a variant of more than one enum (`{}`)", n, list),
                            )
                            .with_note(format!(
                                "qualify it as `{}::{}(..)`, or write `.{}(..)` where the enum type is known",
                                owners[0], n, n
                            )),
                        );
                        return None;
                    }
                    if let Some(Ty::Struct { name: struct_name, .. }) = low.syms.lookup_type(n) {
                        return build_struct_value_named(low, &struct_name, name, args, env, sink);
                    }
                    crate::ir_match::inline_call(low, name, args, env, sink)
                }
                _ => {
                    sink.err_span(
                        low.here(),
                        "this is not something that can be called",
                    );
                    None
                }
            }
        }

        // A block holding one `if`, in a position that wants a value.
        //
        // `let x = if a then b else c` on one line resolves to `Select` in the
        // parser. Wrap the same text onto a continuation line and the indented
        // form makes it a block with an `IfThenElse` statement inside -- so the
        // meaning of the text changed with a line break, and lowering refused
        // it. The arms are already expressions (a chained `else if` resolves as
        // one), so the block is a value and unwrapping it is the whole fix.
        //
        // Every other block shape is refused by the PARSER before it gets
        // here -- an `if` with no `else`, two statements, two `if`s -- so this
        // arm handles the one that arrives and anything else falls through to
        // the refusal below rather than to a message that cannot be produced.
        PrecResExpr::StmtBlock(block)
            if matches!(
                &block.components[..],
                [PrecResInnerStmt::IfThenElse(ite)] if ite.else_case.is_some()
            ) =>
        {
            let [PrecResInnerStmt::IfThenElse(ite)] = &block.components[..] else {
                unreachable!("guarded above")
            };
            let else_case = ite.else_case.clone().expect("guarded above");
            lower_builtin(
                low,
                BuiltinOp::Select,
                &[ite.condition.clone(), ite.then_case.clone(), else_case],
                env,
                sink,
            )
        }

        other => {
            sink.err_span(
                low.here(),
                format!("cannot lower {:?} to hardware yet", other),
            );
            None
        }
    }
}

/// Folds one end of an `a[hi..lo]` range, saying why if it will not fold.
///
/// This used to be `const_eval(..).ok()?`, which returned `None` with nothing
/// added to the sink. A declaration that fails to lower without recording an
/// error is dropped from the module list while the build still reports
/// success (see `lower_all` in driver.rs), so the reason has to be said here.
fn range_bound(
    low: &Lowerer,
    sink: &mut DiagSink,
    end: &PrecResExpr,
    which: &str,
) -> Option<u128> {
    match const_eval_with(end, low.syms) {
        Ok(v) => Some(v),
        Err(e) => {
            let mut diag =
                Diag::error(low.here(), format!("the {} end of a range {}", which, e.reason()));
            // A range is a constant bit selection, so a computed one is not a
            // narrower version of the same thing -- it is the other builtin.
            if matches!(e, ConstError::NotConstant) {
                diag = diag.with_note(
                    "a range needs constant ends so the result has a known width; for a computed position use `@slice(value, base, width)`",
                );
            }
            sink.push(diag);
            None
        }
    }
}

/// `a[i]` and `a[hi..lo]` on a packed `[T; n]`, in elements.
///
/// Element `k` occupies bits `[(k+1)*w-1 : k*w]`, which is how a packed array
/// lays out in SystemVerilog too, so a DDL `[u32; 4]` and its `.svh`
/// counterpart still meet at a module boundary.
fn lower_array_index(
    low: &mut Lowerer,
    sub: &crate::parse::SubscriptAccess,
    base: ValueId,
    elem: &Ty,
    n: u32,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let w = elem.bit_width();
    let display = Ty::Array(Box::new(elem.clone()), n).display();

    let out_of_bounds = |low: &Lowerer, sink: &mut DiagSink, k: u128| {
        sink.push(
            Diag::error(
                low.here(),
                format!("element {} is out of bounds for `{}`", k, display),
            )
            .with_note(format!("it has {} element(s), indexed from 0", n)),
        );
    };

    // `a[hi..lo]` -- a run of elements, which is a shorter array.
    if let PrecResExpr::Span(range) = &sub.index {
        let hi = range_bound(low, sink, &range.left, "high")?;
        let lo = range_bound(low, sink, &range.right, "low")?;
        if hi < lo {
            sink.err_span(low.here(), format!("this range runs backwards: `{}..{}`", hi, lo));
            return None;
        }
        if hi >= n as u128 {
            out_of_bounds(low, sink, hi);
            return None;
        }
        let (hi, lo) = (hi as u32, lo as u32);
        let ty = Ty::Array(Box::new(elem.clone()), hi - lo + 1);
        return Some(low.emit(ty, Op::Slice { arg: base, hi: (hi + 1) * w - 1, lo: lo * w }));
    }

    // `a[k]` -- one element, at a constant index.
    let element = |low: &mut Lowerer, sink: &mut DiagSink, k: u128| {
        if k >= n as u128 {
            out_of_bounds(low, sink, k);
            return None;
        }
        let k = k as u32;
        Some(low.emit(elem.clone(), Op::Slice { arg: base, hi: (k + 1) * w - 1, lo: k * w }))
    };
    if let Ok(k) = const_eval_with(&sub.index, low.syms) {
        return element(low, sink, k);
    }

    // Lowered once, and only then asked whether it folded: `const_eval` works
    // on the syntax, so it misses a constant parameter and misses the
    // induction variable of an unrolled `for`, and both arrive here as an
    // `Op::Const`. Lowering twice to find that out would double whatever the
    // index expression does on the way.
    let idx = lower_expr(low, &sub.index, env, sink)?;
    let idx_ty = low.ty_of(idx);
    if idx_ty.is_signed() {
        sink.push(
            Diag::error(
                low.here(),
                format!("an index must be unsigned, found `{}`", idx_ty.display()),
            )
            .with_note("convert with `@unsigned(x)`"),
        );
        return None;
    }
    if let Op::Const(k) = low.values[idx.0 as usize].op {
        return element(low, sink, k);
    }

    // `a[i]` -- one element, at a computed index, which is a `+:` part-select
    // whose base is the index scaled by the element width.
    //
    // The index is widened first: `i` addressing 32 elements is 5 bits and the
    // base it has to produce is 10, so scaling in the index's own width would
    // shift the top of it off.
    let addr_w = u32::BITS - (n * w - 1).leading_zeros();
    let idx_w = idx_ty.bit_width();

    // Whether the index can even say a number this array does not have. A
    // two-bit index into four elements cannot, and guarding it would be dead
    // logic; a `u8` index into four elements can, and that is the case that
    // used to read back plausible data.
    let index_can_leave_the_array = idx_w >= 128 || (1u128 << idx_w) > n as u128;

    // Tested at the index's OWN width, before the narrowing below. `addr_w`
    // holds the largest legal bit address and no more, so an index that
    // overflows it has already lost the bits that put it out of range: with
    // `[u8; 4]` and a `u8` index, 0 and 4 both scaled to bit address 0 and the
    // read answered with element 0.
    let in_bounds = index_can_leave_the_array.then(|| {
        // `n` is representable in `idx_w` bits exactly when the test above
        // said the index can reach past it.
        let limit = low.emit(idx_ty.clone(), Op::Const(n as u128));
        let (lhs, rhs) = low.extend_for_compare(idx, limit);
        low.emit(Ty::BOOL, Op::Cmp { op: CmpOp::Lt, lhs, rhs })
    });

    // Narrowing is a truncation and is spelled as one. It stays correct
    // because the guard above forces every index it would have mangled to the
    // out-of-range answer instead.
    let wide = match idx_w.cmp(&addr_w) {
        std::cmp::Ordering::Equal => idx,
        std::cmp::Ordering::Less => low.emit(Ty::UInt(addr_w), Op::ZExt { arg: idx, to: addr_w }),
        std::cmp::Ordering::Greater => {
            low.emit(Ty::UInt(addr_w), Op::Trunc { arg: idx, to: addr_w })
        }
    };
    // A shift where the element width allows one. `*` is a multiplier as far
    // as GowinSynthesis is concerned, and an address is the last place to
    // spend a DSP on a constant.
    let scaled = if w.is_power_of_two() {
        let shift = low.emit(Ty::UInt(addr_w), Op::Const(w.trailing_zeros() as u128));
        low.emit(Ty::UInt(addr_w), Op::Bin { op: BinOp::Shl, lhs: wide, rhs: shift })
    } else {
        let width = low.emit(Ty::UInt(addr_w), Op::Const(w as u128));
        low.emit(Ty::UInt(addr_w), Op::Bin { op: BinOp::Mul, lhs: wide, rhs: width })
    };
    let picked = low.emit(elem.clone(), Op::DynSlice { arg: base, base: scaled, width: w });
    match in_bounds {
        None => Some(picked),
        Some(ok) => {
            // Out of range reads as zero, which is the contract written down
            // in docs/overview.md. Anything is better than the old answer:
            // aliasing onto a real element returns data that looks right, and
            // that is the hardest kind of wrong to see in a waveform.
            let out_of_range = low.emit(elem.clone(), Op::Const(0));
            Some(low.emit(
                elem.clone(),
                Op::Mux { cond: ok, then_val: picked, else_val: out_of_range },
            ))
        }
    }
}

fn lower_subscript(
    low: &mut Lowerer,
    sub: &crate::parse::SubscriptAccess,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    // `m[i]` where `m` is a memory is a read of the array, not a bit select.
    if let PrecResExpr::Ref(mem_name) = &sub.base {
        let name = anumspan_to_str(mem_name);
        let is_memory = env.get(name).is_some_and(|b| b.ty.is_memory());
        if is_memory {
            return lower_mem_read(low, mem_name.clone(), &sub.index, env, sink);
        }
    }

    let base = lower_expr(low, &sub.base, env, sink)?;
    let base_ty = low.ty_of(base);
    let base_w = base_ty.bit_width();

    // `a[i]` where `a` is an ARRAY VALUE selects an element, not a bit.
    //
    // An `[T; n]` that is not a memory is still an array: it is a packed
    // vector so that it can be a struct field, a pipe payload or an operand
    // (ty.rs:49), and packing is a representation rather than a change of
    // meaning. Subscripting one used to fall through to the bit selects
    // below, so `line.words[1]` -- a struct field of type `[u32; 4]` -- read
    // bit 1 of the flattened struct and typed as `u1`. That is a wrong answer
    // rather than a diagnostic, and it is the shape of wrong answer that
    // synthesizes and runs.
    if let Ty::Array(elem, n) = &base_ty {
        return lower_array_index(low, sub, base, elem, *n, env, sink);
    }

    // `x[hi..lo]` -- a constant range.
    if let PrecResExpr::Span(range) = &sub.index {
        let hi = range_bound(low, sink, &range.left, "high")?;
        let lo = range_bound(low, sink, &range.right, "low")?;
        let range_is_in_bounds = hi >= lo && hi < base_w as u128;
        if !range_is_in_bounds {
            sink.err_span(
                low.here(),
                format!("bit range [{}..{}] is out of bounds for `{}`", hi, lo, base_ty.display()),
            );
            return None;
        }
        let (hi, lo) = (hi as u32, lo as u32);
        return Some(low.emit(Ty::UInt(hi - lo + 1), Op::Slice { arg: base, hi, lo }));
    }

    // `x[k]` -- a single bit, constant index.
    if let Ok(k) = const_eval_with(&sub.index, low.syms) {
        let bit_is_in_bounds = k < base_w as u128;
        if !bit_is_in_bounds {
            sink.err_span(
                low.here(),
                format!("bit {} is out of bounds for `{}`", k, base_ty.display()),
            );
            return None;
        }
        let k = k as u32;
        return Some(low.emit(Ty::BOOL, Op::Slice { arg: base, hi: k, lo: k }));
    }

    let idx = lower_expr(low, &sub.index, env, sink)?;
    let idx_ty = low.ty_of(idx);
    if idx_ty.is_signed() {
        sink.push(
            Diag::error(
                low.here(),
                format!("an index must be unsigned, found `{}`", idx_ty.display()),
            )
            .with_note("convert with `@unsigned(x)`"),
        );
        return None;
    }

    // An index that folded to a constant is still a single bit. `const_eval`
    // above works on the syntax, so it misses a constant parameter and misses
    // the induction variable of an unrolled `for`; both arrive here as a
    // `Ref` and leave lowering as an `Op::Const`. Without this, `v[i]` inside
    // a `for` becomes `v[i_3 +: 1]` -- a part-select with a constant base,
    // which is correct and is also the construct this backend exists to avoid
    // handing GowinSynthesis.
    if let Op::Const(k) = low.values[idx.0 as usize].op {
        if k >= base_w as u128 {
            sink.err_span(
                low.here(),
                format!("bit {} is out of bounds for `{}`", k, base_ty.display()),
            );
            return None;
        }
        let k = k as u32;
        return Some(low.emit(Ty::BOOL, Op::Slice { arg: base, hi: k, lo: k }));
    }

    // `x[i]` with a computed index -- a one-bit `+:` part-select.
    Some(low.emit(Ty::BOOL, Op::DynSlice { arg: base, base: idx, width: 1 }))
}

/// `@assert(cond)` or `@assert(cond, "message")`.
///
/// The message is a plain string because it is going into `$error`, which
/// takes a format string; there is no interpolation, so nothing in it can
/// depend on a value and it costs nothing to build.
fn lower_assert(
    low: &mut Lowerer,
    args: &[PrecResExpr],
    is_fatal: bool,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let name = if is_fatal { "@fatal" } else { "@assert" };
    let arity_is_right = args.len() == 1 || args.len() == 2;
    if !arity_is_right {
        sink.err_span(
            low.here(),
            format!("{} takes a condition and an optional message", name),
        );
        return None;
    }
    let cond = lower_expr(low, &args[0], env, sink)?;
    let cond_ty = low.ty_of(cond);
    if cond_ty != Ty::BOOL {
        sink.err_span(
            low.here(),
            format!("{} needs an `u1` condition, found `{}`", name, cond_ty.display()),
        );
        return None;
    }
    let message = match args.get(1) {
        None => format!("{} failed", name),
        Some(PrecResExpr::Literal(Literal::StrLiteral(s))) => {
            let mut text = String::new();
            for piece in &s.pieces {
                text.push_str(piece.as_str());
            }
            text
        }
        Some(_) => {
            sink.err_span(
                low.here(),
                format!("the second argument to {} must be a string literal", name),
            );
            return None;
        }
    };
    low.add_assert(cond, message, is_fatal);
    Some(())
}

/// `m[addr]` -- an asynchronous read.
fn lower_mem_read(
    low: &mut Lowerer,
    mem_name: AlphanumSpan,
    index: &PrecResExpr,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let name = anumspan_to_str(&mem_name).to_string();
    let ix = match low.mem_index(&name) {
        Some(ix) => ix,
        None => {
            // The binding says memory but no memory was declared, which can
            // only happen if a memory-typed parameter slipped through.
            sink.err_at(&mem_name, format!("`{}` is not a memory of this process", name));
            return None;
        }
    };
    if !low.mems[ix].kind.reads_async() {
        sink.push(
            Diag::error(
                low.span(&mem_name),
                format!("a read of `{}` takes a cycle, so it cannot sit inside an expression", name),
            )
            // The cycle has to be somewhere the source can point at, and the
            // two kinds of declaration spell that place differently: a state
            // in a process, a stage cut in a sequence.
            .with_note(if low.in_pipeline {
                format!(
                    "bind it on its own line -- `let x = {}[i]` -- and put a `|||` after it, which is the cycle",
                    name
                )
            } else {
                format!(
                    "bind it on its own line -- `let x = {}[i]` -- which makes the cycle a state",
                    name
                )
            }),
        );
        return None;
    }
    let addr_width = low.mems[ix].addr_width;
    let raw = lower_expr(low, index, env, sink)?;
    let addr = low.fit_address(raw, addr_width, &mem_name, sink)?;
    Some(lower_mem_read_at(low, ix, addr, env))
}

/// The read itself, given an address that already fits the memory.
///
/// Split out so a read-modify-write can share it: the load half of
/// `m[a][k] = v` is this exact read, forwarding and bounds guard included, and
/// re-deriving it there would be the second copy of a decision that has to be
/// the same one. The caller owns the kind check -- the read costs no cycle only
/// if `reads_async`, and this cannot say where a cycle would go.
fn lower_mem_read_at(low: &mut Lowerer, ix: usize, addr: ValueId, env: &Env) -> ValueId {
    let elem = low.mems[ix].elem.clone();
    let in_range = low.address_in_bounds(ix, addr);
    let array = low.emit(elem.clone(), Op::MemRead { mem: ix as u32, addr });

    // A write earlier in this state -- or this stage -- has not reached the
    // array yet. The array updates on the clock edge, so `m[a] = v` followed
    // by `m[a]` read the OLD contents, which is not what the two lines say
    // happened. Forwarding the pending write is what makes the source mean
    // what it reads as.
    //
    // Synchronous reads use the same pending-write decision in ir_fsm and
    // ir_pipe, registering it across the read's clock edge.
    let answer = match low.pending_write(ix, addr, env) {
        None => array,
        // An UNCONDITIONAL write to the address being read answers the read by
        // itself. Keeping the mux would leave the array read feeding a branch
        // that can never be taken, which is a wire and a read port asked of
        // the memory for nothing.
        Some((hit, wdata)) if matches!(low.values[hit.0 as usize].op, Op::Const(1)) => wdata,
        Some((hit, wdata)) => low.emit(
            elem.clone(),
            Op::Mux { cond: hit, then_val: wdata, else_val: array },
        ),
    };
    // Outermost, so an out-of-range read answers zero whether the array or a
    // forwarded write would have answered it. A write to that address did not
    // land either.
    low.guarded_read(in_range, answer, &elem)
}

/// Any assignment whose target names a memory.
///
/// A memory is reached by subscript and by nothing else, so the first step of
/// the path picks the element; anything after it picks a part of that element.
///
/// Writing a part still has to offer the port a WHOLE element, so the parts not
/// being written come from a read of the same address -- the read-modify-write
/// the source had to spell out by hand before. That is only free where the read
/// is: a synchronous read costs a cycle and this statement has nowhere to put
/// one, and inside a `sequence` the value would not arrive until after the stage
/// cut, so there is no cycle to spend there at all. Those kinds keep saying so.
fn lower_memory_assign(
    low: &mut Lowerer,
    target: &AlphanumSpan,
    steps: &[LvalueStep],
    assign: &crate::parse::AssignStmt,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let name = anumspan_to_str(target).to_string();
    let is_plain = assign.kind == crate::lex::AssignStmtKind::PlainAssign;
    if !is_plain {
        sink.err_at(target, "compound assignment to a memory is not supported yet");
        return None;
    }

    // The element, and then whatever part of it the rest of the path names.
    let (row, within_element) = match steps.split_first() {
        Some((LvalueStep::Index(row), rest)) => (row, rest),
        // A bare name, or a field of one: neither is a place. `m = v` has no
        // meaning because a memory is not a value, and `m.f` has no meaning
        // because storage has no fields.
        _ => {
            sink.push(
                Diag::error(
                    low.span_of(target),
                    format!("`{}` is storage, and storage is written one element at a time", name),
                )
                .with_note(format!("name the element -- `{}[i] = v`", name)),
            );
            return None;
        }
    };
    if within_element.is_empty() {
        return lower_mem_write(low, target.clone(), row, &assign.rvalue, env, sink);
    }

    let ix = match low.mem_index(&name) {
        Some(ix) => ix,
        None => {
            sink.err_at(target, format!("`{}` is not a memory of this process", name));
            return None;
        }
    };
    let the_read_is_free = low.mems[ix].kind.reads_async();
    if !the_read_is_free {
        sink.push(
            Diag::error(
                low.span_of(target),
                format!(
                    "writing part of an element of `{}` needs a read of it, and a read of `{}` takes a cycle",
                    name, name
                ),
            )
            .with_note(format!(
                "bind the element first -- `var row = {}[i]` -- then assign its parts and write `{}[i] = row` back",
                name, name
            )),
        );
        return None;
    }

    let (elem, addr_width) = (low.mems[ix].elem.clone(), low.mems[ix].addr_width);
    let raw = lower_expr(low, row, env, sink)?;
    let addr = low.fit_address(raw, addr_width, target, sink)?;
    // Read before the port is claimed. `lower_mem_read_at` forwards whatever
    // writes this cycle has already offered, and the slot this one is about to
    // take is not among them -- which is what makes two lanes of one row,
    // written on two lines, both survive. Claiming the slot first would leave
    // the second read looking at an address and data it had just installed.
    let old = lower_mem_read_at(low, ix, addr, env);
    let merged =
        splice_path(
            low,
            &elem,
            Some(old),
            within_element,
            SpliceRhs::Expr(&assign.rvalue),
            target,
            env,
            sink,
        )?;
    put_mem_write(low, ix, addr, merged, env);
    Some(())
}

/// `m[addr] = value` -- an offer to the one write port.
///
/// The write is recorded as three ordinary bindings, so an assignment under an
/// `if` becomes a write enable through the same SSA join that muxes everything
/// else, and two writes on different branches share the port instead of asking
/// for a second one.
fn lower_mem_write(
    low: &mut Lowerer,
    mem_name: AlphanumSpan,
    index: &PrecResExpr,
    rvalue: &PrecResExpr,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let name = anumspan_to_str(&mem_name).to_string();
    let ix = match low.mem_index(&name) {
        Some(ix) => ix,
        None => {
            sink.err_at(&mem_name, format!("`{}` is not a memory of this process", name));
            return None;
        }
    };
    let (elem, addr_width) = (low.mems[ix].elem.clone(), low.mems[ix].addr_width);

    let raw = lower_expr(low, index, env, sink)?;
    let addr = low.fit_address(raw, addr_width, &mem_name, sink)?;

    let mut value = lower_expr_expecting(low, rvalue, Some(&elem), env, sink)?;
    let have = low.ty_of(value);
    if have != elem {
        match low.coerce_const(value, &elem) {
            Some(v) => value = v,
            None => {
                sink.push(
                    Diag::error(
                        low.span_of(&mem_name),
                        format!(
                            "`{}` holds `{}` but this write offers `{}`",
                            name,
                            elem.display(),
                            have.display()
                        ),
                    )
                    .with_note(cast_hint(&have, &elem)),
                );
                return None;
            }
        }
    }

    put_mem_write(low, ix, addr, value, env);
    Some(())
}

/// Offers one whole element to the write port.
///
/// A NEW slot, not an overwrite of the last one. Two writes in a row can both
/// happen this cycle, so they are two ports; before this the second replaced
/// the first in the environment and the first was silently lost. Writes that
/// cannot both happen -- the arms of an `if` -- still share a slot, because
/// both arms start from the same count and the join brings them back together.
fn put_mem_write(low: &mut Lowerer, ix: usize, addr: ValueId, value: ValueId, env: &mut Env) {
    let (name, addr_width) = (low.mems[ix].name.clone(), low.mems[ix].addr_width);
    let elem = low.mems[ix].elem.clone();
    let one = low.emit(Ty::BOOL, Op::Const(1));
    let slot = low.mem_slots(ix);
    low.set_mem_slots(ix, slot + 1);
    let (we_key, addr_key, data_key) = Lowerer::mem_port_keys(&name, slot);
    env.insert(we_key, Binding::constant(one, Ty::BOOL));
    env.insert(addr_key, Binding::constant(addr, Ty::UInt(addr_width)));
    env.insert(data_key, Binding::constant(value, elem));
}

/// Writes `produced` back into an arbitrary lvalue (`x`, `x.f`, `arr[k]`, ...)
/// on behalf of an `inout` parameter (including `inout self` methods).
pub(crate) fn write_back_lvalue_pub(
    low: &mut Lowerer,
    lvalue: &PrecResExpr,
    produced: ValueId,
    callee: &AlphanumSpan,
    param_name: &str,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let Some(path) = lvalue_path(lvalue) else {
        sink.push(
            Diag::error(
                low.span_of(callee),
                format!(
                    "argument for `inout` parameter `{}` has to be a variable or assignable field/element",
                    param_name
                ),
            )
            .with_note(format!(
                "`{}` is written back to whatever is passed for it",
                param_name
            )),
        );
        return None;
    };
    let base_name = anumspan_to_str(&path.base).to_string();
    let (base_ty, is_writable) = match env.get(&base_name) {
        Some(b) => (b.ty.clone(), b.is_mutable || b.is_output),
        None => {
            sink.err_at(&path.base, format!("`{}` is not declared", base_name));
            return None;
        }
    };
    if !is_writable {
        sink.push(
            Diag::error(
                low.span_of(&path.base),
                format!("`{}` is a `let` binding and cannot be assigned", base_name),
            )
            .with_note("an `inout` argument is written to; declare it `var`"),
        );
        return None;
    }
    if base_ty.is_memory() {
        sink.err_at(
            &path.base,
            format!("`{}` is a memory and cannot be passed as an `inout` value", base_name),
        );
        return None;
    }
    let current = env.get(&base_name).and_then(|b| b.value);
    let new_base = splice_path(
        low,
        &base_ty,
        current,
        &path.steps,
        SpliceRhs::Value(produced),
        &path.base,
        env,
        sink,
    )?;
    if let Some(b) = env.get_mut(&base_name) {
        b.value = Some(new_base);
    }
    Some(())
}

/// Extracts individual `u1` bits from a bitmask (`u<W>` or `[u1; W]`), returning
/// `(bits_lsb_first, width)`.
fn extract_mask_bits(
    low: &mut Lowerer,
    mask_id: ValueId,
    op_name: &str,
    sink: &mut DiagSink,
) -> Option<(Vec<ValueId>, u32)> {
    let ty = low.ty_of(mask_id);
    let width = match &ty {
        Ty::UInt(w) => *w,
        Ty::Array(elem, len) if **elem == Ty::UInt(1) => *len,
        _ => {
            sink.err_span(
                low.here(),
                format!(
                    "`{}` expects a bitmask `u<W>` or `[u1; W]`, found `{}`",
                    op_name,
                    ty.display()
                ),
            );
            return None;
        }
    };
    let mut bits = Vec::with_capacity(width as usize);
    for i in 0..width {
        bits.push(low.emit(Ty::BOOL, Op::Slice { arg: mask_id, hi: i, lo: i }));
    }
    Some((bits, width))
}

/// Lowers `let (idx, found) = @first_one(mask)` or `@last_one(mask)` into a
/// balanced O(log W) binary-tree priority encoder with zero adders.
fn lower_priority_enc_binding(
    low: &mut Lowerer,
    decl: &crate::parse::VarDeclStmt,
    is_last: bool,
    args: &[PrecResExpr],
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    let op_name = if is_last { "@last_one" } else { "@first_one" };
    if decl.names().len() != 2 {
        sink.err_at(
            &decl.head_name(),
            format!(
                "`{}` produces 2 values `(index, found)` but {} name(s) were bound",
                op_name,
                decl.names().len()
            ),
        );
        return None;
    }
    if args.len() != 1 {
        sink.err_at(
            &decl.head_name(),
            format!("`{}` takes 1 argument (a bitmask `u<W>` or `[u1; W]`)", op_name),
        );
        return None;
    }
    let mask_id = lower_expr(low, &args[0], env, sink)?;
    let (bits, width) = extract_mask_bits(low, mask_id, op_name, sink)?;

    let (idx_val, found_val) = if width == 1 {
        let zero = low.emit(Ty::UInt(1), Op::Const(0));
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
                    let zero1 = low.emit(Ty::BOOL, Op::Const(0));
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
    let idx_name = anumspan_to_str(&decl.names()[0]).to_string();
    let found_name = anumspan_to_str(&decl.names()[1]).to_string();
    if idx_name != "_" {
        low.values[idx_val.0 as usize].name.get_or_insert(idx_name.clone());
        env.insert(
            idx_name,
            Binding {
                value: Some(idx_val),
                ty: idx_ty,
                is_output: false,
                is_mutable: decl.is_mutable,
            },
        );
    }
    if found_name != "_" {
        low.values[found_val.0 as usize].name.get_or_insert(found_name.clone());
        env.insert(
            found_name,
            Binding {
                value: Some(found_val),
                ty: Ty::BOOL,
                is_output: false,
                is_mutable: decl.is_mutable,
            },
        );
    }
    Some(())
}

/// Finds the first `Ty::Enum` contained directly or recursively inside `ty`
/// (through structs, arrays, and memories).
fn first_enum_in_ty(ty: &Ty, syms: &Symbols) -> Option<String> {
    match ty {
        Ty::Enum { name, .. } => Some(name.clone()),
        Ty::Array(elem, _) | Ty::Mem { elem, .. } => first_enum_in_ty(elem, syms),
        Ty::Struct { name, .. } => syms
            .structs
            .get(name)
            .and_then(|s| s.fields.iter().find_map(|(_, ty)| first_enum_in_ty(ty, syms))),
        Ty::UInt(_) | Ty::SInt(_) => None,
    }
}

/// Lowers `let (val, valid) = @try_cast(EnumType, raw)` into a case check
/// against `EnumType`'s declared discriminants plus an unclamped cast.
fn lower_try_cast_binding(
    low: &mut Lowerer,
    decl: &crate::parse::VarDeclStmt,
    ty_expr: &crate::parse::PrecTypeExpr,
    arg_expr: &PrecResExpr,
    env: &mut Env,
    sink: &mut DiagSink,
) -> Option<()> {
    if decl.names().len() != 2 {
        sink.push(
            Diag::error(
                low.span(&decl.head_name()),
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
        sink.push(
            Diag::error(
                low.span(&decl.head_name()),
                "a tuple binding cannot carry a type annotation",
            )
            .with_note("the target enum type is already the first argument of `@try_cast(EnumType, raw)`"),
        );
        return None;
    }

    let target_ty = match resolve_type_expr(ty_expr, low.syms) {
        Ok(t) => t,
        Err(e) => {
            sink.err_at(&decl.head_name(), e.message());
            return None;
        }
    };
    let enum_name = match &target_ty {
        Ty::Enum { name, .. } => name.clone(),
        other => {
            sink.push(
                Diag::error(
                    low.span(&decl.head_name()),
                    format!(
                        "`@try_cast` targets an enum type, found `{}`",
                        other.display()
                    ),
                )
                .with_note("pass a numeric/unit enum as the first argument of `@try_cast(EnumType, raw)`"),
            );
            return None;
        }
    };
    let def = low.syms.enums.get(&enum_name)?.clone();
    if def.is_tagged_union() {
        sink.push(
            Diag::error(
                low.span(&decl.head_name()),
                format!(
                    "cannot `@try_cast` into tagged enum `{}` because it carries payloads",
                    enum_name
                ),
            )
            .with_note("`@try_cast` only validates unit/numeric enums without variant payloads"),
        );
        return None;
    }

    let arg_id = lower_expr(low, arg_expr, env, sink)?;
    let have = low.ty_of(arg_id);
    let have_w = match have {
        Ty::UInt(w) => w,
        Ty::SInt(w) => {
            sink.push(
                Diag::error(
                    low.span(&decl.head_name()),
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
        other => {
            sink.push(
                Diag::error(
                    low.span(&decl.head_name()),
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
        sink.push(
            Diag::error(
                low.span(&decl.head_name()),
                format!(
                    "`@try_cast` cannot change width: `{}` is {} bits, `{}` is {}",
                    have.display(),
                    have_w,
                    enum_name,
                    def.tag_width
                ),
            )
            .with_note("use `@zext` or `@trunc` to match the enum's tag width"),
        );
        return None;
    }

    // Pure IR constant-fold when every bit pattern of `tag_width` is a
    // declared variant, avoiding an unreachable `default:` branch in Verilog
    // `case` while keeping semantics uniform across all unit enums.
    let all_patterns_covered =
        def.tag_width < 127 && (def.variants.len() as u128) == (1u128 << def.tag_width);
    let valid_val = if all_patterns_covered {
        low.emit(Ty::BOOL, Op::Const(1))
    } else {
        let one = low.emit(Ty::BOOL, Op::Const(1));
        let zero = low.emit(Ty::BOOL, Op::Const(0));
        let labels: Vec<u128> = def.variants.iter().map(|(_, d)| *d).collect();
        low.emit(
            Ty::BOOL,
            Op::Case {
                scrutinee: arg_id,
                arms: vec![(labels, one)],
                default: zero,
            },
        )
    };
    let enum_val = low.emit(target_ty.clone(), Op::Cast { arg: arg_id });

    let val_name = anumspan_to_str(&decl.names()[0]).to_string();
    let valid_name = anumspan_to_str(&decl.names()[1]).to_string();
    if val_name != "_" {
        low.values[enum_val.0 as usize]
            .name
            .get_or_insert(val_name.clone());
        env.insert(
            val_name,
            Binding {
                value: Some(enum_val),
                ty: target_ty,
                is_output: false,
                is_mutable: decl.is_mutable,
            },
        );
    }
    if valid_name != "_" {
        low.values[valid_val.0 as usize]
            .name
            .get_or_insert(valid_name.clone());
        env.insert(
            valid_name,
            Binding {
                value: Some(valid_val),
                ty: Ty::BOOL,
                is_output: false,
                is_mutable: decl.is_mutable,
            },
        );
    }
    Some(())
}

fn lower_builtin(
    low: &mut Lowerer,
    op: BuiltinOp,
    args: &[PrecResExpr],
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    use BuiltinOp::*;

    // A blocking transfer only ever reaches expression lowering by mistake.
    //
    // Both live in STATEMENT position and nowhere else: the scheduler takes
    // `let x = @rcv(p)` and `@send(p, v)` apart before lowering ever sees
    // them, and turns each into a state that waits. What it cannot do is give
    // one a state when it is buried in a larger expression, because there is
    // no way to say that the rest of that expression waits -- the same reason
    // an `if` condition and a `match` scrutinee refuse one (`ir_fsm.rs`).
    //
    // So arriving here means the operand list of something else held one:
    // `@send(dst, @rcv(src))`. Say that, and point at the inner operation
    // rather than at whatever contains it. Without this the call fell through
    // to the arithmetic path below and came out as "this operator takes two
    // operands", which describes neither the operation nor the mistake.
    let blocking = match op {
        // A receive has a value worth keeping, so its fix names it. A send has
        // none -- it is a statement that happens to be spelled like a call --
        // so telling the author to bind it would be telling them to bind
        // nothing.
        BlockingRecieve => Some((
            "@rcv",
            "bind it first -- `let v = @rcv(p)` on its own line -- then use the name here; a blocking transfer costs a cycle, and only a statement can be given one",
        )),
        BlockingSend => Some((
            "@send",
            "give it a line of its own; a `@send` is a statement rather than a value, and a blocking transfer costs a cycle that only a statement can be given",
        )),
        _ => None,
    };
    if let Some((name, fix)) = blocking {
        // `Builtin` carries no span of its own, so the nearest thing to the
        // operation is the first name inside it -- the pipe it names.
        let at = args.iter().find_map(expr_anchor);
        let span = at.map(|a| low.span_of(&a)).unwrap_or_else(|| low.here());
        sink.push(
            Diag::error(
                span,
                format!(
                    "a blocking `{}` has to be a statement of its own, not part of a larger expression",
                    name
                ),
            )
            .with_note(fix),
        );
        return None;
    }

    // `@try_send(p, v)`. The value is offered; the answer is whether the slot
    // took it. Only the offer is recorded here -- the handshake itself is
    // generated after the body, so it cannot be got wrong per call site.
    // `@drop(p)` -- take what `p` offers and discard it. A `@try_rcv` with no
    // binding, so it spends the pipe's one operation for the cycle and answers
    // the same question: did anything transfer.
    if op == Drop {
        if args.len() != 1 {
            sink.err_span(low.here(), "`@drop` takes one pipe");
            return None;
        }
        let PrecResExpr::Ref(n) = &args[0] else {
            sink.err_span(low.here(), "`@drop` needs a pipe name");
            return None;
        };
        let pipe_name = anumspan_to_str(n).to_string();
        let Some(ix) = low.pipes.iter().position(|p| p.name == pipe_name) else {
            sink.err_span(
                low.here(),
                format!("`{}` is not a pipe of this {}", pipe_name, low.declaration_kind()),
            );
            return None;
        };
        if !low.pipes[ix].is_input {
            sink.err_span(
                low.here(),
                format!("`{}` is an `out` pipe; there is nothing on it to drop", pipe_name),
            );
            return None;
        }
        low.claim_transfer(&pipe_name, low.pipes[ix].used, true, sink)?;
        return Some(low.request_pipe(ix, None));
    }

    if op == TrySend {
        return lower_offer(low, args, false, env, sink);
    }

    // `if c then a else b`, desugared by the parser. Both arms must agree on a
    // type -- there is no value an expression could take otherwise.
    if op == Select {
        let arity_is_right = args.len() == 3;
        if !arity_is_right {
            sink.err_span(low.here(), "`if ... then ... else` takes three operands");
            return None;
        }
        let cond = lower_expr(low, &args[0], env, sink)?;
        let cond_is_bool = low.ty_of(cond) == Ty::BOOL;
        if !cond_is_bool {
            sink.push(
                Diag::error(
                    low.here(),
                    format!(
                        "an `if` condition is `u1`, found `{}`",
                        low.ty_of(cond).display()
                    ),
                )
                .with_note("compare it against something, or slice a single bit out"),
            );
            return None;
        }
        // Expressions can send to ports or inline assertions. Their effects
        // belong to the selected arm, just as in a statement-form `if`.
        let depth = low.push_cond(cond, true);
        let then_result = lower_expr(low, &args[1], env, sink);
        low.pop_path(depth);
        let mut then_val = then_result?;
        let depth = low.push_cond(cond, false);
        let else_result = lower_expr(low, &args[2], env, sink);
        low.pop_path(depth);
        let mut else_val = else_result?;

        // An unsized literal on one side adopts the other side's type.
        let tt = low.ty_of(then_val);
        let et = low.ty_of(else_val);
        if tt != et {
            if let Some(v) = low.coerce_const(else_val, &tt) {
                else_val = v;
            } else if let Some(v) = low.coerce_const(then_val, &et) {
                then_val = v;
            } else {
                sink.push(
                    Diag::error(
                        low.here(),
                        format!(
                            "the two arms of this `if` are `{}` and `{}`",
                            tt.display(),
                            et.display()
                        ),
                    )
                    .with_note(cast_hint(&et, &tt)),
                );
                return None;
            }
        }
        let ty = low.ty_of(then_val);
        return Some(low.emit(ty, Op::Mux { cond, then_val, else_val }));
    }

    // Casts take a value and a constant width, so the width argument is folded
    // rather than lowered.
    match op {
        Zeroed => {
            sink.push(
                Diag::error(
                    low.here(),
                    "`@zeroed()` needs a known type from its context",
                )
                .with_note("annotate the binding (`let x: T = @zeroed()`) or compare/assign it against a typed value"),
            );
            return None;
        }
        FirstOne | LastOne => {
            let name = if op == LastOne { "@last_one" } else { "@first_one" };
            sink.push(
                Diag::error(
                    low.here(),
                    format!("`{}` produces two values `(index, found)` and must be bound with a tuple", name),
                )
                .with_note(format!("write `let (idx, found) = {}(mask)`", name)),
            );
            return None;
        }
        OneHotMux => {
            if args.len() != 2 {
                sink.err_span(
                    low.here(),
                    "`@onehot_mux` takes two arguments: `(mask, array)`",
                );
                return None;
            }
            let mask_id = lower_expr(low, &args[0], env, sink)?;
            let arr_id = lower_expr(low, &args[1], env, sink)?;
            let (bits, mask_w) = extract_mask_bits(low, mask_id, "@onehot_mux", sink)?;
            let arr_ty = low.ty_of(arr_id);
            let (elem_ty, arr_len) = match arr_ty {
                Ty::Array(e, n) => (*e, n),
                Ty::Mem { .. } => {
                    sink.err_span(
                        low.here(),
                        "`@onehot_mux` requires a packed array `[T; N]`, not a memory",
                    );
                    return None;
                }
                other => {
                    sink.err_span(
                        low.here(),
                        format!(
                            "`@onehot_mux` expects a packed array `[T; N]` as its second argument, found `{}`",
                            other.display()
                        ),
                    );
                    return None;
                }
            };
            if mask_w != arr_len {
                sink.err_span(
                    low.here(),
                    format!(
                        "`@onehot_mux` mask width ({}) does not match array length ({})",
                        mask_w, arr_len
                    ),
                );
                return None;
            }
            let elem_w = elem_ty.bit_width();
            let zero = low.emit(Ty::UInt(elem_w), Op::Const(0));
            let mut masked = Vec::with_capacity(arr_len as usize);
            for (i, &bit) in bits.iter().enumerate() {
                let lo = (i as u32) * elem_w;
                let hi = lo + elem_w - 1;
                let elem_bits = low.emit(Ty::UInt(elem_w), Op::Slice { arg: arr_id, hi, lo });
                let m = low.emit(
                    Ty::UInt(elem_w),
                    Op::Mux { cond: bit, then_val: elem_bits, else_val: zero },
                );
                masked.push(m);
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
                return Some(reduced);
            }
            return Some(low.emit(elem_ty, Op::Cast { arg: reduced }));
        }
        Popcount => {
            if args.len() != 1 {
                sink.err_span(low.here(), "`@popcount` takes one argument: `(mask)`");
                return None;
            }
            let mask_id = lower_expr(low, &args[0], env, sink)?;
            let (bits, _) = extract_mask_bits(low, mask_id, "@popcount", sink)?;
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
            return Some(add_tree(low, &bits));
        }
        Zext | Sext | Trunc => {
            let (arg, want_w) = cast_args(low, args, env, sink)?;
            let have = low.ty_of(arg);
            let have_w = have.bit_width();
            return match op {
                Zext => {
                    let would_narrow = want_w < have_w;
                    if would_narrow {
                        sink.err_span(low.here(), "`@zext` cannot narrow; use `@trunc`");
                        return None;
                    }
                    Some(low.emit(Ty::UInt(want_w), Op::ZExt { arg, to: want_w }))
                }
                Sext => {
                    let would_narrow = want_w < have_w;
                    if would_narrow {
                        sink.err_span(low.here(), "`@sext` cannot narrow; use `@trunc`");
                        return None;
                    }
                    Some(low.emit(Ty::SInt(want_w), Op::SExt { arg, to: want_w }))
                }
                _ => {
                    let would_widen = want_w > have_w;
                    if would_widen {
                        sink.err_span(
                            low.here(),
                            "`@trunc` cannot widen; use `@zext` or `@sext`",
                        );
                        return None;
                    }
                    Some(low.emit(have.with_width(want_w), Op::Trunc { arg, to: want_w }))
                }
            };
        }
        Signed | Unsigned => {
            if args.len() != 1 {
                sink.err_span(low.here(), "this cast takes exactly one argument");
                return None;
            }
            let arg = lower_expr(low, &args[0], env, sink)?;
            let w = low.ty_of(arg).bit_width();
            let ty = if op == Signed { Ty::SInt(w) } else { Ty::UInt(w) };
            return Some(low.emit(ty, Op::Cast { arg }));
        }
        Slice => {
            // `@slice(x, base, width)`. The width is constant because the type
            // of the result is: a value whose width the cycle decides has no
            // type this compiler can check anything against.
            if args.len() != 3 {
                sink.err_span(
                    low.here(),
                    "`@slice` takes three arguments: a value, a base and a constant width",
                );
                return None;
            }
            let arg = lower_expr(low, &args[0], env, sink)?;
            let arg_ty = low.ty_of(arg);
            let total = arg_ty.bit_width();
            let width = match const_eval_with(&args[2], low.syms) {
                Ok(k) => k,
                Err(e) => {
                    sink.err_span(
                        low.here(),
                        format!("the width of a `@slice` {}", e.reason()),
                    );
                    return None;
                }
            };
            let width_fits = width > 0 && width <= total as u128;
            if !width_fits {
                sink.err_span(
                    low.here(),
                    format!(
                        "a `@slice` of {} bits does not fit in `{}`",
                        width,
                        arg_ty.display()
                    ),
                );
                return None;
            }
            let width = width as u32;
            let base = lower_expr(low, &args[1], env, sink)?;
            let base_ty = low.ty_of(base);
            if base_ty.is_signed() {
                sink.push(
                    Diag::error(
                        low.here(),
                        format!("a `@slice` base must be unsigned, found `{}`", base_ty.display()),
                    )
                    .with_note("convert with `@unsigned(x)`"),
                );
                return None;
            }
            // A constant base is an ordinary bit range, and an ordinary bit
            // range is what the reader wanted to write. `+:` with a literal
            // base is correct and is also the construct this backend exists to
            // keep away from GowinSynthesis.
            if let Op::Const(k) = low.values[base.0 as usize].op {
                let range_fits = k + width as u128 <= total as u128;
                if !range_fits {
                    sink.err_span(
                        low.here(),
                        format!(
                            "`@slice({}, {})` runs past the end of `{}`",
                            k,
                            width,
                            arg_ty.display()
                        ),
                    );
                    return None;
                }
                let lo = k as u32;
                return Some(low.emit(
                    Ty::UInt(width),
                    Op::Slice { arg, hi: lo + width - 1, lo },
                ));
            }
            return Some(low.emit(Ty::UInt(width), Op::DynSlice { arg, base, width }));
        }
        Rep => {
            let (arg, times) = cast_args(low, args, env, sink)?;
            if times == 0 {
                sink.err_span(low.here(), "`@rep` count must be at least 1");
                return None;
            }
            let Some(w) = low.ty_of(arg).bit_width().checked_mul(times) else {
                sink.err_span(low.here(), crate::ty::TyError::WidthOutOfRange.message());
                return None;
            };
            return Some(low.emit(Ty::UInt(w), Op::Repeat { arg, times }));
        }
        Clog2 | Bits | IsPow2 => {
            if args.len() != 1 {
                sink.err_span(low.here(), "this compile-time builtin takes exactly one argument");
                return None;
            }
            let val = match const_eval_with(&args[0], low.syms) {
                Ok(k) => k,
                Err(_) => {
                    let v = lower_expr(low, &args[0], env, sink)?;
                    match low.values[v.0 as usize].op {
                        Op::Const(k) => k,
                        _ => {
                            sink.err_span(
                                low.here(),
                                "argument must be a constant known at compile time",
                            );
                            return None;
                        }
                    }
                }
            };
            return match op {
                Clog2 => {
                    if val == 0 {
                        sink.err_span(low.here(), "`@clog2(0)` is undefined; argument must be at least 1");
                        return None;
                    }
                    let res = if val == 1 { 0 } else { bits_for(val - 1) as u128 };
                    let id = low.emit(Ty::UInt(bits_for(res)), Op::Const(res));
                    low.mark_unsized_literal(id);
                    Some(id)
                }
                Bits => {
                    let res = bits_for(val) as u128;
                    let id = low.emit(Ty::UInt(bits_for(res)), Op::Const(res));
                    low.mark_unsized_literal(id);
                    Some(id)
                }
                IsPow2 => {
                    let b = val > 0 && (val & (val - 1)) == 0;
                    Some(low.emit(Ty::BOOL, Op::Const(b as u128)))
                }
                _ => unreachable!(),
            };
        }
        _ => {}
    }

    // Unary.
    if matches!(op, BitInvert | Neg | LogNot) {
        if args.len() != 1 {
            sink.err_span(low.here(), "this operator takes one operand");
            return None;
        }
        let arg = lower_expr(low, &args[0], env, sink)?;
        let ty = low.ty_of(arg);

        // `-4` is a NEGATIVE LITERAL, not a negation applied to one.
        //
        // Lowered as an operation it kept the operand's type, and an unsized
        // literal's provisional type is as narrow as possible and unsigned:
        // `4` is `u3`, so `-4` was `u3` holding `0b100`, and every widening
        // after that was a ZERO extension. `h < -100` compiled to `h < 28`,
        // and it compiled silently, because a comparison is the one position
        // that never checks a width or a signedness.
        //
        // Folding it here into a signed literal that is still unsized lets it
        // take its partner's type the way any other literal does, and
        // `retype_literal` extends the sign along with the value.
        if matches!(op, Neg)
            && let Some(val) = UnsizedInt::from_value(&low.values[arg.0 as usize])
        {
            return val.negate().emit(low, sink);
        }

        let (un, out_ty) = match op {
            BitInvert => (UnOp::BitNot, ty.clone()),
            Neg => (UnOp::Neg, ty.clone()),
            _ => {
                if ty != Ty::BOOL {
                    sink.err_span(
                        low.here(),
                        format!("`!` needs `u1`, found `{}`", ty.display()),
                    );
                    return None;
                }
                (UnOp::LogNot, Ty::BOOL)
            }
        };
        return Some(low.emit(out_ty, Op::Un { op: un, arg }));
    }

    if args.len() != 2 {
        sink.err_span(low.here(), "this operator takes two operands");
        return None;
    }
    // Cross-infer `.Variant` and `@zeroed()` in comparisons like `state == .Idle`
    // or `self.len == @zeroed()`.
    let needs_expected = |e: &PrecResExpr| match e {
        PrecResExpr::DotVariant(_) => true,
        PrecResExpr::Call { base, args } => {
            args.is_empty() && matches!(&**base, PrecResExpr::Builtin(BuiltinOp::Zeroed))
        }
        _ => false,
    };
    let (mut lhs, mut rhs) = if cmp_of(op).is_some() {
        let lhs_needs = needs_expected(&args[0]);
        let rhs_needs = needs_expected(&args[1]);
        if rhs_needs && !lhs_needs {
            let l = lower_expr(low, &args[0], env, sink)?;
            let lt = low.ty_of(l);
            let r = lower_expr_expecting(low, &args[1], Some(&lt), env, sink)?;
            (l, r)
        } else if lhs_needs && !rhs_needs {
            let r = lower_expr(low, &args[1], env, sink)?;
            let rt = low.ty_of(r);
            let l = lower_expr_expecting(low, &args[0], Some(&rt), env, sink)?;
            (l, r)
        } else {
            (lower_expr(low, &args[0], env, sink)?, lower_expr(low, &args[1], env, sink)?)
        }
    } else {
        (lower_expr(low, &args[0], env, sink)?, lower_expr(low, &args[1], env, sink)?)
    };

    // Comparisons widen internally and never report a mismatch.
    if let Some(cmp) = cmp_of(op) {
        // Except against a tagged union, where a comparison would take in the
        // payload as well as the tag. `r == Nop` reads as "is it a Nop" and
        // is not: it is "is it a Nop AND are the payload bits all zero", which
        // is true for a value this compiler built and says nothing about one
        // that arrived through a port. `match` reads the tag and only the tag.
        for side in [lhs, rhs] {
            if let Ty::Enum { name, .. } = low.ty_of(side) {
                let is_union = low.syms.enums.get(&name).is_some_and(|d| d.is_tagged_union());
                if is_union {
                    sink.push(
                        Diag::error(
                            low.here(),
                            format!("`{}` carries payloads, so comparing it compares those too", name),
                        )
                        .with_note(
                            "use `match`, which reads the tag; a comparison would also have to agree on bits that mean nothing for the variant it is not",
                        ),
                    );
                    return None;
                }
            }
        }
        // A comparison never complains about width, and an enum is scalar, so
        // without this `small == big` between two unrelated enums compiled,
        // zero-extending one to the other. Two named types with nothing to do
        // with each other is the mistake a named type exists to prevent.
        //
        // BOTH sides, deliberately. An enum against a plain integer is left
        // alone: k2g_decode.ddl matches a five-bit instruction field against
        // named opcodes -- `arg2 == EP1_DISP_OFF` -- sixty-five times, so a
        // same-width integer beside an enum is a shape this language means to
        // allow, whatever a strict reading of docs/overview.md would say.
        let lt = low.ty_of(lhs);
        let rt = low.ty_of(rhs);
        if lt != rt && lt.is_enum() && rt.is_enum() {
            let e = OpTyError::EnumMismatch { lhs: lt, rhs: rt };
            let mut d = Diag::error(low.here(), e.message());
            if let Some(note) = e.note() {
                d = d.with_note(note);
            }
            sink.push(d);
            return None;
        }
        let (l, r) = low.extend_for_compare(lhs, rhs);
        return Some(low.emit(Ty::BOOL, Op::Cmp { op: cmp, lhs: l, rhs: r }));
    }

    // Two unsized literals (including unrolled `for` indices like `i + 1` or
    // `1 << i`) live in the mathematical domain rather than a fixed hardware
    // width. Lowering them through the hardware path below operated at their
    // minimal provisional widths (`u1` for `i = 1`, `u2` for `i = 3`, ...),
    // silently wrapping `i + 1` to `0` and `1 << i` to `0`, and turning
    // constant indices like `arr[i + 1]` into dynamic muxes.
    if let (Some(a), Some(b)) = (
        UnsizedInt::from_value(&low.values[lhs.0 as usize]),
        UnsizedInt::from_value(&low.values[rhs.0 as usize]),
    ) && let Some(res) = fold_unsized_binop(op, a, b)
    {
        return match res {
            Ok(val) => val.emit(low, sink),
            Err(msg) => {
                sink.err_span(low.here(), msg);
                None
            }
        };
    }

    // A shift's operands are independent, so only the value side matters.
    let operands_are_independent = matches!(op, Shl | Shr);
    if !operands_are_independent {
        // Give an unsized literal the width of its partner before checking.
        let lt = low.ty_of(lhs);
        let rt = low.ty_of(rhs);
        let types_differ = lt != rt;
        if types_differ {
            if let Some(v) = low.coerce_const(rhs, &lt) {
                rhs = v;
            } else if let Some(v) = low.coerce_const(lhs, &rt) {
                lhs = v;
            }
        }
    }

    let lt = low.ty_of(lhs);
    let rt = low.ty_of(rhs);
    let out_ty = match binop_result(op, &lt, &rt) {
        Ok(t) => t,
        Err(e) => {
            let mut d = Diag::error(low.here(), e.message());
            if let Some(note) = e.note() {
                d = d.with_note(note);
            }
            sink.push(d);
            return None;
        }
    };

    // `*` produces a full-width product, so both operands must first be
    // extended to that width -- Verilog would otherwise truncate to the
    // operand width and silently lose the top half.
    let widens_to_full_product = op == Mul;
    if widens_to_full_product {
        lhs = low.extend_to(lhs, &lt.with_width(out_ty.bit_width()));
        rhs = low.extend_to(rhs, &rt.with_width(out_ty.bit_width()));
    }

    let bin = match op {
        Add => BinOp::Add,
        Sub => BinOp::Sub,
        Mul => BinOp::Mul,
        Div => BinOp::Div,
        Mod => BinOp::Mod,
        Shl => BinOp::Shl,
        Shr => BinOp::Shr,
        And => BinOp::And,
        Or => BinOp::Or,
        Xor => BinOp::Xor,
        LogAnd => BinOp::And,
        LogOr => BinOp::Or,
        other => {
            sink.err_span(
                low.here(),
                format!("`{:?}` is not available in combinational logic", other),
            );
            return None;
        }
    };
    Some(low.emit(out_ty, Op::Bin { op: bin, lhs, rhs }))
}

/// Exact signed integer used to fold operations on unsized compile-time
/// literals (`neg == false` is `+mag`, `neg == true` with `mag > 0` is `-mag`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UnsizedInt {
    neg: bool,
    mag: u128,
}

impl UnsizedInt {
    fn from_value(def: &ValueDef) -> Option<Self> {
        if !def.unsized_literal {
            return None;
        }
        let Op::Const(bits) = def.op else {
            return None;
        };
        if bits == 0 {
            return Some(Self { neg: false, mag: 0 });
        }
        let w = def.ty.bit_width();
        let is_neg = def.ty.is_signed() && w > 0 && w <= 128 && ((bits >> (w - 1)) & 1) == 1;
        if is_neg {
            let low_bits = if w >= 128 { u128::MAX } else { (1u128 << w) - 1 };
            let mag = 0u128.wrapping_sub(bits) & low_bits;
            Some(Self { neg: true, mag })
        } else {
            Some(Self { neg: false, mag: bits })
        }
    }

    fn emit(self, low: &mut Lowerer, sink: &mut DiagSink) -> Option<ValueId> {
        if !self.neg || self.mag == 0 {
            let id = low.emit(Ty::UInt(ty::bits_for(self.mag)), Op::Const(self.mag));
            low.mark_unsized_literal(id);
            return Some(id);
        }
        // The narrowest signed width that holds `-self.mag`: one more bit
        // than `self.mag - 1` needs, because the negative range reaches one
        // further than the positive one.
        let w = (128 - (self.mag - 1).leading_zeros()) + 1;
        if w > 128 {
            sink.err_span(
                low.here(),
                format!("literal -{} does not fit in 128 bits", self.mag),
            );
            return None;
        }
        let low_bits = if w >= 128 { u128::MAX } else { (1u128 << w) - 1 };
        let pattern = 0u128.wrapping_sub(self.mag) & low_bits;
        let id = low.emit(Ty::SInt(w), Op::Const(pattern));
        low.mark_unsized_literal(id);
        Some(id)
    }

    fn negate(self) -> Self {
        if self.mag == 0 {
            Self { neg: false, mag: 0 }
        } else {
            Self { neg: !self.neg, mag: self.mag }
        }
    }

    fn add(self, other: Self) -> Result<Self, &'static str> {
        if self.neg == other.neg {
            let mag = self
                .mag
                .checked_add(other.mag)
                .ok_or("constant expression overflows 128 bits")?;
            Ok(Self { neg: self.neg && mag != 0, mag })
        } else if self.mag >= other.mag {
            let mag = self.mag - other.mag;
            Ok(Self { neg: self.neg && mag != 0, mag })
        } else {
            let mag = other.mag - self.mag;
            Ok(Self { neg: other.neg && mag != 0, mag })
        }
    }
}

/// Evaluates an integer binary operator on two unsized compile-time literals
/// in the mathematical domain (matching `ty::fold`). Returns `None` for
/// operators like `&&`/`||` that keep their boolean type check.
fn fold_unsized_binop(
    op: BuiltinOp,
    a: UnsizedInt,
    b: UnsizedInt,
) -> Option<Result<UnsizedInt, &'static str>> {
    use BuiltinOp::*;
    Some(match op {
        Add => a.add(b),
        Sub => a.add(b.negate()),
        Mul => match a.mag.checked_mul(b.mag) {
            Some(mag) => Ok(UnsizedInt { neg: (a.neg != b.neg) && mag != 0, mag }),
            None => Err("constant expression overflows 128 bits"),
        },
        Div => match a.mag.checked_div(b.mag) {
            Some(mag) => Ok(UnsizedInt { neg: (a.neg != b.neg) && mag != 0, mag }),
            None => Err("constant expression divides by zero"),
        },
        Mod => match a.mag.checked_rem(b.mag) {
            Some(mag) => Ok(UnsizedInt { neg: a.neg && mag != 0, mag }),
            None => Err("constant expression divides by zero"),
        },
        Pow => {
            if b.neg {
                Err("constant exponent cannot be negative")
            } else if let Ok(exp) = u32::try_from(b.mag) {
                match a.mag.checked_pow(exp) {
                    Some(mag) => Ok(UnsizedInt {
                        neg: a.neg && (exp % 2 == 1) && mag != 0,
                        mag,
                    }),
                    None => Err("constant expression overflows 128 bits"),
                }
            } else {
                Err("constant expression overflows 128 bits")
            }
        }
        Shl => {
            if b.neg {
                Err("shift amount cannot be negative")
            } else if a.mag == 0 {
                Ok(UnsizedInt { neg: false, mag: 0 })
            } else if b.mag > a.mag.leading_zeros() as u128 {
                Err("constant shift overflows 128 bits")
            } else {
                Ok(UnsizedInt { neg: a.neg, mag: a.mag << (b.mag as u32) })
            }
        }
        Shr => {
            if b.neg {
                Err("shift amount cannot be negative")
            } else if !a.neg {
                let mag = if b.mag >= 128 { 0 } else { a.mag >> (b.mag as u32) };
                Ok(UnsizedInt { neg: false, mag })
            } else if b.mag >= 128 {
                Ok(UnsizedInt { neg: true, mag: 1 })
            } else {
                let shift = b.mag as u32;
                let q = a.mag >> shift;
                let rem = if shift == 0 { 0 } else { a.mag & ((1u128 << shift) - 1) };
                Ok(UnsizedInt { neg: true, mag: if rem != 0 { q + 1 } else { q } })
            }
        }
        And | Or | Xor => {
            let a_bits = if a.neg { 0u128.wrapping_sub(a.mag) } else { a.mag };
            let b_bits = if b.neg { 0u128.wrapping_sub(b.mag) } else { b.mag };
            let (r_bits, r_neg) = match op {
                And => (a_bits & b_bits, a.neg & b.neg),
                Or => (a_bits | b_bits, a.neg | b.neg),
                Xor => (a_bits ^ b_bits, a.neg ^ b.neg),
                _ => unreachable!(),
            };
            if !r_neg {
                Ok(UnsizedInt { neg: false, mag: r_bits })
            } else {
                match (!r_bits).checked_add(1) {
                    Some(mag) => Ok(UnsizedInt { neg: true, mag }),
                    None => Err("constant expression overflows 128 bits"),
                }
            }
        }
        _ => return None,
    })
}

/// `(value, constant)` argument pair shared by `@zext`/`@sext`/`@trunc`/`@rep`.
fn cast_args(
    low: &mut Lowerer,
    args: &[PrecResExpr],
    env: &Env,
    sink: &mut DiagSink,
) -> Option<(ValueId, u32)> {
    if args.len() != 2 {
        sink.err_span(
            low.here(),
            "expected two arguments: a value and a constant width",
        );
        return None;
    }
    let value = lower_expr(low, &args[0], env, sink)?;
    let k = match const_eval_with(&args[1], low.syms) {
        Ok(k) => k,
        Err(e) => {
            // Also accept a lowered constant (e.g. local `const` or process param).
            if let Some(v) = lower_expr(low, &args[1], env, sink)
                && let Op::Const(c) = low.values[v.0 as usize].op
            {
                c
            } else {
                sink.err_span(low.here(), format!("the second argument {}", e.reason()));
                return None;
            }
        }
    };
    let width_is_sane = k > 0 && k <= 65536;
    if !width_is_sane {
        sink.err_span(low.here(), "width out of range");
        return None;
    }
    Some((value, k as u32))
}

fn cmp_of(op: BuiltinOp) -> Option<CmpOp> {
    Some(match op {
        BuiltinOp::Eq => CmpOp::Eq,
        BuiltinOp::Ne => CmpOp::Ne,
        BuiltinOp::Lt => CmpOp::Lt,
        BuiltinOp::Gt => CmpOp::Gt,
        BuiltinOp::Le => CmpOp::Le,
        BuiltinOp::Ge => CmpOp::Ge,
        _ => return None,
    })
}

/// Silences the unused-import warning for `OpTyError`, which is referenced
/// only through `binop_result`'s error type.
#[allow(dead_code)]
fn _assert_op_ty_error_is_used(e: &OpTyError) -> String {
    e.message()
}

/// `@static_assert(cond)` or `@static_assert(cond, "message")` in statement position.
fn lower_static_assert(
    low: &mut Lowerer,
    args: &[PrecResExpr],
    env: &Env,
    sink: &mut DiagSink,
) -> Option<()> {
    if args.is_empty() || args.len() > 2 {
        sink.err_span(
            low.here(),
            "`@static_assert` takes a condition and an optional message",
        );
        return None;
    }
    let msg = if args.len() == 2 {
        match &args[1] {
            PrecResExpr::Literal(Literal::StrLiteral(s)) => s
                .pieces
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => {
                sink.err_span(
                    low.here(),
                    "the second argument to `@static_assert` must be a string literal",
                );
                return None;
            }
        }
    } else {
        "static assertion failed".to_string()
    };
    let cond = match const_eval_with(&args[0], low.syms) {
        Ok(k) => k,
        Err(_) => {
            let v = lower_expr(low, &args[0], env, sink)?;
            match low.values[v.0 as usize].op {
                Op::Const(k) => k,
                _ => {
                    sink.err_span(
                        low.here(),
                        "`@static_assert` condition must be a constant known at compile time",
                    );
                    return None;
                }
            }
        }
    };
    if cond == 0 {
        sink.err_span(low.here(), msg);
        return None;
    }
    Some(())
}

/// Lowers `if c then a else b` with optional expected type `want` (and
/// cross-arm type inference for `.Variant` / `@zeroed()` when `want` is None).
fn lower_select(
    low: &mut Lowerer,
    cond_expr: &PrecResExpr,
    then_expr: &PrecResExpr,
    else_expr: &PrecResExpr,
    want: Option<&Ty>,
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let cond = lower_expr(low, cond_expr, env, sink)?;
    if low.ty_of(cond) != Ty::BOOL {
        sink.push(
            Diag::error(
                low.here(),
                format!(
                    "an `if` condition is `u1`, found `{}`",
                    low.ty_of(cond).display()
                ),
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
    let (mut then_val, mut else_val) = if want.is_none() && needs_hint(then_expr) && !needs_hint(else_expr) {
        let depth = low.push_cond(cond, false);
        let else_result = lower_expr(low, else_expr, env, sink);
        low.pop_path(depth);
        let e = else_result?;
        let et = low.ty_of(e);
        let depth = low.push_cond(cond, true);
        let then_result = lower_expr_expecting(low, then_expr, Some(&et), env, sink);
        low.pop_path(depth);
        (then_result?, e)
    } else {
        let depth = low.push_cond(cond, true);
        let then_result = lower_expr_expecting(low, then_expr, want, env, sink);
        low.pop_path(depth);
        let t = then_result?;
        let arm_want = want.cloned().or_else(|| Some(low.ty_of(t)));
        let depth = low.push_cond(cond, false);
        let else_result = lower_expr_expecting(
            low,
            else_expr,
            if needs_hint(else_expr) { arm_want.as_ref() } else { want },
            env,
            sink,
        );
        low.pop_path(depth);
        (t, else_result?)
    };

    let tt = low.ty_of(then_val);
    let et = low.ty_of(else_val);
    if tt != et {
        if let Some(v) = low.coerce_const(else_val, &tt) {
            else_val = v;
        } else if let Some(v) = low.coerce_const(then_val, &et) {
            then_val = v;
        } else {
            sink.push(
                Diag::error(
                    low.here(),
                    format!(
                        "the two arms of this `if` are `{}` and `{}`",
                        tt.display(),
                        et.display()
                    ),
                )
                .with_note(cast_hint(&et, &tt)),
            );
            return None;
        }
    }
    let ty = low.ty_of(then_val);
    Some(low.emit(ty, Op::Mux { cond, then_val, else_val }))
}

fn build_bare_enum_value_for(
    low: &mut Lowerer,
    def: &crate::symbols::EnumDef,
    span: &AlphanumSpan,
    discriminant: u128,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let name = anumspan_to_str(span);
    if let Some(payload) = def.payload_of(name) {
        let (enum_name, payload) = (def.name.clone(), payload.display());
        sink.push(
            Diag::error(
                low.span_of(span),
                format!("`{}` carries a `{}`, so it needs one", name, payload),
            )
            .with_note(format!(
                "write `{}(<{}>)`; a bare `{}` would leave the payload undefined and `{}` gives no way to say it is",
                name, payload, name, enum_name
            )),
        );
        return None;
    }
    let ty = def.ty();
    let whole = match def.bare_value(discriminant) {
        Some(w) => w,
        None => {
            sink.push(
                Diag::error(
                    low.span_of(span),
                    format!(
                        "`{}` is {} bits wide, which is wider than a constant can be",
                        def.name, def.width
                    ),
                )
                .with_note(
                    "a compile-time constant is held in 128 bits; narrow the widest payload so the tag still fits above it",
                ),
            );
            return None;
        }
    };
    Some(low.emit(ty, Op::Const(whole)))
}

/// `Read(addr)` / `req_e::Read(addr)` / `.Read(addr)` -- an enum value with its payload.
fn build_enum_value_for(
    low: &mut Lowerer,
    def: &crate::symbols::EnumDef,
    name: &AlphanumSpan,
    discriminant: u128,
    args: &[PrecResExpr],
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let variant = anumspan_to_str(name).to_string();
    let enum_ty = def.ty();
    let (tag_width, payload_width) = (def.tag_width, def.payload_width);
    let payload_ty = def.payload_of(&variant).cloned();

    let want = match payload_ty {
        Some(t) => t,
        None => {
            sink.push(
                Diag::error(
                    low.span_of(name),
                    format!("`{}` carries no payload, so it takes no arguments", variant),
                )
                .with_note(format!("write `{}` on its own", variant)),
            );
            return None;
        }
    };
    if args.len() != 1 {
        sink.push(
            Diag::error(
                low.span_of(name),
                format!(
                    "`{}` carries one `{}`, but {} arguments were given",
                    variant,
                    want.display(),
                    args.len()
                ),
            )
            .with_note("a variant carries at most one value; group several in a struct"),
        );
        return None;
    }

    let mut value = lower_expr_expecting(low, &args[0], Some(&want), env, sink)?;
    let have = low.ty_of(value);
    if have != want {
        match low.coerce_const(value, &want) {
            Some(v) => value = v,
            None => {
                sink.push(
                    Diag::error(
                        low.span_of(name),
                        format!(
                            "`{}` carries a `{}` but a `{}` was given",
                            variant,
                            want.display(),
                            have.display()
                        ),
                    )
                    .with_note(cast_hint(&have, &want)),
                );
                return None;
            }
        }
    }

    let tag = low.emit(Ty::UInt(tag_width), Op::Const(discriminant));
    let mut parts = vec![tag];
    let bits = want.bit_width();
    if bits != payload_width {
        let payload_bits = low.emit(Ty::UInt(bits), Op::Cast { arg: value });
        parts.push(payload_bits);
        parts.push(low.emit(Ty::UInt(payload_width - bits), Op::Const(0)));
    } else {
        parts.push(low.emit(Ty::UInt(bits), Op::Cast { arg: value }));
    }
    let packed = low.emit(Ty::UInt(tag_width + payload_width), Op::Concat(parts));
    Some(low.emit(enum_ty, Op::Cast { arg: packed }))
}

/// `MyStruct(field0, field1, ...)` -- fields in declaration order.
fn build_struct_value_named(
    low: &mut Lowerer,
    struct_name: &str,
    name: &AlphanumSpan,
    args: &[PrecResExpr],
    env: &Env,
    sink: &mut DiagSink,
) -> Option<ValueId> {
    let def = low.syms.structs.get(struct_name)?.clone();

    let arity_matches = args.len() == def.fields.len();
    if !arity_matches {
        sink.err_at(
            name,
            format!(
                "`{}` has {} field(s), found {}",
                struct_name,
                def.fields.len(),
                args.len()
            ),
        );
        return None;
    }

    let mut parts = Vec::new();
    for (arg, (field_name, field_ty)) in args.iter().zip(def.fields.iter()) {
        let mut value = lower_expr_expecting(low, arg, Some(field_ty), env, sink)?;
        let have = low.ty_of(value);
        if have != *field_ty {
            match low.coerce_const(value, field_ty) {
                Some(v) => value = v,
                None => {
                    sink.push(
                        Diag::error(
                            low.span_of(name),
                            format!(
                                "field `{}` of `{}` is `{}` but `{}` was given",
                                field_name,
                                struct_name,
                                field_ty.display(),
                                have.display()
                            ),
                        )
                        .with_note(cast_hint(&have, field_ty)),
                    );
                    return None;
                }
            }
        }
        parts.push(value);
    }
    Some(low.emit(def.ty(), Op::Concat(parts)))
}
