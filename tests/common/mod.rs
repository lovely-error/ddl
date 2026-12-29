//! The lowered-circuit simulator the behavioural tests share.
//!
//! Evaluates one `Module` -- values, registers and memories -- so a test can
//! drive a design cycle by cycle and read what comes out, without a Verilog
//! simulator. `from_module` exists for the modules the compiler writes rather
//! than the program: an adapter has no declaration to compile from.
#![allow(dead_code)]

use ddl::diag::{DiagSink, SourceMap};
use ddl::ir::{self, BinOp, CmpOp, Module, Op, UnOp};
use ddl::lex::TopLevelDecl;
use ddl::parse::*;
use std::collections::HashMap;

pub mod salt;

pub fn modules(src: &str) -> Vec<Module> {
    let map = SourceMap::new("regression.ddl", src);
    let parsed = ddl::driver::parse_source(&map).unwrap();
    let mut sink = DiagSink::new(&map);
    let (mut cs, mut ts, mut sas) = (vec![], vec![], vec![]);
    let (mut es, mut ss, mut sts, mut fs, mut ps) = (vec![], vec![], vec![], vec![], vec![]);
    let mut sequences = vec![];
    let mut graphs = vec![];
    let mut externs = vec![];
    let mut impls = vec![];
    for d in &parsed.decls {
        // All ASTs borrow map until lowering finishes.
        unsafe {
            match d {
                TopLevelDecl::ConstDecl(c) => {
                    cs.push(resolve_precedence_for_const(map.base_ptr(), c).unwrap())
                }
                TopLevelDecl::TypeAliasDecl(t) => {
                    ts.push(resolve_precedence_for_type_alias(map.base_ptr(), t).unwrap())
                }
                TopLevelDecl::StaticAssert(sa) => {
                    sas.push(resolve_precedence_for_static_assert(map.base_ptr(), sa).unwrap())
                }
                TopLevelDecl::EnumDecl(e) => {
                    es.push(resolve_precedence_for_enum(map.base_ptr(), e).unwrap())
                }
                TopLevelDecl::StructDecl(s) => {
                    ss.push(resolve_precedence_for_struct(map.base_ptr(), s).unwrap())
                }
                TopLevelDecl::StateDecl(st) => {
                    sts.push(resolve_precedence_for_state(map.base_ptr(), st).unwrap())
                }
                TopLevelDecl::FunctionStmt(f) => {
                    fs.push(resolve_precedence_for_function(map.base_ptr(), f).unwrap())
                }
                TopLevelDecl::ProcessStmt(p) => {
                    ps.push(resolve_precedence_for_process(map.base_ptr(), p).unwrap())
                }
                TopLevelDecl::SequenceDecl(s) => {
                    sequences.push(resolve_precedence_for_sequence(map.base_ptr(), s).unwrap())
                }
                TopLevelDecl::GraphDecl(g) => {
                    graphs.push(resolve_precedence_for_graph(map.base_ptr(), g).unwrap())
                }
                TopLevelDecl::ExternDecl(e) => {
                    externs.push(resolve_precedence_for_extern(map.base_ptr(), e).unwrap())
                }
                TopLevelDecl::ImplDecl(im) => {
                    impls.push(resolve_precedence_for_impl(map.base_ptr(), im).unwrap())
                }
            }
        }
    }
    let mono_prog = ddl::mono::monomorphize(
        &map,
        ddl::mono::ProgramAst {
            consts: cs,
            type_aliases: ts,
            static_asserts: sas,
            enums: es,
            structs: ss,
            states: sts,
            funcs: fs,
            procs: ps,
            seqs: sequences,
            graphs,
            externs,
            impls,
            state_methods: vec![],
        },
        &mut sink,
    );
    let flat_prog = ddl::ir_state::flatten_states(mono_prog, &mut sink);
    let ddl::mono::ProgramAst {
        consts: cs,
        type_aliases: ts,
        static_asserts: sas,
        enums: es,
        structs: ss,
        funcs: fs,
        procs: ps,
        seqs: sequences,
        ..
    } = flat_prog;
    let syms = ddl::symbols::build_all(&cs, &ts, &sas, &es, &ss, &fs, &mut sink);
    let bodies = fs
        .iter()
        .map(|f| (anumspan_to_str(&f.name).to_string(), f))
        .collect();
    let mut result = vec![];
    for f in &fs {
        if let Some(m) = ir::lower_function(&map, &syms, &bodies, f, &mut sink) {
            result.push(m);
        }
    }
    for p in &ps {
        if let Some(m) = ir::lower_process(&map, &syms, &bodies, p, &mut sink) {
            result.push(m);
        }
    }
    for s in &sequences {
        if let Some(m) = ddl::ir_pipe::lower_sequence(&map, &syms, &bodies, s, &mut sink) {
            result.push(m);
        }
    }
    let diags = sink.into_diags();
    assert!(
        !diags
            .iter()
            .any(|d| d.severity == ddl::diag::Severity::Error),
        "{}",
        map.render_all(&diags)
    );
    result
}

