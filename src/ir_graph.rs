// `graph` lowered to structural Verilog.
//
// Everywhere else in this compiler, hierarchy is removed: a `fun` call is
// inlined, and one declaration becomes one flat module. A graph is the
// opposite and the only place instances come from. It computes nothing --
// there is no expression in a graph body -- so its module has no values, no
// registers and no memories. It has wires and instances.
//
// WHAT IT CHECKS, and why each one is worth checking here rather than leaving
// to the synthesizer:
//
//   * every pipe has exactly one producer and exactly one consumer. Verilog
//     would take two drivers on one net and resolve them to `x`; a pipe with
//     no producer would sit at `z` and read as an intermittent hang.
//   * both ends agree on the payload type. A width mismatch is a silent
//     truncation at an instance port, and it is silent in every tool.
//
// Cycles are fine and need no handling: a net is a net whichever order the
// instances appear in. desc.md:111 asks for that explicitly, and it is what
// makes a feedback path -- a retry queue, a credit return -- expressible.
//
// External IO crosses via `extern` and `wire` ports: desc.md:29 draws the line
// -- "compute only logic in ddl, io in verilog". Built-in `@merge` and `@split`
// combinators follow desc.md:135 for fan-in and fan-out over pipes.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{Diag, DiagSink, Span};
use crate::hir::{HirExtern, HirGraph, HirGraphPort, HirGraphPortKind, HirPipe, HirProcess, HirSequence};
use crate::ir::{Instance, Module, Net, Port, PortDir};
use crate::ty::Ty;

/// One pipe parameter of something a graph can instantiate.
#[derive(Debug, Clone)]
pub struct PipeSig {
    pub name: String,
    pub is_input: bool,
    pub ty: Ty,
}

/// One `wire` parameter -- a bare signal of the declared width, carrying no
/// handshake at all.
#[derive(Debug, Clone)]
pub struct WireSig {
    pub name: String,
    pub is_input: bool,
    pub ty: Ty,
}

/// One parameter, in the position it was declared in.
#[derive(Debug, Clone)]
pub enum ArgSig {
    Pipe(PipeSig),
    Wire(WireSig),
}

impl ArgSig {
    pub fn name(&self) -> &str {
        match self {
            ArgSig::Pipe(p) => &p.name,
            ArgSig::Wire(w) => &w.name,
        }
    }

    /// How the parameter reads back in a diagnostic, in source spelling.
    pub fn display(&self) -> String {
        match self {
            ArgSig::Pipe(p) => format!(
                "{}: buffer {} {}",
                p.name,
                if p.is_input { "in" } else { "out" },
                p.ty.display()
            ),
            ArgSig::Wire(w) => format!(
                "{}: wire {} {}",
                w.name,
                if w.is_input { "in" } else { "out" },
                w.ty.display()
            ),
        }
    }
}

/// The connectable interface of a declaration, which is all a graph can see of
/// it. Constant parameters are folded inside the callee and are not ports, so
/// they do not appear here and are not connected.
#[derive(Debug, Clone)]
pub struct BlockSig {
    pub name: String,
    pub kind: &'static str,
    pub args: Vec<ArgSig>,
}

impl BlockSig {
    /// The pipe parameters alone, for the callers that only ever had those.
    pub fn pipes(&self) -> impl Iterator<Item = &PipeSig> {
        self.args.iter().filter_map(|a| match a {
            ArgSig::Pipe(p) => Some(p),
            ArgSig::Wire(_) => None,
        })
    }
}

fn pipes_to_args(pipes: &[HirPipe]) -> Vec<ArgSig> {
    pipes
        .iter()
        .map(|p| {
            ArgSig::Pipe(PipeSig {
                name: p.name.clone(),
                is_input: p.is_input,
                ty: p.ty.clone(),
            })
        })
        .collect()
}

fn graph_ports_to_args(ports: &[HirGraphPort]) -> Vec<ArgSig> {
    ports
        .iter()
        .map(|p| match &p.kind {
            HirGraphPortKind::Pipe { is_input, ty } => ArgSig::Pipe(PipeSig {
                name: p.name.clone(),
                is_input: *is_input,
                ty: ty.clone(),
            }),
            HirGraphPortKind::Wire { is_input, ty } => ArgSig::Wire(WireSig {
                name: p.name.clone(),
                is_input: *is_input,
                ty: ty.clone(),
            }),
        })
        .collect()
}

