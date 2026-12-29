// Backtick generic parameter kind inference and monomorphization.
//
// Runs after precedence resolution and before symbol-table construction.
// Every generic `struct`, `enum`, `type`, `fun`, `process`, `sequence`, and
// `graph` parameterized by backtick identifiers (`` `T ``, `` `K ``, `` `N ``)
// is kind-checked (Type vs. Const integer, inferred from declaration uses) and
// specialized into concrete mangled declarations. Downstream passes
// (`symbols`, `ir`, `ir_fsm`, `ir_pipe`, `ir_graph`, `ir_export`, `verilog`)
// therefore see only concrete types and concrete modules.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::diag::{Diag, DiagSink, SourceMap};
use crate::lex::{AlphanumSpan, ArgTypeQualifier, SelfReceiver};
use crate::parse::{
    AssignStmt, CallStmt, ConstDecl, EnumDecl, EnumVariant, EnumVariantValueKind, ExternDecl,
    ForLoopStmt, FunctionDecl, GraphDecl, GraphInstance, GraphPipe, GraphStmt, ITEStmt, ImplDecl,
    ImplItem, Literal, LoopStmt, MatchArm, MatchStmt, PrecArgDefTuple, PrecArgTupleEntry,
    PrecGenericArg, PrecResExpr, PrecResInnerStmt, PrecSeqInnerStmt, PrecTypeExpr, ProcessDecl,
    SequenceDecl, Span as AstSpan, StateDecl, StateField, StaticAssert, StmtBlock, StructDecl,
    StructField, SubscriptAccess, TypeAliasDecl, VarDeclStmt, anumspan_to_str,
};
use crate::symbols::{self, Symbols};
use crate::ty::{MemKind, Ty, const_eval_folded_with, const_eval_with, parse_scalar_type_name, resolve_type_expr};

/// Maximum nested generic instantiation depth before diagnosing infinite recursion.
const MAX_MONO_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Type,
    Const,
}

#[derive(Debug, Clone)]
pub struct ConcreteStateMethod {
    pub state_name: String,
    pub method_name: String,
    pub is_proc: bool,
    pub receiver: Option<SelfReceiver>,
    pub decl: FunctionDecl,
}

#[derive(Debug, Clone)]
pub struct ProgramAst {
    pub consts: Vec<ConstDecl>,
    pub type_aliases: Vec<TypeAliasDecl>,
    pub static_asserts: Vec<StaticAssert>,
    pub enums: Vec<EnumDecl>,
    pub structs: Vec<StructDecl>,
    pub states: Vec<StateDecl>,
    pub funcs: Vec<FunctionDecl>,
    pub procs: Vec<ProcessDecl>,
    pub seqs: Vec<SequenceDecl>,
    pub graphs: Vec<GraphDecl>,
    pub externs: Vec<ExternDecl>,
    pub impls: Vec<ImplDecl>,
    pub state_methods: Vec<ConcreteStateMethod>,
}

#[derive(Debug, Clone)]
struct ImplBlock {
    decl: ImplDecl,
    target_name: String,
    target_args: Vec<PrecGenericArg>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MonoType {
    UInt(u32),
    SInt(u32),
    Named(String),
    Array(Box<MonoType>, u32),
    Mem(Box<MonoType>, u32, MemKind),
}

impl MonoType {
    fn from_ty(ty: &Ty) -> Self {
        match ty {
            Ty::UInt(w) => MonoType::UInt(*w),
            Ty::SInt(w) => MonoType::SInt(*w),
            Ty::Enum { name, .. } | Ty::Struct { name, .. } => MonoType::Named(name.clone()),
            Ty::Array(e, n) => MonoType::Array(Box::new(MonoType::from_ty(e)), *n),
            Ty::Mem { elem, len, kind } => {
                MonoType::Mem(Box::new(MonoType::from_ty(elem)), *len, *kind)
            }
        }
    }

    fn mangle(&self) -> String {
        match self {
            MonoType::UInt(w) => format!("u{}", w),
            MonoType::SInt(w) => format!("i{}", w),
            MonoType::Named(n) => n.clone(),
            MonoType::Array(e, n) => format!("arr{}_{}", n, e.mangle()),
            MonoType::Mem(e, n, k) => format!("mem_{}_{}_{}", k.display(), n, e.mangle()),
        }
    }

    fn display(&self) -> String {
        match self {
            MonoType::UInt(w) => format!("u{}", w),
            MonoType::SInt(w) => format!("i{}", w),
            MonoType::Named(n) => n.clone(),
            MonoType::Array(e, n) => format!("[{}; {}]", e.display(), n),
            MonoType::Mem(e, n, k) => format!("#[impl({})] [{}; {}]", k.display(), e.display(), n),
        }
    }