/// Low `w` bits set.
///
/// The ends are handled rather than assumed: `128 - w` is a shift by 128 at
/// `w == 0` and a negative one above 128, and this is reached with whatever
/// widths the compiler accepted, not only the ones this file writes.
pub fn mask(w: u32) -> u128 {
    match w {
        0 => 0,
        w if w >= 128 => u128::MAX,
        w => u128::MAX >> (128 - w),
    }
}

/// Reinterprets the low `w` bits as a two's-complement signed value.
pub fn signed(v: u128, w: u32) -> i128 {
    match w {
        0 => 0,
        w if w >= 128 => v as i128,
        w => ((v << (128 - w)) as i128) >> (128 - w),
    }
}

/// A behavioural interpreter for a lowered module, used as a test oracle.
///
/// What it models, stated so a test can tell whether its answer means
/// anything:
///
/// - Two-state. There is no `x` and no `z`, so a value is always SOME number.
///   Division by zero answers zero, and an uninitialised memory or read
///   register reads as zero, where hardware and Verilog would say `x`. A test
///   about undefined state cannot be written against this.
/// - Widths from 1 to 128. `mask` and `signed` handle the ends, but a value
///   wider than 128 bits does not fit the `u128` a value is held in at all.
/// - Signedness is honoured by the operators that need it: comparison, shift
///   right, division and remainder.
///
/// Anything outside that belongs in an RTL test against a real simulator.
pub struct Circuit {
    pub m: Module,
    pub regs: Vec<u128>,
    pub inputs: HashMap<String, u128>,
    pub memories: Vec<Vec<u128>>,
    pub read_outputs: Vec<Vec<u128>>,
    pub read_events: Vec<(usize, u128)>,
}
impl Circuit {
    pub fn new(src: &str, name: &str) -> Self {
        let m = modules(src).into_iter().find(|m| m.name == name).unwrap();
        let regs = m.regs.iter().map(|r| r.reset).collect();
        let memories = m.mems.iter().map(|mem| vec![mem.reset.unwrap_or(0); mem.len as usize]).collect();
        let read_outputs = m.mems.iter().map(|mem| vec![0; mem.read.len()]).collect();
        Self {
            m,
            regs,
            inputs: HashMap::new(),
            memories,
            read_outputs,
            read_events: vec![],
        }
    }
    pub fn set(&mut self, n: &str, v: u128) {
        self.inputs.insert(n.into(), v);
    }
    pub fn eval(&self) -> Vec<u128> {
        let mut vs = vec![0u128; self.m.values.len()];
        for d in &self.m.values {
            let v = |id: ir::ValueId| vs[id.0 as usize];
            let width = |id| self.m.value(id).ty.bit_width();
            let result = match &d.op {
                Op::Port(p) => *self.inputs.get(&self.m.port(*p).name).unwrap_or(&0),
                Op::RegRead(i) => self.regs[*i as usize],
                Op::Const(c) => *c,
                Op::Bin { op, lhs, rhs } => {
                    let (a, b) = (v(*lhs), v(*rhs));
                    match op {
                        BinOp::Add => a.wrapping_add(b),
                        BinOp::Sub => a.wrapping_sub(b),
                        BinOp::Mul => a.wrapping_mul(b),
                        // Signedness decides what these MEAN, and ignoring it
                        // made the oracle wrong rather than approximate: `i8`
                        // `-4 / 2` folded as `252 / 2` and answered 126 where
                        // the hardware answers 254 (`-2`). The backend emits a
                        // typed Verilog operator, so the simulator and the
                        // thing it is checking disagreed.
                        //
                        // `wrapping_*` covers `MIN / -1`, which overflows and
                        // panics in every profile.
                        BinOp::Div if self.m.value(*lhs).ty.is_signed() => {
                            let (x, y) = (signed(a, width(*lhs)), signed(b, width(*rhs)));
                            if y == 0 { 0 } else { x.wrapping_div(y) as u128 }
                        }
                        BinOp::Mod if self.m.value(*lhs).ty.is_signed() => {
                            let (x, y) = (signed(a, width(*lhs)), signed(b, width(*rhs)));
                            if y == 0 { 0 } else { x.wrapping_rem(y) as u128 }
                        }
                        // Division by zero answers zero. Verilog says `x`, and
                        // this is a two-state simulator; see the note on
                        // `Circuit`.
                        BinOp::Div => a.checked_div(b).unwrap_or(0),
                        BinOp::Mod => a.checked_rem(b).unwrap_or(0),
                        BinOp::And => a & b,
                        BinOp::Or => a | b,
                        BinOp::Xor => a ^ b,
                        BinOp::Shl => {
                            if b < 128 {
                                a << b
                            } else {
                                0
                            }
                        }
                        BinOp::Shr if self.m.value(*lhs).ty.is_signed() => {
                            (signed(a, width(*lhs)) >> b.min(127)) as u128
                        }
                        BinOp::Shr => {
                            if b < 128 {
                                a >> b
                            } else {
                                0
                            }
                        }
                    }
                }
                Op::Cmp { op, lhs, rhs } => {
                    let ord = if self.m.value(*lhs).ty.is_signed() {
                        signed(v(*lhs), width(*lhs)).cmp(&signed(v(*rhs), width(*rhs)))
                    } else {
                        v(*lhs).cmp(&v(*rhs))
                    };
                    (match op {
                        CmpOp::Eq => ord.is_eq(),
                        CmpOp::Ne => !ord.is_eq(),
                        CmpOp::Lt => ord.is_lt(),
                        CmpOp::Gt => ord.is_gt(),
                        CmpOp::Le => !ord.is_gt(),
                        CmpOp::Ge => !ord.is_lt(),
                    }) as u128
                }
                Op::Un { op, arg } => match op {
                    UnOp::BitNot => !v(*arg),
                    UnOp::Neg => 0u128.wrapping_sub(v(*arg)),
                    UnOp::LogNot => (v(*arg) == 0) as u128,
                },
                Op::Slice { arg, lo, .. } => v(*arg) >> lo,
                Op::DynSlice { arg, base, .. } => v(*arg).checked_shr(v(*base) as u32).unwrap_or(0),
                Op::Concat(parts) => parts
                    .iter()
                    .fold(0u128, |a, p| a.checked_shl(width(*p)).unwrap_or(0) | v(*p)),
                Op::Repeat { arg, times } => (0..*times).fold(0u128, |a, _| {
                    a.checked_shl(width(*arg)).unwrap_or(0) | v(*arg)
                }),
                Op::SExt { arg, .. } => signed(v(*arg), width(*arg)) as u128,
                Op::ZExt { arg, .. } | Op::Trunc { arg, .. } | Op::Cast { arg } => v(*arg),
                Op::Mux {
                    cond,
                    then_val,
                    else_val,
                } => v(if v(*cond) != 0 { *then_val } else { *else_val }),
                Op::Case {
                    scrutinee,
                    arms,
                    default,
                } => v(arms
                    .iter()
                    .find(|(labels, _)| labels.contains(&v(*scrutinee)))
                    .map(|(_, x)| *x)
                    .unwrap_or(*default)),
                Op::MemRead { mem, addr } => self.memories[*mem as usize][v(*addr) as usize],
                Op::MemReadReg { mem, port } => self.read_outputs[*mem as usize][*port as usize],
            };
            vs[d.id.0 as usize] = result & mask(d.ty.bit_width());
        }
        vs
    }
    pub fn out(&self, n: &str) -> u128 {
        let vs = self.eval();
        let (_, v) = self
            .m
            .drivers
            .iter()
            .find(|(p, _)| self.m.port(*p).name == n)
            .unwrap();
        vs[v.0 as usize]
    }
    pub fn assertions_ok(&self) -> bool {
        let vs = self.eval();
        self.m.asserts.iter().all(|a| vs[a.cond.0 as usize] != 0)
    }
    pub fn tick(&mut self) {
        let vs = self.eval();
        // Synchronous reads observe memory before this edge's writes.
        for (ix, mem) in self.m.mems.iter().enumerate() {
            for (port, read) in mem.read.iter().enumerate() {
                if vs[read.en.0 as usize] != 0 {
                    let addr = vs[read.addr.0 as usize];
                    self.read_outputs[ix][port] = self.memories[ix][addr as usize];
                    self.read_events.push((ix, addr));
                }
            }
            for write in &mem.write {
                if vs[write.we.0 as usize] != 0 {
                    self.memories[ix][vs[write.addr.0 as usize] as usize] = vs[write.data.0 as usize];
                }
            }
        }
        self.regs = self.m.regs.iter().map(|r| vs[r.next.0 as usize]).collect();
    }
    pub fn collect(&mut self, cycles: usize, width: u32) -> Vec<u128> {
        let mut result = vec![];
        let mut r = 0;
        for cycle in 0..cycles {
            // Irregular backpressure, including more than a FIFO's capacity.
            if cycle % 11 >= 5 && self.out("o_wsalt") != r {
                let ix = (r ^ (r >> 1)) & 1;
                result.push((self.out("o_data") >> (ix as u32 * width)) & mask(width));
                r ^= if ix == 0 { 1 } else { 2 };
                self.set("o_rsalt", r);
            }
            assert!(self.assertions_ok());
            self.tick();
        }
        result
    }
}


impl Circuit {
    /// A circuit over a module the compiler wrote, which has no source to
    /// compile from.
    pub fn from_module(m: Module) -> Self {
        let regs = m.regs.iter().map(|r| r.reset).collect();
        let memories = m
            .mems
            .iter()
            .map(|mem| vec![mem.reset.unwrap_or(0); mem.len as usize])
            .collect();
        let read_outputs = m.mems.iter().map(|mem| vec![0; mem.read.len()]).collect();
        Self { m, regs, inputs: HashMap::new(), memories, read_outputs, read_events: vec![] }
    }
}