pub fn signature_of_proc(p: &HirProcess) -> BlockSig {
    BlockSig { name: p.name.clone(), kind: "process", args: pipes_to_args(&p.pipes) }
}

pub fn signature_of_seq(s: &HirSequence) -> BlockSig {
    BlockSig { name: s.name.clone(), kind: "sequence", args: pipes_to_args(&s.pipes) }
}

pub fn signature_of_extern(e: &HirExtern) -> BlockSig {
    BlockSig { name: e.name.clone(), kind: "extern", args: graph_ports_to_args(&e.ports) }
}

pub fn signature_of_graph(g: &HirGraph) -> BlockSig {
    BlockSig { name: g.name.clone(), kind: "graph", args: graph_ports_to_args(&g.ports) }
}

/// Reports a graph hierarchy that contains itself.
pub fn check_graph_cycles(graphs: &[HirGraph], sink: &mut DiagSink) {
    let mut edges: BTreeMap<&str, Vec<(&str, Span)>> = BTreeMap::new();
    for g in graphs {
        let out = edges.entry(g.name.as_str()).or_default();
        for inst in &g.instances {
            out.push((inst.module.as_str(), inst.span));
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Grey,
        Black,
    }
    let mut marks: BTreeMap<&str, Mark> = BTreeMap::new();
    let mut reported: BTreeSet<&str> = BTreeSet::new();

    struct Frame<'a> {
        name: &'a str,
        next: usize,
    }

    for g in graphs {
        let root = g.name.as_str();
        if marks.contains_key(root) {
            continue;
        }
        let mut stack = vec![Frame { name: root, next: 0 }];
        marks.insert(root, Mark::Grey);
        while let Some(top) = stack.last_mut() {
            let name = top.name;
            let ix = top.next;
            top.next += 1;
            let Some(&(callee_name, callee_span)) = edges.get(name).and_then(|v| v.get(ix)) else {
                marks.insert(name, Mark::Black);
                stack.pop();
                continue;
            };
            if !edges.contains_key(callee_name) {
                continue;
            }
            match marks.get(callee_name) {
                Some(Mark::Black) => {}
                Some(Mark::Grey) => {
                    if reported.insert(callee_name) {
                        let start = stack
                            .iter()
                            .position(|f| f.name == callee_name)
                            .unwrap_or(0);
                        let mut path: Vec<&str> =
                            stack[start..].iter().map(|f| f.name).collect();
                        path.push(callee_name);
                        let msg = if path.len() <= 2 {
                            format!("`{}` cannot instantiate itself", callee_name)
                        } else {
                            format!(
                                "`{}` instantiates itself through {}",
                                callee_name,
                                path.join(" -> ")
                            )
                        };
                        sink.push(
                            Diag::error(callee_span, msg).with_note(
                                "a graph is elaborated structurally, so a hierarchy that contains itself has no finite hardware; feedback between instances belongs on a pipe, not on an instantiation",
                            ),
                        );
                    }
                }
                None => {
                    marks.insert(callee_name, Mark::Grey);
                    stack.push(Frame { name: callee_name, next: 0 });
                }
            }
        }
    }
}