    fn to_type_expr(&self) -> PrecTypeExpr {
        match self {
            MonoType::UInt(w) => PrecTypeExpr::Ident(AlphanumSpan::new(format!("u{}", w))),
            MonoType::SInt(w) => PrecTypeExpr::Ident(AlphanumSpan::new(format!("i{}", w))),
            MonoType::Named(n) => PrecTypeExpr::Ident(AlphanumSpan::new(n.as_str())),
            MonoType::Array(e, n) => PrecTypeExpr::Array(
                Box::new(e.to_type_expr()),
                const_int_expr(*n as u128),
            ),
            MonoType::Mem(e, n, k) => PrecTypeExpr::MemArray {
                elem: Box::new(e.to_type_expr()),
                len: const_int_expr(*n as u128),
                kind: *k,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MonoArg {
    Type(MonoType),
    Const(u128),
}

impl MonoArg {
    fn mangle(&self) -> String {
        match self {
            MonoArg::Type(t) => t.mangle(),
            MonoArg::Const(v) => v.to_string(),
        }
    }

    fn display(&self) -> String {
        match self {
            MonoArg::Type(t) => t.display(),
            MonoArg::Const(v) => v.to_string(),
        }
    }
}

fn const_int_expr(value: u128) -> PrecResExpr {
    PrecResExpr::Literal(Literal::IntLiteral {
        value,
        width: None,
        overflow: false,
    })
}

fn is_generic_param_name(name: &str) -> bool {
    name.starts_with('`')
}

/// Template metadata shared across all generic declaration kinds.
#[derive(Debug, Clone)]
enum GenericTemplate {
    Enum(EnumDecl),
    Struct(StructDecl),
    State(StateDecl),
    TypeAlias(TypeAliasDecl),
    Func(FunctionDecl),
    Proc(ProcessDecl),
    Seq(SequenceDecl),
    Graph(GraphDecl),
}

impl GenericTemplate {
    fn kind_label(&self) -> &'static str {
        match self {
            GenericTemplate::Enum(_) => "enum",
            GenericTemplate::Struct(_) => "struct",
            GenericTemplate::State(_) => "state",
            GenericTemplate::TypeAlias(_) => "type",
            GenericTemplate::Func(_) => "fun",
            GenericTemplate::Proc(_) => "process",
            GenericTemplate::Seq(_) => "sequence",
            GenericTemplate::Graph(_) => "graph",
        }
    }

    fn generic_params(&self) -> &[AlphanumSpan] {
        match self {
            GenericTemplate::Enum(d) => &d.generic_params,
            GenericTemplate::Struct(d) => &d.generic_params,
            GenericTemplate::State(d) => &d.generic_params,
            GenericTemplate::TypeAlias(d) => &d.generic_params,
            GenericTemplate::Func(d) => &d.generic_params,
            GenericTemplate::Proc(d) => &d.generic_params,
            GenericTemplate::Seq(d) => &d.generic_params,
            GenericTemplate::Graph(d) => &d.generic_params,
        }
    }
}

/// Monomorphizes all generic declarations in `program` into concrete AST items.
pub fn monomorphize(
    _map: &SourceMap,
    program: ProgramAst,
    sink: &mut DiagSink,
) -> ProgramAst {
    let mut m = Monomorphizer::new(program, sink);
    m.run();
    m.finish()
}

struct Monomorphizer<'a, 'b> {
    sink: &'a mut DiagSink<'b>,

    // Generic templates indexed by source name.
    templates: BTreeMap<String, GenericTemplate>,
    // Inferred parameter kinds for every generic template (positional).
    param_kinds: HashMap<String, Vec<ParamKind>>,

    // Non-generic input declarations (rewritten in place).
    consts: Vec<ConstDecl>,
    type_aliases: Vec<TypeAliasDecl>,
    static_asserts: Vec<StaticAssert>,
    enums: Vec<EnumDecl>,
    structs: Vec<StructDecl>,
    states: Vec<StateDecl>,
    funcs: Vec<FunctionDecl>,
    procs: Vec<ProcessDecl>,
    seqs: Vec<SequenceDecl>,
    graphs: Vec<GraphDecl>,
    externs: Vec<ExternDecl>,
    raw_impls: Vec<ImplDecl>,
    impls: Vec<ImplBlock>,

    // Concrete symbols table kept up to date as concrete types/consts resolve,
    // so `const` expressions, `@width(T)`, and `type` aliases work inside
    // generic arguments.
    eval_syms: Symbols,
    // Resolved non-generic type aliases (name -> concrete PrecTypeExpr) for
    // canonicalizing `MonoType`.
    alias_exprs: HashMap<String, PrecTypeExpr>,

    // Specialization cache: (template_name, mono_args) -> mangled name.
    instantiated: HashMap<(String, Vec<MonoArg>), String>,
    // Reverse map from concrete/mangled type name -> (base_name, concrete_args).
    mono_origin: HashMap<String, (String, Vec<MonoArg>)>,
    // Concrete/mangled `state` names (distinguishes stateful containers from value types).
    state_names: HashSet<String>,
    // Cache of instantiated impl methods: (mangled_ty, method, method_args) -> mangled fn name.
    instantiated_methods: HashMap<(String, String, Vec<MonoArg>), String>,
    // Cache of instantiated `state` methods: (mangled_state, method, method_args) -> effective name.
    instantiated_state_methods: HashMap<(String, String, Vec<MonoArg>), String>,
    // Return types of instantiated `state` methods: (mangled_state, effective_method) -> ret_ty.
    state_method_ret_types: HashMap<(String, String), Option<PrecTypeExpr>>,
    // Cache of instantiated impl associated consts: (mangled_ty, const_name) -> mangled const name.
    instantiated_assoc_consts: HashMap<(String, String), String>,
    // Return types of instantiated methods (and concrete funcs) recorded before body rewrite.
    method_ret_types: HashMap<String, Option<PrecTypeExpr>>,
    // All occupied top-level names (to prevent mangled collisions).
    used_names: HashSet<String>,
    // Active instantiation stack for cycle detection & error notes.
    inst_stack: Vec<String>,
    // Lexical stack of folded local `const` values inside statement blocks, so
    // `const W = @clog2(N)` feeds subsequent `const`s, `u<W>`, `[T; W]`, and `0..W`.
    // `None` marks a local runtime variable that shadows an outer local `const`.
    local_consts: Vec<HashMap<String, Option<u128>>>,
    // Emitted concrete specializations appended to output.
    gen_consts: Vec<ConstDecl>,
    gen_enums: Vec<EnumDecl>,
    gen_structs: Vec<StructDecl>,
    gen_states: Vec<StateDecl>,
    gen_state_methods: Vec<ConcreteStateMethod>,
    gen_funcs: Vec<FunctionDecl>,
    gen_procs: Vec<ProcessDecl>,
    gen_seqs: Vec<SequenceDecl>,
    gen_graphs: Vec<GraphDecl>,
}

impl<'a, 'b> Monomorphizer<'a, 'b> {
    fn new(program: ProgramAst, sink: &'a mut DiagSink<'b>) -> Self {
        let mut templates = BTreeMap::new();
        let mut used_names = HashSet::new();
        let mut mono_origin = HashMap::new();
        let mut state_names = HashSet::new();

        let mut register_name = |name: &str| {
            used_names.insert(name.to_string());
        };
        for c in &program.consts {
            register_name(anumspan_to_str(&c.name));
        }
        for e in &program.externs {
            register_name(anumspan_to_str(&e.name));
        }

        let mut type_aliases = Vec::new();
        for t in program.type_aliases {
            let n = anumspan_to_str(&t.name).to_string();
            register_name(&n);
            if t.generic_params.is_empty() {
                type_aliases.push(t);
            } else {
                templates.insert(n, GenericTemplate::TypeAlias(t));
            }
        }
        let mut enums = Vec::new();
        for e in program.enums {
            let n = anumspan_to_str(&e.name).to_string();
            register_name(&n);
            if e.generic_params.is_empty() {
                mono_origin.insert(n.clone(), (n, Vec::new()));
                enums.push(e);
            } else {
                templates.insert(n, GenericTemplate::Enum(e));
            }
        }
        let mut structs = Vec::new();
        for s in program.structs {
            let n = anumspan_to_str(&s.name).to_string();
            register_name(&n);
            if s.generic_params.is_empty() {
                mono_origin.insert(n.clone(), (n, Vec::new()));
                structs.push(s);
            } else {
                templates.insert(n, GenericTemplate::Struct(s));
            }
        }
        let mut states = Vec::new();
        for st in program.states {
            let n = anumspan_to_str(&st.name).to_string();
            register_name(&n);
            if st.generic_params.is_empty() {
                mono_origin.insert(n.clone(), (n.clone(), Vec::new()));
                state_names.insert(n);
                states.push(st);
            } else {
                templates.insert(n, GenericTemplate::State(st));
            }
        }
        let mut funcs = Vec::new();
        for f in program.funcs {
            let n = anumspan_to_str(&f.name).to_string();
            register_name(&n);
            if f.generic_params.is_empty() {
                funcs.push(f);
            } else {
                templates.insert(n, GenericTemplate::Func(f));
            }
        }
        let mut procs = Vec::new();
        for p in program.procs {
            let n = anumspan_to_str(&p.name).to_string();
            register_name(&n);
            if p.generic_params.is_empty() {
                procs.push(p);
            } else {
                templates.insert(n, GenericTemplate::Proc(p));
            }
        }
        let mut seqs = Vec::new();
        for s in program.seqs {
            let n = anumspan_to_str(&s.name).to_string();
            register_name(&n);
            if s.generic_params.is_empty() {
                seqs.push(s);
            } else {
                templates.insert(n, GenericTemplate::Seq(s));
            }
        }
        let mut graphs = Vec::new();
        for g in program.graphs {
            let n = anumspan_to_str(&g.name).to_string();
            register_name(&n);
            if g.generic_params.is_empty() {
                graphs.push(g);
            } else {
                templates.insert(n, GenericTemplate::Graph(g));
            }
        }

        Monomorphizer {
            sink,
            templates,
            param_kinds: HashMap::new(),
            consts: program.consts,
            type_aliases,
            static_asserts: program.static_asserts,
            enums,
            structs,
            states,
            funcs,
            procs,
            seqs,
            graphs,
            externs: program.externs,
            raw_impls: program.impls,
            impls: Vec::new(),
            eval_syms: Symbols::default(),
            alias_exprs: HashMap::new(),
            instantiated: HashMap::new(),
            mono_origin,
            state_names,
            instantiated_methods: HashMap::new(),
            instantiated_state_methods: HashMap::new(),
            state_method_ret_types: HashMap::new(),
            instantiated_assoc_consts: HashMap::new(),
            method_ret_types: HashMap::new(),
            used_names,
            inst_stack: Vec::new(),
            local_consts: Vec::new(),
            gen_consts: Vec::new(),
            gen_enums: Vec::new(),
            gen_structs: Vec::new(),
            gen_states: Vec::new(),
            gen_state_methods: Vec::new(),
            gen_funcs: Vec::new(),
            gen_procs: Vec::new(),
            gen_seqs: Vec::new(),
            gen_graphs: Vec::new(),
        }
    }

    fn finish(mut self) -> ProgramAst {
        self.consts.extend(self.gen_consts);
        self.enums.extend(self.gen_enums);
        self.structs.extend(self.gen_structs);
        self.states.extend(self.gen_states);
        self.funcs.extend(self.gen_funcs);
        self.procs.extend(self.gen_procs);
        self.seqs.extend(self.gen_seqs);
        self.graphs.extend(self.gen_graphs);
        ProgramAst {
            consts: self.consts,
            type_aliases: self.type_aliases,
            static_asserts: self.static_asserts,
            enums: self.enums,
            structs: self.structs,
            states: self.states,
            funcs: self.funcs,
            procs: self.procs,
            seqs: self.seqs,
            graphs: self.graphs,
            externs: self.externs,
            impls: Vec::new(),
            state_methods: self.gen_state_methods,
        }
    }

    fn run(&mut self) {
        // 1. Validate backtick params & infer Type vs. Const kinds for all templates.
        self.infer_all_kinds();
        self.check_no_stray_backticks_in_concrete();
        self.validate_impl_blocks();
        if self.sink.has_errors() {
            return;
        }

        // 2. Seed `eval_syms` with concrete non-generic consts and simple types
        // so generic arguments like `BitSet<DEPTH>` or `Option<word_t>` fold.
        self.refresh_eval_syms();

        // 3. Rewrite all non-generic roots, triggering transitive monomorphization.
        // Order: type aliases -> consts -> enums/structs -> static_asserts ->
        // externs -> funcs -> procs -> seqs -> graphs.
        let mut type_aliases = std::mem::take(&mut self.type_aliases);
        for t in &mut type_aliases {
            t.target = self.rewrite_type(&t.target);
        }
        self.type_aliases = type_aliases;
        self.refresh_eval_syms();

        let mut consts = std::mem::take(&mut self.consts);
        for c in &mut consts {
            let env = HashMap::new();
            c.value = self.rewrite_expr(&c.value, None, &env);
        }
        self.consts = consts;
        self.refresh_eval_syms();

        let mut enums = std::mem::take(&mut self.enums);
        for e in &mut enums {
            self.rewrite_enum_body(e);
        }
        self.enums = enums;

        let mut structs = std::mem::take(&mut self.structs);
        for s in &mut structs {
            self.rewrite_struct_body(s);
        }
        self.structs = structs;
        self.refresh_eval_syms();

        let mut states = std::mem::take(&mut self.states);
        for st in &mut states {
            self.rewrite_state_body(st);
        }
        self.states = states;

        let mut static_asserts = std::mem::take(&mut self.static_asserts);
        for sa in &mut static_asserts {
            let env = HashMap::new();
            sa.cond = self.rewrite_expr(&sa.cond, None, &env);
        }
        self.static_asserts = static_asserts;

        let mut externs = std::mem::take(&mut self.externs);
        for ext in &mut externs {
            self.rewrite_arg_tuple(&mut ext.args);
        }
        self.externs = externs;

        let mut funcs = std::mem::take(&mut self.funcs);
        for f in &mut funcs {
            self.rewrite_func_body(f);
        }
        self.funcs = funcs;

        let mut procs = std::mem::take(&mut self.procs);
        for p in &mut procs {
            self.rewrite_proc_body(p);
        }
        self.procs = procs;

        let mut seqs = std::mem::take(&mut self.seqs);
        for s in &mut seqs {
            self.rewrite_seq_body(s);
        }
        self.seqs = seqs;

        let mut graphs = std::mem::take(&mut self.graphs);
        for g in &mut graphs {
            self.rewrite_graph_body(g);
        }
        self.graphs = graphs;

        self.check_state_value_separation();
    }

    // ---- Step 1: Kind inference & stray backtick validation --------------

    fn infer_all_kinds(&mut self) {
        #[derive(Default, Clone, Copy)]
        struct Seen {
            as_type: bool,
            as_const: bool,
        }

        let mut seen: HashMap<(String, String), Seen> = HashMap::new();
        let mut declared: HashMap<String, Vec<(String, AlphanumSpan)>> = HashMap::new();

        for (tname, tmpl) in &self.templates {
            let mut list = Vec::new();
            let mut dup_check = HashSet::new();
            for p in tmpl.generic_params() {
                let pname = anumspan_to_str(p).to_string();
                if !dup_check.insert(pname.clone()) {
                    self.sink.err_at(
                        p,
                        format!("generic parameter `{}` is declared more than once on `{}`", pname, tname),
                    );
                }
                list.push((pname, p.clone()));
            }
            declared.insert(tname.clone(), list);
        }

        // Direct uses first, then propagate through nested generic arguments.
        let direct_pass = |seen: &mut HashMap<(String, String), Seen>,
                               sink: &mut DiagSink| {
            let mut record = |owner: &str, span: &AlphanumSpan, is_type: bool| {
                let pname = anumspan_to_str(span);
                if !is_generic_param_name(pname) {
                    return;
                }
                let known = declared
                    .get(owner)
                    .is_some_and(|ps| ps.iter().any(|(n, _)| n == pname));
                if !known {
                    sink.err_at(
                        span,
                        format!("generic parameter `{}` is not declared on `{}`", pname, owner),
                    );
                    return;
                }
                let entry = seen.entry((owner.to_string(), pname.to_string())).or_default();
                if is_type {
                    entry.as_type = true;
                } else {
                    entry.as_const = true;
                }
            };

            fn walk_ty(
                owner: &str,
                ty: &PrecTypeExpr,
                rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
            ) {
                match ty {
                    PrecTypeExpr::Ident(s) => rec(owner, s, true),
                    PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
                        walk_ty(owner, e, rec);
                        walk_expr(owner, l, rec);
                    }
                    PrecTypeExpr::IntWidth { width, .. } => walk_expr(owner, width, rec),
                    PrecTypeExpr::Generic { args, .. } => {
                        for a in args {
                            walk_garg(owner, a, rec);
                        }
                    }
                }
            }
            fn walk_garg(
                owner: &str,
                arg: &PrecGenericArg,
                rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
            ) {
                match arg {
                    PrecGenericArg::Type(t) => walk_ty(owner, t, rec),
                    PrecGenericArg::Const(e) => walk_expr(owner, e, rec),
                    // `Ident` is resolved during fixed-point propagation below,
                    // though we still validate undeclared backticks later.
                    PrecGenericArg::Ident(_) => {}
                }
            }
            fn walk_expr(
                owner: &str,
                expr: &PrecResExpr,
                rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
            ) {
                match expr {
                    PrecResExpr::Ref(s) => rec(owner, s, false),
                    PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
                        walk_expr(owner, base, rec)
                    }
                    PrecResExpr::Turbofish { base, args } => {
                        walk_expr(owner, base, rec);
                        for a in args {
                            walk_garg(owner, a, rec);
                        }
                    }
                    PrecResExpr::Call { base, args } => {
                        walk_expr(owner, base, rec);
                        for a in args {
                            walk_expr(owner, a, rec);
                        }
                    }
                    PrecResExpr::SubscriptAccess(s) => {
                        walk_expr(owner, &s.base, rec);
                        walk_expr(owner, &s.index, rec);
                    }
                    PrecResExpr::Splice(ps) => {
                        for p in ps {
                            walk_expr(owner, p, rec);
                        }
                    }
                    PrecResExpr::Span(sp) => {
                        walk_expr(owner, &sp.left, rec);
                        walk_expr(owner, &sp.right, rec);
                    }
                    PrecResExpr::StmtBlock(b) => {
                        for s in &b.components {
                            walk_stmt(owner, s, rec);
                        }
                    }
                    PrecResExpr::WidthOf(t) => walk_ty(owner, t, rec),
                    PrecResExpr::TryCast { ty, arg } => {
                        walk_ty(owner, ty, rec);
                        walk_expr(owner, arg, rec);
                    }
                    PrecResExpr::Literal(_)
                    | PrecResExpr::Builtin(_)
                    | PrecResExpr::DotVariant(_) => {}
                }
            }
            fn walk_stmt(
                owner: &str,
                stmt: &PrecResInnerStmt,
                rec: &mut impl FnMut(&str, &AlphanumSpan, bool),
            ) {
                match stmt {
                    PrecResInnerStmt::VarDecl(d) => {
                        if let Some(t) = &d.ty_expr {
                            walk_ty(owner, t, rec);
                        }
                        if let Some(e) = &d.assign_val {
                            walk_expr(owner, e, rec);
                        }
                    }
                    PrecResInnerStmt::ConstDecl(c) => walk_expr(owner, &c.value, rec),
                    PrecResInnerStmt::AssignStmt(a) => {
                        walk_expr(owner, &a.lvalue, rec);
                        walk_expr(owner, &a.rvalue, rec);
                    }
                    PrecResInnerStmt::CallStmt(c) => {
                        walk_expr(owner, &c.base, rec);
                        for a in &c.args {
                            walk_expr(owner, a, rec);
                        }
                    }
                    PrecResInnerStmt::IfThenElse(i) => {
                        walk_expr(owner, &i.condition, rec);
                        walk_expr(owner, &i.then_case, rec);
                        if let Some(e) = &i.else_case {
                            walk_expr(owner, e, rec);
                        }
                    }
                    PrecResInnerStmt::MatchStmt(m) => {
                        for s in &m.scrutinees {
                            walk_expr(owner, s, rec);
                        }
                        for arm in &m.cases {
                            walk_expr(owner, &arm.rhs, rec);
                        }
                    }
                    PrecResInnerStmt::Loop(l) => walk_expr(owner, &l.repeat_expr, rec),
                    PrecResInnerStmt::ForLoop(f) => {
                        walk_expr(owner, &f.target, rec);
                        walk_expr(owner, &f.body, rec);
                    }
                    PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
                        walk_expr(owner, e, rec)
                    }
                    PrecResInnerStmt::Break | PrecResInnerStmt::ReturnStmt(None) => {}
                }
            }

            for (tname, tmpl) in &self.templates {
                match tmpl {
                    GenericTemplate::Enum(d) => {
                        if let Some(t) = &d.tag_type {
                            walk_ty(tname, t, &mut record);
                        }
                        for v in &d.variants {
                            match &v.value {
                                Some(EnumVariantValueKind::Datatype(t)) => {
                                    walk_ty(tname, t, &mut record)
                                }
                                Some(EnumVariantValueKind::Numeric(e)) => {
                                    walk_expr(tname, e, &mut record)
                                }
                                None => {}
                            }
                        }
                    }
                    GenericTemplate::Struct(d) => {
                        for f in &d.fields {
                            walk_ty(tname, &f.field_type, &mut record);
                        }
                        for sa in &d.static_asserts {
                            walk_expr(tname, &sa.cond, &mut record);
                        }
                    }
                    GenericTemplate::State(d) => {
                        for f in &d.fields {
                            walk_ty(tname, &f.field_type, &mut record);
                            if let Some(init) = &f.init {
                                walk_expr(tname, init, &mut record);
                            }
                        }
                        for sa in &d.static_asserts {
                            walk_expr(tname, &sa.cond, &mut record);
                        }
                    }
                    GenericTemplate::TypeAlias(d) => walk_ty(tname, &d.target, &mut record),
                    GenericTemplate::Func(d) => {
                        for a in &d.args.entries {
                            walk_ty(tname, &a.type_expr, &mut record);
                            if let Some(def) = &a.default {
                                walk_expr(tname, def, &mut record);
                            }
                        }
                        if let Some(rt) = &d.return_type {
                            walk_ty(tname, rt, &mut record);
                        }
                        for s in &d.body {
                            walk_stmt(tname, s, &mut record);
                        }
                    }
                    GenericTemplate::Proc(d) => {
                        for a in &d.args.entries {
                            walk_ty(tname, &a.type_expr, &mut record);
                            if let Some(def) = &a.default {
                                walk_expr(tname, def, &mut record);
                            }
                        }
                        for s in &d.body {
                            walk_stmt(tname, s, &mut record);
                        }
                    }
                    GenericTemplate::Seq(d) => {
                        for a in &d.args.entries {
                            walk_ty(tname, &a.type_expr, &mut record);
                            if let Some(def) = &a.default {
                                walk_expr(tname, def, &mut record);
                            }
                        }
                        for item in &d.body {
                            if let PrecSeqInnerStmt::Stmt(s) = item {
                                walk_stmt(tname, s, &mut record);
                            }
                        }
                    }
                    GenericTemplate::Graph(d) => {
                        for a in &d.args.entries {
                            walk_ty(tname, &a.type_expr, &mut record);
                        }
                        for item in &d.body {
                            match item {
                                GraphStmt::Pipe(p) => walk_ty(tname, &p.ty, &mut record),
                                GraphStmt::Instance(inst) => {
                                    for a in &inst.generic_args {
                                        walk_garg(tname, a, &mut record);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        };

        direct_pass(&mut seen, self.sink);

        // Fixed-point propagation through generic-argument `Ident` edges:
        // e.g. `graph Wrapper<`T, `N>` instantiating `FifoServer<`T, `N>`
        // inherits `FifoServer`'s inferred kinds for `` `T `` and `` `N ``.
        let mut edges: Vec<(String, AlphanumSpan, String, usize)> = Vec::new();
        {
            fn collect_edges_ty(
                owner: &str,
                ty: &PrecTypeExpr,
                out: &mut Vec<(String, AlphanumSpan, String, usize)>,
            ) {
                match ty {
                    PrecTypeExpr::Generic { name, args } => {
                        let callee = anumspan_to_str(name).to_string();
                        for (ix, a) in args.iter().enumerate() {
                            match a {
                                PrecGenericArg::Ident(s)
                                    if is_generic_param_name(anumspan_to_str(s)) =>
                                {
                                    out.push((owner.to_string(), s.clone(), callee.clone(), ix));
                                }
                                PrecGenericArg::Type(t) => collect_edges_ty(owner, t, out),
                                PrecGenericArg::Const(e) => collect_edges_expr(owner, e, out),
                                _ => {}
                            }
                        }
                    }
                    PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
                        collect_edges_ty(owner, e, out);
                        collect_edges_expr(owner, l, out);
                    }
                    PrecTypeExpr::IntWidth { width, .. } => collect_edges_expr(owner, width, out),
                    PrecTypeExpr::Ident(_) => {}
                }
            }
            fn collect_edges_expr(
                owner: &str,
                expr: &PrecResExpr,
                out: &mut Vec<(String, AlphanumSpan, String, usize)>,
            ) {
                match expr {
                    PrecResExpr::Turbofish { base, args } => {
                        collect_edges_expr(owner, base, out);
                        if let PrecResExpr::Ref(n) = &**base {
                            let callee = anumspan_to_str(n).to_string();
                            for (ix, a) in args.iter().enumerate() {
                                match a {
                                    PrecGenericArg::Ident(s)
                                        if is_generic_param_name(anumspan_to_str(s)) =>
                                    {
                                        out.push((
                                            owner.to_string(),
                                            s.clone(),
                                            callee.clone(),
                                            ix,
                                        ));
                                    }
                                    PrecGenericArg::Type(t) => collect_edges_ty(owner, t, out),
                                    PrecGenericArg::Const(e) => collect_edges_expr(owner, e, out),
                                    _ => {}
                                }
                            }
                        }
                    }
                    PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
                        collect_edges_expr(owner, base, out)
                    }
                    PrecResExpr::Call { base, args } => {
                        collect_edges_expr(owner, base, out);
                        for a in args {
                            collect_edges_expr(owner, a, out);
                        }
                    }
                    PrecResExpr::SubscriptAccess(s) => {
                        collect_edges_expr(owner, &s.base, out);
                        collect_edges_expr(owner, &s.index, out);
                    }
                    PrecResExpr::Splice(ps) => {
                        for p in ps {
                            collect_edges_expr(owner, p, out);
                        }
                    }
                    PrecResExpr::Span(sp) => {
                        collect_edges_expr(owner, &sp.left, out);
                        collect_edges_expr(owner, &sp.right, out);
                    }
                    PrecResExpr::StmtBlock(b) => {
                        for s in &b.components {
                            collect_edges_stmt(owner, s, out);
                        }
                    }
                    PrecResExpr::WidthOf(t) => collect_edges_ty(owner, t, out),
                    PrecResExpr::TryCast { ty, arg } => {
                        collect_edges_ty(owner, ty, out);
                        collect_edges_expr(owner, arg, out);
                    }
                    _ => {}
                }
            }
            fn collect_edges_stmt(
                owner: &str,
                stmt: &PrecResInnerStmt,
                out: &mut Vec<(String, AlphanumSpan, String, usize)>,
            ) {
                match stmt {
                    PrecResInnerStmt::VarDecl(d) => {
                        if let Some(t) = &d.ty_expr {
                            collect_edges_ty(owner, t, out);
                        }
                        if let Some(e) = &d.assign_val {
                            collect_edges_expr(owner, e, out);
                        }
                    }
                    PrecResInnerStmt::ConstDecl(c) => collect_edges_expr(owner, &c.value, out),
                    PrecResInnerStmt::AssignStmt(a) => {
                        collect_edges_expr(owner, &a.lvalue, out);
                        collect_edges_expr(owner, &a.rvalue, out);
                    }
                    PrecResInnerStmt::CallStmt(c) => {
                        collect_edges_expr(owner, &c.base, out);
                        for a in &c.args {
                            collect_edges_expr(owner, a, out);
                        }
                    }
                    PrecResInnerStmt::IfThenElse(i) => {
                        collect_edges_expr(owner, &i.condition, out);
                        collect_edges_expr(owner, &i.then_case, out);
                        if let Some(e) = &i.else_case {
                            collect_edges_expr(owner, e, out);
                        }
                    }
                    PrecResInnerStmt::MatchStmt(m) => {
                        for s in &m.scrutinees {
                            collect_edges_expr(owner, s, out);
                        }
                        for arm in &m.cases {
                            collect_edges_expr(owner, &arm.rhs, out);
                        }
                    }
                    PrecResInnerStmt::Loop(l) => collect_edges_expr(owner, &l.repeat_expr, out),
                    PrecResInnerStmt::ForLoop(f) => {
                        collect_edges_expr(owner, &f.target, out);
                        collect_edges_expr(owner, &f.body, out);
                    }
                    PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
                        collect_edges_expr(owner, e, out)
                    }
                    _ => {}
                }
            }

            for (tname, tmpl) in &self.templates {
                match tmpl {
                    GenericTemplate::Enum(d) => {
                        for v in &d.variants {
                            if let Some(EnumVariantValueKind::Datatype(t)) = &v.value {
                                collect_edges_ty(tname, t, &mut edges);
                            }
                        }
                    }
                    GenericTemplate::Struct(d) => {
                        for f in &d.fields {
                            collect_edges_ty(tname, &f.field_type, &mut edges);
                        }
                    }
                    GenericTemplate::State(d) => {
                        for f in &d.fields {
                            collect_edges_ty(tname, &f.field_type, &mut edges);
                            if let Some(init) = &f.init {
                                collect_edges_expr(tname, init, &mut edges);
                            }
                        }
                        for sa in &d.static_asserts {
                            collect_edges_expr(tname, &sa.cond, &mut edges);
                        }
                    }
                    GenericTemplate::TypeAlias(d) => collect_edges_ty(tname, &d.target, &mut edges),
                    GenericTemplate::Func(d) => {
                        for a in &d.args.entries {
                            collect_edges_ty(tname, &a.type_expr, &mut edges);
                        }
                        if let Some(rt) = &d.return_type {
                            collect_edges_ty(tname, rt, &mut edges);
                        }
                        for s in &d.body {
                            collect_edges_stmt(tname, s, &mut edges);
                        }
                    }
                    GenericTemplate::Proc(d) => {
                        for a in &d.args.entries {
                            collect_edges_ty(tname, &a.type_expr, &mut edges);
                        }
                        for s in &d.body {
                            collect_edges_stmt(tname, s, &mut edges);
                        }
                    }
                    GenericTemplate::Seq(d) => {
                        for a in &d.args.entries {
                            collect_edges_ty(tname, &a.type_expr, &mut edges);
                        }
                        for item in &d.body {
                            if let PrecSeqInnerStmt::Stmt(s) = item {
                                collect_edges_stmt(tname, s, &mut edges);
                            }
                        }
                    }
                    GenericTemplate::Graph(d) => {
                        for a in &d.args.entries {
                            collect_edges_ty(tname, &a.type_expr, &mut edges);
                        }
                        for item in &d.body {
                            match item {
                                GraphStmt::Pipe(p) => collect_edges_ty(tname, &p.ty, &mut edges),
                                GraphStmt::Instance(inst) => {
                                    let callee = anumspan_to_str(&inst.module).to_string();
                                    for (ix, a) in inst.generic_args.iter().enumerate() {
                                        if let PrecGenericArg::Ident(s) = a
                                            && is_generic_param_name(anumspan_to_str(s))
                                        {
                                            edges.push((tname.clone(), s.clone(), callee.clone(), ix));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Validate that every backtick ident on an edge is declared on its owner.
        for (owner, span, _, _) in &edges {
            let pname = anumspan_to_str(span);
            let known = declared
                .get(owner)
                .is_some_and(|ps| ps.iter().any(|(n, _)| n == pname));
            if !known {
                self.sink.err_at(
                    span,
                    format!("generic parameter `{}` is not declared on `{}`", pname, owner),
                );
            }
        }

        // Fixed-point propagation.
        loop {
            let mut changed = false;
            for (owner, span, callee, ix) in &edges {
                let pname = anumspan_to_str(span);
                let Some(callee_params) = declared.get(callee) else {
                    continue;
                };
                let Some((callee_pname, _)) = callee_params.get(*ix) else {
                    continue;
                };
                let Some(callee_seen) = seen.get(&(callee.clone(), callee_pname.clone())).copied()
                else {
                    continue;
                };
                let entry = seen.entry((owner.clone(), pname.to_string())).or_default();
                if callee_seen.as_type && !entry.as_type {
                    entry.as_type = true;
                    changed = true;
                }
                if callee_seen.as_const && !entry.as_const {
                    entry.as_const = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        // Finalize positional kinds for every template.
        for (tname, params) in &declared {
            let mut kinds = Vec::with_capacity(params.len());
            for (pname, span) in params {
                let s = seen.get(&(tname.clone(), pname.clone())).copied().unwrap_or_default();
                match (s.as_type, s.as_const) {
                    (true, false) => kinds.push(ParamKind::Type),
                    (false, true) => kinds.push(ParamKind::Const),
                    (true, true) => {
                        self.sink.err_at(
                            span,
                            format!(
                                "generic parameter `{}` on `{}` is used as both a type and a compile-time constant",
                                pname, tname
                            ),
                        );
                        kinds.push(ParamKind::Type);
                    }
                    (false, false) => {
                        self.sink.err_at(
                            span,
                            format!(
                                "generic parameter `{}` on `{}` is never used, so its kind (type or constant) cannot be inferred",
                                pname, tname
                            ),
                        );
                        kinds.push(ParamKind::Type);
                    }
                }
            }
            self.param_kinds.insert(tname.clone(), kinds);
        }
    }

    fn check_no_stray_backticks_in_concrete(&mut self) {
        fn check_ty(ty: &PrecTypeExpr, sink: &mut DiagSink) {
            match ty {
                PrecTypeExpr::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => {
                    sink.err_at(
                        s,
                        format!(
                            "generic parameter `{}` is not declared on this item",
                            anumspan_to_str(s)
                        ),
                    );
                }
                PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
                    check_ty(e, sink);
                    check_expr(l, sink);
                }
                PrecTypeExpr::IntWidth { width, .. } => check_expr(width, sink),
                PrecTypeExpr::Generic { args, .. } => {
                    for a in args {
                        check_garg(a, sink);
                    }
                }
                PrecTypeExpr::Ident(_) => {}
            }
        }
        fn check_garg(a: &PrecGenericArg, sink: &mut DiagSink) {
            match a {
                PrecGenericArg::Type(t) => check_ty(t, sink),
                PrecGenericArg::Const(e) => check_expr(e, sink),
                PrecGenericArg::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => {
                    sink.err_at(
                        s,
                        format!(
                            "generic parameter `{}` is not declared on this item",
                            anumspan_to_str(s)
                        ),
                    );
                }
                PrecGenericArg::Ident(_) => {}
            }
        }
        fn check_expr(expr: &PrecResExpr, sink: &mut DiagSink) {
            match expr {
                PrecResExpr::Ref(s) if is_generic_param_name(anumspan_to_str(s)) => {
                    sink.err_at(
                        s,
                        format!(
                            "generic parameter `{}` is not declared on this item",
                            anumspan_to_str(s)
                        ),
                    );
                }
                PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
                    check_expr(base, sink)
                }
                PrecResExpr::Turbofish { base, args } => {
                    check_expr(base, sink);
                    for a in args {
                        check_garg(a, sink);
                    }
                }
                PrecResExpr::Call { base, args } => {
                    check_expr(base, sink);
                    for a in args {
                        check_expr(a, sink);
                    }
                }
                PrecResExpr::SubscriptAccess(s) => {
                    check_expr(&s.base, sink);
                    check_expr(&s.index, sink);
                }
                PrecResExpr::Splice(ps) => {
                    for p in ps {
                        check_expr(p, sink);
                    }
                }
                PrecResExpr::Span(sp) => {
                    check_expr(&sp.left, sink);
                    check_expr(&sp.right, sink);
                }
                PrecResExpr::StmtBlock(b) => {
                    for s in &b.components {
                        check_stmt(s, sink);
                    }
                }
                PrecResExpr::WidthOf(t) => check_ty(t, sink),
                PrecResExpr::TryCast { ty, arg } => {
                    check_ty(ty, sink);
                    check_expr(arg, sink);
                }
                _ => {}
            }
        }
        fn check_stmt(stmt: &PrecResInnerStmt, sink: &mut DiagSink) {
            match stmt {
                PrecResInnerStmt::VarDecl(d) => {
                    if let Some(t) = &d.ty_expr {
                        check_ty(t, sink);
                    }
                    if let Some(e) = &d.assign_val {
                        check_expr(e, sink);
                    }
                }
                PrecResInnerStmt::ConstDecl(c) => check_expr(&c.value, sink),
                PrecResInnerStmt::AssignStmt(a) => {
                    check_expr(&a.lvalue, sink);
                    check_expr(&a.rvalue, sink);
                }
                PrecResInnerStmt::CallStmt(c) => {
                    check_expr(&c.base, sink);
                    for a in &c.args {
                        check_expr(a, sink);
                    }
                }
                PrecResInnerStmt::IfThenElse(i) => {
                    check_expr(&i.condition, sink);
                    check_expr(&i.then_case, sink);
                    if let Some(e) = &i.else_case {
                        check_expr(e, sink);
                    }
                }
                PrecResInnerStmt::MatchStmt(m) => {
                    for s in &m.scrutinees {
                        check_expr(s, sink);
                    }
                    for arm in &m.cases {
                        check_expr(&arm.rhs, sink);
                    }
                }
                PrecResInnerStmt::Loop(l) => check_expr(&l.repeat_expr, sink),
                PrecResInnerStmt::ForLoop(f) => {
                    check_expr(&f.target, sink);
                    check_expr(&f.body, sink);
                }
                PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
                    check_expr(e, sink)
                }
                _ => {}
            }
        }

        for c in &self.consts {
            check_expr(&c.value, self.sink);
        }
        for t in &self.type_aliases {
            check_ty(&t.target, self.sink);
        }
        for sa in &self.static_asserts {
            check_expr(&sa.cond, self.sink);
        }
        for e in &self.enums {
            if let Some(t) = &e.tag_type {
                check_ty(t, self.sink);
            }
            for v in &e.variants {
                match &v.value {
                    Some(EnumVariantValueKind::Datatype(t)) => check_ty(t, self.sink),
                    Some(EnumVariantValueKind::Numeric(expr)) => check_expr(expr, self.sink),
                    None => {}
                }
            }
        }
        for s in &self.structs {
            for f in &s.fields {
                check_ty(&f.field_type, self.sink);
            }
            for sa in &s.static_asserts {
                check_expr(&sa.cond, self.sink);
            }
        }
        for st in &self.states {
            for f in &st.fields {
                check_ty(&f.field_type, self.sink);
                if let Some(init) = &f.init {
                    check_expr(init, self.sink);
                }
            }
            for sa in &st.static_asserts {
                check_expr(&sa.cond, self.sink);
            }
        }
        for f in &self.funcs {
            for a in &f.args.entries {
                check_ty(&a.type_expr, self.sink);
                if let Some(d) = &a.default {
                    check_expr(d, self.sink);
                }
            }
            if let Some(rt) = &f.return_type {
                check_ty(rt, self.sink);
            }
            for st in &f.body {
                check_stmt(st, self.sink);
            }
        }
        for p in &self.procs {
            for a in &p.args.entries {
                check_ty(&a.type_expr, self.sink);
                if let Some(d) = &a.default {
                    check_expr(d, self.sink);
                }
            }
            for st in &p.body {
                check_stmt(st, self.sink);
            }
        }
        for sq in &self.seqs {
            for a in &sq.args.entries {
                check_ty(&a.type_expr, self.sink);
                if let Some(d) = &a.default {
                    check_expr(d, self.sink);
                }
            }
            for item in &sq.body {
                if let PrecSeqInnerStmt::Stmt(st) = item {
                    check_stmt(st, self.sink);
                }
            }
        }
        for g in &self.graphs {
            for a in &g.args.entries {
                check_ty(&a.type_expr, self.sink);
            }
            for item in &g.body {
                match item {
                    GraphStmt::Pipe(p) => check_ty(&p.ty, self.sink),
                    GraphStmt::Instance(inst) => {
                        for a in &inst.generic_args {
                            check_garg(a, self.sink);
                        }
                    }
                }
            }
        }
        for ext in &self.externs {
            for a in &ext.args.entries {
                check_ty(&a.type_expr, self.sink);
            }
        }
    }

    // ---- Step 2: Concrete symbol table for folding generic args ----------

    fn refresh_eval_syms(&mut self) {
        self.alias_exprs.clear();
        for t in &self.type_aliases {
            self.alias_exprs
                .insert(anumspan_to_str(&t.name).to_string(), t.target.clone());
        }
        // Build a quiet throwaway `Symbols` over all currently concrete
        // consts, type aliases, enums, and structs (without emitting errors on
        // not-yet-monomorphized items).
        let mut all_consts = self.consts.clone();
        all_consts.extend(self.gen_consts.clone());
        let mut all_enums = self.enums.clone();
        all_enums.extend(self.gen_enums.clone());
        let mut all_structs = self.structs.clone();
        all_structs.extend(self.gen_structs.clone());

        let dummy_map = SourceMap::new("<mono>", "");
        let mut quiet = DiagSink::new(&dummy_map);
        self.eval_syms = symbols::build_all(
            &all_consts,
            &self.type_aliases,
            &[],
            &all_enums,
            &all_structs,
            &[],
            &mut quiet,
        );
    }

    /// Validates `impl` block headers and checks backtick parameter references
    /// inside every `impl` item against the header (and method-local) params.
    fn validate_impl_blocks(&mut self) {
        let raw_impls = std::mem::take(&mut self.raw_impls);
        for decl in raw_impls {
            let (target_span, target_args) = match &decl.target {
                PrecTypeExpr::Ident(name) => (name.clone(), Vec::new()),
                PrecTypeExpr::Generic { name, args } => (name.clone(), args.clone()),
                _ => {
                    self.sink.err_at(
                        &decl.keyword,
                        "an `impl` block must target a named `struct` or `enum` type",
                    );
                    continue;
                }
            };
            let target_name = anumspan_to_str(&target_span).to_string();

            // Check that target is a known struct, enum, or state (concrete or generic).
            let (expected_arity, target_is_state) = match self.templates.get(&target_name) {
                Some(GenericTemplate::Struct(s)) => (Some(s.generic_params.len()), false),
                Some(GenericTemplate::Enum(e)) => (Some(e.generic_params.len()), false),
                Some(GenericTemplate::State(st)) => (Some(st.generic_params.len()), true),
                Some(other) => {
                    self.sink.err_at(
                        &target_span,
                        format!(
                            "cannot write `impl` for `{}` (it is a `{}`, not a `struct`, `enum`, or `state`)",
                            target_name,
                            other.kind_label()
                        ),
                    );
                    continue;
                }
                None => {
                    if self
                        .structs
                        .iter()
                        .any(|s| anumspan_to_str(&s.name) == target_name)
                        || self
                            .enums
                            .iter()
                            .any(|e| anumspan_to_str(&e.name) == target_name)
                    {
                        (Some(0), false)
                    } else if self
                        .states
                        .iter()
                        .any(|st| anumspan_to_str(&st.name) == target_name)
                    {
                        (Some(0), true)
                    } else {
                        self.sink.err_at(
                            &target_span,
                            format!(
                                "`{}` is not a declared `struct`, `enum`, or `state`",
                                target_name
                            ),
                        );
                        continue;
                    }
                }
            };
            let Some(expected_arity) = expected_arity else { continue };
            if target_args.len() != expected_arity {
                self.sink.err_at(
                    &target_span,
                    format!(
                        "`impl {}` supplies {} generic argument(s), but `{}` declares {}",
                        target_name,
                        target_args.len(),
                        target_name,
                        expected_arity
                    ),
                );
                continue;
            }

            // Collect distinct backtick generic parameters introduced by the `impl` target.
            let mut seen_params: HashSet<String> = HashSet::new();
            let mut param_expected_kind: HashMap<String, ParamKind> = HashMap::new();
            let target_kinds = self.param_kinds.get(&target_name).cloned().unwrap_or_default();
            for (ix, arg) in target_args.iter().enumerate() {
                if let PrecGenericArg::Ident(sp) = arg
                    && is_generic_param_name(anumspan_to_str(sp))
                {
                    let pname = anumspan_to_str(sp).to_string();
                    seen_params.insert(pname.clone());
                    if let Some(&k) = target_kinds.get(ix) {
                        if let Some(&prev) = param_expected_kind.get(&pname)
                            && prev != k
                        {
                            self.sink.err_at(
                                sp,
                                format!(
                                    "generic parameter `{}` is bound as both a type and a constant in `impl {}`",
                                    pname, target_name
                                ),
                            );
                        } else {
                            param_expected_kind.insert(pname, k);
                        }
                    }
                } else {
                    // Reject complex backtick patterns inside `impl` args that aren't bare `` `P ``.
                    let mut nested = Vec::new();
                    collect_backticks_garg(arg, &mut nested);
                    if let Some(sp) = nested.first() {
                        self.sink.err_at(
                            sp,
                            "generic parameter in an `impl` target must be a direct argument like `impl Type<`T>`",
                        );
                    }
                }
            }

            // Check that every backtick param inside items is in scope and kind-consistent.
            for item in &decl.items {
                match item {
                    ImplItem::Const(c) => {
                        check_expr_backticks_scoped(
                            &c.value,
                            &seen_params,
                            &param_expected_kind,
                            &target_name,
                            self.sink,
                        );
                    }
                    ImplItem::Fun { decl: f, .. } | ImplItem::Proc { decl: f, .. } => {
                        if matches!(item, ImplItem::Proc { .. }) && !target_is_state {
                            self.sink.err_at(
                                &f.name,
                                format!(
                                    "`proc` method `{}` is only allowed in an `impl` for a `state` container",
                                    anumspan_to_str(&f.name)
                                ),
                            );
                        }
                        let mut allowed = seen_params.clone();
                        for p in &f.generic_params {
                            allowed.insert(anumspan_to_str(p).to_string());
                        }
                        for a in &f.args.entries {
                            check_ty_backticks_scoped(
                                &a.type_expr,
                                &allowed,
                                &param_expected_kind,
                                &target_name,
                                self.sink,
                            );
                            if let Some(d) = &a.default {
                                check_expr_backticks_scoped(
                                    d,
                                    &allowed,
                                    &param_expected_kind,
                                    &target_name,
                                    self.sink,
                                );
                            }
                        }
                        if let Some(rt) = &f.return_type {
                            check_ty_backticks_scoped(
                                rt,
                                &allowed,
                                &param_expected_kind,
                                &target_name,
                                self.sink,
                            );
                        }
                        for st in &f.body {
                            check_stmt_backticks_scoped(
                                st,
                                &allowed,
                                &param_expected_kind,
                                &target_name,
                                self.sink,
                            );
                        }
                    }
                }
            }

            self.impls.push(ImplBlock {
                decl,
                target_name,
                target_args,
            });
        }
    }

    // ---- Step 3: Canonicalizing types & instantiating templates ----------

    fn canonicalize_type(&mut self, ty: &PrecTypeExpr, at: &AlphanumSpan) -> Option<MonoType> {
        let rewritten = self.rewrite_type(ty);
        // Fast path: if `eval_syms` already knows the full concrete `Ty`, use it.
        if let Ok(resolved) = resolve_type_expr(&rewritten, &self.eval_syms) {
            return Some(MonoType::from_ty(&resolved));
        }
        match &rewritten {
            PrecTypeExpr::Ident(span) => {
                let name = anumspan_to_str(span);
                if let Some(alias) = self.alias_exprs.get(name).cloned() {
                    return self.canonicalize_type(&alias, span);
                }
                if let Ok(scalar) = parse_scalar_type_name(name) {
                    return Some(MonoType::from_ty(&scalar));
                }
                // Concrete struct/enum declared later in the file whose fields
                // are still being rewritten: keep its concrete name.
                let is_concrete_decl = self
                    .structs
                    .iter()
                    .any(|s| anumspan_to_str(&s.name) == name)
                    || self.enums.iter().any(|e| anumspan_to_str(&e.name) == name)
                    || self
                        .gen_structs
                        .iter()
                        .any(|s| anumspan_to_str(&s.name) == name)
                    || self
                        .gen_enums
                        .iter()
                        .any(|e| anumspan_to_str(&e.name) == name)
                    || self.state_names.contains(name);
                if is_concrete_decl {
                    return Some(MonoType::Named(name.to_string()));
                }
                if self.templates.contains_key(name) {
                    self.sink.err_at(
                        span,
                        format!("`{}` is generic and requires `<...>` type/const arguments", name),
                    );
                } else {
                    self.sink.err_at(span, format!("`{}` is not a known type", name));
                }
                None
            }
            PrecTypeExpr::IntWidth { signed, width } => {
                match const_eval_with(width, &self.eval_syms) {
                    Ok(w) if w > 0 && w <= u32::MAX as u128 => Some(if *signed {
                        MonoType::SInt(w as u32)
                    } else {
                        MonoType::UInt(w as u32)
                    }),
                    Ok(w) => {
                        let p = if *signed { "i" } else { "u" };
                        self.sink
                            .err_at(at, format!("`{}{}` has an invalid width", p, w));
                        None
                    }
                    Err(e) => {
                        self.sink
                            .err_at(at, format!("integer width {}", e.reason()));
                        None
                    }
                }
            }
            PrecTypeExpr::Array(elem, len) => {
                let e = self.canonicalize_type(elem, at)?;
                let n = match const_eval_with(len, &self.eval_syms) {
                    Ok(v) if v > 0 && v <= u32::MAX as u128 => v as u32,
                    Ok(v) => {
                        self.sink
                            .err_at(at, format!("array length {} is out of range", v));
                        return None;
                    }
                    Err(e) => {
                        self.sink.err_at(at, format!("array length {}", e.reason()));
                        return None;
                    }
                };
                Some(MonoType::Array(Box::new(e), n))
            }
            PrecTypeExpr::MemArray { elem, len, kind } => {
                let e = self.canonicalize_type(elem, at)?;
                let n = match const_eval_with(len, &self.eval_syms) {
                    Ok(v) if v > 0 && v <= u32::MAX as u128 => v as u32,
                    Ok(v) => {
                        self.sink
                            .err_at(at, format!("array length {} is out of range", v));
                        return None;
                    }
                    Err(e) => {
                        self.sink.err_at(at, format!("array length {}", e.reason()));
                        return None;
                    }
                };
                Some(MonoType::Mem(Box::new(e), n, *kind))
            }
            PrecTypeExpr::Generic { name, .. } => {
                // `rewrite_type` already reported any error if it couldn't resolve.
                self.sink.err_at(
                    name,
                    format!("could not resolve generic type `{}`", anumspan_to_str(name)),
                );
                None
            }
        }
    }

    fn resolve_mono_args(
        &mut self,
        target: &str,
        at: &AlphanumSpan,
        raw_args: &[PrecGenericArg],
    ) -> Option<Vec<MonoArg>> {
        let kinds = self.param_kinds.get(target).cloned()?;
        if raw_args.len() != kinds.len() {
            let mut d = Diag::error(
                self.sink.span_of(at),
                format!(
                    "`{}` expects {} generic argument(s), found {}",
                    target,
                    kinds.len(),
                    raw_args.len()
                ),
            );
            d = self.with_inst_trace(d);
            self.sink.push(d);
            return None;
        }
        let mut out = Vec::with_capacity(kinds.len());
        for (ix, (arg, kind)) in raw_args.iter().zip(kinds.iter()).enumerate() {
            match kind {
                ParamKind::Type => {
                    let ty_expr = match arg {
                        PrecGenericArg::Type(t) => t.clone(),
                        PrecGenericArg::Ident(s) => PrecTypeExpr::Ident(s.clone()),
                        PrecGenericArg::Const(_) => {
                            let mut d = Diag::error(
                                self.sink.span_of(at),
                                format!(
                                    "generic argument {} of `{}` must be a type, not a constant expression",
                                    ix + 1,
                                    target
                                ),
                            );
                            d = self.with_inst_trace(d);
                            self.sink.push(d);
                            return None;
                        }
                    };
                    let mt = self.canonicalize_type(&ty_expr, at)?;
                    out.push(MonoArg::Type(mt));
                }
                ParamKind::Const => {
                    let expr = match arg {
                        PrecGenericArg::Const(e) => {
                            let empty = HashMap::new();
                            self.rewrite_expr(e, None, &empty)
                        }
                        PrecGenericArg::Ident(s) => PrecResExpr::Ref(s.clone()),
                        PrecGenericArg::Type(_) => {
                            let mut d = Diag::error(
                                self.sink.span_of(at),
                                format!(
                                    "generic argument {} of `{}` must be a compile-time constant, not a type",
                                    ix + 1,
                                    target
                                ),
                            );
                            d = self.with_inst_trace(d);
                            self.sink.push(d);
                            return None;
                        }
                    };
                    match const_eval_folded_with(&expr, &self.eval_syms) {
                        Ok((val, _)) => out.push(MonoArg::Const(val)),
                        Err(e) => {
                            let mut d = Diag::error(
                                self.sink.span_of(at),
                                format!(
                                    "generic argument {} of `{}` {}",
                                    ix + 1,
                                    target,
                                    e.reason()
                                ),
                            );
                            d = self.with_inst_trace(d);
                            self.sink.push(d);
                            return None;
                        }
                    }
                }
            }
        }
        Some(out)
    }

    fn with_inst_trace(&self, mut d: Diag) -> Diag {
        if !self.inst_stack.is_empty() {
            let chain: Vec<&str> = self.inst_stack.iter().rev().map(|s| s.as_str()).collect();
            d = d.with_note(format!("while instantiating: {}", chain.join(" <- ")));
        }
        d
    }

    fn allocate_mangled_name(&mut self, base: &str, args: &[MonoArg]) -> String {
        let candidate = if args.is_empty() {
            base.to_string()
        } else {
            let suffix: Vec<String> = args.iter().map(|a| a.mangle()).collect();
            format!("{}__{}", base, suffix.join("__"))
        };
        if self.used_names.insert(candidate.clone()) {
            return candidate;
        }
        let mut n = 2usize;
        loop {
            let alt = format!("{}_{}", candidate, n);
            if self.used_names.insert(alt.clone()) {
                return alt;
            }
            n += 1;
        }
    }

    fn build_subst(
        params: &[AlphanumSpan],
        args: &[MonoArg],
    ) -> (HashMap<String, PrecTypeExpr>, HashMap<String, PrecResExpr>) {
        let mut ty_map = HashMap::new();
        let mut const_map = HashMap::new();
        for (p, a) in params.iter().zip(args.iter()) {
            let pname = anumspan_to_str(p).to_string();
            match a {
                MonoArg::Type(mt) => {
                    ty_map.insert(pname, mt.to_type_expr());
                }
                MonoArg::Const(v) => {
                    const_map.insert(pname, const_int_expr(*v));
                }
            }
        }
        (ty_map, const_map)
    }

    /// Instantiates a generic type alias inline into its concrete `PrecTypeExpr`.
    fn instantiate_type_alias(
        &mut self,
        name: &str,
        at: &AlphanumSpan,
        raw_args: &[PrecGenericArg],
    ) -> Option<PrecTypeExpr> {
        let mono_args = self.resolve_mono_args(name, at, raw_args)?;
        let disp = format!(
            "{}<{}>",
            name,
            mono_args.iter().map(|a| a.display()).collect::<Vec<_>>().join(", ")
        );
        if self.inst_stack.len() >= MAX_MONO_DEPTH {
            let mut d = Diag::error(
                self.sink.span_of(at),
                format!("generic instantiation depth limit ({}) exceeded on `{}`", MAX_MONO_DEPTH, disp),
            );
            d = self.with_inst_trace(d);
            self.sink.push(d);
            return None;
        }
        let Some(GenericTemplate::TypeAlias(tmpl)) = self.templates.get(name).cloned() else {
            return None;
        };
        let (ty_map, const_map) = Self::build_subst(&tmpl.generic_params, &mono_args);
        let subst = subst_type(&tmpl.target, &ty_map, &const_map);
        self.inst_stack.push(disp);
        let out = self.rewrite_type(&subst);
        self.inst_stack.pop();
        Some(out)
    }

    /// Instantiates a generic `enum`, `struct`, `fun`, `process`, `sequence`,
    /// or `graph`, returning its concrete mangled name.
    fn instantiate_decl(
        &mut self,
        name: &str,
        at: &AlphanumSpan,
        raw_args: &[PrecGenericArg],
    ) -> Option<String> {
        let mono_args = self.resolve_mono_args(name, at, raw_args)?;
        self.instantiate_decl_with_mono(name, at, mono_args)
    }

    fn instantiate_decl_with_mono(
        &mut self,
        name: &str,
        at: &AlphanumSpan,
        mono_args: Vec<MonoArg>,
    ) -> Option<String> {
        let key = (name.to_string(), mono_args.clone());
        if let Some(existing) = self.instantiated.get(&key) {
            return Some(existing.clone());
        }

        let disp = format!(
            "{}<{}>",
            name,
            mono_args.iter().map(|a| a.display()).collect::<Vec<_>>().join(", ")
        );
        if self.inst_stack.len() >= MAX_MONO_DEPTH {
            let mut d = Diag::error(
                self.sink.span_of(at),
                format!(
                    "generic instantiation depth limit ({}) exceeded on `{}`",
                    MAX_MONO_DEPTH, disp
                ),
            );
            d = self.with_inst_trace(d);
            self.sink.push(d);
            return None;
        }

        let tmpl = self.templates.get(name)?.clone();
        let mangled = self.allocate_mangled_name(name, &mono_args);
        // Reserve BEFORE recursing so self-referential struct/enum cycles still
        // terminate here and get diagnosed cleanly as unsizable cycles by `symbols`.
        self.instantiated.insert(key, mangled.clone());
        if matches!(
            tmpl,
            GenericTemplate::Enum(_) | GenericTemplate::Struct(_) | GenericTemplate::State(_)
        ) {
            self.mono_origin
                .insert(mangled.clone(), (name.to_string(), mono_args.clone()));
        }
        if matches!(tmpl, GenericTemplate::State(_)) {
            self.state_names.insert(mangled.clone());
        }

        let (ty_map, const_map) = Self::build_subst(tmpl.generic_params(), &mono_args);
        let mangled_span = AlphanumSpan::new(mangled.as_str());

        self.inst_stack.push(disp);
        match tmpl {
            GenericTemplate::Enum(mut d) => {
                d.name = mangled_span;
                d.generic_params.clear();
                subst_enum(&mut d, &ty_map, &const_map);
                self.rewrite_enum_body(&mut d);
                self.gen_enums.push(d);
                self.refresh_eval_syms();
            }
            GenericTemplate::Struct(mut d) => {
                d.name = mangled_span;
                d.generic_params.clear();
                subst_struct(&mut d, &ty_map, &const_map);
                self.rewrite_struct_body(&mut d);
                self.gen_structs.push(d);
                self.refresh_eval_syms();
            }
            GenericTemplate::State(mut d) => {
                d.name = mangled_span;
                d.generic_params.clear();
                subst_state(&mut d, &ty_map, &const_map);
                self.rewrite_state_body(&mut d);
                self.gen_states.push(d);
            }
            GenericTemplate::Func(mut d) => {
                d.name = mangled_span;
                d.generic_params.clear();
                subst_func(&mut d, &ty_map, &const_map);
                self.rewrite_func_body(&mut d);
                self.gen_funcs.push(d);
            }
            GenericTemplate::Proc(mut d) => {
                d.name = mangled_span;
                d.generic_params.clear();
                subst_proc(&mut d, &ty_map, &const_map);
                self.rewrite_proc_body(&mut d);
                self.gen_procs.push(d);
            }
            GenericTemplate::Seq(mut d) => {
                d.name = mangled_span;
                d.generic_params.clear();
                subst_seq(&mut d, &ty_map, &const_map);
                self.rewrite_seq_body(&mut d);
                self.gen_seqs.push(d);
            }
            GenericTemplate::Graph(mut d) => {
                d.name = mangled_span;
                d.generic_params.clear();
                subst_graph(&mut d, &ty_map, &const_map);
                self.rewrite_graph_body(&mut d);
                self.gen_graphs.push(d);
            }
            GenericTemplate::TypeAlias(_) => unreachable!("handled by instantiate_type_alias"),
        }
        self.inst_stack.pop();

        Some(mangled)
    }

    // ---- Step 4: AST rewriting & generic function call inference ---------

    fn rewrite_type(&mut self, ty: &PrecTypeExpr) -> PrecTypeExpr {
        match ty {
            PrecTypeExpr::Ident(span) => {
                let name = anumspan_to_str(span);
                if self.templates.contains_key(name) {
                    let mut d = Diag::error(
                        self.sink.span_of(span),
                        format!("`{}` is generic and requires `<...>` arguments", name),
                    );
                    d = self.with_inst_trace(d);
                    self.sink.push(d);
                }
                PrecTypeExpr::Ident(span.clone())
            }
            PrecTypeExpr::Array(elem, len) => {
                let e = self.rewrite_type(elem);
                let empty = HashMap::new();
                let l = self.rewrite_expr(len, None, &empty);
                PrecTypeExpr::Array(Box::new(e), l)
            }
            PrecTypeExpr::MemArray { elem, len, kind } => {
                let e = self.rewrite_type(elem);
                let empty = HashMap::new();
                let l = self.rewrite_expr(len, None, &empty);
                PrecTypeExpr::MemArray { elem: Box::new(e), len: l, kind: *kind }
            }
            PrecTypeExpr::IntWidth { signed, width } => {
                let empty = HashMap::new();
                let w = self.rewrite_expr(width, None, &empty);
                PrecTypeExpr::IntWidth { signed: *signed, width: Box::new(w) }
            }
            PrecTypeExpr::Generic { name, args } => {
                let tname = anumspan_to_str(name);
                match self.templates.get(tname) {
                    Some(GenericTemplate::TypeAlias(_)) => {
                        match self.instantiate_type_alias(tname, name, args) {
                            Some(expanded) => expanded,
                            None => ty.clone(),
                        }
                    }
                    Some(
                        GenericTemplate::Enum(_)
                        | GenericTemplate::Struct(_)
                        | GenericTemplate::State(_),
                    ) => {
                        match self.instantiate_decl(tname, name, args) {
                            Some(mangled) => PrecTypeExpr::Ident(AlphanumSpan::new(mangled)),
                            None => ty.clone(),
                        }
                    }
                    Some(other) => {
                        self.sink.err_at(
                            name,
                            format!("`{}` is a `{}`, not a type", tname, other.kind_label()),
                        );
                        ty.clone()
                    }
                    None => {
                        self.sink.err_at(
                            name,
                            format!("`{}` is not a generic type", tname),
                        );
                        ty.clone()
                    }
                }
            }
        }
    }

    fn rewrite_arg_tuple(&mut self, args: &mut PrecArgDefTuple) {
        let empty = HashMap::new();
        for entry in &mut args.entries {
            entry.type_expr = self.rewrite_type(&entry.type_expr);
            if let Some(def) = &entry.default {
                entry.default = Some(self.rewrite_expr(def, Some(&entry.type_expr), &empty));
            }
        }
    }

    fn rewrite_enum_body(&mut self, e: &mut EnumDecl) {
        if let Some(t) = &e.tag_type {
            e.tag_type = Some(self.rewrite_type(t));
        }
        let empty = HashMap::new();
        for v in &mut e.variants {
            match &mut v.value {
                Some(EnumVariantValueKind::Datatype(t)) => *t = self.rewrite_type(t),
                Some(EnumVariantValueKind::Numeric(expr)) => {
                    *expr = self.rewrite_expr(expr, None, &empty)
                }
                None => {}
            }
        }
    }

    fn rewrite_struct_body(&mut self, s: &mut StructDecl) {
        for f in &mut s.fields {
            f.field_type = self.rewrite_type(&f.field_type);
        }
        let empty = HashMap::new();
        for sa in &mut s.static_asserts {
            sa.cond = self.rewrite_expr(&sa.cond, None, &empty);
        }
    }

    fn rewrite_state_body(&mut self, st: &mut StateDecl) {
        let empty = HashMap::new();
        for f in &mut st.fields {
            f.field_type = self.rewrite_type(&f.field_type);
            if let Some(init) = &f.init {
                f.init = Some(self.rewrite_expr(init, Some(&f.field_type), &empty));
            }
        }
        for sa in &mut st.static_asserts {
            sa.cond = self.rewrite_expr(&sa.cond, None, &empty);
            self.static_asserts.push(sa.clone());
        }
    }

    fn push_local_consts(&mut self) {
        self.local_consts.push(HashMap::new());
    }

    fn pop_local_consts(&mut self) {
        self.local_consts.pop();
    }

    fn lookup_local_const(&self, name: &str) -> Option<u128> {
        for scope in self.local_consts.iter().rev() {
            if let Some(entry) = scope.get(name) {
                return *entry;
            }
        }
        None
    }

    fn shadow_local_const(&mut self, name: &str) {
        if let Some(top) = self.local_consts.last_mut() {
            top.insert(name.to_string(), None);
        }
    }

    fn rewrite_func_body(&mut self, f: &mut FunctionDecl) {
        self.rewrite_arg_tuple(&mut f.args);
        if let Some(rt) = &f.return_type {
            f.return_type = Some(self.rewrite_type(rt));
        }
        let mut type_env = HashMap::new();
        self.push_local_consts();
        for a in &f.args.entries {
            let n = anumspan_to_str(&a.arg_name).to_string();
            self.shadow_local_const(&n);
            type_env.insert(n, a.type_expr.clone());
        }
        let ret_ty = f.return_type.clone();
        self.rewrite_stmts(&mut f.body, ret_ty.as_ref(), &mut type_env);
        self.pop_local_consts();
    }

    fn rewrite_proc_body(&mut self, p: &mut ProcessDecl) {
        self.rewrite_arg_tuple(&mut p.args);
        let mut type_env = HashMap::new();
        self.push_local_consts();
        for a in &p.args.entries {
            let n = anumspan_to_str(&a.arg_name).to_string();
            self.shadow_local_const(&n);
            type_env.insert(n, a.type_expr.clone());
        }
        self.rewrite_stmts(&mut p.body, None, &mut type_env);
        self.pop_local_consts();
    }

    fn rewrite_seq_body(&mut self, s: &mut SequenceDecl) {
        self.rewrite_arg_tuple(&mut s.args);
        let mut type_env = HashMap::new();
        self.push_local_consts();
        for a in &s.args.entries {
            let n = anumspan_to_str(&a.arg_name).to_string();
            self.shadow_local_const(&n);
            type_env.insert(n, a.type_expr.clone());
        }
        for item in &mut s.body {
            if let PrecSeqInnerStmt::Stmt(stmt) = item {
                self.rewrite_stmt(stmt, None, &mut type_env);
            }
        }
        self.pop_local_consts();
    }

    fn rewrite_graph_body(&mut self, g: &mut GraphDecl) {
        self.rewrite_arg_tuple(&mut g.args);
        for item in &mut g.body {
            match item {
                GraphStmt::Pipe(pipe) => {
                    pipe.ty = self.rewrite_type(&pipe.ty);
                }
                GraphStmt::Instance(inst) => {
                    let mod_name = anumspan_to_str(&inst.module).to_string();
                    let is_generic_tmpl = self.templates.contains_key(&mod_name);
                    if !inst.generic_args.is_empty() {
                        if !is_generic_tmpl {
                            self.sink.err_at(
                                &inst.module,
                                format!("`{}` is not generic and takes no `<...>` arguments", mod_name),
                            );
                            continue;
                        }
                        if let Some(mangled) =
                            self.instantiate_decl(&mod_name, &inst.module, &inst.generic_args)
                        {
                            inst.module = AlphanumSpan::new(mangled);
                            inst.generic_args.clear();
                        }
                    } else if is_generic_tmpl {
                        self.sink.err_at(
                            &inst.module,
                            format!(
                                "`{}` is generic and requires `<...>` arguments when instantiated in a `graph`",
                                mod_name
                            ),
                        );
                    }
                }
            }
        }
    }

    fn rewrite_stmts(
        &mut self,
        stmts: &mut [PrecResInnerStmt],
        ret_ty: Option<&PrecTypeExpr>,
        type_env: &mut HashMap<String, PrecTypeExpr>,
    ) {
        for stmt in stmts {
            self.rewrite_stmt(stmt, ret_ty, type_env);
        }
    }

    fn rewrite_stmt(
        &mut self,
        stmt: &mut PrecResInnerStmt,
        ret_ty: Option<&PrecTypeExpr>,
        type_env: &mut HashMap<String, PrecTypeExpr>,
    ) {
        match stmt {
            PrecResInnerStmt::VarDecl(d) => {
                if let Some(t) = &d.ty_expr {
                    d.ty_expr = Some(self.rewrite_type(t));
                }
                let expected = d.ty_expr.clone();
                if let Some(init) = &d.assign_val {
                    d.assign_val = Some(self.rewrite_expr(init, expected.as_ref(), type_env));
                }
                if d.names().len() == 1 {
                    let bname = anumspan_to_str(&d.head_name()).to_string();
                    let inferred = d.ty_expr.clone().or_else(|| {
                        d.assign_val
                            .as_ref()
                            .and_then(|e| self.guess_expr_type(e, type_env))
                    });
                    if let Some(ty) = inferred {
                        type_env.insert(bname, ty);
                    }
                } else if d.names().len() == 2
                    && let Some(PrecResExpr::TryCast { ty, .. }) = &d.assign_val
                {
                    type_env.insert(
                        anumspan_to_str(&d.names()[0]).to_string(),
                        (**ty).clone(),
                    );
                    type_env.insert(
                        anumspan_to_str(&d.names()[1]).to_string(),
                        PrecTypeExpr::Ident(AlphanumSpan::new("u1")),
                    );
                } else if d.names().len() == 2
                    && let Some(PrecResExpr::Call { base, args }) = &d.assign_val
                {
                    match &**base {
                        PrecResExpr::Builtin(
                            crate::parse::BuiltinOp::TryRecieve | crate::parse::BuiltinOp::Peek,
                        ) if args.len() == 1 => {
                            if let Some(elem_ty) = self.guess_expr_type(&args[0], type_env) {
                                type_env.insert(
                                    anumspan_to_str(&d.names()[0]).to_string(),
                                    elem_ty,
                                );
                            }
                            type_env.insert(
                                anumspan_to_str(&d.names()[1]).to_string(),
                                PrecTypeExpr::Ident(AlphanumSpan::new("u1")),
                            );
                        }
                        PrecResExpr::Builtin(
                            crate::parse::BuiltinOp::FirstOne | crate::parse::BuiltinOp::LastOne,
                        ) => {
                            type_env.insert(
                                anumspan_to_str(&d.names()[1]).to_string(),
                                PrecTypeExpr::Ident(AlphanumSpan::new("u1")),
                            );
                        }
                        _ => {}
                    }
                }
                for n in d.names() {
                    self.shadow_local_const(anumspan_to_str(n));
                }
            }
            PrecResInnerStmt::ConstDecl(c) => {
                c.value = self.rewrite_expr(&c.value, None, type_env);
                if let Ok(val) = const_eval_with(&c.value, &self.eval_syms)
                    && let Some(top) = self.local_consts.last_mut()
                {
                    top.insert(anumspan_to_str(&c.name).to_string(), Some(val));
                }
            }
            PrecResInnerStmt::AssignStmt(a) => {
                let target_ty = self.guess_expr_type(&a.lvalue, type_env);
                a.lvalue = self.rewrite_expr(&a.lvalue, None, type_env);
                a.rvalue = self.rewrite_expr(&a.rvalue, target_ty.as_ref(), type_env);
            }
            PrecResInnerStmt::CallStmt(c) => {
                let dummy = PrecResExpr::Call {
                    base: Box::new(c.base.clone()),
                    args: c.args.clone(),
                };
                if let PrecResExpr::Call { base, args } = self.rewrite_expr(&dummy, None, type_env)
                {
                    c.base = *base;
                    c.args = args;
                }
            }
            PrecResInnerStmt::IfThenElse(i) => {
                i.condition = self.rewrite_expr(&i.condition, None, type_env);
                let mut then_env = type_env.clone();
                i.then_case = self.rewrite_branch_expr(&i.then_case, ret_ty, &mut then_env);
                if let Some(e) = &i.else_case {
                    let mut else_env = type_env.clone();
                    i.else_case = Some(self.rewrite_branch_expr(e, ret_ty, &mut else_env));
                }
            }
            PrecResInnerStmt::MatchStmt(m) => {
                for s in &mut m.scrutinees {
                    *s = self.rewrite_expr(s, None, type_env);
                }
                let scrut_ty = m
                    .scrutinees
                    .first()
                    .and_then(|s| self.guess_expr_type(s, type_env))
                    .map(|t| self.chase_type_alias(&t));
                for arm in &mut m.cases {
                    let mut arm_env = type_env.clone();
                    self.push_local_consts();
                    for pat in &arm.binding_patterns {
                        match pat {
                            crate::lex::BindingPattern::Alphanum(b)
                            | crate::lex::BindingPattern::EnumCase { subbinding: Some(b), .. } => {
                                self.shadow_local_const(anumspan_to_str(b));
                            }
                            _ => {}
                        }
                    }
                    if let Some(PrecTypeExpr::Ident(ename)) = &scrut_ty
                        && let Some(crate::lex::BindingPattern::EnumCase {
                            base,
                            subbinding: Some(bind),
                        }) = arm.binding_patterns.first()
                        && let Some(payload_ty) = self.lookup_enum_variant_payload(
                            anumspan_to_str(ename),
                            anumspan_to_str(base),
                        )
                    {
                        arm_env.insert(anumspan_to_str(bind).to_string(), payload_ty);
                    }
                    arm.rhs = self.rewrite_branch_expr(&arm.rhs, ret_ty, &mut arm_env);
                    self.pop_local_consts();
                }
            }
            PrecResInnerStmt::Loop(l) => {
                let mut loop_env = type_env.clone();
                l.repeat_expr = self.rewrite_branch_expr(&l.repeat_expr, ret_ty, &mut loop_env);
            }
            PrecResInnerStmt::ForLoop(f) => {
                f.target = self.rewrite_expr(&f.target, None, type_env);
                let mut body_env = type_env.clone();
                self.push_local_consts();
                self.shadow_local_const(anumspan_to_str(&f.binding));
                f.body = self.rewrite_branch_expr(&f.body, ret_ty, &mut body_env);
                self.pop_local_consts();
            }
            PrecResInnerStmt::TailVal(e) => {
                *e = self.rewrite_expr(e, ret_ty, type_env);
            }
            PrecResInnerStmt::ReturnStmt(Some(e)) => {
                *e = self.rewrite_expr(e, ret_ty, type_env);
            }
            PrecResInnerStmt::Break | PrecResInnerStmt::ReturnStmt(None) => {}
        }
    }

    fn rewrite_branch_expr(
        &mut self,
        expr: &PrecResExpr,
        ret_ty: Option<&PrecTypeExpr>,
        type_env: &mut HashMap<String, PrecTypeExpr>,
    ) -> PrecResExpr {
        if let PrecResExpr::StmtBlock(b) = expr {
            let mut components = b.components.clone();
            self.push_local_consts();
            self.rewrite_stmts(&mut components, ret_ty, type_env);
            self.pop_local_consts();
            PrecResExpr::StmtBlock(StmtBlock { components })
        } else {
            self.rewrite_expr(expr, ret_ty, type_env)
        }
    }

    fn rewrite_expr(
        &mut self,
        expr: &PrecResExpr,
        expected: Option<&PrecTypeExpr>,
        type_env: &HashMap<String, PrecTypeExpr>,
    ) -> PrecResExpr {
        match expr {
            PrecResExpr::WidthOf(ty) => PrecResExpr::WidthOf(Box::new(self.rewrite_type(ty))),
            PrecResExpr::TryCast { ty, arg } => PrecResExpr::TryCast {
                ty: Box::new(self.rewrite_type(ty)),
                arg: Box::new(self.rewrite_expr(arg, None, type_env)),
            },
            PrecResExpr::Turbofish { base, args } => {
                if let PrecResExpr::Ref(name) = &**base {
                    let tname = anumspan_to_str(name);
                    if let Some(GenericTemplate::TypeAlias(_)) = self.templates.get(tname) {
                        if let Some(PrecTypeExpr::Ident(resolved)) =
                            self.instantiate_type_alias(tname, name, args)
                        {
                            return PrecResExpr::Ref(resolved);
                        }
                    } else if self.templates.contains_key(tname) {
                        if let Some(mangled) = self.instantiate_decl(tname, name, args) {
                            return PrecResExpr::Ref(AlphanumSpan::new(mangled));
                        }
                    } else {
                        self.sink.err_at(
                            name,
                            format!("`{}` is not generic and takes no `::<...>` arguments", tname),
                        );
                    }
                }
                PrecResExpr::Turbofish {
                    base: Box::new(self.rewrite_expr(base, None, type_env)),
                    args: args.clone(),
                }
            }
            PrecResExpr::Path { base, member } => {
                let new_base = self.rewrite_expr(base, None, type_env);
                if let PrecResExpr::Ref(ty_span) = &new_base {
                    let ty_name = anumspan_to_str(ty_span);
                    let mname = anumspan_to_str(member);
                    let resolved_ty = self.chase_type_alias(&PrecTypeExpr::Ident(ty_span.clone()));
                    if let PrecTypeExpr::Ident(rspan) = &resolved_ty {
                        let rname = anumspan_to_str(rspan);
                        if !self.is_enum_variant(rname, mname)
                            && let Some((base_name, concrete_args)) =
                                self.mono_origin.get(rname).cloned()
                            && let Some(mangled_const) = self.try_instantiate_assoc_const(
                                rname,
                                &base_name,
                                &concrete_args,
                                mname,
                                member,
                            )
                        {
                            return PrecResExpr::Ref(AlphanumSpan::new(mangled_const));
                        }
                    } else if ty_name != mname {
                        // non-named alias; fall through
                    }
                }
                PrecResExpr::Path {
                    base: Box::new(new_base),
                    member: member.clone(),
                }
            }
            PrecResExpr::Call { base, args } => {
                // 1. Method call: `recv.method(args)` or `recv.method::<...>(args)`.
                let method_call = match &**base {
                    PrecResExpr::FieldAccess { base: recv, field_name } => {
                        Some((recv.as_ref(), field_name, &[][..]))
                    }
                    PrecResExpr::Turbofish { base: inner, args: m_gargs } => match &**inner {
                        PrecResExpr::FieldAccess { base: recv, field_name } => {
                            Some((recv.as_ref(), field_name, m_gargs.as_slice()))
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((recv, method_span, m_gargs)) = method_call {
                    let new_recv = self.rewrite_expr(recv, None, type_env);
                    let mname = anumspan_to_str(method_span);
                    let Some(recv_ty) = self.guess_expr_type(&new_recv, type_env) else {
                        self.sink.err_at(
                            method_span,
                            format!(
                                "cannot resolve method `{}`: receiver type is not known here",
                                mname
                            ),
                        );
                        return PrecResExpr::Call {
                            base: Box::new(PrecResExpr::FieldAccess {
                                base: Box::new(new_recv),
                                field_name: method_span.clone(),
                            }),
                            args: args
                                .iter()
                                .map(|a| self.rewrite_expr(a, None, type_env))
                                .collect(),
                        };
                    };
                    let resolved_ty = self.chase_type_alias(&recv_ty);
                    let origin = if let PrecTypeExpr::Ident(tname) = &resolved_ty {
                        let rname = anumspan_to_str(tname).to_string();
                        self.mono_origin
                            .get(&rname)
                            .cloned()
                            .map(|(b, c)| (rname, b, c))
                    } else {
                        None
                    };
                    let Some((mangled_ty, base_name, concrete_args)) = origin else {
                        self.sink.err_at(
                            method_span,
                            format!("no method `{}` found on this type", mname),
                        );
                        return PrecResExpr::Call {
                            base: Box::new(PrecResExpr::FieldAccess {
                                base: Box::new(new_recv),
                                field_name: method_span.clone(),
                            }),
                            args: args
                                .iter()
                                .map(|a| self.rewrite_expr(a, None, type_env))
                                .collect(),
                        };
                    };
                    let new_args: Vec<PrecResExpr> = args
                        .iter()
                        .map(|a| self.rewrite_expr(a, None, type_env))
                        .collect();
                    if self.state_names.contains(&mangled_ty) {
                        if let Some(effective_method) = self.instantiate_state_method(
                            &mangled_ty,
                            &base_name,
                            &concrete_args,
                            mname,
                            m_gargs,
                            method_span,
                            &new_args,
                            expected,
                            type_env,
                        ) {
                            return PrecResExpr::Call {
                                base: Box::new(PrecResExpr::FieldAccess {
                                    base: Box::new(new_recv),
                                    field_name: AlphanumSpan::new(effective_method.as_str()),
                                }),
                                args: new_args,
                            };
                        }
                        return PrecResExpr::Call {
                            base: Box::new(PrecResExpr::FieldAccess {
                                base: Box::new(new_recv),
                                field_name: method_span.clone(),
                            }),
                            args: new_args,
                        };
                    }
                    if let Some(mangled_fn) = self.instantiate_impl_method(
                        &mangled_ty,
                        &base_name,
                        &concrete_args,
                        mname,
                        m_gargs,
                        method_span,
                        true,
                        &new_args,
                        expected,
                        type_env,
                    ) {
                        let mut full_args = Vec::with_capacity(new_args.len() + 1);
                        full_args.push(new_recv);
                        full_args.extend(new_args);
                        return PrecResExpr::Call {
                            base: Box::new(PrecResExpr::Ref(AlphanumSpan::new(mangled_fn))),
                            args: full_args,
                        };
                    }
                    return PrecResExpr::Call {
                        base: Box::new(PrecResExpr::FieldAccess {
                            base: Box::new(new_recv),
                            field_name: method_span.clone(),
                        }),
                        args: new_args,
                    };
                }

                // 2. Associated function call: `Type::fn(args)`, `Type::<...>::fn(args)`,
                //    or `Type::fn::<...>(args)` (disambiguated from `Enum::Variant(payload)`).
                let assoc_call = match &**base {
                    PrecResExpr::Path { base: ty_base, member } => {
                        Some((ty_base.as_ref(), member, &[][..]))
                    }
                    PrecResExpr::Turbofish { base: inner, args: m_gargs } => match &**inner {
                        PrecResExpr::Path { base: ty_base, member } => {
                            Some((ty_base.as_ref(), member, m_gargs.as_slice()))
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((ty_base, member_span, m_gargs)) = assoc_call {
                    let new_ty_base = self.rewrite_expr(ty_base, None, type_env);
                    let mname = anumspan_to_str(member_span);
                    if let PrecResExpr::Ref(ty_span) = &new_ty_base {
                        let resolved_ty =
                            self.chase_type_alias(&PrecTypeExpr::Ident(ty_span.clone()));
                        if let PrecTypeExpr::Ident(rspan) = &resolved_ty {
                            let rname = anumspan_to_str(rspan).to_string();
                            if !self.is_enum_variant(&rname, mname)
                                && let Some((base_name, concrete_args)) =
                                    self.mono_origin.get(&rname).cloned()
                                && self.has_impl_method(&base_name, &concrete_args, mname)
                            {
                                let new_args: Vec<PrecResExpr> = args
                                    .iter()
                                    .map(|a| self.rewrite_expr(a, None, type_env))
                                    .collect();
                                if let Some(mangled_fn) = self.instantiate_impl_method(
                                    &rname,
                                    &base_name,
                                    &concrete_args,
                                    mname,
                                    m_gargs,
                                    member_span,
                                    false,
                                    &new_args,
                                    expected,
                                    type_env,
                                ) {
                                    return PrecResExpr::Call {
                                        base: Box::new(PrecResExpr::Ref(AlphanumSpan::new(
                                            mangled_fn,
                                        ))),
                                        args: new_args,
                                    };
                                }
                            }
                        }
                    }
                    let new_args: Vec<PrecResExpr> = args
                        .iter()
                        .map(|a| self.rewrite_expr(a, None, type_env))
                        .collect();
                    return PrecResExpr::Call {
                        base: Box::new(PrecResExpr::Path {
                            base: Box::new(new_ty_base),
                            member: member_span.clone(),
                        }),
                        args: new_args,
                    };
                }

                // 3. Bare generic `fun` calls `f(a, b)` without turbofish:
                //    infer generic arguments from argument types + expected return type.
                if let PrecResExpr::Ref(callee) = &**base {
                    let cname = anumspan_to_str(callee);
                    if let Some(GenericTemplate::Func(ftmpl)) = self.templates.get(cname).cloned() {
                        let rewritten_args: Vec<PrecResExpr> = args
                            .iter()
                            .map(|a| self.rewrite_expr(a, None, type_env))
                            .collect();
                        if let Some(mangled) = self.infer_and_instantiate_func(
                            &ftmpl,
                            callee,
                            &rewritten_args,
                            expected,
                            type_env,
                        ) {
                            return PrecResExpr::Call {
                                base: Box::new(PrecResExpr::Ref(AlphanumSpan::new(mangled))),
                                args: rewritten_args,
                            };
                        }
                        return PrecResExpr::Call {
                            base: base.clone(),
                            args: rewritten_args,
                        };
                    }
                    if let Some(GenericTemplate::Struct(_)) = self.templates.get(cname) {
                        self.sink.push(
                            Diag::error(
                                self.sink.span_of(callee),
                                format!(
                                    "`{}` is a generic struct and needs explicit arguments here",
                                    cname
                                ),
                            )
                            .with_note(format!("write `{}::<...>(..)`", cname)),
                        );
                    }
                }
                let new_base = self.rewrite_expr(base, None, type_env);
                let new_args: Vec<PrecResExpr> = args
                    .iter()
                    .map(|a| self.rewrite_expr(a, None, type_env))
                    .collect();
                PrecResExpr::Call {
                    base: Box::new(new_base),
                    args: new_args,
                }
            }
            PrecResExpr::FieldAccess { base, field_name } => PrecResExpr::FieldAccess {
                base: Box::new(self.rewrite_expr(base, None, type_env)),
                field_name: field_name.clone(),
            },
            PrecResExpr::SubscriptAccess(sub) => {
                PrecResExpr::SubscriptAccess(Box::new(SubscriptAccess {
                    base: self.rewrite_expr(&sub.base, None, type_env),
                    index: self.rewrite_expr(&sub.index, None, type_env),
                }))
            }
            PrecResExpr::Splice(parts) => PrecResExpr::Splice(
                parts
                    .iter()
                    .map(|p| self.rewrite_expr(p, None, type_env))
                    .collect(),
            ),
            PrecResExpr::Span(sp) => PrecResExpr::Span(Box::new(AstSpan {
                left: self.rewrite_expr(&sp.left, None, type_env),
                right: self.rewrite_expr(&sp.right, None, type_env),
            })),
            PrecResExpr::StmtBlock(b) => {
                let mut components = b.components.clone();
                let mut env = type_env.clone();
                self.push_local_consts();
                self.rewrite_stmts(&mut components, expected, &mut env);
                self.pop_local_consts();
                PrecResExpr::StmtBlock(StmtBlock { components })
            }
            PrecResExpr::Ref(n) => {
                if let Some(val) = self.lookup_local_const(anumspan_to_str(n)) {
                    const_int_expr(val)
                } else {
                    expr.clone()
                }
            }
            PrecResExpr::Literal(_) | PrecResExpr::Builtin(_) | PrecResExpr::DotVariant(_) => {
                expr.clone()
            }
        }
    }

    fn lookup_enum_variant_payload(&self, enum_name: &str, variant: &str) -> Option<PrecTypeExpr> {
        let find_in = |list: &[EnumDecl]| {
            list.iter()
                .find(|e| anumspan_to_str(&e.name) == enum_name)
                .and_then(|e| {
                    e.variants
                        .iter()
                        .find(|v| anumspan_to_str(&v.name) == variant)
                        .and_then(|v| v.payload().cloned())
                })
        };
        find_in(&self.enums).or_else(|| find_in(&self.gen_enums))
    }

    /// Best-effort concrete `PrecTypeExpr` inference for an expression, used to
    /// infer generic arguments on `fun` calls without turbofish.
    fn guess_expr_type(
        &self,
        expr: &PrecResExpr,
        type_env: &HashMap<String, PrecTypeExpr>,
    ) -> Option<PrecTypeExpr> {
        match expr {
            PrecResExpr::Ref(n) => {
                let name = anumspan_to_str(n);
                if let Some(t) = type_env.get(name) {
                    return Some(t.clone());
                }
                if let Some((def, _)) = self.eval_syms.lookup_variant(name) {
                    return Some(PrecTypeExpr::Ident(AlphanumSpan::new(def.name.as_str())));
                }
                None
            }
            PrecResExpr::Literal(Literal::IntLiteral { width: Some(w), .. }) => {
                Some(PrecTypeExpr::Ident(AlphanumSpan::new(format!("u{}", w))))
            }
            PrecResExpr::Path { base, .. } => {
                if let PrecResExpr::Ref(enum_name) = &**base {
                    return Some(PrecTypeExpr::Ident(enum_name.clone()));
                }
                None
            }
            PrecResExpr::FieldAccess { base, field_name } => {
                let base_ty = self.chase_type_alias(&self.guess_expr_type(base, type_env)?);
                if let PrecTypeExpr::Ident(sname) = base_ty {
                    let s = anumspan_to_str(&sname);
                    let f = anumspan_to_str(field_name);
                    let lookup = |list: &[StructDecl]| {
                        list.iter()
                            .find(|d| anumspan_to_str(&d.name) == s)
                            .and_then(|d| {
                                d.fields
                                    .iter()
                                    .find(|fld| anumspan_to_str(&fld.name) == f)
                                    .map(|fld| fld.field_type.clone())
                            })
                    };
                    let lookup_state = |list: &[StateDecl]| {
                        list.iter()
                            .find(|d| anumspan_to_str(&d.name) == s)
                            .and_then(|d| {
                                d.fields
                                    .iter()
                                    .find(|fld| anumspan_to_str(&fld.name) == f)
                                    .map(|fld| fld.field_type.clone())
                            })
                    };
                    return lookup(&self.structs)
                        .or_else(|| lookup(&self.gen_structs))
                        .or_else(|| lookup_state(&self.states))
                        .or_else(|| lookup_state(&self.gen_states));
                }
                None
            }
            PrecResExpr::SubscriptAccess(sub) => {
                let base_ty = self.chase_type_alias(&self.guess_expr_type(&sub.base, type_env)?);
                match base_ty {
                    PrecTypeExpr::Array(elem, _) | PrecTypeExpr::MemArray { elem, .. } => {
                        Some(*elem)
                    }
                    _ => None,
                }
            }
            PrecResExpr::Call { base, args } => match &**base {
                PrecResExpr::FieldAccess { base: recv, field_name } => {
                    let recv_ty = self.chase_type_alias(&self.guess_expr_type(recv, type_env)?);
                    if let PrecTypeExpr::Ident(tname) = recv_ty {
                        let key = (
                            anumspan_to_str(&tname).to_string(),
                            anumspan_to_str(field_name).to_string(),
                        );
                        if let Some(rt) = self.state_method_ret_types.get(&key) {
                            return rt.clone();
                        }
                    }
                    None
                }
                PrecResExpr::Path { base: enum_base, .. } => {
                    if let PrecResExpr::Ref(enum_name) = &**enum_base {
                        return Some(PrecTypeExpr::Ident(enum_name.clone()));
                    }
                    None
                }
                PrecResExpr::Ref(name) => {
                    let n = anumspan_to_str(name);
                    if self.structs.iter().any(|s| anumspan_to_str(&s.name) == n)
                        || self
                            .gen_structs
                            .iter()
                            .any(|s| anumspan_to_str(&s.name) == n)
                    {
                        return Some(PrecTypeExpr::Ident(name.clone()));
                    }
                    if let Some((def, _)) = self.eval_syms.lookup_variant(n) {
                        return Some(PrecTypeExpr::Ident(AlphanumSpan::new(def.name.as_str())));
                    }
                    if let Some(rt) = self.method_ret_types.get(n) {
                        return rt.clone();
                    }
                    let lookup_fn = |list: &[FunctionDecl]| {
                        list.iter()
                            .find(|f| anumspan_to_str(&f.name) == n)
                            .and_then(|f| f.return_type.clone())
                    };
                    lookup_fn(&self.funcs).or_else(|| lookup_fn(&self.gen_funcs))
                }
                PrecResExpr::Builtin(crate::parse::BuiltinOp::BlockingRecieve)
                    if args.len() == 1 =>
                {
                    self.guess_expr_type(&args[0], type_env)
                }
                PrecResExpr::Builtin(crate::parse::BuiltinOp::Select) if args.len() == 3 => {
                    self.guess_expr_type(&args[1], type_env)
                        .or_else(|| self.guess_expr_type(&args[2], type_env))
                }
                PrecResExpr::Builtin(crate::parse::BuiltinOp::OneHotMux) if args.len() == 2 => {
                    let arr_ty =
                        self.chase_type_alias(&self.guess_expr_type(&args[1], type_env)?);
                    match arr_ty {
                        PrecTypeExpr::Array(elem, _) => Some(*elem),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn infer_and_instantiate_func(
        &mut self,
        ftmpl: &FunctionDecl,
        callee: &AlphanumSpan,
        args: &[PrecResExpr],
        expected: Option<&PrecTypeExpr>,
        type_env: &HashMap<String, PrecTypeExpr>,
    ) -> Option<String> {
        let fname = anumspan_to_str(&ftmpl.name).to_string();
        let kinds = self.param_kinds.get(&fname)?.clone();
        let mut bound: HashMap<String, MonoArg> = HashMap::new();

        // Collect input params (In and Inout) to align with actual `args`.
        let input_params: Vec<&PrecArgTupleEntry> = ftmpl
            .args
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.qualifier,
                    crate::lex::ArgTypeQualifier::In | crate::lex::ArgTypeQualifier::Inout
                )
            })
            .collect();

        for (param, actual) in input_params.iter().zip(args.iter()) {
            if let Some(actual_ty) = self.guess_expr_type(actual, type_env)
                && let Some(actual_mt) = self.canonicalize_type(&actual_ty, callee)
            {
                self.unify_pattern(&param.type_expr, &actual_mt, &mut bound);
            }
        }
        if let (Some(ret_pat), Some(exp_ty)) = (&ftmpl.return_type, expected)
            && let Some(exp_mt) = self.canonicalize_type(exp_ty, callee)
        {
            self.unify_pattern(ret_pat, &exp_mt, &mut bound);
        }

        let mut mono_args = Vec::with_capacity(ftmpl.generic_params.len());
        for (p, _) in ftmpl.generic_params.iter().zip(kinds.iter()) {
            let pname = anumspan_to_str(p);
            match bound.get(pname) {
                Some(a) => mono_args.push(a.clone()),
                None => {
                    let placeholder: Vec<&str> =
                        ftmpl.generic_params.iter().map(|_| "...").collect();
                    let mut d = Diag::error(
                        self.sink.span_of(callee),
                        format!(
                            "cannot infer generic parameter `{}` for `{}`",
                            pname, fname
                        ),
                    )
                    .with_note(format!(
                        "specify generic arguments explicitly with `{}::<{}>(..)`",
                        fname,
                        placeholder.join(", ")
                    ));
                    d = self.with_inst_trace(d);
                    self.sink.push(d);
                    return None;
                }
            }
        }
        self.instantiate_decl_with_mono(&fname, callee, mono_args)
    }

    fn unify_pattern(
        &self,
        pat: &PrecTypeExpr,
        concrete: &MonoType,
        bound: &mut HashMap<String, MonoArg>,
    ) {
        match pat {
            PrecTypeExpr::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => {
                bound
                    .entry(anumspan_to_str(s).to_string())
                    .or_insert_with(|| MonoArg::Type(concrete.clone()));
            }
            PrecTypeExpr::IntWidth { signed, width } => {
                let w = match (signed, concrete) {
                    (false, MonoType::UInt(w)) | (true, MonoType::SInt(w)) => Some(*w),
                    _ => None,
                };
                if let (Some(w), PrecResExpr::Ref(p)) = (w, &**width)
                    && is_generic_param_name(anumspan_to_str(p))
                {
                    bound
                        .entry(anumspan_to_str(p).to_string())
                        .or_insert(MonoArg::Const(w as u128));
                }
            }
            PrecTypeExpr::Array(pe, pl) => {
                if let MonoType::Array(ce, cn) = concrete {
                    self.unify_pattern(pe, ce, bound);
                    if let PrecResExpr::Ref(p) = pl
                        && is_generic_param_name(anumspan_to_str(p))
                    {
                        bound
                            .entry(anumspan_to_str(p).to_string())
                            .or_insert(MonoArg::Const(*cn as u128));
                    }
                }
            }
            PrecTypeExpr::Generic { name, args } => {
                // Reverse-lookup `concrete` if it is a known specialization of `name`.
                if let MonoType::Named(mangled) = concrete {
                    let tname = anumspan_to_str(name);
                    if let Some((_, spec_args)) = self
                        .instantiated
                        .iter()
                        .find(|((k, _), v)| k == tname && *v == mangled)
                        .map(|(k, _)| k)
                    {
                        for (pa, sa) in args.iter().zip(spec_args.iter()) {
                            match (pa, sa) {
                                (PrecGenericArg::Ident(s), _)
                                    if is_generic_param_name(anumspan_to_str(s)) =>
                                {
                                    bound
                                        .entry(anumspan_to_str(s).to_string())
                                        .or_insert_with(|| sa.clone());
                                }
                                (PrecGenericArg::Type(pt), MonoArg::Type(ct)) => {
                                    self.unify_pattern(pt, ct, bound);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // ---- Step 5: `impl` block matching, method & associated const lowering

    fn chase_type_alias(&self, ty: &PrecTypeExpr) -> PrecTypeExpr {
        let mut cur = ty.clone();
        let mut seen = HashSet::new();
        while let PrecTypeExpr::Ident(span) = &cur {
            let name = anumspan_to_str(span).to_string();
            if !seen.insert(name.clone()) {
                break;
            }
            if let Some(next) = self.alias_exprs.get(&name) {
                cur = next.clone();
            } else {
                break;
            }
        }
        cur
    }

    fn is_enum_variant(&self, enum_name: &str, variant: &str) -> bool {
        let check = |list: &[EnumDecl]| {
            list.iter().any(|e| {
                anumspan_to_str(&e.name) == enum_name
                    && e.variants.iter().any(|v| anumspan_to_str(&v.name) == variant)
            })
        };
        check(&self.enums) || check(&self.gen_enums)
    }

    fn match_impl_target(
        &mut self,
        im: &ImplBlock,
        base_name: &str,
        concrete_args: &[MonoArg],
        at: &AlphanumSpan,
    ) -> Option<(HashMap<String, MonoArg>, usize)> {
        if im.target_name != base_name || im.target_args.len() != concrete_args.len() {
            return None;
        }
        let kinds = self.param_kinds.get(base_name).cloned().unwrap_or_default();
        let mut bound: HashMap<String, MonoArg> = HashMap::new();
        let mut specificity = 0usize;
        for (ix, (pat, actual)) in im.target_args.iter().zip(concrete_args.iter()).enumerate() {
            if let PrecGenericArg::Ident(sp) = pat
                && is_generic_param_name(anumspan_to_str(sp))
            {
                let pname = anumspan_to_str(sp).to_string();
                if let Some(prev) = bound.get(&pname) {
                    if prev != actual {
                        return None;
                    }
                } else {
                    bound.insert(pname, actual.clone());
                }
            } else {
                let kind = kinds.get(ix).copied().unwrap_or(ParamKind::Type);
                let expected_arg = match kind {
                    ParamKind::Type => {
                        let texpr = match pat {
                            PrecGenericArg::Type(t) => t.clone(),
                            PrecGenericArg::Ident(s) => PrecTypeExpr::Ident(s.clone()),
                            PrecGenericArg::Const(_) => return None,
                        };
                        MonoArg::Type(self.canonicalize_type(&texpr, at)?)
                    }
                    ParamKind::Const => {
                        let expr = match pat {
                            PrecGenericArg::Const(e) => e.clone(),
                            PrecGenericArg::Ident(s) => PrecResExpr::Ref(s.clone()),
                            PrecGenericArg::Type(_) => return None,
                        };
                        let empty = HashMap::new();
                        let rw = self.rewrite_expr(&expr, None, &empty);
                        let val = const_eval_with(&rw, &self.eval_syms).ok()?;
                        MonoArg::Const(val)
                    }
                };
                if expected_arg != *actual {
                    return None;
                }
                specificity += 1;
            }
        }
        Some((bound, specificity))
    }

    fn has_impl_method(&mut self, base_name: &str, concrete_args: &[MonoArg], mname: &str) -> bool {
        let impls = self.impls.clone();
        let dummy = AlphanumSpan::new(mname);
        for im in &impls {
            if self
                .match_impl_target(im, base_name, concrete_args, &dummy)
                .is_none()
            {
                continue;
            }
            for item in &im.decl.items {
                if let ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } = item
                    && anumspan_to_str(&decl.name) == mname
                {
                    return true;
                }
            }
        }
        false
    }

    fn find_impl_method(
        &mut self,
        base_name: &str,
        concrete_args: &[MonoArg],
        mname: &str,
        at: &AlphanumSpan,
    ) -> Option<(usize, usize, HashMap<String, MonoArg>)> {
        let impls = self.impls.clone();
        let mut best: Option<(usize, usize, HashMap<String, MonoArg>, usize)> = None;
        let mut ambiguous = false;
        for (im_idx, im) in impls.iter().enumerate() {
            let Some((bound, spec)) = self.match_impl_target(im, base_name, concrete_args, at)
            else {
                continue;
            };
            for (item_idx, item) in im.decl.items.iter().enumerate() {
                if let ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } = item
                    && anumspan_to_str(&decl.name) == mname
                {
                    match &best {
                        None => best = Some((im_idx, item_idx, bound.clone(), spec)),
                        Some((_, _, _, prev_spec)) if spec > *prev_spec => {
                            best = Some((im_idx, item_idx, bound.clone(), spec));
                            ambiguous = false;
                        }
                        Some((_, _, _, prev_spec)) if spec == *prev_spec => {
                            ambiguous = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        if ambiguous {
            self.sink.err_at(
                at,
                format!(
                    "method `{}` is defined in more than one equally specific `impl` for `{}`",
                    mname, base_name
                ),
            );
            return None;
        }
        best.map(|(i, j, b, _)| (i, j, b))
    }

    fn find_impl_const(
        &mut self,
        base_name: &str,
        concrete_args: &[MonoArg],
        cname: &str,
        at: &AlphanumSpan,
    ) -> Option<(usize, usize, HashMap<String, MonoArg>)> {
        let impls = self.impls.clone();
        let mut best: Option<(usize, usize, HashMap<String, MonoArg>, usize)> = None;
        let mut ambiguous = false;
        for (im_idx, im) in impls.iter().enumerate() {
            let Some((bound, spec)) = self.match_impl_target(im, base_name, concrete_args, at)
            else {
                continue;
            };
            for (item_idx, item) in im.decl.items.iter().enumerate() {
                if let ImplItem::Const(c) = item
                    && anumspan_to_str(&c.name) == cname
                {
                    match &best {
                        None => best = Some((im_idx, item_idx, bound.clone(), spec)),
                        Some((_, _, _, prev_spec)) if spec > *prev_spec => {
                            best = Some((im_idx, item_idx, bound.clone(), spec));
                            ambiguous = false;
                        }
                        Some((_, _, _, prev_spec)) if spec == *prev_spec => {
                            ambiguous = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        if ambiguous {
            self.sink.err_at(
                at,
                format!(
                    "associated const `{}` is defined in more than one `impl` for `{}`",
                    cname, base_name
                ),
            );
            return None;
        }
        best.map(|(i, j, b, _)| (i, j, b))
    }

    fn build_subst_from_map(
        bound: &HashMap<String, MonoArg>,
    ) -> (HashMap<String, PrecTypeExpr>, HashMap<String, PrecResExpr>) {
        let mut ty_map = HashMap::new();
        let mut const_map = HashMap::new();
        for (k, v) in bound {
            match v {
                MonoArg::Type(mt) => {
                    ty_map.insert(k.clone(), mt.to_type_expr());
                }
                MonoArg::Const(val) => {
                    const_map.insert(k.clone(), const_int_expr(*val));
                }
            }
        }
        (ty_map, const_map)
    }

    fn try_instantiate_assoc_const(
        &mut self,
        mangled_ty: &str,
        base_name: &str,
        concrete_args: &[MonoArg],
        cname: &str,
        at: &AlphanumSpan,
    ) -> Option<String> {
        let key = (mangled_ty.to_string(), cname.to_string());
        if let Some(existing) = self.instantiated_assoc_consts.get(&key) {
            return Some(existing.clone());
        }
        let (im_idx, item_idx, bound) = self.find_impl_const(base_name, concrete_args, cname, at)?;
        let cdecl = match &self.impls[im_idx].decl.items[item_idx] {
            ImplItem::Const(c) => c.clone(),
            _ => return None,
        };
        let mangled = self.allocate_mangled_name(&format!("{}__{}", mangled_ty, cname), &[]);
        self.instantiated_assoc_consts.insert(key, mangled.clone());

        let (ty_map, const_map) = Self::build_subst_from_map(&bound);
        let subst_val = subst_expr(&cdecl.value, &ty_map, &const_map);
        let empty = HashMap::new();
        let rw_val = self.rewrite_expr(&subst_val, None, &empty);
        self.gen_consts.push(ConstDecl {
            name: AlphanumSpan::new(mangled.as_str()),
            value: rw_val,
        });
        self.refresh_eval_syms();
        Some(mangled)
    }

    #[allow(clippy::too_many_arguments)]
    fn instantiate_impl_method(
        &mut self,
        mangled_ty: &str,
        base_name: &str,
        concrete_args: &[MonoArg],
        mname: &str,
        method_gargs: &[PrecGenericArg],
        at: &AlphanumSpan,
        via_dot: bool,
        call_args: &[PrecResExpr],
        expected: Option<&PrecTypeExpr>,
        type_env: &HashMap<String, PrecTypeExpr>,
    ) -> Option<String> {
        let Some((im_idx, item_idx, mut bound)) =
            self.find_impl_method(base_name, concrete_args, mname, at)
        else {
            self.sink.err_at(
                at,
                format!("no method `{}` found on `{}`", mname, base_name),
            );
            return None;
        };

        let (receiver, method_decl) = match &self.impls[im_idx].decl.items[item_idx] {
            ImplItem::Fun { receiver, decl } => (receiver.clone(), decl.clone()),
            _ => return None,
        };

        if via_dot && receiver.is_none() {
            self.sink.push(
                Diag::error(
                    self.sink.span_of(at),
                    format!(
                        "`{}` is an associated function on `{}` (no `self` parameter)",
                        mname, base_name
                    ),
                )
                .with_note(format!("call it as `{}::{}(..)`", base_name, mname)),
            );
            return None;
        }

        // Resolve any method-level generic parameters (`fun foo<`U>(...)`).
        let mut method_mono_args: Vec<MonoArg> = Vec::new();
        if !method_decl.generic_params.is_empty() {
            let mkinds = infer_local_func_param_kinds(&method_decl, &bound);
            if !method_gargs.is_empty() {
                if method_gargs.len() != method_decl.generic_params.len() {
                    self.sink.err_at(
                        at,
                        format!(
                            "method `{}` expects {} generic argument(s), found {}",
                            mname,
                            method_decl.generic_params.len(),
                            method_gargs.len()
                        ),
                    );
                    return None;
                }
                for (ix, (arg, &kind)) in method_gargs.iter().zip(mkinds.iter()).enumerate() {
                    let ma = match kind {
                        ParamKind::Type => {
                            let te = match arg {
                                PrecGenericArg::Type(t) => t.clone(),
                                PrecGenericArg::Ident(s) => PrecTypeExpr::Ident(s.clone()),
                                PrecGenericArg::Const(_) => {
                                    self.sink.err_at(
                                        at,
                                        format!(
                                            "generic argument {} of method `{}` must be a type",
                                            ix + 1,
                                            mname
                                        ),
                                    );
                                    return None;
                                }
                            };
                            MonoArg::Type(self.canonicalize_type(&te, at)?)
                        }
                        ParamKind::Const => {
                            let ex = match arg {
                                PrecGenericArg::Const(e) => e.clone(),
                                PrecGenericArg::Ident(s) => PrecResExpr::Ref(s.clone()),
                                PrecGenericArg::Type(_) => {
                                    self.sink.err_at(
                                        at,
                                        format!(
                                            "generic argument {} of method `{}` must be a constant integer",
                                            ix + 1,
                                            mname
                                        ),
                                    );
                                    return None;
                                }
                            };
                            let empty = HashMap::new();
                            let rw = self.rewrite_expr(&ex, None, &empty);
                            match const_eval_with(&rw, &self.eval_syms) {
                                Ok(v) => MonoArg::Const(v),
                                Err(e) => {
                                    self.sink.err_at(
                                        at,
                                        format!(
                                            "generic argument {} of method `{}` {}",
                                            ix + 1,
                                            mname,
                                            e.reason()
                                        ),
                                    );
                                    return None;
                                }
                            }
                        }
                    };
                    bound.insert(
                        anumspan_to_str(&method_decl.generic_params[ix]).to_string(),
                        ma.clone(),
                    );
                    method_mono_args.push(ma);
                }
            } else {
                // Attempt inference from arguments & expected return type.
                let (ty_map0, const_map0) = Self::build_subst_from_map(&bound);
                let mut tmp_decl = method_decl.clone();
                subst_func(&mut tmp_decl, &ty_map0, &const_map0);
                let mut inferred: HashMap<String, MonoArg> = HashMap::new();
                let input_params: Vec<&PrecArgTupleEntry> = tmp_decl
                    .args
                    .entries
                    .iter()
                    .filter(|e| {
                        matches!(e.qualifier, ArgTypeQualifier::In | ArgTypeQualifier::Inout)
                    })
                    .collect();
                let arg_slice = if !via_dot && receiver.is_some() && !call_args.is_empty() {
                    &call_args[1..]
                } else {
                    call_args
                };
                for (param, actual) in input_params.iter().zip(arg_slice.iter()) {
                    if let Some(actual_ty) = self.guess_expr_type(actual, type_env)
                        && let Some(actual_mt) = self.canonicalize_type(&actual_ty, at)
                    {
                        self.unify_pattern(&param.type_expr, &actual_mt, &mut inferred);
                    }
                }
                if let (Some(ret_pat), Some(exp_ty)) = (&tmp_decl.return_type, expected)
                    && let Some(exp_mt) = self.canonicalize_type(exp_ty, at)
                {
                    self.unify_pattern(ret_pat, &exp_mt, &mut inferred);
                }
                for p in &method_decl.generic_params {
                    let pname = anumspan_to_str(p);
                    match inferred.get(pname) {
                        Some(ma) => {
                            bound.insert(pname.to_string(), ma.clone());
                            method_mono_args.push(ma.clone());
                        }
                        None => {
                            self.sink.err_at(
                                at,
                                format!(
                                    "cannot infer generic parameter `{}` for method `{}`; specify `::<...>`",
                                    pname, mname
                                ),
                            );
                            return None;
                        }
                    }
                }
            }
        } else if !method_gargs.is_empty() {
            self.sink.err_at(
                at,
                format!("method `{}` is not generic and takes no `::<...>` arguments", mname),
            );
            return None;
        }

        let key = (
            mangled_ty.to_string(),
            mname.to_string(),
            method_mono_args.clone(),
        );
        if let Some(existing) = self.instantiated_methods.get(&key) {
            return Some(existing.clone());
        }

        let disp = format!("{}::{}", mangled_ty, mname);
        if self.inst_stack.len() >= MAX_MONO_DEPTH {
            let mut d = Diag::error(
                self.sink.span_of(at),
                format!(
                    "generic instantiation depth limit ({}) exceeded on `{}`",
                    MAX_MONO_DEPTH, disp
                ),
            );
            d = self.with_inst_trace(d);
            self.sink.push(d);
            return None;
        }

        let mangled_fn =
            self.allocate_mangled_name(&format!("{}__{}", mangled_ty, mname), &method_mono_args);
        self.instantiated_methods.insert(key, mangled_fn.clone());

        // Materialize associated consts from this `impl` so unqualified references
        // inside the method body resolve cleanly.
        let mut assoc_consts: HashMap<String, String> = HashMap::new();
        let impl_consts: Vec<String> = self.impls[im_idx]
            .decl
            .items
            .iter()
            .filter_map(|it| match it {
                ImplItem::Const(c) => Some(anumspan_to_str(&c.name).to_string()),
                _ => None,
            })
            .collect();
        for cname in impl_consts {
            if let Some(mc) =
                self.try_instantiate_assoc_const(mangled_ty, base_name, concrete_args, &cname, at)
            {
                assoc_consts.insert(cname, mc);
            }
        }

        let (ty_map, const_map) = Self::build_subst_from_map(&bound);
        let mut inst_fn = method_decl;
        inst_fn.name = AlphanumSpan::new(mangled_fn.as_str());
        inst_fn.generic_params.clear();
        subst_func(&mut inst_fn, &ty_map, &const_map);

        // Prepend `self` parameter when receiver is present.
        if let Some(recv) = receiver {
            let (self_span, qual) = match recv {
                SelfReceiver::Value(sp) => (sp, ArgTypeQualifier::In),
                SelfReceiver::Inout(sp) => (sp, ArgTypeQualifier::Inout),
            };
            inst_fn.args.entries.insert(
                0,
                PrecArgTupleEntry {
                    arg_name: self_span,
                    qualifier: qual,
                    type_expr: PrecTypeExpr::Ident(AlphanumSpan::new(mangled_ty)),
                    default: None,
                },
            );
        }

        if !assoc_consts.is_empty() {
            rewrite_assoc_const_refs_in_func(&mut inst_fn, &assoc_consts);
        }

        self.inst_stack.push(disp);
        self.rewrite_arg_tuple(&mut inst_fn.args);
        if let Some(rt) = &inst_fn.return_type {
            inst_fn.return_type = Some(self.rewrite_type(rt));
        }
        // Record return type BEFORE rewriting body so chained & mutual calls
        // can resolve the return type immediately.
        self.method_ret_types
            .insert(mangled_fn.clone(), inst_fn.return_type.clone());
        let mut body_env = HashMap::new();
        self.push_local_consts();
        for a in &inst_fn.args.entries {
            let n = anumspan_to_str(&a.arg_name).to_string();
            self.shadow_local_const(&n);
            body_env.insert(n, a.type_expr.clone());
        }
        let ret_ty = inst_fn.return_type.clone();
        self.rewrite_stmts(&mut inst_fn.body, ret_ty.as_ref(), &mut body_env);
        self.pop_local_consts();
        self.gen_funcs.push(inst_fn);
        self.inst_stack.pop();

        Some(mangled_fn)
    }

    #[allow(clippy::too_many_arguments)]
    fn instantiate_state_method(
        &mut self,
        mangled_state: &str,
        base_name: &str,
        concrete_args: &[MonoArg],
        mname: &str,
        method_gargs: &[PrecGenericArg],
        at: &AlphanumSpan,
        call_args: &[PrecResExpr],
        expected: Option<&PrecTypeExpr>,
        type_env: &HashMap<String, PrecTypeExpr>,
    ) -> Option<String> {
        let Some((im_idx, item_idx, mut bound)) =
            self.find_impl_method(base_name, concrete_args, mname, at)
        else {
            self.sink.err_at(
                at,
                format!("no method `{}` found on state `{}`", mname, base_name),
            );
            return None;
        };

        let (is_proc, receiver, method_decl) = match &self.impls[im_idx].decl.items[item_idx] {
            ImplItem::Fun { receiver, decl } => (false, receiver.clone(), decl.clone()),
            ImplItem::Proc { receiver, decl } => (true, receiver.clone(), decl.clone()),
            ImplItem::Const(_) => return None,
        };

        if receiver.is_none() {
            self.sink.push(
                Diag::error(
                    self.sink.span_of(at),
                    format!(
                        "`{}` on `state {}` has no `self` receiver and cannot be called with `.`",
                        mname, base_name
                    ),
                )
                .with_note("state methods must take `self` or `inout self`"),
            );
            return None;
        }

        // Resolve any method-level generic parameters (`fun foo<`U>(self, ...)`).
        let mut method_mono_args: Vec<MonoArg> = Vec::new();
        if !method_decl.generic_params.is_empty() {
            let mkinds = infer_local_func_param_kinds(&method_decl, &bound);
            if !method_gargs.is_empty() {
                if method_gargs.len() != method_decl.generic_params.len() {
                    self.sink.err_at(
                        at,
                        format!(
                            "method `{}` expects {} generic argument(s), found {}",
                            mname,
                            method_decl.generic_params.len(),
                            method_gargs.len()
                        ),
                    );
                    return None;
                }
                for (ix, (arg, &kind)) in method_gargs.iter().zip(mkinds.iter()).enumerate() {
                    let ma = match kind {
                        ParamKind::Type => {
                            let te = match arg {
                                PrecGenericArg::Type(t) => t.clone(),
                                PrecGenericArg::Ident(s) => PrecTypeExpr::Ident(s.clone()),
                                PrecGenericArg::Const(_) => {
                                    self.sink.err_at(
                                        at,
                                        format!(
                                            "generic argument {} of method `{}` must be a type",
                                            ix + 1,
                                            mname
                                        ),
                                    );
                                    return None;
                                }
                            };
                            MonoArg::Type(self.canonicalize_type(&te, at)?)
                        }
                        ParamKind::Const => {
                            let ex = match arg {
                                PrecGenericArg::Const(e) => e.clone(),
                                PrecGenericArg::Ident(s) => PrecResExpr::Ref(s.clone()),
                                PrecGenericArg::Type(_) => {
                                    self.sink.err_at(
                                        at,
                                        format!(
                                            "generic argument {} of method `{}` must be a constant integer",
                                            ix + 1,
                                            mname
                                        ),
                                    );
                                    return None;
                                }
                            };
                            let empty = HashMap::new();
                            let rw = self.rewrite_expr(&ex, None, &empty);
                            match const_eval_with(&rw, &self.eval_syms) {
                                Ok(v) => MonoArg::Const(v),
                                Err(e) => {
                                    self.sink.err_at(
                                        at,
                                        format!(
                                            "generic argument {} of method `{}` {}",
                                            ix + 1,
                                            mname,
                                            e.reason()
                                        ),
                                    );
                                    return None;
                                }
                            }
                        }
                    };
                    bound.insert(
                        anumspan_to_str(&method_decl.generic_params[ix]).to_string(),
                        ma.clone(),
                    );
                    method_mono_args.push(ma);
                }
            } else {
                let (ty_map0, const_map0) = Self::build_subst_from_map(&bound);
                let mut tmp_decl = method_decl.clone();
                subst_func(&mut tmp_decl, &ty_map0, &const_map0);
                let mut inferred: HashMap<String, MonoArg> = HashMap::new();
                let input_params: Vec<&PrecArgTupleEntry> = tmp_decl
                    .args
                    .entries
                    .iter()
                    .filter(|e| {
                        matches!(e.qualifier, ArgTypeQualifier::In | ArgTypeQualifier::Inout)
                    })
                    .collect();
                for (param, actual) in input_params.iter().zip(call_args.iter()) {
                    if let Some(actual_ty) = self.guess_expr_type(actual, type_env)
                        && let Some(actual_mt) = self.canonicalize_type(&actual_ty, at)
                    {
                        self.unify_pattern(&param.type_expr, &actual_mt, &mut inferred);
                    }
                }
                if let (Some(ret_pat), Some(exp_ty)) = (&tmp_decl.return_type, expected)
                    && let Some(exp_mt) = self.canonicalize_type(exp_ty, at)
                {
                    self.unify_pattern(ret_pat, &exp_mt, &mut inferred);
                }
                for p in &method_decl.generic_params {
                    let pname = anumspan_to_str(p);
                    match inferred.get(pname) {
                        Some(ma) => {
                            bound.insert(pname.to_string(), ma.clone());
                            method_mono_args.push(ma.clone());
                        }
                        None => {
                            self.sink.err_at(
                                at,
                                format!(
                                    "cannot infer generic parameter `{}` for method `{}`; specify `::<...>`",
                                    pname, mname
                                ),
                            );
                            return None;
                        }
                    }
                }
            }
        } else if !method_gargs.is_empty() {
            self.sink.err_at(
                at,
                format!(
                    "method `{}` is not generic and takes no `::<...>` arguments",
                    mname
                ),
            );
            return None;
        }

        let key = (
            mangled_state.to_string(),
            mname.to_string(),
            method_mono_args.clone(),
        );
        if let Some(existing) = self.instantiated_state_methods.get(&key) {
            return Some(existing.clone());
        }

        let effective_name = if method_mono_args.is_empty() {
            mname.to_string()
        } else {
            let suffix: Vec<String> = method_mono_args.iter().map(|a| a.mangle()).collect();
            format!("{}__{}", mname, suffix.join("__"))
        };
        self.instantiated_state_methods
            .insert(key, effective_name.clone());

        let disp = format!("{}::{}", mangled_state, effective_name);
        if self.inst_stack.len() >= MAX_MONO_DEPTH {
            let mut d = Diag::error(
                self.sink.span_of(at),
                format!(
                    "generic instantiation depth limit ({}) exceeded on `{}`",
                    MAX_MONO_DEPTH, disp
                ),
            );
            d = self.with_inst_trace(d);
            self.sink.push(d);
            return None;
        }

        // Materialize associated consts on this `impl`.
        let mut assoc_consts: HashMap<String, String> = HashMap::new();
        let impl_consts: Vec<String> = self.impls[im_idx]
            .decl
            .items
            .iter()
            .filter_map(|it| match it {
                ImplItem::Const(c) => Some(anumspan_to_str(&c.name).to_string()),
                _ => None,
            })
            .collect();
        for cname in impl_consts {
            if let Some(mc) = self.try_instantiate_assoc_const(
                mangled_state,
                base_name,
                concrete_args,
                &cname,
                at,
            ) {
                assoc_consts.insert(cname, mc);
            }
        }

        let (ty_map, const_map) = Self::build_subst_from_map(&bound);
        let mut inst_fn = method_decl;
        inst_fn.generic_params.clear();
        subst_func(&mut inst_fn, &ty_map, &const_map);
        if !assoc_consts.is_empty() {
            rewrite_assoc_const_refs_in_func(&mut inst_fn, &assoc_consts);
        }

        self.inst_stack.push(disp);
        self.rewrite_arg_tuple(&mut inst_fn.args);
        if let Some(rt) = &inst_fn.return_type {
            inst_fn.return_type = Some(self.rewrite_type(rt));
        }
        self.state_method_ret_types.insert(
            (mangled_state.to_string(), effective_name.clone()),
            inst_fn.return_type.clone(),
        );
        let mut body_env = HashMap::new();
        self.push_local_consts();
        body_env.insert(
            "self".to_string(),
            PrecTypeExpr::Ident(AlphanumSpan::new(mangled_state)),
        );
        for a in &inst_fn.args.entries {
            let n = anumspan_to_str(&a.arg_name).to_string();
            self.shadow_local_const(&n);
            body_env.insert(n, a.type_expr.clone());
        }
        let ret_ty = inst_fn.return_type.clone();
        self.rewrite_stmts(&mut inst_fn.body, ret_ty.as_ref(), &mut body_env);
        self.pop_local_consts();
        self.gen_state_methods.push(ConcreteStateMethod {
            state_name: mangled_state.to_string(),
            method_name: effective_name.clone(),
            is_proc,
            receiver,
            decl: inst_fn,
        });
        self.inst_stack.pop();

        Some(effective_name)
    }

    /// Enforces value vs. storage separation: `state` containers are hardware
    /// storage and cannot appear inside value types (`struct`, `enum`, arrays),
    /// pipes (`buffer`/`wire`), or `fun` parameters/return values.
    fn check_state_value_separation(&mut self) {
        if self.state_names.is_empty() {
            return;
        }
        let state_names = self.state_names.clone();
        let alias_exprs = self.alias_exprs.clone();

        fn chase<'c>(
            ty: &'c PrecTypeExpr,
            aliases: &'c HashMap<String, PrecTypeExpr>,
        ) -> PrecTypeExpr {
            let mut cur = ty.clone();
            let mut seen = HashSet::new();
            while let PrecTypeExpr::Ident(s) = &cur {
                let n = anumspan_to_str(s).to_string();
                if !seen.insert(n.clone()) {
                    break;
                }
                if let Some(next) = aliases.get(&n) {
                    cur = next.clone();
                } else {
                    break;
                }
            }
            cur
        }

        fn contains_state(
            ty: &PrecTypeExpr,
            state_names: &HashSet<String>,
            aliases: &HashMap<String, PrecTypeExpr>,
        ) -> Option<String> {
            let cur = chase(ty, aliases);
            match &cur {
                PrecTypeExpr::Ident(s) => {
                    let n = anumspan_to_str(s);
                    if state_names.contains(n) {
                        Some(n.to_string())
                    } else {
                        None
                    }
                }
                PrecTypeExpr::Array(e, _) | PrecTypeExpr::MemArray { elem: e, .. } => {
                    contains_state(e, state_names, aliases)
                }
                _ => None,
            }
        }

        let mut refuse = |span: &AlphanumSpan, st_name: &str, where_ctx: &str| {
            self.sink.push(
                Diag::error(
                    self.sink.span_of(span),
                    format!(
                        "`{}` is a `state` container and cannot be used in {}",
                        st_name, where_ctx
                    ),
                )
                .with_note(
                    "a `state` holds persistent storage (registers/RAM); declare it directly as a `var` at the top of a `process`, `sequence`, or enclosing `state`",
                ),
            );
        };

        for s in self.structs.iter().chain(self.gen_structs.iter()) {
            for f in &s.fields {
                if let Some(st) = contains_state(&f.field_type, &state_names, &alias_exprs) {
                    refuse(&f.name, &st, "a `struct` field");
                }
            }
        }
        for e in self.enums.iter().chain(self.gen_enums.iter()) {
            for v in &e.variants {
                if let Some(EnumVariantValueKind::Datatype(t)) = &v.value
                    && let Some(st) = contains_state(t, &state_names, &alias_exprs)
                {
                    refuse(&v.name, &st, "an `enum` payload");
                }
            }
        }
        for st_decl in self.states.iter().chain(self.gen_states.iter()) {
            for f in &st_decl.fields {
                let cur = chase(&f.field_type, &alias_exprs);
                if let PrecTypeExpr::Array(elem, _) | PrecTypeExpr::MemArray { elem, .. } = &cur
                    && let Some(st) = contains_state(elem, &state_names, &alias_exprs)
                {
                    refuse(&f.name, &st, "an array element");
                }
            }
        }
        for f in self.funcs.iter().chain(self.gen_funcs.iter()) {
            for a in &f.args.entries {
                if let Some(st) = contains_state(&a.type_expr, &state_names, &alias_exprs) {
                    refuse(&a.arg_name, &st, "a `fun` parameter");
                }
            }
            if let Some(rt) = &f.return_type
                && let Some(st) = contains_state(rt, &state_names, &alias_exprs)
            {
                refuse(&f.name, &st, "a `fun` return type");
            }
        }
        for sm in &self.gen_state_methods {
            for a in &sm.decl.args.entries {
                if let Some(st) = contains_state(&a.type_expr, &state_names, &alias_exprs) {
                    refuse(&a.arg_name, &st, "a method parameter");
                }
            }
            if let Some(rt) = &sm.decl.return_type
                && let Some(st) = contains_state(rt, &state_names, &alias_exprs)
            {
                refuse(&sm.decl.name, &st, "a method return type");
            }
        }
        for p in self.procs.iter().chain(self.gen_procs.iter()) {
            for a in &p.args.entries {
                if let Some(st) = contains_state(&a.type_expr, &state_names, &alias_exprs) {
                    refuse(&a.arg_name, &st, "a `process` pipe/parameter");
                }
            }
        }
        for sq in self.seqs.iter().chain(self.gen_seqs.iter()) {
            for a in &sq.args.entries {
                if let Some(st) = contains_state(&a.type_expr, &state_names, &alias_exprs) {
                    refuse(&a.arg_name, &st, "a `sequence` pipe/parameter");
                }
            }
        }
        for g in self.graphs.iter().chain(self.gen_graphs.iter()) {
            for a in &g.args.entries {
                if let Some(st) = contains_state(&a.type_expr, &state_names, &alias_exprs) {
                    refuse(&a.arg_name, &st, "a `graph` pipe");
                }
            }
            for item in &g.body {
                if let GraphStmt::Pipe(pipe) = item
                    && let Some(st) = contains_state(&pipe.ty, &state_names, &alias_exprs)
                {
                    refuse(&pipe.name, &st, "a `graph` `buffer` pipe");
                }
            }
        }
        for ext in &self.externs {
            for a in &ext.args.entries {
                if let Some(st) = contains_state(&a.type_expr, &state_names, &alias_exprs) {
                    refuse(&a.arg_name, &st, "an `extern` pipe");
                }
            }
        }
    }
}

fn collect_backticks_ty(ty: &PrecTypeExpr, out: &mut Vec<AlphanumSpan>) {
    match ty {
        PrecTypeExpr::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => out.push(s.clone()),
        PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
            collect_backticks_ty(e, out);
            collect_backticks_expr(l, out);
        }
        PrecTypeExpr::IntWidth { width, .. } => collect_backticks_expr(width, out),
        PrecTypeExpr::Generic { args, .. } => {
            for a in args {
                collect_backticks_garg(a, out);
            }
        }
        PrecTypeExpr::Ident(_) => {}
    }
}

fn collect_backticks_garg(arg: &PrecGenericArg, out: &mut Vec<AlphanumSpan>) {
    match arg {
        PrecGenericArg::Type(t) => collect_backticks_ty(t, out),
        PrecGenericArg::Const(e) => collect_backticks_expr(e, out),
        PrecGenericArg::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => {
            out.push(s.clone())
        }
        PrecGenericArg::Ident(_) => {}
    }
}

fn collect_backticks_expr(expr: &PrecResExpr, out: &mut Vec<AlphanumSpan>) {
    match expr {
        PrecResExpr::Ref(s) if is_generic_param_name(anumspan_to_str(s)) => out.push(s.clone()),
        PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
            collect_backticks_expr(base, out)
        }
        PrecResExpr::Turbofish { base, args } => {
            collect_backticks_expr(base, out);
            for a in args {
                collect_backticks_garg(a, out);
            }
        }
        PrecResExpr::Call { base, args } => {
            collect_backticks_expr(base, out);
            for a in args {
                collect_backticks_expr(a, out);
            }
        }
        PrecResExpr::SubscriptAccess(s) => {
            collect_backticks_expr(&s.base, out);
            collect_backticks_expr(&s.index, out);
        }
        PrecResExpr::Splice(ps) => {
            for p in ps {
                collect_backticks_expr(p, out);
            }
        }
        PrecResExpr::Span(sp) => {
            collect_backticks_expr(&sp.left, out);
            collect_backticks_expr(&sp.right, out);
        }
        PrecResExpr::WidthOf(t) => collect_backticks_ty(t, out),
        PrecResExpr::TryCast { ty, arg } => {
            collect_backticks_ty(ty, out);
            collect_backticks_expr(arg, out);
        }
        _ => {}
    }
}

fn check_ty_backticks_scoped(
    ty: &PrecTypeExpr,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match ty {
        PrecTypeExpr::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => {
            let pname = anumspan_to_str(s);
            if !allowed.contains(pname) {
                sink.err_at(
                    s,
                    format!("generic parameter `{}` is not declared on `impl {}`", pname, owner),
                );
            } else if kinds.get(pname) == Some(&ParamKind::Const) {
                sink.err_at(
                    s,
                    format!(
                        "generic parameter `{}` is a constant integer on `{}`, not a type",
                        pname, owner
                    ),
                );
            }
        }
        PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
            check_ty_backticks_scoped(e, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(l, allowed, kinds, owner, sink);
        }
        PrecTypeExpr::IntWidth { width, .. } => {
            check_expr_backticks_scoped(width, allowed, kinds, owner, sink);
        }
        PrecTypeExpr::Generic { args, .. } => {
            for a in args {
                check_garg_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
        PrecTypeExpr::Ident(_) => {}
    }
}

fn check_garg_backticks_scoped(
    arg: &PrecGenericArg,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match arg {
        PrecGenericArg::Type(t) => check_ty_backticks_scoped(t, allowed, kinds, owner, sink),
        PrecGenericArg::Const(e) => check_expr_backticks_scoped(e, allowed, kinds, owner, sink),
        PrecGenericArg::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => {
            let pname = anumspan_to_str(s);
            if !allowed.contains(pname) {
                sink.err_at(
                    s,
                    format!("generic parameter `{}` is not declared on `impl {}`", pname, owner),
                );
            }
        }
        PrecGenericArg::Ident(_) => {}
    }
}

fn check_expr_backticks_scoped(
    expr: &PrecResExpr,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match expr {
        PrecResExpr::Ref(s) if is_generic_param_name(anumspan_to_str(s)) => {
            let pname = anumspan_to_str(s);
            if !allowed.contains(pname) {
                sink.err_at(
                    s,
                    format!("generic parameter `{}` is not declared on `impl {}`", pname, owner),
                );
            } else if kinds.get(pname) == Some(&ParamKind::Type) {
                sink.err_at(
                    s,
                    format!(
                        "generic parameter `{}` is a type on `{}`, not a constant integer",
                        pname, owner
                    ),
                );
            }
        }
        PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
            check_expr_backticks_scoped(base, allowed, kinds, owner, sink)
        }
        PrecResExpr::Turbofish { base, args } => {
            check_expr_backticks_scoped(base, allowed, kinds, owner, sink);
            for a in args {
                check_garg_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::Call { base, args } => {
            check_expr_backticks_scoped(base, allowed, kinds, owner, sink);
            for a in args {
                check_expr_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::SubscriptAccess(s) => {
            check_expr_backticks_scoped(&s.base, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&s.index, allowed, kinds, owner, sink);
        }
        PrecResExpr::Splice(ps) => {
            for p in ps {
                check_expr_backticks_scoped(p, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::Span(sp) => {
            check_expr_backticks_scoped(&sp.left, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&sp.right, allowed, kinds, owner, sink);
        }
        PrecResExpr::StmtBlock(b) => {
            for st in &b.components {
                check_stmt_backticks_scoped(st, allowed, kinds, owner, sink);
            }
        }
        PrecResExpr::WidthOf(t) => check_ty_backticks_scoped(t, allowed, kinds, owner, sink),
        PrecResExpr::TryCast { ty, arg } => {
            check_ty_backticks_scoped(ty, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(arg, allowed, kinds, owner, sink);
        }
        _ => {}
    }
}

fn check_stmt_backticks_scoped(
    stmt: &PrecResInnerStmt,
    allowed: &HashSet<String>,
    kinds: &HashMap<String, ParamKind>,
    owner: &str,
    sink: &mut DiagSink,
) {
    match stmt {
        PrecResInnerStmt::VarDecl(d) => {
            if let Some(t) = &d.ty_expr {
                check_ty_backticks_scoped(t, allowed, kinds, owner, sink);
            }
            if let Some(e) = &d.assign_val {
                check_expr_backticks_scoped(e, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::ConstDecl(c) => {
            check_expr_backticks_scoped(&c.value, allowed, kinds, owner, sink)
        }
        PrecResInnerStmt::AssignStmt(a) => {
            check_expr_backticks_scoped(&a.lvalue, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&a.rvalue, allowed, kinds, owner, sink);
        }
        PrecResInnerStmt::CallStmt(c) => {
            check_expr_backticks_scoped(&c.base, allowed, kinds, owner, sink);
            for a in &c.args {
                check_expr_backticks_scoped(a, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::IfThenElse(i) => {
            check_expr_backticks_scoped(&i.condition, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&i.then_case, allowed, kinds, owner, sink);
            if let Some(e) = &i.else_case {
                check_expr_backticks_scoped(e, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::MatchStmt(m) => {
            for s in &m.scrutinees {
                check_expr_backticks_scoped(s, allowed, kinds, owner, sink);
            }
            for arm in &m.cases {
                check_expr_backticks_scoped(&arm.rhs, allowed, kinds, owner, sink);
            }
        }
        PrecResInnerStmt::Loop(l) => {
            check_expr_backticks_scoped(&l.repeat_expr, allowed, kinds, owner, sink)
        }
        PrecResInnerStmt::ForLoop(f) => {
            check_expr_backticks_scoped(&f.target, allowed, kinds, owner, sink);
            check_expr_backticks_scoped(&f.body, allowed, kinds, owner, sink);
        }
        PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
            check_expr_backticks_scoped(e, allowed, kinds, owner, sink)
        }
        _ => {}
    }
}

fn infer_local_func_param_kinds(
    f: &FunctionDecl,
    already_bound: &HashMap<String, MonoArg>,
) -> Vec<ParamKind> {
    let mut as_type: HashSet<String> = HashSet::new();
    let mut as_const: HashSet<String> = HashSet::new();
    fn walk_t(ty: &PrecTypeExpr, at: &mut HashSet<String>, ac: &mut HashSet<String>) {
        match ty {
            PrecTypeExpr::Ident(s) if is_generic_param_name(anumspan_to_str(s)) => {
                at.insert(anumspan_to_str(s).to_string());
            }
            PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
                walk_t(e, at, ac);
                walk_e(l, at, ac);
            }
            PrecTypeExpr::IntWidth { width, .. } => walk_e(width, at, ac),
            PrecTypeExpr::Generic { args, .. } => {
                for a in args {
                    match a {
                        PrecGenericArg::Type(t) => walk_t(t, at, ac),
                        PrecGenericArg::Const(e) => walk_e(e, at, ac),
                        PrecGenericArg::Ident(_) => {}
                    }
                }
            }
            PrecTypeExpr::Ident(_) => {}
        }
    }
    fn walk_e(expr: &PrecResExpr, at: &mut HashSet<String>, ac: &mut HashSet<String>) {
        match expr {
            PrecResExpr::Ref(s) if is_generic_param_name(anumspan_to_str(s)) => {
                ac.insert(anumspan_to_str(s).to_string());
            }
            PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
                walk_e(base, at, ac)
            }
            PrecResExpr::Turbofish { base, args } => {
                walk_e(base, at, ac);
                for a in args {
                    match a {
                        PrecGenericArg::Type(t) => walk_t(t, at, ac),
                        PrecGenericArg::Const(e) => walk_e(e, at, ac),
                        PrecGenericArg::Ident(_) => {}
                    }
                }
            }
            PrecResExpr::Call { base, args } => {
                walk_e(base, at, ac);
                for a in args {
                    walk_e(a, at, ac);
                }
            }
            PrecResExpr::SubscriptAccess(s) => {
                walk_e(&s.base, at, ac);
                walk_e(&s.index, at, ac);
            }
            PrecResExpr::Splice(ps) => {
                for p in ps {
                    walk_e(p, at, ac);
                }
            }
            PrecResExpr::Span(sp) => {
                walk_e(&sp.left, at, ac);
                walk_e(&sp.right, at, ac);
            }
            PrecResExpr::StmtBlock(b) => {
                for s in &b.components {
                    walk_s(s, at, ac);
                }
            }
            PrecResExpr::WidthOf(t) => walk_t(t, at, ac),
            PrecResExpr::TryCast { ty, arg } => {
                walk_t(ty, at, ac);
                walk_e(arg, at, ac);
            }
            _ => {}
        }
    }
    fn walk_s(s: &PrecResInnerStmt, at: &mut HashSet<String>, ac: &mut HashSet<String>) {
        match s {
            PrecResInnerStmt::VarDecl(d) => {
                if let Some(t) = &d.ty_expr {
                    walk_t(t, at, ac);
                }
                if let Some(e) = &d.assign_val {
                    walk_e(e, at, ac);
                }
            }
            PrecResInnerStmt::ConstDecl(c) => walk_e(&c.value, at, ac),
            PrecResInnerStmt::AssignStmt(a) => {
                walk_e(&a.lvalue, at, ac);
                walk_e(&a.rvalue, at, ac);
            }
            PrecResInnerStmt::CallStmt(c) => {
                walk_e(&c.base, at, ac);
                for a in &c.args {
                    walk_e(a, at, ac);
                }
            }
            PrecResInnerStmt::IfThenElse(i) => {
                walk_e(&i.condition, at, ac);
                walk_e(&i.then_case, at, ac);
                if let Some(e) = &i.else_case {
                    walk_e(e, at, ac);
                }
            }
            PrecResInnerStmt::MatchStmt(m) => {
                for sc in &m.scrutinees {
                    walk_e(sc, at, ac);
                }
                for arm in &m.cases {
                    walk_e(&arm.rhs, at, ac);
                }
            }
            PrecResInnerStmt::Loop(l) => walk_e(&l.repeat_expr, at, ac),
            PrecResInnerStmt::ForLoop(fl) => {
                walk_e(&fl.target, at, ac);
                walk_e(&fl.body, at, ac);
            }
            PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
                walk_e(e, at, ac)
            }
            _ => {}
        }
    }
    for a in &f.args.entries {
        walk_t(&a.type_expr, &mut as_type, &mut as_const);
    }
    if let Some(rt) = &f.return_type {
        walk_t(rt, &mut as_type, &mut as_const);
    }
    for s in &f.body {
        walk_s(s, &mut as_type, &mut as_const);
    }
    f.generic_params
        .iter()
        .map(|p| {
            let n = anumspan_to_str(p);
            if already_bound.get(n).is_some_and(|a| matches!(a, MonoArg::Const(_)))
                || (as_const.contains(n) && !as_type.contains(n))
            {
                ParamKind::Const
            } else {
                ParamKind::Type
            }
        })
        .collect()
}

fn rewrite_assoc_const_refs_in_func(f: &mut FunctionDecl, map: &HashMap<String, String>) {
    let mut shadowed: HashSet<String> = HashSet::new();
    for a in &mut f.args.entries {
        rewrite_assoc_ty(&mut a.type_expr, map, &shadowed);
        if let Some(d) = &mut a.default {
            rewrite_assoc_expr(d, map, &shadowed);
        }
        shadowed.insert(anumspan_to_str(&a.arg_name).to_string());
    }
    if let Some(rt) = &mut f.return_type {
        rewrite_assoc_ty(rt, map, &shadowed);
    }
    rewrite_assoc_stmts(&mut f.body, map, &mut shadowed);
}

fn rewrite_assoc_ty(
    ty: &mut PrecTypeExpr,
    map: &HashMap<String, String>,
    shadowed: &HashSet<String>,
) {
    match ty {
        PrecTypeExpr::Array(e, l) | PrecTypeExpr::MemArray { elem: e, len: l, .. } => {
            rewrite_assoc_ty(e, map, shadowed);
            rewrite_assoc_expr(l, map, shadowed);
        }
        PrecTypeExpr::IntWidth { width, .. } => rewrite_assoc_expr(width, map, shadowed),
        PrecTypeExpr::Generic { args, .. } => {
            for a in args {
                match a {
                    PrecGenericArg::Type(t) => rewrite_assoc_ty(t, map, shadowed),
                    PrecGenericArg::Const(e) => rewrite_assoc_expr(e, map, shadowed),
                    PrecGenericArg::Ident(s) => {
                        let n = anumspan_to_str(s);
                        if !shadowed.contains(n)
                            && let Some(rep) = map.get(n)
                        {
                            *s = AlphanumSpan::new(rep.as_str());
                        }
                    }
                }
            }
        }
        PrecTypeExpr::Ident(_) => {}
    }
}

fn rewrite_assoc_expr(
    expr: &mut PrecResExpr,
    map: &HashMap<String, String>,
    shadowed: &HashSet<String>,
) {
    match expr {
        PrecResExpr::Ref(s) => {
            let n = anumspan_to_str(s);
            if !shadowed.contains(n)
                && let Some(rep) = map.get(n)
            {
                *s = AlphanumSpan::new(rep.as_str());
            }
        }
        PrecResExpr::FieldAccess { base, .. } | PrecResExpr::Path { base, .. } => {
            rewrite_assoc_expr(base, map, shadowed)
        }
        PrecResExpr::Turbofish { base, args } => {
            rewrite_assoc_expr(base, map, shadowed);
            for a in args {
                match a {
                    PrecGenericArg::Type(t) => rewrite_assoc_ty(t, map, shadowed),
                    PrecGenericArg::Const(e) => rewrite_assoc_expr(e, map, shadowed),
                    PrecGenericArg::Ident(s) => {
                        let n = anumspan_to_str(s);
                        if !shadowed.contains(n)
                            && let Some(rep) = map.get(n)
                        {
                            *s = AlphanumSpan::new(rep.as_str());
                        }
                    }
                }
            }
        }
        PrecResExpr::Call { base, args } => {
            rewrite_assoc_expr(base, map, shadowed);
            for a in args {
                rewrite_assoc_expr(a, map, shadowed);
            }
        }
        PrecResExpr::SubscriptAccess(s) => {
            rewrite_assoc_expr(&mut s.base, map, shadowed);
            rewrite_assoc_expr(&mut s.index, map, shadowed);
        }
        PrecResExpr::Splice(ps) => {
            for p in ps {
                rewrite_assoc_expr(p, map, shadowed);
            }
        }
        PrecResExpr::Span(sp) => {
            rewrite_assoc_expr(&mut sp.left, map, shadowed);
            rewrite_assoc_expr(&mut sp.right, map, shadowed);
        }
        PrecResExpr::StmtBlock(b) => {
            let mut inner = shadowed.clone();
            rewrite_assoc_stmts(&mut b.components, map, &mut inner);
        }
        PrecResExpr::WidthOf(t) => rewrite_assoc_ty(t, map, shadowed),
        PrecResExpr::TryCast { ty, arg } => {
            rewrite_assoc_ty(ty, map, shadowed);
            rewrite_assoc_expr(arg, map, shadowed);
        }
        _ => {}
    }
}

fn rewrite_assoc_stmts(
    stmts: &mut [PrecResInnerStmt],
    map: &HashMap<String, String>,
    shadowed: &mut HashSet<String>,
) {
    for st in stmts {
        match st {
            PrecResInnerStmt::VarDecl(d) => {
                if let Some(t) = &mut d.ty_expr {
                    rewrite_assoc_ty(t, map, shadowed);
                }
                if let Some(e) = &mut d.assign_val {
                    rewrite_assoc_expr(e, map, shadowed);
                }
                for n in d.names() {
                    shadowed.insert(anumspan_to_str(n).to_string());
                }
            }
            PrecResInnerStmt::ConstDecl(c) => {
                rewrite_assoc_expr(&mut c.value, map, shadowed);
                shadowed.insert(anumspan_to_str(&c.name).to_string());
            }
            PrecResInnerStmt::AssignStmt(a) => {
                rewrite_assoc_expr(&mut a.lvalue, map, shadowed);
                rewrite_assoc_expr(&mut a.rvalue, map, shadowed);
            }
            PrecResInnerStmt::CallStmt(c) => {
                rewrite_assoc_expr(&mut c.base, map, shadowed);
                for a in &mut c.args {
                    rewrite_assoc_expr(a, map, shadowed);
                }
            }
            PrecResInnerStmt::IfThenElse(i) => {
                rewrite_assoc_expr(&mut i.condition, map, shadowed);
                rewrite_assoc_expr(&mut i.then_case, map, shadowed);
                if let Some(e) = &mut i.else_case {
                    rewrite_assoc_expr(e, map, shadowed);
                }
            }
            PrecResInnerStmt::MatchStmt(m) => {
                for s in &mut m.scrutinees {
                    rewrite_assoc_expr(s, map, shadowed);
                }
                for arm in &mut m.cases {
                    let mut arm_s = shadowed.clone();
                    for p in &arm.binding_patterns {
                        if let crate::lex::BindingPattern::Alphanum(n)
                        | crate::lex::BindingPattern::EnumCase { subbinding: Some(n), .. } = p
                        {
                            arm_s.insert(anumspan_to_str(n).to_string());
                        }
                    }
                    rewrite_assoc_expr(&mut arm.rhs, map, &arm_s);
                }
            }
            PrecResInnerStmt::Loop(l) => rewrite_assoc_expr(&mut l.repeat_expr, map, shadowed),
            PrecResInnerStmt::ForLoop(fl) => {
                rewrite_assoc_expr(&mut fl.target, map, shadowed);
                let mut inner = shadowed.clone();
                inner.insert(anumspan_to_str(&fl.binding).to_string());
                rewrite_assoc_expr(&mut fl.body, map, &inner);
            }
            PrecResInnerStmt::TailVal(e) | PrecResInnerStmt::ReturnStmt(Some(e)) => {
                rewrite_assoc_expr(e, map, shadowed)
            }
            _ => {}
        }
    }
}

// ---- AST substitution helpers --------------------------------------------

fn subst_type(
    ty: &PrecTypeExpr,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) -> PrecTypeExpr {
    match ty {
        PrecTypeExpr::Ident(span) => {
            if let Some(rep) = ty_map.get(anumspan_to_str(span)) {
                rep.clone()
            } else {
                PrecTypeExpr::Ident(span.clone())
            }
        }
        PrecTypeExpr::Array(e, l) => PrecTypeExpr::Array(
            Box::new(subst_type(e, ty_map, const_map)),
            subst_expr(l, ty_map, const_map),
        ),
        PrecTypeExpr::MemArray { elem, len, kind } => PrecTypeExpr::MemArray {
            elem: Box::new(subst_type(elem, ty_map, const_map)),
            len: subst_expr(len, ty_map, const_map),
            kind: *kind,
        },
        PrecTypeExpr::IntWidth { signed, width } => PrecTypeExpr::IntWidth {
            signed: *signed,
            width: Box::new(subst_expr(width, ty_map, const_map)),
        },
        PrecTypeExpr::Generic { name, args } => PrecTypeExpr::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| subst_garg(a, ty_map, const_map))
                .collect(),
        },
    }
}

fn subst_garg(
    arg: &PrecGenericArg,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) -> PrecGenericArg {
    match arg {
        PrecGenericArg::Type(t) => PrecGenericArg::Type(subst_type(t, ty_map, const_map)),
        PrecGenericArg::Const(e) => PrecGenericArg::Const(subst_expr(e, ty_map, const_map)),
        PrecGenericArg::Ident(s) => {
            let n = anumspan_to_str(s);
            if let Some(t) = ty_map.get(n) {
                PrecGenericArg::Type(t.clone())
            } else if let Some(c) = const_map.get(n) {
                PrecGenericArg::Const(c.clone())
            } else {
                PrecGenericArg::Ident(s.clone())
            }
        }
    }
}

fn subst_expr(
    expr: &PrecResExpr,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) -> PrecResExpr {
    match expr {
        PrecResExpr::Ref(s) => {
            if let Some(c) = const_map.get(anumspan_to_str(s)) {
                c.clone()
            } else {
                PrecResExpr::Ref(s.clone())
            }
        }
        PrecResExpr::FieldAccess { base, field_name } => PrecResExpr::FieldAccess {
            base: Box::new(subst_expr(base, ty_map, const_map)),
            field_name: field_name.clone(),
        },
        PrecResExpr::Path { base, member } => PrecResExpr::Path {
            base: Box::new(subst_expr(base, ty_map, const_map)),
            member: member.clone(),
        },
        PrecResExpr::Turbofish { base, args } => PrecResExpr::Turbofish {
            base: Box::new(subst_expr(base, ty_map, const_map)),
            args: args
                .iter()
                .map(|a| subst_garg(a, ty_map, const_map))
                .collect(),
        },
        PrecResExpr::Call { base, args } => PrecResExpr::Call {
            base: Box::new(subst_expr(base, ty_map, const_map)),
            args: args
                .iter()
                .map(|a| subst_expr(a, ty_map, const_map))
                .collect(),
        },
        PrecResExpr::SubscriptAccess(s) => PrecResExpr::SubscriptAccess(Box::new(SubscriptAccess {
            base: subst_expr(&s.base, ty_map, const_map),
            index: subst_expr(&s.index, ty_map, const_map),
        })),
        PrecResExpr::Splice(ps) => PrecResExpr::Splice(
            ps.iter()
                .map(|p| subst_expr(p, ty_map, const_map))
                .collect(),
        ),
        PrecResExpr::Span(sp) => PrecResExpr::Span(Box::new(AstSpan {
            left: subst_expr(&sp.left, ty_map, const_map),
            right: subst_expr(&sp.right, ty_map, const_map),
        })),
        PrecResExpr::StmtBlock(b) => PrecResExpr::StmtBlock(StmtBlock {
            components: b
                .components
                .iter()
                .map(|s| subst_stmt(s, ty_map, const_map))
                .collect(),
        }),
        PrecResExpr::WidthOf(t) => PrecResExpr::WidthOf(Box::new(subst_type(t, ty_map, const_map))),
        PrecResExpr::TryCast { ty, arg } => PrecResExpr::TryCast {
            ty: Box::new(subst_type(ty, ty_map, const_map)),
            arg: Box::new(subst_expr(arg, ty_map, const_map)),
        },
        PrecResExpr::Literal(_) | PrecResExpr::Builtin(_) | PrecResExpr::DotVariant(_) => {
            expr.clone()
        }
    }
}

fn subst_stmt(
    stmt: &PrecResInnerStmt,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) -> PrecResInnerStmt {
    match stmt {
        PrecResInnerStmt::VarDecl(d) => PrecResInnerStmt::VarDecl(VarDeclStmt {
            is_mutable: d.is_mutable,
            is_persistent: d.is_persistent,
            binding: d.binding.clone(),
            ty_expr: d.ty_expr.as_ref().map(|t| subst_type(t, ty_map, const_map)),
            assign_val: d
                .assign_val
                .as_ref()
                .map(|e| subst_expr(e, ty_map, const_map)),
        }),
        PrecResInnerStmt::ConstDecl(c) => PrecResInnerStmt::ConstDecl(ConstDecl {
            name: c.name.clone(),
            value: subst_expr(&c.value, ty_map, const_map),
        }),
        PrecResInnerStmt::AssignStmt(a) => PrecResInnerStmt::AssignStmt(AssignStmt {
            lvalue: subst_expr(&a.lvalue, ty_map, const_map),
            rvalue: subst_expr(&a.rvalue, ty_map, const_map),
            kind: a.kind,
        }),
        PrecResInnerStmt::CallStmt(c) => PrecResInnerStmt::CallStmt(CallStmt {
            base: subst_expr(&c.base, ty_map, const_map),
            args: c
                .args
                .iter()
                .map(|a| subst_expr(a, ty_map, const_map))
                .collect(),
        }),
        PrecResInnerStmt::IfThenElse(i) => PrecResInnerStmt::IfThenElse(ITEStmt {
            condition: subst_expr(&i.condition, ty_map, const_map),
            then_case: subst_expr(&i.then_case, ty_map, const_map),
            else_case: i
                .else_case
                .as_ref()
                .map(|e| subst_expr(e, ty_map, const_map)),
        }),
        PrecResInnerStmt::MatchStmt(m) => PrecResInnerStmt::MatchStmt(MatchStmt {
            scrutinees: m
                .scrutinees
                .iter()
                .map(|e| subst_expr(e, ty_map, const_map))
                .collect(),
            cases: m
                .cases
                .iter()
                .map(|arm| MatchArm {
                    binding_patterns: arm.binding_patterns.clone(),
                    rhs: subst_expr(&arm.rhs, ty_map, const_map),
                })
                .collect(),
        }),
        PrecResInnerStmt::Loop(l) => PrecResInnerStmt::Loop(LoopStmt {
            repeat_expr: subst_expr(&l.repeat_expr, ty_map, const_map),
        }),
        PrecResInnerStmt::ForLoop(f) => PrecResInnerStmt::ForLoop(Box::new(ForLoopStmt {
            binding: f.binding.clone(),
            target: subst_expr(&f.target, ty_map, const_map),
            body: subst_expr(&f.body, ty_map, const_map),
        })),
        PrecResInnerStmt::TailVal(e) => PrecResInnerStmt::TailVal(subst_expr(e, ty_map, const_map)),
        PrecResInnerStmt::ReturnStmt(e) => {
            PrecResInnerStmt::ReturnStmt(e.as_ref().map(|x| subst_expr(x, ty_map, const_map)))
        }
        PrecResInnerStmt::Break => PrecResInnerStmt::Break,
    }
}

fn subst_args(
    args: &mut PrecArgDefTuple,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    for entry in &mut args.entries {
        entry.type_expr = subst_type(&entry.type_expr, ty_map, const_map);
        entry.default = entry
            .default
            .as_ref()
            .map(|e| subst_expr(e, ty_map, const_map));
    }
}

fn subst_enum(
    d: &mut EnumDecl,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    d.tag_type = d.tag_type.as_ref().map(|t| subst_type(t, ty_map, const_map));
    d.variants = d
        .variants
        .iter()
        .map(|v| EnumVariant {
            name: v.name.clone(),
            value: v.value.as_ref().map(|k| match k {
                EnumVariantValueKind::Numeric(e) => {
                    EnumVariantValueKind::Numeric(subst_expr(e, ty_map, const_map))
                }
                EnumVariantValueKind::Datatype(t) => {
                    EnumVariantValueKind::Datatype(subst_type(t, ty_map, const_map))
                }
            }),
        })
        .collect();
}

fn subst_struct(
    d: &mut StructDecl,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    d.fields = d
        .fields
        .iter()
        .map(|f| StructField {
            name: f.name.clone(),
            field_type: subst_type(&f.field_type, ty_map, const_map),
        })
        .collect();
    d.static_asserts = d
        .static_asserts
        .iter()
        .map(|sa| StaticAssert {
            anchor: sa.anchor.clone(),
            cond: subst_expr(&sa.cond, ty_map, const_map),
            message: sa.message.clone(),
        })
        .collect();
}

fn subst_state(
    d: &mut StateDecl,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    d.fields = d
        .fields
        .iter()
        .map(|f| StateField {
            name: f.name.clone(),
            field_type: subst_type(&f.field_type, ty_map, const_map),
            init: f.init.as_ref().map(|e| subst_expr(e, ty_map, const_map)),
        })
        .collect();
    d.static_asserts = d
        .static_asserts
        .iter()
        .map(|sa| StaticAssert {
            anchor: sa.anchor.clone(),
            cond: subst_expr(&sa.cond, ty_map, const_map),
            message: sa.message.clone(),
        })
        .collect();
}

fn subst_func(
    d: &mut FunctionDecl,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    subst_args(&mut d.args, ty_map, const_map);
    d.return_type = d
        .return_type
        .as_ref()
        .map(|t| subst_type(t, ty_map, const_map));
    d.body = d
        .body
        .iter()
        .map(|s| subst_stmt(s, ty_map, const_map))
        .collect();
}

fn subst_proc(
    d: &mut ProcessDecl,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    subst_args(&mut d.args, ty_map, const_map);
    d.body = d
        .body
        .iter()
        .map(|s| subst_stmt(s, ty_map, const_map))
        .collect();
}

fn subst_seq(
    d: &mut SequenceDecl,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    subst_args(&mut d.args, ty_map, const_map);
    d.body = d
        .body
        .iter()
        .map(|item| match item {
            PrecSeqInnerStmt::SegmentSeparator => PrecSeqInnerStmt::SegmentSeparator,
            PrecSeqInnerStmt::Stmt(s) => PrecSeqInnerStmt::Stmt(subst_stmt(s, ty_map, const_map)),
        })
        .collect();
}

fn subst_graph(
    d: &mut GraphDecl,
    ty_map: &HashMap<String, PrecTypeExpr>,
    const_map: &HashMap<String, PrecResExpr>,
) {
    subst_args(&mut d.args, ty_map, const_map);
    d.body = d
        .body
        .iter()
        .map(|item| match item {
            GraphStmt::Pipe(p) => GraphStmt::Pipe(GraphPipe {
                name: p.name.clone(),
                pipe_word: p.pipe_word,
                ty: subst_type(&p.ty, ty_map, const_map),
            }),
            GraphStmt::Instance(inst) => GraphStmt::Instance(GraphInstance {
                module: inst.module.clone(),
                generic_args: inst
                    .generic_args
                    .iter()
                    .map(|a| subst_garg(a, ty_map, const_map))
                    .collect(),
                args: inst.args.clone(),
            }),
        })
        .collect();
}