/// Reports a loop of pipes that can never carry its first item.
pub fn check_pipe_deadlock(
    sigs: &BTreeMap<String, BlockSig>,
    heads: &BTreeMap<String, crate::ir_pipe::HeadInputs>,
    graphs: &[HirGraph],
    sink: &mut DiagSink,
) {
    struct Node<'a> {
        module: &'a str,
        at: Span,
        is_sequence: bool,
        waits_on_all: Vec<String>,
        waits_on_any: Vec<String>,
        produces: Vec<String>,
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Grey,
        Black,
    }
    struct Frame {
        node: usize,
        next: usize,
    }

    for g in graphs {
        let mut nodes: Vec<Node> = Vec::new();
        for inst in &g.instances {
            let module = inst.module.as_str();
            let Some(sig) = sigs.get(module) else {
                continue;
            };
            let is_sequence = sig.kind == "sequence";
            let head = heads.get(module).filter(|_| is_sequence);
            let mut waits_on_all = Vec::new();
            let mut waits_on_any = Vec::new();
            let mut produces = Vec::new();
            for (formal, (actual_name, _)) in sig.args.iter().zip(inst.args.iter()) {
                let ArgSig::Pipe(pipe) = formal else {
                    continue;
                };
                if !pipe.is_input {
                    produces.push(actual_name.clone());
                    continue;
                }
                let Some(head) = head else {
                    continue;
                };
                if head.blocking.contains(&pipe.name) {
                    waits_on_all.push(actual_name.clone());
                } else if head.optional.contains(&pipe.name) {
                    waits_on_any.push(actual_name.clone());
                }
            }
            if !waits_on_all.is_empty() {
                waits_on_any.clear();
            }
            nodes.push(Node {
                module,
                at: inst.span,
                is_sequence,
                waits_on_all,
                waits_on_any,
                produces,
            });
        }

        let mut producer_of: BTreeMap<&str, usize> = BTreeMap::new();
        for (ix, node) in nodes.iter().enumerate() {
            for pipe in &node.produces {
                producer_of.insert(pipe.as_str(), ix);
            }
        }
        let mut can_fire: Vec<bool> = nodes.iter().map(|n| !n.is_sequence).collect();
        loop {
            let mut changed = false;
            for ix in 0..nodes.len() {
                if can_fire[ix] {
                    continue;
                }
                let can_arrive = |pipe: &String| match producer_of.get(pipe.as_str()) {
                    None => true,
                    Some(source) => can_fire[*source],
                };
                let node = &nodes[ix];
                let is_an_and = !node.waits_on_all.is_empty();
                let fires = if is_an_and {
                    node.waits_on_all.iter().all(can_arrive)
                } else {
                    node.waits_on_any.iter().any(can_arrive)
                };
                if fires {
                    can_fire[ix] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for ix in 0..nodes.len() {
            if can_fire[ix] {
                continue;
            }
            let node = &nodes[ix];
            let awaited = node.waits_on_all.iter().chain(node.waits_on_any.iter());
            for pipe in awaited {
                let Some(source) = producer_of.get(pipe.as_str()).copied() else {
                    continue;
                };
                if !can_fire[source] {
                    edges[ix].push(source);
                }
            }
        }

        let mut marks: Vec<Option<Mark>> = vec![None; nodes.len()];
        let mut reported: BTreeSet<usize> = BTreeSet::new();

        for root in 0..nodes.len() {
            if marks[root].is_some() {
                continue;
            }
            let mut stack = vec![Frame { node: root, next: 0 }];
            marks[root] = Some(Mark::Grey);
            while let Some(top) = stack.last_mut() {
                let node = top.node;
                let ix = top.next;
                top.next += 1;
                let Some(callee) = edges[node].get(ix).copied() else {
                    marks[node] = Some(Mark::Black);
                    stack.pop();
                    continue;
                };
                match marks[callee] {
                    Some(Mark::Black) => {}
                    Some(Mark::Grey) => {
                        let is_new = reported.insert(callee);
                        if !is_new {
                            continue;
                        }
                        let start = stack.iter().position(|f| f.node == callee).unwrap_or(0);
                        let mut path: Vec<&str> =
                            stack[start..].iter().map(|f| nodes[f.node].module).collect();
                        path.push(nodes[callee].module);
                        let is_one_node = path.len() <= 2;
                        let msg = if is_one_node {
                            format!(
                                "`{}` waits on an item it is the only source of",
                                nodes[callee].module
                            )
                        } else {
                            format!(
                                "`{}` waits on itself through {}",
                                nodes[callee].module,
                                path.join(" -> ")
                            )
                        };
                        sink.push(
                            Diag::error(nodes[callee].at, msg).with_note(
                                "a sequence produces an item only after one enters its head -- on every pipe it blocks on with `@rcv`, or, with none, on any pipe its first stage reads with `@try_rcv`, `@peek` or `@drop` -- and every pipe starts empty, so no item on this loop can ever be the first; break the loop with a `process`, or give the head an input from outside the loop that it does not have to wait for the loop to fill",
                            ),
                        );
                    }
                    None => {
                        marks[callee] = Some(Mark::Grey);
                        stack.push(Frame { node: callee, next: 0 });
                    }
                }
            }
        }
    }
}

struct GraphWireInfo {
    ty: Ty,
    declared_at: Span,
    is_input: bool,
    drivers: Vec<Span>,
}

struct GraphPipeInfo {
    ty: Ty,
    declared_at: Span,
    external: Option<bool>,
    producers: Vec<Span>,
    consumers: Vec<Span>,
}

/// One combinator a graph asked for: which, how wide, and carrying what.
#[derive(Debug, Clone)]
pub struct CombUse {
    pub kind: crate::ir_comb::Comb,
    pub fan: usize,
    pub ty: Ty,
}

impl PartialEq for CombUse {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.fan == other.fan
            && self.ty.bit_width() == other.ty.bit_width()
    }
}

impl Eq for CombUse {}

#[allow(clippy::too_many_arguments)]
pub fn lower_graph(
    sigs: &BTreeMap<String, BlockSig>,
    graph: &HirGraph,
    combs: &mut Vec<CombUse>,
    adapts: &mut Vec<crate::ir_adapt::AdaptUse>,
    flags: &crate::ir_export::ExportFlags,
    cdcs: &mut Vec<crate::ir_cdc_lib::CdcUse>,
    sink: &mut DiagSink,
) -> Option<Module> {
    let graph_name = graph.name.clone();
    let mut ports = Vec::new();
    let mut domains: Vec<String> = Vec::new();
    let mut nets = Vec::new();
    let mut pipes: BTreeMap<String, GraphPipeInfo> = BTreeMap::new();
    let mut wires: BTreeMap<String, GraphWireInfo> = BTreeMap::new();

    for implicit in ["clk", "rst_n"] {
        ports.push(Port { name: implicit.to_string(), dir: PortDir::In, ty: Ty::BOOL });
    }

    // ---- the graph's own ports ------------------------------------------
    for port in &graph.ports {
        let name = port.name.clone();
        if name == "clk" || name == "rst_n" {
            sink.err_span(port.span, format!("`{}` is implicit on a graph", name));
            return None;
        }
        if pipes.contains_key(&name) || wires.contains_key(&name) {
            sink.err_span(port.span, format!("`{}` is declared twice", name));
            return None;
        }
        match &port.kind {
            HirGraphPortKind::Wire { is_input, ty } => {
                ports.push(Port {
                    name: name.clone(),
                    dir: if *is_input { PortDir::In } else { PortDir::Out },
                    ty: ty.clone(),
                });
                wires.insert(
                    name,
                    GraphWireInfo {
                        ty: ty.clone(),
                        declared_at: port.span,
                        is_input: *is_input,
                        drivers: Vec::new(),
                    },
                );
            }
            HirGraphPortKind::Pipe { is_input, ty } => {
                let (vd, rd, dd) = if *is_input {
                    (PortDir::In, PortDir::Out, PortDir::In)
                } else {
                    (PortDir::Out, PortDir::In, PortDir::Out)
                };
                ports.push(Port { name: format!("{}_wsalt", name), dir: vd, ty: crate::ir::SALT });
                ports.push(Port { name: format!("{}_rsalt", name), dir: rd, ty: crate::ir::SALT });
                let pair = Ty::Array(Box::new(ty.clone()), 2);
                ports.push(Port { name: format!("{}_data", name), dir: dd, ty: pair });

                pipes.insert(
                    name,
                    GraphPipeInfo {
                        ty: ty.clone(),
                        declared_at: port.span,
                        external: Some(*is_input),
                        producers: Vec::new(),
                        consumers: Vec::new(),
                    },
                );
            }
        }
    }

    // ---- internal pipes --------------------------------------------------
    for pipe in &graph.pipes {
        let name = pipe.name.clone();
        if pipes.contains_key(&name) {
            sink.err_span(pipe.span, format!("`{}` is declared twice", name));
            return None;
        }
        nets.push(Net { name: format!("{}_wsalt", name), ty: crate::ir::SALT });
        nets.push(Net { name: format!("{}_rsalt", name), ty: crate::ir::SALT });
        let pair = Ty::Array(Box::new(pipe.ty.clone()), 2);
        nets.push(Net { name: format!("{}_data", name), ty: pair });

        pipes.insert(
            name,
            GraphPipeInfo {
                ty: pipe.ty.clone(),
                declared_at: pipe.span,
                external: None,
                producers: Vec::new(),
                consumers: Vec::new(),
            },
        );
    }

    // ---- instances -------------------------------------------------------
    let mut instances: Vec<Instance> = Vec::new();
    let mut used_names: BTreeMap<String, u32> = BTreeMap::new();

    for inst in &graph.instances {
        let module = inst.module.clone();
        let sigs_for_this_instance: Option<&BlockSig>;
        if module == graph_name {
            sink.err_span(inst.span, format!("`{}` cannot instantiate itself", module));
            return None;
        }
        let synthesised;
        if let Some(kind) = crate::ir_comb::Comb::of(&module) {
            let needs_two_sides = inst.args.len() >= 2;
            if !needs_two_sides {
                sink.push(
                    Diag::error(inst.span, format!("`{}` needs at least two pipes", module))
                        .with_note(match kind {
                            crate::ir_comb::Comb::Merge => {
                                "write `@merge(a, b, out)`: the sources, then the sink"
                            }
                            crate::ir_comb::Comb::Split => {
                                "write `@split(src, a, b)`: the source, then the sinks"
                            }
                        }),
                );
                return None;
            }
            let (first, first_sp) = &inst.args[0];
            let ty = match pipes.get(first) {
                Some(info) => info.ty.clone(),
                None => {
                    sink.err_span(*first_sp, format!("`{}` is not a pipe of this graph", first));
                    return None;
                }
            };
            let fan = kind.fan(inst.args.len());
            let use_ = CombUse { kind, fan, ty: ty.clone() };
            if !combs.contains(&use_) {
                combs.push(use_);
            }
            synthesised = BlockSig {
                name: crate::ir_comb::module_name(kind, fan, &ty),
                kind: "combinator",
                args: crate::ir_comb::pipe_names(kind, fan)
                    .into_iter()
                    .map(|(name, is_input)| {
                        ArgSig::Pipe(PipeSig { name, is_input, ty: ty.clone() })
                    })
                    .collect(),
            };
            sigs_for_this_instance = Some(&synthesised);
        } else {
            sigs_for_this_instance = None;
        }

        let sig = match sigs_for_this_instance.or_else(|| sigs.get(&module)) {
            Some(s) => s,
            None => {
                let mut known: Vec<&str> = sigs.keys().map(|k| k.as_str()).collect();
                known.retain(|k| *k != graph_name);
                let note = if known.is_empty() {
                    "a graph instantiates a `process`, a `sequence` or another `graph`".to_string()
                } else {
                    format!("declared here: {}", known.join(", "))
                };
                sink.push(
                    Diag::error(
                        inst.span,
                        format!("`{}` is not a process, sequence or graph", module),
                    )
                    .with_note(note),
                );
                return None;
            }
        };

        if inst.args.len() != sig.args.len() {
            sink.push(
                Diag::error(
                    inst.span,
                    format!(
                        "`{}` has {} parameter{}, but {} {} given",
                        module,
                        sig.args.len(),
                        if sig.args.len() == 1 { "" } else { "s" },
                        inst.args.len(),
                        if inst.args.len() == 1 { "was" } else { "were" }
                    ),
                )
                .with_note(format!(
                    "it takes: {}",
                    sig.args
                        .iter()
                        .map(|a| a.display())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            );
            return None;
        }

        let is_extern = sig.kind == "extern";
        let module = sig.name.clone();

        let seen = used_names.entry(module.clone()).or_insert(0);
        let inst_name = if *seen == 0 {
            format!("u_{}", module)
        } else {
            format!("u_{}_{}", module, seen)
        };
        *seen += 1;

        let mut conns = vec![
            ("clk".to_string(), "clk".to_string()),
            ("rst_n".to_string(), "rst_n".to_string()),
        ];
        let mut produces: Vec<String> = Vec::new();
        let mut adapters: Vec<Instance> = Vec::new();

        for (formal, (actual_name, actual_span)) in sig.args.iter().zip(inst.args.iter()) {
            let formal = match formal {
                ArgSig::Wire(w) => {
                    let info = match wires.get_mut(actual_name) {
                        Some(i) => i,
                        None => {
                            sink.push(
                                Diag::error(
                                    *actual_span,
                                    format!("`{}` is not a wire of this graph", actual_name),
                                )
                                .with_note(
                                    "a wire reaches a graph only as a parameter; declare it with `<name>: wire in <T>` or `wire out <T>`",
                                ),
                            );
                            return None;
                        }
                    };
                    if info.ty != w.ty {
                        sink.push(
                            Diag::error(
                                *actual_span,
                                format!(
                                    "`{}` carries `{}`, but `{}.{}` carries `{}`",
                                    actual_name,
                                    info.ty.display(),
                                    module,
                                    w.name,
                                    w.ty.display()
                                ),
                            )
                            .with_note("a wire and the port it connects to must be the same width"),
                        );
                        return None;
                    }
                    if !w.is_input {
                        if info.is_input {
                            sink.push(
                                Diag::error(
                                    *actual_span,
                                    format!(
                                        "`{}` is an input of this graph, and `{}.{}` drives it",
                                        actual_name, module, w.name
                                    ),
                                )
                                .with_note(
                                    "an input wire is driven from outside; declare it `wire out` to drive it here",
                                ),
                            );
                            return None;
                        }
                        info.drivers.push(*actual_span);
                    }
                    conns.push((w.name.clone(), actual_name.clone()));
                    continue;
                }
                ArgSig::Pipe(p) => p,
            };

            let info = match pipes.get_mut(actual_name) {
                Some(i) => i,
                None => {
                    sink.push(
                        Diag::error(
                            *actual_span,
                            format!("`{}` is not a pipe of this graph", actual_name),
                        )
                        .with_note("declare it with `let <name>: buffer <T>`, or make it a parameter"),
                    );
                    return None;
                }
            };

            if info.ty != formal.ty {
                sink.push(
                    Diag::error(
                        *actual_span,
                        format!(
                            "`{}` carries `{}`, but `{}.{}` carries `{}`",
                            actual_name,
                            info.ty.display(),
                            module,
                            formal.name,
                            formal.ty.display()
                        ),
                    )
                    .with_note("a pipe and the port it connects to must carry the same type"),
                );
                return None;
            }
            if formal.is_input {
                info.consumers.push(*actual_span);
            } else {
                info.producers.push(*actual_span);
                produces.push(actual_name.clone());
            }

            if !is_extern {
                conns.push((format!("{}_wsalt", formal.name), format!("{}_wsalt", actual_name)));
                conns.push((format!("{}_rsalt", formal.name), format!("{}_rsalt", actual_name)));
                conns.push((format!("{}_data", formal.name), format!("{}_data", actual_name)));
                continue;
            }

            let kind = crate::ir_adapt::Adapt::at(formal.is_input, true);
            let use_ = crate::ir_adapt::AdaptUse { kind, ty: formal.ty.clone() };
            if !adapts.contains(&use_) {
                adapts.push(use_);
            }

            let [flag, go, data] = kind.face();
            let leg = |suffix: &str| format!("{}_{}_{}", inst_name, formal.name, suffix);
            nets.push(Net { name: leg(flag), ty: Ty::BOOL });
            nets.push(Net { name: leg(go), ty: Ty::BOOL });
            nets.push(Net { name: leg(data), ty: formal.ty.clone() });

            let salt = kind.salt_pipe();
            let mut adapt_conns = vec![
                ("clk".to_string(), "clk".to_string()),
                ("rst_n".to_string(), "rst_n".to_string()),
                (format!("{}_wsalt", salt), format!("{}_wsalt", actual_name)),
                (format!("{}_rsalt", salt), format!("{}_rsalt", actual_name)),
                (format!("{}_data", salt), format!("{}_data", actual_name)),
            ];

            let crossed = flags.crossings.iter().find(|c| {
                c.owner == graph_name
                    && c.instance.as_deref() == Some(inst_name.as_str())
                    && c.pipe == formal.name
            });

            if let Some(c) = crossed {
                let width = formal.ty.bit_width();
                let ck = crate::ir_cdc_lib::Cdc::at(formal.is_input, true);
                let use_ = crate::ir_cdc_lib::CdcUse { kind: ck, width, depth: c.depth };
                if !cdcs.contains(&use_) {
                    cdcs.push(use_);
                }

                let clk_port = format!("{}_clk", c.domain);
                let rst_port = format!("{}_rst_n", c.domain);
                if !domains.contains(&c.domain) {
                    domains.push(c.domain.clone());
                    ports.push(Port { name: clk_port.clone(), dir: PortDir::In, ty: Ty::BOOL });
                    ports.push(Port { name: rst_port.clone(), dir: PortDir::In, ty: Ty::BOOL });
                }

                let mut shell = vec![
                    ("clk".to_string(), "clk".to_string()),
                    ("rst_n".to_string(), "rst_n".to_string()),
                    ("f_clk".to_string(), clk_port),
                ];
                for (ix, suffix) in [flag, go, data].iter().enumerate() {
                    let core_net = format!("{}_{}_c_{}", inst_name, formal.name, suffix);
                    nets.push(Net {
                        name: core_net.clone(),
                        ty: if ix == 2 { formal.ty.clone() } else { Ty::BOOL },
                    });
                    adapt_conns.push((suffix.to_string(), core_net.clone()));
                    shell.push((format!("c_{}", suffix), core_net));
                    shell.push((format!("f_{}", suffix), leg(suffix)));
                    conns.push((format!("{}_{}", formal.name, suffix), leg(suffix)));
                }
                conns.push((format!("{}_clk", formal.name), format!("{}_clk", c.domain)));
                conns.push((format!("{}_rst_n", formal.name), rst_port));

                adapters.push(Instance {
                    module: crate::ir_cdc_lib::module_name(ck, width, c.depth),
                    name: format!("{}_{}_cdc", inst_name, formal.name),
                    conns: shell,
                    produces: Vec::new(),
                });
            } else {
                for suffix in [flag, go, data] {
                    adapt_conns.push((suffix.to_string(), leg(suffix)));
                    conns.push((format!("{}_{}", formal.name, suffix), leg(suffix)));
                }
            }
            adapters.push(Instance {
                module: crate::ir_adapt::module_name(kind, &formal.ty),
                name: format!("{}_{}_adapt", inst_name, formal.name),
                conns: adapt_conns,
                produces: Vec::new(),
            });
        }

        instances.extend(adapters);
        instances.push(Instance { module, name: inst_name, conns, produces });
    }

    if instances.is_empty() {
        sink.push(
            Diag::error(graph.span, format!("`{}` instantiates nothing", graph_name))
                .with_note("a graph is its instances; an empty one would emit an unconnected module"),
        );
        return None;
    }

    if !check_wires(&wires, sink) {
        return None;
    }

    if !check_endpoints(&graph_name, &pipes, sink) {
        return None;
    }

    Some(Module {
        calls: Vec::new(),
        name: graph_name,
        ports,
        values: Vec::new(),
        drivers: Vec::new(),
        regs: Vec::new(),
        mems: Vec::new(),
        asserts: Vec::new(),
        params: Vec::new(),
        nets,
        instances,
    })
}

fn check_wires(wires: &BTreeMap<String, GraphWireInfo>, sink: &mut DiagSink) -> bool {
    let mut ok = true;
    for (name, info) in wires {
        if info.is_input {
            continue;
        }
        match info.drivers.len() {
            1 => {}
            0 => {
                sink.push(
                    Diag::error(
                        info.declared_at,
                        format!("`{}` is an output wire that nothing drives", name),
                    )
                    .with_note(
                        "connect it to a `wire out` parameter of something this graph instantiates",
                    ),
                );
                ok = false;
            }
            n => {
                sink.push(
                    Diag::error(
                        info.drivers[1],
                        format!("`{}` is driven by {} instances", name, n),
                    )
                    .with_note("a wire has no arbitration; exactly one thing may drive it"),
                );
                ok = false;
            }
        }
    }
    ok
}

fn check_endpoints(
    graph_name: &str,
    pipes: &BTreeMap<String, GraphPipeInfo>,
    sink: &mut DiagSink,
) -> bool {
    let mut ok = true;
    for (name, info) in pipes {
        let (mut producers, mut consumers) = (info.producers.len(), info.consumers.len());
        match info.external {
            Some(true) => producers += 1,
            Some(false) => consumers += 1,
            None => {}
        }

        let where_to_blame = info
            .producers
            .iter()
            .chain(info.consumers.iter())
            .next()
            .copied()
            .unwrap_or(info.declared_at);
        let mut report = |msg: String, note: &str| {
            ok = false;
            sink.push(Diag::error(where_to_blame, msg).with_note(note.to_string()));
        };

        if producers == 0 {
            report(
                format!("nothing sends to `{}`", name),
                "every pipe needs a producer; an unconnected one reads as an intermittent hang",
            );
        } else if producers > 1 {
            report(
                format!("`{}` has {} producers", name, producers),
                "write `@merge(a, b, p)`, which grants one of them per cycle in rotation; \
                 two drivers on one net resolve to `x`",
            );
        }

        if consumers == 0 {
            report(
                format!("nothing receives from `{}` in `{}`", name, graph_name),
                "every pipe needs a consumer, or its producer stalls forever once the slot fills",
            );
        } else if consumers > 1 {
            report(
                format!("`{}` has {} consumers", name, consumers),
                "write `@split(p, a, b)`, which gives each consumer its own copy and its \
                 own pair of entries; naming one pipe twice puts two drivers on one salt",
            );
        }
    }
    ok
}
