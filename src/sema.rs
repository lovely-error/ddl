//! Demand-driven semantic database (`SemaDb`).
//!
//! Replaces `mono.rs` and `symbols.rs` with pull-based memoized queries that
//! interleave generic instantiation, type/layout resolution, `typeck`, and
//! `const_eval` on demand, with exact O(1) cycle detection via `active_stack`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use crate::bitval::{BitVal, ConstVal};
use crate::const_eval::{self, ConstEvalHost};
use crate::diag::{Diag, DiagSink, SourceMap, Span};
use crate::hir::{
    FunId, HirEnumDef, HirEnumShell, HirExtern, HirFun, HirFuncSig, HirGraph, HirGraphPort,
    HirGraphPortKind, HirProcess, HirProgram, HirSequence, HirStateDef, HirStateField,
    HirStateFieldKind, HirStateMethod, HirStructDef, ParamDir, StateId, StateMethodId,
};
use crate::lex::{AlphanumSpan, ArgTypeQualifier, SelfReceiver};
use crate::parse::{
    ImplItem, PrecGenericArg, PrecResExpr, PrecTypeExpr, StaticAssert,
    anumspan_to_str,
};
use crate::sema_kinds::{
    KindTable, ParamKind, RawProgram, TargetKind, ValidatedImpl, check_all_kinds,
    is_generic_param_name,
};
use crate::ty::{MemKind, Ty, bits_for, parse_scalar_type_name};
use crate::typeck;

const MAX_MONO_DEPTH: usize = 64;
const MAX_QUERY_DEPTH: usize = 256;

/// Canonical monomorphized type key (aliases & computed widths already expanded).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MonoType {
    UInt(u32),
    SInt(u32),
    Struct(usize, Vec<MonoArg>),
    Enum(usize, Vec<MonoArg>),
    State(usize, Vec<MonoArg>),
    Array(Box<MonoType>, u32),
    Mem(Box<MonoType>, u32, MemKind),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MonoArg {
    Type(MonoType),
    Const(u128),
}

pub type ImplTargetKey = (TargetKind, usize, Vec<MonoArg>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FunKey {
    Free(usize, Vec<MonoArg>),
    ImplMethod {
        target: ImplTargetKey,
        impl_ix: usize,
        item_ix: usize,
        method_args: Vec<MonoArg>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StateMethodKey {
    pub state_id: StateId,
    pub impl_ix: usize,
    pub item_ix: usize,
    pub method_args: Vec<MonoArg>,
}

#[derive(Debug, Clone)]
pub struct StateMethodSig {
    pub id: StateMethodId,
    pub state_id: StateId,
    pub name: String,
    pub is_proc: bool,
    pub self_mut: bool,
    pub params: Vec<(String, ParamDir, Ty)>,
    pub return_ty: Option<Ty>,
}

/// Active generic parameter substitutions and same-`impl` associated constants.
#[derive(Debug, Clone, Default)]
pub struct GenericEnv {
    pub types: HashMap<String, MonoType>,
    pub consts: HashMap<String, ConstVal>,
    pub assoc_consts: HashMap<String, (ImplTargetKey, String)>,
}

#[derive(Debug, Clone)]
pub enum VariantLookup {
    NotFound,
    Unique {
        enum_ix: usize,
        args: Vec<MonoArg>,
        discriminant: u128,
    },
    Ambiguous(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QueryKey {
    Const(usize),
    AssocConst(ImplTargetKey, String),
    TypeAlias(usize, Vec<MonoArg>),
    EnumShell(usize, Vec<MonoArg>),
    EnumDef(usize, Vec<MonoArg>),
    StructDef(usize, Vec<MonoArg>),
    StateDef(usize, Vec<MonoArg>),
    FunSig(FunKey),
    FunHir(FunKey),
    StateMethodSig(StateMethodKey),
    StateMethodHir(StateMethodKey),
    ExternSig(usize),
    ProcHir(usize, Vec<MonoArg>),
    SeqHir(usize, Vec<MonoArg>),
    GraphHir(usize, Vec<MonoArg>),
}

#[derive(Debug, Clone)]
enum CacheEntry<T> {
    InProgress,
    Done(Option<T>),
}

pub struct SemaDb<'a> {
    pub map: &'a SourceMap,
    pub sink: DiagSink<'a>,
    pub prog: RawProgram,
    pub kinds: KindTable,
    pub max_const_steps: usize,

    // Top-level declaration indices by source name.
    pub const_by_name: HashMap<String, usize>,
    pub alias_by_name: HashMap<String, usize>,
    pub enum_by_name: HashMap<String, usize>,
    pub struct_by_name: HashMap<String, usize>,
    pub state_by_name: HashMap<String, usize>,
    pub func_by_name: HashMap<String, usize>,
    pub proc_by_name: HashMap<String, usize>,
    pub seq_by_name: HashMap<String, usize>,
    pub graph_by_name: HashMap<String, usize>,
    pub extern_by_name: HashMap<String, usize>,

    // Unqualified variant -> concrete owning enums `(mangled_name, enum_ix, args)`.
    variant_owners: HashMap<String, Vec<(String, usize, Vec<MonoArg>)>>,

    // Mangling / canonical name allocation.
    used_names: HashSet<String>,
    mangled_structs: HashMap<(usize, Vec<MonoArg>), String>,
    mangled_enums: HashMap<(usize, Vec<MonoArg>), String>,
    mangled_states: HashMap<(usize, Vec<MonoArg>), String>,
    mangled_funcs: HashMap<FunKey, String>,
    mangled_procs: HashMap<(usize, Vec<MonoArg>), String>,
    mangled_seqs: HashMap<(usize, Vec<MonoArg>), String>,
    mangled_graphs: HashMap<(usize, Vec<MonoArg>), String>,
    // Reverse lookup from mangled name -> canonical origin.
    struct_origin: HashMap<String, (usize, Vec<MonoArg>)>,
    enum_origin: HashMap<String, (usize, Vec<MonoArg>)>,
    state_origin: HashMap<StateId, (usize, Vec<MonoArg>)>,

    // Assigned concrete IDs & collected HIR items.
    fun_ids: HashMap<FunKey, FunId>,
    fun_key_by_id: Vec<FunKey>,
    state_ids: HashMap<(usize, Vec<MonoArg>), StateId>,
    state_defs: Vec<Option<HirStateDef>>,
    state_method_ids: HashMap<StateMethodKey, StateMethodId>,
    state_method_key_by_id: Vec<StateMethodKey>,

    // Memoization caches.
    const_cache: HashMap<usize, CacheEntry<ConstVal>>,
    assoc_const_cache: HashMap<(ImplTargetKey, String), CacheEntry<ConstVal>>,
    alias_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<MonoType>>,
    enum_shell_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<Rc<HirEnumShell>>>,
    enum_def_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<Rc<HirEnumDef>>>,
    struct_def_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<Rc<HirStructDef>>>,
    state_def_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<StateId>>,
    fun_sig_cache: HashMap<FunKey, CacheEntry<Rc<HirFuncSig>>>,
    fun_hir_cache: HashMap<FunKey, CacheEntry<Rc<HirFun>>>,
    sm_sig_cache: HashMap<StateMethodKey, CacheEntry<StateMethodSig>>,
    sm_hir_cache: HashMap<StateMethodKey, CacheEntry<Rc<HirStateMethod>>>,
    extern_cache: HashMap<usize, CacheEntry<HirExtern>>,
    proc_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<Rc<HirProcess>>>,
    seq_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<Rc<HirSequence>>>,
    graph_cache: HashMap<(usize, Vec<MonoArg>), CacheEntry<Rc<HirGraph>>>,

    // Ordered output lists (deterministic emission order).
    emitted_funs: Vec<FunKey>,
    emitted_funs_set: HashSet<FunKey>,
    emitted_seqs: Vec<(usize, Vec<MonoArg>)>,
    emitted_seqs_set: HashSet<(usize, Vec<MonoArg>)>,
    emitted_procs: Vec<(usize, Vec<MonoArg>)>,
    emitted_procs_set: HashSet<(usize, Vec<MonoArg>)>,
    emitted_graphs: Vec<(usize, Vec<MonoArg>)>,
    emitted_graphs_set: HashSet<(usize, Vec<MonoArg>)>,

    // Cycle & recursion guards.
    active_stack: Vec<(QueryKey, Span)>,
    mono_depth: usize,
    /// When evaluating a `process` / `sequence` reset or constant param, records
    /// every `FunId` transitively called at compile time for export root checks.
    const_call_collector: Option<BTreeSet<FunId>>,
}

impl<'a> SemaDb<'a> {
    pub fn new(map: &'a SourceMap, prog: RawProgram, max_const_steps: usize) -> Self {
        let mut sink = DiagSink::new(map);
        let kinds = check_all_kinds(&prog, &mut sink);

        let mut const_by_name = HashMap::new();
        let mut alias_by_name = HashMap::new();
        let mut enum_by_name = HashMap::new();
        let mut struct_by_name = HashMap::new();
        let mut state_by_name = HashMap::new();
        let mut func_by_name = HashMap::new();
        let mut proc_by_name = HashMap::new();
        let mut seq_by_name = HashMap::new();
        let mut graph_by_name = HashMap::new();
        let mut extern_by_name = HashMap::new();
        let mut used_names = HashSet::new();

        // Check duplicate type names across enum/struct/state/alias.
        let mut type_names: HashSet<String> = HashSet::new();
        // Check duplicate module names across fun/proc/seq/graph/extern.
        let mut mod_names: HashSet<String> = HashSet::new();

        for (ix, c) in prog.consts.iter().enumerate() {
            let n = anumspan_to_str(&c.name).to_string();
            used_names.insert(n.clone());
            match const_by_name.entry(n) {
                std::collections::hash_map::Entry::Occupied(e) => {
                    sink.err_at(&c.name, format!("const `{}` is declared more than once", e.key()));
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(ix);
                }
            }
        }
        for (ix, ta) in prog.type_aliases.iter().enumerate() {
            let n = anumspan_to_str(&ta.name).to_string();
            used_names.insert(n.clone());
            if !type_names.insert(n.clone()) {
                sink.err_at(&ta.name, format!("`{}` is declared more than once", n));
            } else {
                alias_by_name.insert(n, ix);
            }
        }
        for (ix, e) in prog.enums.iter().enumerate() {
            let n = anumspan_to_str(&e.name).to_string();
            used_names.insert(n.clone());
            if !type_names.insert(n.clone()) {
                sink.err_at(&e.name, format!("`{}` is declared more than once", n));
            } else {
                enum_by_name.insert(n, ix);
            }
        }
        for (ix, s) in prog.structs.iter().enumerate() {
            let n = anumspan_to_str(&s.name).to_string();
            used_names.insert(n.clone());
            if !type_names.insert(n.clone()) {
                sink.err_at(&s.name, format!("`{}` is declared more than once", n));
            } else {
                struct_by_name.insert(n, ix);
            }
        }
        for (ix, st) in prog.states.iter().enumerate() {
            let n = anumspan_to_str(&st.name).to_string();
            used_names.insert(n.clone());
            if !type_names.insert(n.clone()) {
                sink.err_at(&st.name, format!("`{}` is declared more than once", n));
            } else {
                state_by_name.insert(n, ix);
            }
        }
        for (ix, f) in prog.funcs.iter().enumerate() {
            let n = anumspan_to_str(&f.name).to_string();
            used_names.insert(n.clone());
            if !mod_names.insert(n.clone()) {
                sink.err_at(&f.name, format!("module `{}` is declared more than once", n));
            } else {
                func_by_name.insert(n, ix);
            }
        }
        for (ix, p) in prog.procs.iter().enumerate() {
            let n = anumspan_to_str(&p.name).to_string();
            used_names.insert(n.clone());
            if !mod_names.insert(n.clone()) {
                sink.err_at(&p.name, format!("module `{}` is declared more than once", n));
            } else {
                proc_by_name.insert(n, ix);
            }
        }
        for (ix, sq) in prog.seqs.iter().enumerate() {
            let n = anumspan_to_str(&sq.name).to_string();
            used_names.insert(n.clone());
            if !mod_names.insert(n.clone()) {
                sink.err_at(&sq.name, format!("module `{}` is declared more than once", n));
            } else {
                seq_by_name.insert(n, ix);
            }
        }
        for (ix, g) in prog.graphs.iter().enumerate() {
            let n = anumspan_to_str(&g.name).to_string();
            used_names.insert(n.clone());
            if !mod_names.insert(n.clone()) {
                sink.err_at(&g.name, format!("module `{}` is declared more than once", n));
            } else {
                graph_by_name.insert(n, ix);
            }
        }
        for (ix, ext) in prog.externs.iter().enumerate() {
            let n = anumspan_to_str(&ext.name).to_string();
            used_names.insert(n.clone());
            if !mod_names.insert(n.clone()) {
                sink.err_at(&ext.name, format!("module `{}` is declared more than once", n));
            } else {
                extern_by_name.insert(n, ix);
            }
        }

        // Pre-register variants of non-generic enums for unqualified lookup.
        let mut variant_owners: HashMap<String, Vec<(String, usize, Vec<MonoArg>)>> =
            HashMap::new();
        for (ix, e) in prog.enums.iter().enumerate() {
            if !e.generic_params.is_empty() {
                continue;
            }
            let ename = anumspan_to_str(&e.name).to_string();
            let mut local_seen = HashSet::new();
            for v in &e.variants {
                let vn = anumspan_to_str(&v.name).to_string();
                if local_seen.insert(vn.clone()) {
                    variant_owners
                        .entry(vn)
                        .or_default()
                        .push((ename.clone(), ix, Vec::new()));
                }
            }
        }

        Self {
            map,
            sink,
            prog,
            kinds,
            max_const_steps,
            const_by_name,
            alias_by_name,
            enum_by_name,
            struct_by_name,
            state_by_name,
            func_by_name,
            proc_by_name,
            seq_by_name,
            graph_by_name,
            extern_by_name,
            variant_owners,
            used_names,
            mangled_structs: HashMap::new(),
            mangled_enums: HashMap::new(),
            mangled_states: HashMap::new(),
            mangled_funcs: HashMap::new(),
            mangled_procs: HashMap::new(),
            mangled_seqs: HashMap::new(),
            mangled_graphs: HashMap::new(),
            struct_origin: HashMap::new(),
            enum_origin: HashMap::new(),
            state_origin: HashMap::new(),
            fun_ids: HashMap::new(),
            fun_key_by_id: Vec::new(),
            state_ids: HashMap::new(),
            state_defs: Vec::new(),
            state_method_ids: HashMap::new(),
            state_method_key_by_id: Vec::new(),
            const_cache: HashMap::new(),
            assoc_const_cache: HashMap::new(),
            alias_cache: HashMap::new(),
            enum_shell_cache: HashMap::new(),
            enum_def_cache: HashMap::new(),
            struct_def_cache: HashMap::new(),
            state_def_cache: HashMap::new(),
            fun_sig_cache: HashMap::new(),
            fun_hir_cache: HashMap::new(),
            sm_sig_cache: HashMap::new(),
            sm_hir_cache: HashMap::new(),
            extern_cache: HashMap::new(),
            proc_cache: HashMap::new(),
            seq_cache: HashMap::new(),
            graph_cache: HashMap::new(),
            emitted_funs: Vec::new(),
            emitted_funs_set: HashSet::new(),
            emitted_seqs: Vec::new(),
            emitted_seqs_set: HashSet::new(),
            emitted_procs: Vec::new(),
            emitted_procs_set: HashSet::new(),
            emitted_graphs: Vec::new(),
            emitted_graphs_set: HashSet::new(),
            active_stack: Vec::new(),
            mono_depth: 0,
            const_call_collector: None,
        }
    }

    pub fn span_of(&self, sp: &AlphanumSpan) -> Span {
        self.map.span_of(sp)
    }

    pub fn err_span(&mut self, span: Span, msg: impl Into<String>) {
        self.sink.err_span(span, msg);
    }

    pub fn err_at(&mut self, at: &AlphanumSpan, msg: impl Into<String>) {
        self.sink.err_at(at, msg);
    }

    pub fn push_diag(&mut self, diag: Diag) {
        self.sink.push(diag);
    }

    pub fn begin_const_call_capture(&mut self) -> Option<BTreeSet<FunId>> {
        self.const_call_collector.replace(BTreeSet::new())
    }

    pub fn end_const_call_capture(&mut self, mut prev: Option<BTreeSet<FunId>>) -> BTreeSet<FunId> {
        let captured = self.const_call_collector.take().unwrap_or_default();
        if let Some(p) = &mut prev {
            p.extend(captured.iter().copied());
        }
        self.const_call_collector = prev;
        captured
    }

    // ---- Top-level Tier A Eager Check Entrypoint -------------------------

    pub fn check_all(&mut self) -> Option<HirProgram> {
        let err_mark = self.sink.error_mark();
        let prev_const_calls = self.begin_const_call_capture();

        // 1. Concrete type aliases, consts, enums, structs, states, static asserts, externs.
        for ix in 0..self.prog.type_aliases.len() {
            if self.prog.type_aliases[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.type_aliases[ix].name);
                let _ = self.query_type_alias(ix, &[], sp);
            }
        }
        for ix in 0..self.prog.consts.len() {
            let _ = self.query_const(ix);
        }
        for ix in 0..self.prog.enums.len() {
            if self.prog.enums[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.enums[ix].name);
                let _ = self.query_enum_def(ix, &[], sp);
            }
        }
        for ix in 0..self.prog.structs.len() {
            if self.prog.structs[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.structs[ix].name);
                let _ = self.query_struct_def(ix, &[], sp);
            }
        }
        for ix in 0..self.prog.states.len() {
            if self.prog.states[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.states[ix].name);
                let _ = self.query_state_def(ix, &[], sp);
            }
        }
        let n_sa = self.prog.static_asserts.len();
        for ix in 0..n_sa {
            let sa = self.prog.static_asserts[ix].clone();
            let _ = self.eval_static_assert(&sa, &GenericEnv::default(), &HashMap::new());
        }
        let mut externs = Vec::new();
        for ix in 0..self.prog.externs.len() {
            if let Some(ext) = self.query_extern_sig(ix) {
                externs.push(ext);
            }
        }

        // 2. Tier A eager checking of all concrete / fully-specialized `impl` blocks.
        let concrete_impls: Vec<ValidatedImpl> = self
            .kinds
            .validated_impls
            .iter()
            .filter(|im| !im.has_free_params)
            .cloned()
            .collect();
        for vim in concrete_impls {
            let kw_span = self.span_of(&self.prog.impls[vim.impl_ix].keyword);
            let target_kinds = self
                .kinds
                .by_name
                .get(&vim.target_name)
                .cloned()
                .unwrap_or_default();
            let Some(concrete_args) = self.resolve_mono_args(
                &vim.target_name,
                &target_kinds,
                &vim.target_args,
                &GenericEnv::default(),
                &HashMap::new(),
                kw_span,
            ) else {
                continue;
            };
            let target: ImplTargetKey = (vim.target_kind, vim.target_ix, concrete_args.clone());
            // Ensure the concrete target itself exists (e.g. `impl Option<u16>`).
            match vim.target_kind {
                TargetKind::Struct => {
                    if self.query_struct_def(vim.target_ix, &concrete_args, kw_span).is_none() {
                        continue;
                    }
                }
                TargetKind::Enum => {
                    if self.query_enum_def(vim.target_ix, &concrete_args, kw_span).is_none() {
                        continue;
                    }
                }
                TargetKind::State => {
                    if self.query_state_def(vim.target_ix, &concrete_args, kw_span).is_none() {
                        continue;
                    }
                }
            }
            let item_count = self.prog.impls[vim.impl_ix].items.len();
            for item_ix in 0..item_count {
                match self.prog.impls[vim.impl_ix].items[item_ix].clone() {
                    ImplItem::Const(c) => {
                        let cname = anumspan_to_str(&c.name).to_string();
                        let sp = self.span_of(&c.name);
                        let _ = self.query_assoc_const(&target, &cname, sp);
                    }
                    ImplItem::Fun { receiver, decl } => {
                        if !decl.generic_params.is_empty() {
                            continue;
                        }
                        let sp = self.span_of(&decl.name);
                        if vim.target_kind == TargetKind::State && receiver.is_some() {
                            if let Some(sid) =
                                self.query_state_def(vim.target_ix, &concrete_args, sp)
                            {
                                let key = StateMethodKey {
                                    state_id: sid,
                                    impl_ix: vim.impl_ix,
                                    item_ix,
                                    method_args: Vec::new(),
                                };
                                let _ = self.query_state_method_hir(key, sp);
                            }
                        } else {
                            let key = FunKey::ImplMethod {
                                target: target.clone(),
                                impl_ix: vim.impl_ix,
                                item_ix,
                                method_args: Vec::new(),
                            };
                            let _ = self.query_fun_hir(key, sp);
                        }
                    }
                    ImplItem::Proc { receiver, decl } => {
                        if !decl.generic_params.is_empty()
                            || vim.target_kind != TargetKind::State
                            || receiver.is_none()
                        {
                            continue;
                        }
                        let sp = self.span_of(&decl.name);
                        if let Some(sid) =
                            self.query_state_def(vim.target_ix, &concrete_args, sp)
                        {
                            let key = StateMethodKey {
                                state_id: sid,
                                impl_ix: vim.impl_ix,
                                item_ix,
                                method_args: Vec::new(),
                            };
                            let _ = self.query_state_method_hir(key, sp);
                        }
                    }
                }
            }
        }

        // 3. Concrete top-level funcs, sequences, processes, graphs.
        for ix in 0..self.prog.funcs.len() {
            if self.prog.funcs[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.funcs[ix].name);
                let _ = self.query_fun_hir(FunKey::Free(ix, Vec::new()), sp);
            }
        }
        for ix in 0..self.prog.seqs.len() {
            if self.prog.seqs[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.seqs[ix].name);
                let _ = self.query_seq_hir(ix, &[], sp);
            }
        }
        for ix in 0..self.prog.procs.len() {
            if self.prog.procs[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.procs[ix].name);
                let _ = self.query_proc_hir(ix, &[], sp);
            }
        }
        for ix in 0..self.prog.graphs.len() {
            if self.prog.graphs[ix].generic_params.is_empty() {
                let sp = self.span_of(&self.prog.graphs[ix].name);
                let _ = self.query_graph_hir(ix, &[], sp);
            }
        }

        // Ensure every FunId / StateMethodId referenced during typechecking
        // (e.g. from runtime calls inside processes/sequences) has its body
        // typechecked too!
        loop {
            let mut progress = false;
            let fun_keys = self.fun_key_by_id.clone();
            for key in fun_keys {
                if !self.fun_hir_cache.contains_key(&key) {
                    let sp = self.span_of_fun_key(&key);
                    let _ = self.query_fun_hir(key, sp);
                    progress = true;
                }
            }
            let sm_keys = self.state_method_key_by_id.clone();
            for key in sm_keys {
                if !self.sm_hir_cache.contains_key(&key) {
                    let sp = self.span_of_sm_key(&key);
                    let _ = self.query_state_method_hir(key, sp);
                    progress = true;
                }
            }
            if !progress {
                break;
            }
        }

        let const_calls = self.end_const_call_capture(prev_const_calls);
        if self.sink.errored_since(err_mark) {
            return None;
        }

        // Assemble HirProgram cleanly.
        let mut structs = HashMap::new();
        for entry in self.struct_def_cache.values() {
            if let CacheEntry::Done(Some(def)) = entry {
                structs.insert(def.name.clone(), (**def).clone());
            }
        }
        let mut enums = HashMap::new();
        for entry in self.enum_def_cache.values() {
            if let CacheEntry::Done(Some(def)) = entry {
                enums.insert(def.name.clone(), (**def).clone());
            }
        }
        let states: Vec<HirStateDef> = self
            .state_defs
            .iter()
            .filter_map(|s| s.clone())
            .collect();

        // Build `funcs` indexed by `FunId(0..len)` so `program.funcs[id.0]` is O(1).
        let mut funcs = Vec::with_capacity(self.fun_key_by_id.len());
        for key in &self.fun_key_by_id {
            if let Some(CacheEntry::Done(Some(f))) = self.fun_hir_cache.get(key) {
                funcs.push((**f).clone());
            }
        }
        let mut state_methods = Vec::with_capacity(self.state_method_key_by_id.len());
        for key in &self.state_method_key_by_id {
            if let Some(CacheEntry::Done(Some(m))) = self.sm_hir_cache.get(key) {
                state_methods.push((**m).clone());
            }
        }
        let mut seqs = Vec::with_capacity(self.emitted_seqs.len());
        for k in &self.emitted_seqs {
            if let Some(CacheEntry::Done(Some(s))) = self.seq_cache.get(k) {
                seqs.push((**s).clone());
            }
        }
        let mut procs = Vec::with_capacity(self.emitted_procs.len());
        for k in &self.emitted_procs {
            if let Some(CacheEntry::Done(Some(p))) = self.proc_cache.get(k) {
                procs.push((**p).clone());
            }
        }
        let mut graphs = Vec::with_capacity(self.emitted_graphs.len());
        for k in &self.emitted_graphs {
            if let Some(CacheEntry::Done(Some(g))) = self.graph_cache.get(k) {
                graphs.push((**g).clone());
            }
        }

        Some(HirProgram {
            structs,
            enums,
            states,
            state_methods,
            funcs,
            seqs,
            procs,
            externs,
            graphs,
            const_calls,
        })
    }

    // ---- Cycle & Depth Guard Helpers -------------------------------------

    fn describe_query(&self, key: &QueryKey) -> String {
        match key {
            QueryKey::Const(ix) => format!("const `{}`", anumspan_to_str(&self.prog.consts[*ix].name)),
            QueryKey::AssocConst((_, ix, _), cname) => format!("associated const `{}::{}`", ix, cname),
            QueryKey::TypeAlias(ix, _) => format!("type `{}`", anumspan_to_str(&self.prog.type_aliases[*ix].name)),
            QueryKey::EnumShell(ix, _) | QueryKey::EnumDef(ix, _) => {
                format!("enum `{}`", anumspan_to_str(&self.prog.enums[*ix].name))
            }
            QueryKey::StructDef(ix, _) => {
                format!("struct `{}`", anumspan_to_str(&self.prog.structs[*ix].name))
            }
            QueryKey::StateDef(ix, _) => {
                format!("state `{}`", anumspan_to_str(&self.prog.states[*ix].name))
            }
            QueryKey::FunSig(k) | QueryKey::FunHir(k) => match k {
                FunKey::Free(ix, _) => format!("fun `{}`", anumspan_to_str(&self.prog.funcs[*ix].name)),
                FunKey::ImplMethod { impl_ix, item_ix, .. } => {
                    let name = match &self.prog.impls[*impl_ix].items[*item_ix] {
                        ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => {
                            anumspan_to_str(&decl.name)
                        }
                        ImplItem::Const(c) => anumspan_to_str(&c.name),
                    };
                    format!("method `{}`", name)
                }
            },
            QueryKey::StateMethodSig(k) | QueryKey::StateMethodHir(k) => {
                let name = match &self.prog.impls[k.impl_ix].items[k.item_ix] {
                    ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => {
                        anumspan_to_str(&decl.name)
                    }
                    ImplItem::Const(c) => anumspan_to_str(&c.name),
                };
                format!("state method `{}`", name)
            }
            QueryKey::ExternSig(ix) => {
                format!("extern `{}`", anumspan_to_str(&self.prog.externs[*ix].name))
            }
            QueryKey::ProcHir(ix, _) => {
                format!("process `{}`", anumspan_to_str(&self.prog.procs[*ix].name))
            }
            QueryKey::SeqHir(ix, _) => {
                format!("sequence `{}`", anumspan_to_str(&self.prog.seqs[*ix].name))
            }
            QueryKey::GraphHir(ix, _) => {
                format!("graph `{}`", anumspan_to_str(&self.prog.graphs[*ix].name))
            }
        }
    }

    fn report_cycle(&mut self, key: &QueryKey, at: Span) {
        let start = self
            .active_stack
            .iter()
            .position(|(k, _)| k == key)
            .unwrap_or(0);
        let mut chain: Vec<String> = self.active_stack[start..]
            .iter()
            .map(|(k, _)| self.describe_query(k))
            .collect();
        chain.push(self.describe_query(key));
        let what = self.describe_query(key);
        let msg = match key {
            QueryKey::EnumDef(ix, _) => {
                let n = anumspan_to_str(&self.prog.enums[*ix].name);
                format!(
                    "{} cannot be sized because it depends on itself in a cycle (needs `{}`'s size to know its own)",
                    what, n
                )
            }
            QueryKey::StructDef(ix, _) => {
                let n = anumspan_to_str(&self.prog.structs[*ix].name);
                format!(
                    "{} cannot be sized because it depends on itself in a cycle (needs `{}`'s size to know its own)",
                    what, n
                )
            }
            _ => format!("{} depends on itself in a cycle", what),
        };
        self.sink.push(Diag::error(at, msg).with_note(format!("cycle: {}", chain.join(" -> "))));
    }

    fn enter_query(&mut self, key: QueryKey, at: Span, is_generic: bool) -> Option<()> {
        if is_generic && self.mono_depth >= MAX_MONO_DEPTH {
            self.sink.push(
                Diag::error(
                    at,
                    format!(
                        "generic instantiation depth limit ({}) exceeded while resolving {}",
                        MAX_MONO_DEPTH,
                        self.describe_query(&key)
                    ),
                )
                .with_note("this usually indicates infinite recursive generic instantiation"),
            );
            return None;
        }
        if self.active_stack.len() >= MAX_QUERY_DEPTH {
            self.sink.err_span(
                at,
                format!(
                    "semantic resolution depth limit ({}) exceeded while resolving {}",
                    MAX_QUERY_DEPTH,
                    self.describe_query(&key)
                ),
            );
            return None;
        }
        self.active_stack.push((key, at));
        if is_generic {
            self.mono_depth += 1;
        }
        Some(())
    }

    fn leave_query(&mut self, is_generic: bool) {
        self.active_stack.pop();
        if is_generic {
            self.mono_depth = self.mono_depth.saturating_sub(1);
        }
    }

    // ---- Mangling & Origin Allocation ------------------------------------

    pub fn mangle_mono_type(&mut self, mt: &MonoType) -> String {
        match mt {
            MonoType::UInt(w) => format!("u{}", w),
            MonoType::SInt(w) => format!("i{}", w),
            MonoType::Struct(ix, args) => self.mangled_struct_name(*ix, args),
            MonoType::Enum(ix, args) => self.mangled_enum_name(*ix, args),
            MonoType::State(ix, args) => self.mangled_state_name(*ix, args),
            MonoType::Array(e, n) => format!("arr{}_{}", n, self.mangle_mono_type(e)),
            MonoType::Mem(e, n, k) => {
                format!("mem_{}_{}_{}", k.display(), n, self.mangle_mono_type(e))
            }
        }
    }

    fn mangle_mono_arg(&mut self, arg: &MonoArg) -> String {
        match arg {
            MonoArg::Type(t) => self.mangle_mono_type(t),
            MonoArg::Const(v) => v.to_string(),
        }
    }

    fn allocate_name(&mut self, base: &str, args: &[MonoArg]) -> String {
        if args.is_empty() {
            self.used_names.insert(base.to_string());
            return base.to_string();
        }
        let mut parts = Vec::with_capacity(args.len());
        for a in args {
            parts.push(self.mangle_mono_arg(a));
        }
        let candidate = format!("{}__{}", base, parts.join("__"));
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

    pub fn mangled_struct_name(&mut self, ix: usize, args: &[MonoArg]) -> String {
        let key = (ix, args.to_vec());
        if let Some(n) = self.mangled_structs.get(&key) {
            return n.clone();
        }
        let base = anumspan_to_str(&self.prog.structs[ix].name).to_string();
        let name = self.allocate_name(&base, args);
        self.mangled_structs.insert(key.clone(), name.clone());
        self.struct_origin.insert(name.clone(), key);
        name
    }

    pub fn mangled_enum_name(&mut self, ix: usize, args: &[MonoArg]) -> String {
        let key = (ix, args.to_vec());
        if let Some(n) = self.mangled_enums.get(&key) {
            return n.clone();
        }
        let base = anumspan_to_str(&self.prog.enums[ix].name).to_string();
        let name = self.allocate_name(&base, args);
        self.mangled_enums.insert(key.clone(), name.clone());
        self.enum_origin.insert(name.clone(), key);
        name
    }

    pub fn mangled_state_name(&mut self, ix: usize, args: &[MonoArg]) -> String {
        let key = (ix, args.to_vec());
        if let Some(n) = self.mangled_states.get(&key) {
            return n.clone();
        }
        let base = anumspan_to_str(&self.prog.states[ix].name).to_string();
        let name = self.allocate_name(&base, args);
        self.mangled_states.insert(key, name.clone());
        name
    }

    fn mangled_fun_name(&mut self, key: &FunKey) -> String {
        if let Some(n) = self.mangled_funcs.get(key) {
            return n.clone();
        }
        let name = match key {
            FunKey::Free(ix, args) => {
                let base = anumspan_to_str(&self.prog.funcs[*ix].name).to_string();
                self.allocate_name(&base, args)
            }
            FunKey::ImplMethod { target: (tk, tix, targs), impl_ix, item_ix, method_args } => {
                let ty_name = match tk {
                    TargetKind::Struct => self.mangled_struct_name(*tix, targs),
                    TargetKind::Enum => self.mangled_enum_name(*tix, targs),
                    TargetKind::State => self.mangled_state_name(*tix, targs),
                };
                let mname = match &self.prog.impls[*impl_ix].items[*item_ix] {
                    ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => {
                        anumspan_to_str(&decl.name).to_string()
                    }
                    ImplItem::Const(c) => anumspan_to_str(&c.name).to_string(),
                };
                let base = format!("{}__{}", ty_name, mname);
                if method_args.is_empty() {
                    if self.used_names.insert(base.clone()) {
                        base
                    } else {
                        let mut n = 2usize;
                        loop {
                            let alt = format!("{}_{}", base, n);
                            if self.used_names.insert(alt.clone()) {
                                break alt;
                            }
                            n += 1;
                        }
                    }
                } else {
                    self.allocate_name(&base, method_args)
                }
            }
        };
        self.mangled_funcs.insert(key.clone(), name.clone());
        name
    }

    pub fn get_or_alloc_fun_id(&mut self, key: FunKey) -> FunId {
        if let Some(&id) = self.fun_ids.get(&key) {
            return id;
        }
        let id = FunId(self.fun_key_by_id.len() as u32);
        self.fun_key_by_id.push(key.clone());
        self.fun_ids.insert(key, id);
        id
    }

    pub fn get_or_alloc_sm_id(&mut self, key: StateMethodKey) -> StateMethodId {
        if let Some(&id) = self.state_method_ids.get(&key) {
            return id;
        }
        let id = StateMethodId(self.state_method_key_by_id.len() as u32);
        self.state_method_key_by_id.push(key.clone());
        self.state_method_ids.insert(key, id);
        id
    }

    fn span_of_fun_key(&self, key: &FunKey) -> Span {
        match key {
            FunKey::Free(ix, _) => self.span_of(&self.prog.funcs[*ix].name),
            FunKey::ImplMethod { impl_ix, item_ix, .. } => {
                match &self.prog.impls[*impl_ix].items[*item_ix] {
                    ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => {
                        self.span_of(&decl.name)
                    }
                    ImplItem::Const(c) => self.span_of(&c.name),
                }
            }
        }
    }

    fn span_of_sm_key(&self, key: &StateMethodKey) -> Span {
        match &self.prog.impls[key.impl_ix].items[key.item_ix] {
            ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => self.span_of(&decl.name),
            ImplItem::Const(c) => self.span_of(&c.name),
        }
    }

    fn build_template_env(&self, owner: &str, args: &[MonoArg]) -> GenericEnv {
        let mut genv = GenericEnv::default();
        if let Some(ks) = self.kinds.by_name.get(owner) {
            for ((pname, _), arg) in ks.iter().zip(args.iter()) {
                match arg {
                    MonoArg::Type(mt) => {
                        genv.types.insert(pname.clone(), mt.clone());
                    }
                    MonoArg::Const(v) => {
                        genv.consts.insert(pname.clone(), ConstVal::unsized_uint(*v));
                    }
                }
            }
        }
        genv
    }

    // ---- Type & Generic Argument Resolution ------------------------------

    pub fn resolve_mono_args(
        &mut self,
        owner: &str,
        expected: &[(String, ParamKind)],
        args: &[PrecGenericArg],
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
        at: Span,
    ) -> Option<Vec<MonoArg>> {
        if args.len() != expected.len() {
            self.err_span(
                at,
                format!(
                    "`{}` expects {} generic argument(s), found {}",
                    owner,
                    expected.len(),
                    args.len()
                ),
            );
            return None;
        }
        let mut out = Vec::with_capacity(args.len());
        for (ix, (arg, (_, kind))) in args.iter().zip(expected.iter()).enumerate() {
            match kind {
                ParamKind::Type => {
                    let texpr = match arg {
                        PrecGenericArg::Type(t) => t.clone(),
                        PrecGenericArg::Ident(sp) => PrecTypeExpr::Ident(sp.clone()),
                        PrecGenericArg::Const(_) => {
                            self.err_span(
                                at,
                                format!(
                                    "generic argument {} of `{}` must be a type, not a constant",
                                    ix + 1,
                                    owner
                                ),
                            );
                            return None;
                        }
                    };
                    let mt = self.resolve_mono_type(&texpr, genv, lconsts)?;
                    out.push(MonoArg::Type(mt));
                }
                ParamKind::Const => {
                    let expr = match arg {
                        PrecGenericArg::Const(e) => e.clone(),
                        PrecGenericArg::Ident(sp) => PrecResExpr::Ref(sp.clone()),
                        PrecGenericArg::Type(_) => {
                            self.err_span(
                                at,
                                format!(
                                    "generic argument {} of `{}` must be a compile-time constant, not a type",
                                    ix + 1,
                                    owner
                                ),
                            );
                            return None;
                        }
                    };
                    let val = self.eval_const_u128(&expr, genv, lconsts, at)?;
                    out.push(MonoArg::Const(val));
                }
            }
        }
        Some(out)
    }

    pub fn resolve_mono_type(
        &mut self,
        te: &PrecTypeExpr,
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
    ) -> Option<MonoType> {
        match te {
            PrecTypeExpr::Ident(sp) => {
                let name = anumspan_to_str(sp);
                let span = self.span_of(sp);
                if let Some(mt) = genv.types.get(name) {
                    return Some(mt.clone());
                }
                if let Some(&ix) = self.alias_by_name.get(name) {
                    if !self.prog.type_aliases[ix].generic_params.is_empty() {
                        self.err_span(
                            span,
                            format!("generic type `{}` requires explicit generic arguments `<...>`", name),
                        );
                        return None;
                    }
                    return self.query_type_alias(ix, &[], span);
                }
                if let Some(&ix) = self.struct_by_name.get(name) {
                    if !self.prog.structs[ix].generic_params.is_empty() {
                        self.err_span(
                            span,
                            format!("generic struct `{}` requires explicit generic arguments `<...>`", name),
                        );
                        return None;
                    }
                    return Some(MonoType::Struct(ix, Vec::new()));
                }
                if let Some(&ix) = self.enum_by_name.get(name) {
                    if !self.prog.enums[ix].generic_params.is_empty() {
                        self.err_span(
                            span,
                            format!("generic enum `{}` requires explicit generic arguments `<...>`", name),
                        );
                        return None;
                    }
                    return Some(MonoType::Enum(ix, Vec::new()));
                }
                if let Some(&ix) = self.state_by_name.get(name) {
                    if !self.prog.states[ix].generic_params.is_empty() {
                        self.err_span(
                            span,
                            format!("generic state `{}` requires explicit generic arguments `<...>`", name),
                        );
                        return None;
                    }
                    return Some(MonoType::State(ix, Vec::new()));
                }
                match parse_scalar_type_name(name) {
                    Ok(Ty::UInt(w)) => Some(MonoType::UInt(w)),
                    Ok(Ty::SInt(w)) => Some(MonoType::SInt(w)),
                    Ok(_) => unreachable!(),
                    Err(e) => {
                        self.err_span(span, e.message());
                        None
                    }
                }
            }
            PrecTypeExpr::IntWidth { signed, width } => {
                let fallback = typeck::expr_span(self.map, width);
                let w_u128 = self.eval_const_u128_labeled(
                    width,
                    genv,
                    lconsts,
                    fallback,
                    "integer width",
                )?;
                if w_u128 == 0 || w_u128 > u32::MAX as u128 {
                    let prefix = if *signed { "i" } else { "u" };
                    self.err_span(
                        fallback,
                        format!("`{}{}` has an invalid width", prefix, w_u128),
                    );
                    return None;
                }
                let w = w_u128 as u32;
                Some(if *signed { MonoType::SInt(w) } else { MonoType::UInt(w) })
            }
            PrecTypeExpr::Array(elem, len) => {
                let emt = self.resolve_mono_type(elem, genv, lconsts)?;
                let fallback = typeck::expr_span(self.map, len);
                let n = self.eval_const_u128_labeled(len, genv, lconsts, fallback, "array length")?;
                if n == 0 {
                    self.err_span(
                        fallback,
                        "an array length of 0 holds nothing; it must be 1 or more",
                    );
                    return None;
                }
                if n > u32::MAX as u128 {
                    self.err_span(
                        fallback,
                        format!(
                            "array length {} is past what an index can address; the limit is {}",
                            n,
                            u32::MAX
                        ),
                    );
                    return None;
                }
                Some(MonoType::Array(Box::new(emt), n as u32))
            }
            PrecTypeExpr::MemArray { elem, len, kind } => {
                let emt = self.resolve_mono_type(elem, genv, lconsts)?;
                let fallback = typeck::expr_span(self.map, len);
                let n = self.eval_const_u128_labeled(len, genv, lconsts, fallback, "array length")?;
                if n == 0 {
                    self.err_span(
                        fallback,
                        "an array length of 0 holds nothing; it must be 1 or more",
                    );
                    return None;
                }
                if n > u32::MAX as u128 {
                    self.err_span(
                        fallback,
                        format!(
                            "array length {} is past what an index can address; the limit is {}",
                            n,
                            u32::MAX
                        ),
                    );
                    return None;
                }
                Some(MonoType::Mem(Box::new(emt), n as u32, *kind))
            }
            PrecTypeExpr::Generic { name, args } => {
                let tname = anumspan_to_str(name).to_string();
                let span = self.span_of(name);
                if let Some(&ix) = self.alias_by_name.get(&tname) {
                    if self.prog.type_aliases[ix].generic_params.is_empty() {
                        self.err_span(span, format!("`{}` is not generic and takes no `<...>` arguments", tname));
                        return None;
                    }
                    let expected = self.kinds.by_name.get(&tname).cloned().unwrap_or_default();
                    let margs = self.resolve_mono_args(&tname, &expected, args, genv, lconsts, span)?;
                    return self.query_type_alias(ix, &margs, span);
                }
                if let Some(&ix) = self.struct_by_name.get(&tname) {
                    if self.prog.structs[ix].generic_params.is_empty() {
                        self.err_span(span, format!("`{}` is not generic and takes no `<...>` arguments", tname));
                        return None;
                    }
                    let expected = self.kinds.by_name.get(&tname).cloned().unwrap_or_default();
                    let margs = self.resolve_mono_args(&tname, &expected, args, genv, lconsts, span)?;
                    return Some(MonoType::Struct(ix, margs));
                }
                if let Some(&ix) = self.enum_by_name.get(&tname) {
                    if self.prog.enums[ix].generic_params.is_empty() {
                        self.err_span(span, format!("`{}` is not generic and takes no `<...>` arguments", tname));
                        return None;
                    }
                    let expected = self.kinds.by_name.get(&tname).cloned().unwrap_or_default();
                    let margs = self.resolve_mono_args(&tname, &expected, args, genv, lconsts, span)?;
                    return Some(MonoType::Enum(ix, margs));
                }
                if let Some(&ix) = self.state_by_name.get(&tname) {
                    if self.prog.states[ix].generic_params.is_empty() {
                        self.err_span(span, format!("`{}` is not generic and takes no `<...>` arguments", tname));
                        return None;
                    }
                    let expected = self.kinds.by_name.get(&tname).cloned().unwrap_or_default();
                    let margs = self.resolve_mono_args(&tname, &expected, args, genv, lconsts, span)?;
                    return Some(MonoType::State(ix, margs));
                }
                self.err_span(span, format!("`{}` is not a generic type", tname));
                None
            }
        }
    }

    pub fn mono_to_value_ty(&mut self, mt: &MonoType, at: Span, allow_mem: bool) -> Option<Ty> {
        match mt {
            MonoType::UInt(w) => Some(Ty::UInt(*w)),
            MonoType::SInt(w) => Some(Ty::SInt(*w)),
            MonoType::Struct(ix, args) => {
                let def = self.query_struct_def(*ix, args, at)?;
                Some(def.ty())
            }
            MonoType::Enum(ix, args) => {
                let def = self.query_enum_def(*ix, args, at)?;
                Some(def.ty())
            }
            MonoType::State(ix, _) => {
                let name = anumspan_to_str(&self.prog.states[*ix].name);
                self.sink.push(
                    Diag::error(
                        at,
                        format!("`{}` is a `state` container and cannot be used as a value type", name),
                    )
                    .with_note("`state` containers cannot be stored inside a `struct`, passed on a `pipe`, or used as a value type; declare them as leading `var` fields inside a `process`, `sequence`, or another `state`"),
                );
                None
            }
            MonoType::Array(elem, len) => {
                if matches!(&**elem, MonoType::Mem(..)) {
                    self.err_span(
                        at,
                        "an array of memories is not supported; a memory is storage rather than a value",
                    );
                    return None;
                }
                let et = self.mono_to_value_ty(elem, at, false)?;
                let ty = Ty::Array(Box::new(et), *len);
                if ty.checked_bit_width().is_none() {
                    self.err_span(
                        at,
                        format!(
                            "this type is wider than {} bits, which is the widest the compiler can represent",
                            u32::MAX
                        ),
                    );
                    return None;
                }
                Some(ty)
            }
            MonoType::Mem(elem, len, kind) => {
                if !allow_mem {
                    self.err_span(
                        at,
                        "a memory is storage rather than a value and cannot be used here",
                    );
                    return None;
                }
                if matches!(&**elem, MonoType::Mem(..)) {
                    self.err_span(
                        at,
                        "a memory of memories is not supported; a memory is storage rather than a value",
                    );
                    return None;
                }
                let et = self.mono_to_value_ty(elem, at, false)?;
                let ty = Ty::Mem { elem: Box::new(et), len: *len, kind: *kind };
                if ty.checked_bit_width().is_none() {
                    self.err_span(
                        at,
                        format!(
                            "this type is wider than {} bits, which is the widest the compiler can represent",
                            u32::MAX
                        ),
                    );
                    return None;
                }
                Some(ty)
            }
        }
    }

    pub fn resolve_value_ty(
        &mut self,
        te: &PrecTypeExpr,
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
        at: Span,
        allow_mem: bool,
    ) -> Option<Ty> {
        let mt = self.resolve_mono_type(te, genv, lconsts)?;
        self.mono_to_value_ty(&mt, at, allow_mem)
    }

    pub fn ty_to_mono_type(&self, ty: &Ty) -> Option<MonoType> {
        match ty {
            Ty::UInt(w) => Some(MonoType::UInt(*w)),
            Ty::SInt(w) => Some(MonoType::SInt(*w)),
            Ty::Struct { name, .. } => {
                let (ix, args) = self.struct_origin.get(name)?;
                Some(MonoType::Struct(*ix, args.clone()))
            }
            Ty::Enum { name, .. } => {
                let (ix, args) = self.enum_origin.get(name)?;
                Some(MonoType::Enum(*ix, args.clone()))
            }
            Ty::Array(e, n) => Some(MonoType::Array(Box::new(self.ty_to_mono_type(e)?), *n)),
            Ty::Mem { elem, len, kind } => {
                Some(MonoType::Mem(Box::new(self.ty_to_mono_type(elem)?), *len, *kind))
            }
        }
    }

    // ---- Queries ---------------------------------------------------------

    pub fn query_type_alias(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<MonoType> {
        let key_pair = (ix, args.to_vec());
        match self.alias_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::TypeAlias(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::TypeAlias(ix, args.to_vec()), at, is_gen)?;
        self.alias_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let owner = anumspan_to_str(&self.prog.type_aliases[ix].name).to_string();
        let genv = self.build_template_env(&owner, args);
        let target = self.prog.type_aliases[ix].target.clone();
        let res = self.resolve_mono_type(&target, &genv, &HashMap::new());

        self.leave_query(is_gen);
        self.alias_cache.insert(key_pair, CacheEntry::Done(res.clone()));
        res
    }

    pub fn query_const(&mut self, ix: usize) -> Option<ConstVal> {
        let at = self.span_of(&self.prog.consts[ix].name);
        match self.const_cache.get(&ix) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::Const(ix), at);
                return None;
            }
            None => {}
        }
        self.enter_query(QueryKey::Const(ix), at, false)?;
        self.const_cache.insert(ix, CacheEntry::InProgress);

        let expr = self.prog.consts[ix].value.clone();
        let res = self.eval_const_expr(&expr, None, &GenericEnv::default(), &HashMap::new(), at);

        self.leave_query(false);
        self.const_cache.insert(ix, CacheEntry::Done(res.clone()));
        res
    }

    pub fn query_const_by_name(&mut self, name: &str) -> Option<Option<ConstVal>> {
        let &ix = self.const_by_name.get(name)?;
        Some(self.query_const(ix))
    }

    pub fn query_assoc_const(
        &mut self,
        target: &ImplTargetKey,
        cname: &str,
        at: Span,
    ) -> Option<ConstVal> {
        let key = (target.clone(), cname.to_string());
        match self.assoc_const_cache.get(&key) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::AssocConst(target.clone(), cname.to_string()), at);
                return None;
            }
            None => {}
        }
        let (impl_ix, item_ix) = self.find_impl_const(target, cname, at)?;
        let is_gen = !target.2.is_empty();
        self.enter_query(QueryKey::AssocConst(target.clone(), cname.to_string()), at, is_gen)?;
        self.assoc_const_cache.insert(key.clone(), CacheEntry::InProgress);

        let genv = self.build_impl_generic_env(target, impl_ix, None, &[], at);
        let res = if let Some(genv) = genv {
            let expr = match &self.prog.impls[impl_ix].items[item_ix] {
                ImplItem::Const(c) => c.value.clone(),
                _ => unreachable!(),
            };
            self.eval_const_expr(&expr, None, &genv, &HashMap::new(), at)
        } else {
            None
        };

        self.leave_query(is_gen);
        self.assoc_const_cache.insert(key, CacheEntry::Done(res.clone()));
        res
    }

    pub fn query_enum_shell(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<Rc<HirEnumShell>> {
        let key_pair = (ix, args.to_vec());
        match self.enum_shell_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::EnumShell(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::EnumShell(ix, args.to_vec()), at, is_gen)?;
        self.enum_shell_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let res = self.compute_enum_shell(ix, args);

        self.leave_query(is_gen);
        self.enum_shell_cache.insert(key_pair, CacheEntry::Done(res.clone()));
        res
    }

    fn compute_enum_shell(&mut self, ix: usize, args: &[MonoArg]) -> Option<Rc<HirEnumShell>> {
        let decl = self.prog.enums[ix].clone();
        let owner = anumspan_to_str(&decl.name).to_string();
        let mangled = self.mangled_enum_name(ix, args);
        let genv = self.build_template_env(&owner, args);
        let lconsts = HashMap::new();

        if decl.variants.is_empty() {
            self.err_at(&decl.name, format!("enum `{}` has no variants", owner));
            return None;
        }

        let mut variants: Vec<(String, u128)> = Vec::with_capacity(decl.variants.len());
        let mut seen_names: HashSet<String> = HashSet::new();
        let mut seen_discs: HashMap<u128, String> = HashMap::new();
        let mut next_val: Option<u128> = Some(0);

        for v in &decl.variants {
            let vname = anumspan_to_str(&v.name).to_string();
            let vspan = self.span_of(&v.name);
            if !seen_names.insert(vname.clone()) {
                self.err_span(
                    vspan,
                    format!("variant `{}` is declared more than once in `{}`", vname, owner),
                );
                return None;
            }
            let disc = match v.discriminant() {
                Some(e) => {
                    self.eval_const_u128_labeled(e, &genv, &lconsts, vspan, "discriminant")?
                }
                None => match next_val {
                    Some(d) => d,
                    None => {
                        self.err_span(
                            vspan,
                            format!(
                                "there is no discriminant after {} for variant `{}` in `{}`",
                                u128::MAX,
                                vname,
                                owner
                            ),
                        );
                        return None;
                    }
                },
            };
            if let Some(prev) = seen_discs.get(&disc) {
                self.err_span(
                    vspan,
                    format!(
                        "discriminant {} for `{}` is already used by `{}` in `{}`",
                        disc, vname, prev, owner
                    ),
                );
                return None;
            }
            seen_discs.insert(disc, vname.clone());
            variants.push((vname, disc));
            next_val = disc.checked_add(1);
        }

        let (max_name, max_disc) = variants
            .iter()
            .max_by_key(|(_, d)| *d)
            .map(|(n, d)| (n.as_str(), *d))
            .unwrap_or(("", 0));
        let needed = bits_for(max_disc);
        let tag_width = if let Some(tag_ty_expr) = &decl.tag_type {
            let dspan = self.span_of(&decl.name);
            let tag_ty = self.resolve_value_ty(tag_ty_expr, &genv, &lconsts, dspan, false)?;
            match tag_ty {
                Ty::UInt(w) => {
                    if w < needed {
                        self.err_span(
                            dspan,
                            format!(
                                "`{}` is {} bits wide, but `{}` ({}) needs {} bits",
                                owner, w, max_name, max_disc, needed
                            ),
                        );
                        return None;
                    }
                    w
                }
                Ty::SInt(w) => {
                    self.sink.push(
                        Diag::error(
                            dspan,
                            format!(
                                "enum `{}` tag type must be unsigned (`uN`), found `i{}`",
                                owner, w
                            ),
                        )
                        .with_note("enum tags must be unsigned (`uN`)"),
                    );
                    return None;
                }
                other => {
                    self.sink.push(
                        Diag::error(
                            dspan,
                            format!(
                                "enum `{}` tag type must be unsigned (`uN`), found `{}`",
                                owner,
                                other.display()
                            ),
                        )
                        .with_note("use an unsigned integer type such as `u2` or `u8`"),
                    );
                    return None;
                }
            }
        } else {
            needed
        };

        // Register generic enum variants so ambiguous bare variant diagnostics work.
        if !args.is_empty() {
            for (vn, _) in &variants {
                let list = self.variant_owners.entry(vn.clone()).or_default();
                if !list.iter().any(|(m, _, _)| m == &mangled) {
                    list.push((mangled.clone(), ix, args.to_vec()));
                }
            }
        }

        Some(Rc::new(HirEnumShell { name: mangled, tag_width, variants }))
    }

    pub fn query_enum_def(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<Rc<HirEnumDef>> {
        let key_pair = (ix, args.to_vec());
        match self.enum_def_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::EnumDef(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::EnumDef(ix, args.to_vec()), at, is_gen)?;
        self.enum_def_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let res = self.compute_enum_def(ix, args, at);

        self.leave_query(is_gen);
        self.enum_def_cache.insert(key_pair, CacheEntry::Done(res.clone()));
        res
    }

    fn compute_enum_def(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<Rc<HirEnumDef>> {
        let shell = self.query_enum_shell(ix, args, at)?;
        let decl = self.prog.enums[ix].clone();
        let owner = anumspan_to_str(&decl.name).to_string();
        let genv = self.build_template_env(&owner, args);
        let lconsts = HashMap::new();

        let mut payloads = HashMap::new();
        let mut payload_width = 0u32;
        for v in &decl.variants {
            let Some(pty_expr) = v.payload() else { continue };
            let vspan = self.span_of(&v.name);
            let mt = self.resolve_mono_type(pty_expr, &genv, &lconsts)?;
            if matches!(mt, MonoType::Mem(..)) {
                self.err_span(vspan, "a memory cannot be an enum payload; it is storage rather than a value");
                return None;
            }
            let pty = self.mono_to_value_ty(&mt, vspan, false)?;
            payload_width = payload_width.max(pty.bit_width());
            payloads.insert(anumspan_to_str(&v.name).to_string(), pty);
        }

        if payload_width > 0 && decl.tag_type.is_some() {
            let dspan = self.span_of(&decl.name);
            let max_d = shell.variants.iter().map(|(_, d)| *d).max().unwrap_or(0);
            let natural_tag = bits_for(max_d);
            self.sink.push(
                Diag::error(
                    dspan,
                    format!("`{}` carries a payload, so its width is not a choice", owner),
                )
                .with_note(format!(
                    "drop the `:` annotation -- {} variant(s) need a {}-bit tag and the widest payload is {} bits, so a value is {}",
                    shell.variants.len(),
                    natural_tag,
                    payload_width,
                    natural_tag + payload_width
                )),
            );
            return None;
        }

        let Some(width) = shell.tag_width.checked_add(payload_width) else {
            self.err_at(
                &decl.name,
                format!(
                    "this type is wider than {} bits, which is the widest the compiler can represent",
                    u32::MAX
                ),
            );
            return None;
        };

        Some(Rc::new(HirEnumDef {
            name: shell.name.clone(),
            width,
            tag_width: shell.tag_width,
            payload_width,
            variants: shell.variants.clone(),
            payloads,
        }))
    }

    pub fn query_struct_def(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<Rc<HirStructDef>> {
        let key_pair = (ix, args.to_vec());
        match self.struct_def_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::StructDef(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::StructDef(ix, args.to_vec()), at, is_gen)?;
        self.struct_def_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let res = self.compute_struct_def(ix, args);

        self.leave_query(is_gen);
        self.struct_def_cache.insert(key_pair, CacheEntry::Done(res.clone()));
        res
    }

    fn compute_struct_def(&mut self, ix: usize, args: &[MonoArg]) -> Option<Rc<HirStructDef>> {
        let decl = self.prog.structs[ix].clone();
        let owner = anumspan_to_str(&decl.name).to_string();
        let mangled = self.mangled_struct_name(ix, args);
        let genv = self.build_template_env(&owner, args);
        let lconsts = HashMap::new();

        for sa in &decl.static_asserts {
            self.eval_static_assert(sa, &genv, &lconsts)?;
        }

        if decl.fields.is_empty() {
            self.err_at(&decl.name, format!("struct `{}` has no fields", owner));
            return None;
        }
        let mut fields = Vec::with_capacity(decl.fields.len());
        let mut seen = HashSet::new();
        for f in &decl.fields {
            let fname = anumspan_to_str(&f.name).to_string();
            let fspan = self.span_of(&f.name);
            if !seen.insert(fname.clone()) {
                self.err_span(
                    fspan,
                    format!("field `{}` is declared more than once in `{}`", fname, owner),
                );
                return None;
            }
            let fty = self.resolve_value_ty(&f.field_type, &genv, &lconsts, fspan, false)?;
            fields.push((fname, fty));
        }

        let def = HirStructDef { name: mangled, fields };
        if def.checked_bit_width().is_none() {
            self.err_at(
                &decl.name,
                format!(
                    "this type is wider than {} bits, which is the widest the compiler can represent",
                    u32::MAX
                ),
            );
            return None;
        }
        Some(Rc::new(def))
    }

    pub fn query_state_def(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<StateId> {
        let key_pair = (ix, args.to_vec());
        match self.state_def_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return *v,
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::StateDef(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::StateDef(ix, args.to_vec()), at, is_gen)?;
        self.state_def_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let res = self.compute_state_def(ix, args);

        self.leave_query(is_gen);
        self.state_def_cache.insert(key_pair, CacheEntry::Done(res));
        res
    }

    fn compute_state_def(&mut self, ix: usize, args: &[MonoArg]) -> Option<StateId> {
        let decl = self.prog.states[ix].clone();
        let owner = anumspan_to_str(&decl.name).to_string();
        let mangled = self.mangled_state_name(ix, args);
        let genv = self.build_template_env(&owner, args);
        let lconsts = HashMap::new();

        for sa in &decl.static_asserts {
            self.eval_static_assert(sa, &genv, &lconsts)?;
        }

        let mut fields = Vec::with_capacity(decl.fields.len());
        let mut seen = HashSet::new();
        for f in &decl.fields {
            let fname = anumspan_to_str(&f.name).to_string();
            let fspan = self.span_of(&f.name);
            if !seen.insert(fname.clone()) {
                self.err_span(
                    fspan,
                    format!("field `{}` is declared more than once in `state {}`", fname, owner),
                );
                return None;
            }
            let mt = self.resolve_mono_type(&f.field_type, &genv, &lconsts)?;
            let kind = match mt {
                MonoType::State(sub_ix, sub_args) => {
                    if f.init.is_some() {
                        self.err_span(
                            fspan,
                            format!("nested `state` field `{}` cannot have an `=` initializer", fname),
                        );
                        return None;
                    }
                    let sub_id = self.query_state_def(sub_ix, &sub_args, fspan)?;
                    HirStateFieldKind::SubState(sub_id)
                }
                MonoType::Mem(elem_mt, len, mem_kind) => {
                    let elem = self.mono_to_value_ty(&elem_mt, fspan, false)?;
                    if mem_kind == MemKind::BankedRam {
                        self.sink.push(
                            Diag::error(fspan, "`#[impl(bkram)]` is not supported yet")
                                .with_note("banking needs a conflict model; `lutram` and `bram` are available"),
                        );
                        return None;
                    }
                    let reset = match &f.init {
                        None => None,
                        Some(init_e) => {
                            let cv = self.eval_const_expr(init_e, Some(&elem), &genv, &lconsts, fspan)?;
                            let bits = self.const_val_to_typed_bits(&cv, &elem, fspan)?;
                            Some(bits)
                        }
                    };
                    if mem_kind == MemKind::BlockRam && reset.is_some() {
                        self.sink.push(
                            Diag::error(fspan, format!("`{}` is a block RAM, which cannot be reset", fname))
                                .with_note("leave the initialiser off; a block RAM powers up from the bitstream, and resetting one costs a flip-flop per bit"),
                        );
                        return None;
                    }
                    let addr_width = bits_for((len - 1) as u128);
                    HirStateFieldKind::Mem { elem, len, kind: mem_kind, addr_width, reset }
                }
                other => {
                    let ty = self.mono_to_value_ty(&other, fspan, false)?;
                    let reset = match &f.init {
                        Some(init_e) => {
                            let cv = self.eval_const_expr(init_e, Some(&ty), &genv, &lconsts, fspan)?;
                            self.const_val_to_typed_bits(&cv, &ty, fspan)?
                        }
                        None => {
                            if let Some(ename) = self.first_enum_in_ty(&ty, fspan) {
                                let msg = if matches!(ty, Ty::Enum { .. }) {
                                    format!("cannot construct enum `{}` with `@zeroed()`", ename)
                                } else {
                                    format!(
                                        "cannot construct `{}` with `@zeroed()` because it contains enum `{}`",
                                        ty.display(),
                                        ename
                                    )
                                };
                                self.sink.push(
                                    Diag::error(fspan, msg)
                                        .with_note("enums must be initialized with one of their declared variants"),
                                );
                                return None;
                            }
                            BitVal::zero(ty.bit_width())
                        }
                    };
                    HirStateFieldKind::Reg { ty, reset }
                }
            };
            fields.push(HirStateField { name: fname, kind, span: fspan });
        }

        let id = StateId(self.state_defs.len() as u32);
        let key_pair = (ix, args.to_vec());
        self.state_ids.insert(key_pair.clone(), id);
        self.state_origin.insert(id, key_pair);
        self.state_defs.push(Some(HirStateDef {
            id,
            name: mangled,
            fields,
            span: self.span_of(&decl.name),
        }));
        Some(id)
    }

    pub fn state_def(&self, id: StateId) -> &HirStateDef {
        self.state_defs[id.0 as usize]
            .as_ref()
            .expect("resolved StateId")
    }

    pub fn state_origin_of(&self, id: StateId) -> (usize, Vec<MonoArg>) {
        self.state_origin[&id].clone()
    }

    pub fn query_fun_sig(&mut self, key: FunKey, at: Span) -> Option<Rc<HirFuncSig>> {
        match self.fun_sig_cache.get(&key) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::FunSig(key), at);
                return None;
            }
            None => {}
        }
        let is_gen = matches!(
            &key,
            FunKey::Free(_, a) if !a.is_empty()
        ) || matches!(
            &key,
            FunKey::ImplMethod { target: (_, _, ta), method_args: ma, .. }
                if !ta.is_empty() || !ma.is_empty()
        );
        self.enter_query(QueryKey::FunSig(key.clone()), at, is_gen)?;
        self.fun_sig_cache.insert(key.clone(), CacheEntry::InProgress);

        let res = self.compute_fun_sig(&key, at);

        self.leave_query(is_gen);
        self.fun_sig_cache.insert(key, CacheEntry::Done(res.clone()));
        res
    }

    fn compute_fun_sig(&mut self, key: &FunKey, at: Span) -> Option<Rc<HirFuncSig>> {
        let id = self.get_or_alloc_fun_id(key.clone());
        let mangled = self.mangled_fun_name(key);
        let (decl, genv, self_param) = match key {
            FunKey::Free(ix, args) => {
                let d = self.prog.funcs[*ix].clone();
                let owner = anumspan_to_str(&d.name).to_string();
                let genv = self.build_template_env(&owner, args);
                (d, genv, None)
            }
            FunKey::ImplMethod { target, impl_ix, item_ix, method_args } => {
                let genv = self.build_impl_generic_env(target, *impl_ix, Some(*item_ix), method_args, at)?;
                let (receiver, d) = match &self.prog.impls[*impl_ix].items[*item_ix] {
                    ImplItem::Fun { receiver, decl } => (receiver.clone(), decl.clone()),
                    _ => return None,
                };
                let self_param = if let Some(recv) = receiver {
                    let self_ty = match target.0 {
                        TargetKind::Struct => {
                            self.query_struct_def(target.1, &target.2, at)?.ty()
                        }
                        TargetKind::Enum => {
                            self.query_enum_def(target.1, &target.2, at)?.ty()
                        }
                        TargetKind::State => return None,
                    };
                    let dir = match recv {
                        SelfReceiver::Value(_) => ParamDir::In,
                        SelfReceiver::Inout(_) => ParamDir::InOut,
                    };
                    Some((dir, self_ty))
                } else {
                    None
                };
                (d, genv, self_param)
            }
        };

        let lconsts = HashMap::new();
        let mut params = Vec::new();
        if let Some((dir, sty)) = self_param {
            params.push(("self".to_string(), dir, sty));
        }
        let mut has_out = false;
        for entry in &decl.args.entries {
            let pname = anumspan_to_str(&entry.arg_name).to_string();
            let pspan = self.span_of(&entry.arg_name);
            let dir = match entry.qualifier {
                ArgTypeQualifier::In => ParamDir::In,
                ArgTypeQualifier::Out => {
                    has_out = true;
                    ParamDir::Out
                }
                ArgTypeQualifier::Inout => ParamDir::InOut,
                _ => {
                    self.err_span(pspan, "pipe parameters need a `process` or `sequence`, not a `fun`");
                    return None;
                }
            };
            let ty = self.resolve_value_ty(&entry.type_expr, &genv, &lconsts, pspan, false)?;
            params.push((pname, dir, ty));
        }
        let return_ty = match &decl.return_type {
            Some(rt) => {
                let rspan = self.span_of(&decl.name);
                if has_out {
                    self.err_span(
                        rspan,
                        "a `fun` cannot have both a `->` return type and an `out` parameter",
                    );
                    return None;
                }
                Some(self.resolve_value_ty(rt, &genv, &lconsts, rspan, false)?)
            }
            None => None,
        };

        Some(Rc::new(HirFuncSig { id, name: mangled, params, return_ty }))
    }

    pub fn query_fun_hir(&mut self, key: FunKey, at: Span) -> Option<Rc<HirFun>> {
        match self.fun_hir_cache.get(&key) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::FunHir(key), at);
                return None;
            }
            None => {}
        }
        let is_gen = matches!(&key, FunKey::Free(_, a) if !a.is_empty())
            || matches!(
                &key,
                FunKey::ImplMethod { target: (_, _, ta), method_args: ma, .. }
                    if !ta.is_empty() || !ma.is_empty()
            );
        self.enter_query(QueryKey::FunHir(key.clone()), at, is_gen)?;
        self.fun_hir_cache.insert(key.clone(), CacheEntry::InProgress);

        let sig = self.query_fun_sig(key.clone(), at);
        let res = if let Some(sig) = sig {
            let (decl, genv, self_param, is_root_decl) = match &key {
                FunKey::Free(ix, args) => {
                    let d = self.prog.funcs[*ix].clone();
                    let owner = anumspan_to_str(&d.name).to_string();
                    let genv = self.build_template_env(&owner, args);
                    (d, genv, None, args.is_empty())
                }
                FunKey::ImplMethod { target, impl_ix, item_ix, method_args } => {
                    let Some(genv) = self.build_impl_generic_env(target, *impl_ix, Some(*item_ix), method_args, at)
                    else {
                        self.leave_query(is_gen);
                        self.fun_hir_cache.insert(key, CacheEntry::Done(None));
                        return None;
                    };
                    let (receiver, d) = match &self.prog.impls[*impl_ix].items[*item_ix] {
                        ImplItem::Fun { receiver, decl } => (receiver.clone(), decl.clone()),
                        _ => unreachable!(),
                    };
                    let sp = receiver.map(|r| {
                        let is_mut = matches!(r, SelfReceiver::Inout(_));
                        (sig.params[0].2.clone(), is_mut)
                    });
                    (d, genv, sp, false)
                }
            };
            typeck::check_fun(
                self,
                &decl,
                self_param,
                sig.id,
                sig.name.clone(),
                is_root_decl,
                &genv,
            )
            .map(Rc::new)
        } else {
            None
        };

        self.leave_query(is_gen);
        self.fun_hir_cache.insert(key.clone(), CacheEntry::Done(res.clone()));
        if res.is_some() && self.emitted_funs_set.insert(key.clone()) {
            self.emitted_funs.push(key);
        }
        res
    }

    pub fn query_state_method_sig(
        &mut self,
        key: StateMethodKey,
        at: Span,
    ) -> Option<StateMethodSig> {
        match self.sm_sig_cache.get(&key) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::StateMethodSig(key), at);
                return None;
            }
            None => {}
        }
        let (state_ix, state_args) = self.state_origin_of(key.state_id);
        let is_gen = !state_args.is_empty() || !key.method_args.is_empty();
        self.enter_query(QueryKey::StateMethodSig(key.clone()), at, is_gen)?;
        self.sm_sig_cache.insert(key.clone(), CacheEntry::InProgress);

        let id = self.get_or_alloc_sm_id(key.clone());
        let target: ImplTargetKey = (TargetKind::State, state_ix, state_args);
        let res = (|| {
            let genv = self.build_impl_generic_env(&target, key.impl_ix, Some(key.item_ix), &key.method_args, at)?;
            let (is_proc, receiver, decl) = match &self.prog.impls[key.impl_ix].items[key.item_ix] {
                ImplItem::Fun { receiver, decl } => (false, receiver.clone(), decl.clone()),
                ImplItem::Proc { receiver, decl } => (true, receiver.clone(), decl.clone()),
                ImplItem::Const(_) => return None,
            };
            let self_mut = matches!(receiver, Some(SelfReceiver::Inout(_)));
            let lconsts = HashMap::new();
            let mut params = Vec::new();
            for entry in &decl.args.entries {
                let pname = anumspan_to_str(&entry.arg_name).to_string();
                let pspan = self.span_of(&entry.arg_name);
                let dir = match entry.qualifier {
                    ArgTypeQualifier::In => ParamDir::In,
                    ArgTypeQualifier::Out => ParamDir::Out,
                    ArgTypeQualifier::Inout => ParamDir::InOut,
                    _ => {
                        self.err_span(pspan, "pipe parameters are not allowed on `state` methods");
                        return None;
                    }
                };
                let ty = self.resolve_value_ty(&entry.type_expr, &genv, &lconsts, pspan, false)?;
                params.push((pname, dir, ty));
            }
            let return_ty = match &decl.return_type {
                Some(rt) => Some(self.resolve_value_ty(
                    rt,
                    &genv,
                    &lconsts,
                    self.span_of(&decl.name),
                    false,
                )?),
                None => None,
            };
            let name = anumspan_to_str(&decl.name).to_string();
            Some(StateMethodSig {
                id,
                state_id: key.state_id,
                name,
                is_proc,
                self_mut,
                params,
                return_ty,
            })
        })();

        self.leave_query(is_gen);
        self.sm_sig_cache.insert(key, CacheEntry::Done(res.clone()));
        res
    }

    pub fn query_state_method_hir(
        &mut self,
        key: StateMethodKey,
        at: Span,
    ) -> Option<Rc<HirStateMethod>> {
        match self.sm_hir_cache.get(&key) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::StateMethodHir(key), at);
                return None;
            }
            None => {}
        }
        let (state_ix, state_args) = self.state_origin_of(key.state_id);
        let is_gen = !state_args.is_empty() || !key.method_args.is_empty();
        self.enter_query(QueryKey::StateMethodHir(key.clone()), at, is_gen)?;
        self.sm_hir_cache.insert(key.clone(), CacheEntry::InProgress);

        let target: ImplTargetKey = (TargetKind::State, state_ix, state_args);
        let res = (|| {
            let sig = self.query_state_method_sig(key.clone(), at)?;
            let genv = self.build_impl_generic_env(&target, key.impl_ix, Some(key.item_ix), &key.method_args, at)?;
            let decl = match &self.prog.impls[key.impl_ix].items[key.item_ix] {
                ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => decl.clone(),
                ImplItem::Const(_) => return None,
            };
            typeck::check_state_method(
                self,
                sig.state_id,
                sig.is_proc,
                sig.self_mut,
                &decl,
                sig.id,
                sig.name,
                &genv,
            )
            .map(Rc::new)
        })();

        self.leave_query(is_gen);
        self.sm_hir_cache.insert(key, CacheEntry::Done(res.clone()));
        res
    }

    pub fn query_extern_sig(&mut self, ix: usize) -> Option<HirExtern> {
        let at = self.span_of(&self.prog.externs[ix].name);
        match self.extern_cache.get(&ix) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::ExternSig(ix), at);
                return None;
            }
            None => {}
        }
        self.enter_query(QueryKey::ExternSig(ix), at, false)?;
        self.extern_cache.insert(ix, CacheEntry::InProgress);

        let decl = self.prog.externs[ix].clone();
        let res = self.compute_graph_ports(&decl.args, &GenericEnv::default(), "extern").map(
            |ports| HirExtern {
                name: anumspan_to_str(&decl.name).to_string(),
                ports,
                span: at,
            },
        );

        self.leave_query(false);
        self.extern_cache.insert(ix, CacheEntry::Done(res.clone()));
        res
    }

    pub fn compute_graph_ports(
        &mut self,
        args: &crate::parse::PrecArgDefTuple,
        genv: &GenericEnv,
        kind_label: &str,
    ) -> Option<Vec<HirGraphPort>> {
        let mut seen = HashSet::new();
        let mut ports = Vec::new();
        let lconsts = HashMap::new();
        for entry in &args.entries {
            let name = anumspan_to_str(&entry.arg_name).to_string();
            let pspan = self.span_of(&entry.arg_name);
            if !seen.insert(name.clone()) {
                self.err_span(
                    pspan,
                    format!("`{}` uses the same name twice: `{}`", kind_label, name),
                );
                return None;
            }
            let kind = match entry.qualifier {
                ArgTypeQualifier::BufferIn => {
                    let ty = self.resolve_value_ty(&entry.type_expr, genv, &lconsts, pspan, false)?;
                    HirGraphPortKind::Pipe { is_input: true, ty }
                }
                ArgTypeQualifier::BufferOut => {
                    let ty = self.resolve_value_ty(&entry.type_expr, genv, &lconsts, pspan, false)?;
                    HirGraphPortKind::Pipe { is_input: false, ty }
                }
                ArgTypeQualifier::WireIn => {
                    let ty = self.resolve_value_ty(&entry.type_expr, genv, &lconsts, pspan, false)?;
                    HirGraphPortKind::Wire { is_input: true, ty }
                }
                ArgTypeQualifier::WireOut => {
                    let ty = self.resolve_value_ty(&entry.type_expr, genv, &lconsts, pspan, false)?;
                    HirGraphPortKind::Wire { is_input: false, ty }
                }
                _ => {
                    self.err_span(
                        pspan,
                        format!(
                            "`{}` is not a pipe or a wire (expected `buffer in`, `buffer out`, `wire in`, or `wire out`)",
                            name
                        ),
                    );
                    return None;
                }
            };
            ports.push(HirGraphPort { name, kind, span: pspan });
        }
        Some(ports)
    }

    pub fn query_proc_hir(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<Rc<HirProcess>> {
        let key_pair = (ix, args.to_vec());
        match self.proc_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::ProcHir(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::ProcHir(ix, args.to_vec()), at, is_gen)?;
        self.proc_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let decl = self.prog.procs[ix].clone();
        let owner = anumspan_to_str(&decl.name).to_string();
        let mangled = if let Some(n) = self.mangled_procs.get(&key_pair) {
            n.clone()
        } else {
            let n = self.allocate_name(&owner, args);
            self.mangled_procs.insert(key_pair.clone(), n.clone());
            n
        };
        let genv = self.build_template_env(&owner, args);
        let res = typeck::check_process(self, &decl, mangled, &genv).map(Rc::new);

        self.leave_query(is_gen);
        self.proc_cache.insert(key_pair.clone(), CacheEntry::Done(res.clone()));
        if res.is_some() && self.emitted_procs_set.insert(key_pair.clone()) {
            self.emitted_procs.push(key_pair);
        }
        res
    }

    pub fn query_seq_hir(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<Rc<HirSequence>> {
        let key_pair = (ix, args.to_vec());
        match self.seq_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::SeqHir(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::SeqHir(ix, args.to_vec()), at, is_gen)?;
        self.seq_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let decl = self.prog.seqs[ix].clone();
        let owner = anumspan_to_str(&decl.name).to_string();
        let mangled = if let Some(n) = self.mangled_seqs.get(&key_pair) {
            n.clone()
        } else {
            let n = self.allocate_name(&owner, args);
            self.mangled_seqs.insert(key_pair.clone(), n.clone());
            n
        };
        let genv = self.build_template_env(&owner, args);
        let res = typeck::check_sequence(self, &decl, mangled, &genv).map(Rc::new);

        self.leave_query(is_gen);
        self.seq_cache.insert(key_pair.clone(), CacheEntry::Done(res.clone()));
        if res.is_some() && self.emitted_seqs_set.insert(key_pair.clone()) {
            self.emitted_seqs.push(key_pair);
        }
        res
    }

    pub fn query_graph_hir(
        &mut self,
        ix: usize,
        args: &[MonoArg],
        at: Span,
    ) -> Option<Rc<HirGraph>> {
        let key_pair = (ix, args.to_vec());
        match self.graph_cache.get(&key_pair) {
            Some(CacheEntry::Done(v)) => return v.clone(),
            Some(CacheEntry::InProgress) => {
                self.report_cycle(&QueryKey::GraphHir(ix, args.to_vec()), at);
                return None;
            }
            None => {}
        }
        let is_gen = !args.is_empty();
        self.enter_query(QueryKey::GraphHir(ix, args.to_vec()), at, is_gen)?;
        self.graph_cache.insert(key_pair.clone(), CacheEntry::InProgress);

        let decl = self.prog.graphs[ix].clone();
        let owner = anumspan_to_str(&decl.name).to_string();
        let mangled = if let Some(n) = self.mangled_graphs.get(&key_pair) {
            n.clone()
        } else {
            let n = self.allocate_name(&owner, args);
            self.mangled_graphs.insert(key_pair.clone(), n.clone());
            n
        };
        let genv = self.build_template_env(&owner, args);
        let res = typeck::check_graph(self, &decl, mangled, &genv).map(Rc::new);

        self.leave_query(is_gen);
        self.graph_cache.insert(key_pair.clone(), CacheEntry::Done(res.clone()));
        if res.is_some() && self.emitted_graphs_set.insert(key_pair.clone()) {
            self.emitted_graphs.push(key_pair);
        }
        res
    }

    pub fn resolve_graph_instance(
        &mut self,
        module: &str,
        gargs: &[PrecGenericArg],
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
        at: Span,
    ) -> Option<String> {
        if module == "@merge" || module == "@split" {
            if !gargs.is_empty() {
                self.err_span(at, format!("`{}` takes no generic arguments", module));
                return None;
            }
            return Some(module.to_string());
        }
        if let Some(&ix) = self.proc_by_name.get(module) {
            let is_gen = !self.prog.procs[ix].generic_params.is_empty();
            if is_gen {
                let expected = self.kinds.by_name.get(module).cloned().unwrap_or_default();
                let margs = self.resolve_mono_args(module, &expected, gargs, genv, lconsts, at)?;
                let p = self.query_proc_hir(ix, &margs, at)?;
                return Some(p.name.clone());
            } else if !gargs.is_empty() {
                self.err_span(at, format!("`{}` is not generic and takes no `<...>` arguments", module));
                return None;
            }
            return Some(module.to_string());
        }
        if let Some(&ix) = self.seq_by_name.get(module) {
            let is_gen = !self.prog.seqs[ix].generic_params.is_empty();
            if is_gen {
                let expected = self.kinds.by_name.get(module).cloned().unwrap_or_default();
                let margs = self.resolve_mono_args(module, &expected, gargs, genv, lconsts, at)?;
                let s = self.query_seq_hir(ix, &margs, at)?;
                return Some(s.name.clone());
            } else if !gargs.is_empty() {
                self.err_span(at, format!("`{}` is not generic and takes no `<...>` arguments", module));
                return None;
            }
            return Some(module.to_string());
        }
        if let Some(&ix) = self.graph_by_name.get(module) {
            let is_gen = !self.prog.graphs[ix].generic_params.is_empty();
            if is_gen {
                let expected = self.kinds.by_name.get(module).cloned().unwrap_or_default();
                let margs = self.resolve_mono_args(module, &expected, gargs, genv, lconsts, at)?;
                let g = self.query_graph_hir(ix, &margs, at)?;
                return Some(g.name.clone());
            } else if !gargs.is_empty() {
                self.err_span(at, format!("`{}` is not generic and takes no `<...>` arguments", module));
                return None;
            }
            return Some(module.to_string());
        }
        if self.extern_by_name.contains_key(module) {
            if !gargs.is_empty() {
                self.err_span(at, format!("`{}` is an `extern` and takes no generic arguments", module));
                return None;
            }
            return Some(module.to_string());
        }
        // Let downstream `ir_graph` report unknown module name cleanly if non-generic,
        // or report here if generic args were passed.
        if !gargs.is_empty() {
            self.err_span(at, format!("unknown generic module `{}`", module));
            return None;
        }
        Some(module.to_string())
    }

    // ---- `impl` Target Matching & Specificity ----------------------------

    fn match_impl_target(
        &mut self,
        vim: &ValidatedImpl,
        target: &ImplTargetKey,
        at: Span,
    ) -> Option<(usize, HashMap<String, MonoArg>)> {
        if vim.target_kind != target.0 || vim.target_ix != target.1 {
            return None;
        }
        if vim.target_args.len() != target.2.len() {
            return None;
        }
        let target_kinds = self
            .kinds
            .by_name
            .get(&vim.target_name)
            .cloned()
            .unwrap_or_default();
        let mut bindings: HashMap<String, MonoArg> = HashMap::new();
        let mut specificity = 0usize;
        let empty_genv = GenericEnv::default();
        let empty_lc = HashMap::new();

        for (ix, (pat, actual)) in vim.target_args.iter().zip(target.2.iter()).enumerate() {
            if let PrecGenericArg::Ident(sp) = pat
                && is_generic_param_name(anumspan_to_str(sp))
            {
                let pname = anumspan_to_str(sp).to_string();
                if let Some(prev) = bindings.get(&pname) {
                    if prev != actual {
                        return None;
                    }
                    specificity += 1;
                } else {
                    bindings.insert(pname, actual.clone());
                }
            } else {
                let expected_kind = target_kinds
                    .get(ix)
                    .map(|(_, k)| *k)
                    .unwrap_or(ParamKind::Type);
                let concrete_pat = match expected_kind {
                    ParamKind::Type => {
                        let texpr = match pat {
                            PrecGenericArg::Type(t) => t.clone(),
                            PrecGenericArg::Ident(sp) => PrecTypeExpr::Ident(sp.clone()),
                            PrecGenericArg::Const(_) => return None,
                        };
                        MonoArg::Type(self.resolve_mono_type(&texpr, &empty_genv, &empty_lc)?)
                    }
                    ParamKind::Const => {
                        let expr = match pat {
                            PrecGenericArg::Const(e) => e.clone(),
                            PrecGenericArg::Ident(sp) => PrecResExpr::Ref(sp.clone()),
                            PrecGenericArg::Type(_) => return None,
                        };
                        MonoArg::Const(self.eval_const_u128(&expr, &empty_genv, &empty_lc, at)?)
                    }
                };
                if &concrete_pat != actual {
                    return None;
                }
                specificity += 1;
            }
        }
        Some((specificity, bindings))
    }

    pub fn find_impl_method(
        &mut self,
        target: &ImplTargetKey,
        mname: &str,
        at: Span,
    ) -> Option<(usize, usize)> {
        let impls = self.kinds.validated_impls.clone();
        let mut best: Vec<(usize, usize, usize)> = Vec::new();
        for vim in &impls {
            let item_ix = self.prog.impls[vim.impl_ix].items.iter().position(|it| match it {
                ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => {
                    anumspan_to_str(&decl.name) == mname
                }
                ImplItem::Const(_) => false,
            });
            let Some(item_ix) = item_ix else { continue };
            if let Some((spec, _)) = self.match_impl_target(vim, target, at) {
                best.push((spec, vim.impl_ix, item_ix));
            }
        }
        if best.is_empty() {
            return None;
        }
        let max_spec = best.iter().map(|(s, _, _)| *s).max().unwrap();
        let winners: Vec<_> = best.into_iter().filter(|(s, _, _)| *s == max_spec).collect();
        if winners.len() > 1 {
            self.err_span(
                at,
                format!("ambiguous `impl` method `{}`: multiple equally specific `impl` blocks match", mname),
            );
            return None;
        }
        Some((winners[0].1, winners[0].2))
    }

    pub fn find_impl_const(
        &mut self,
        target: &ImplTargetKey,
        cname: &str,
        at: Span,
    ) -> Option<(usize, usize)> {
        let impls = self.kinds.validated_impls.clone();
        let mut best: Vec<(usize, usize, usize)> = Vec::new();
        for vim in &impls {
            let item_ix = self.prog.impls[vim.impl_ix].items.iter().position(|it| match it {
                ImplItem::Const(c) => anumspan_to_str(&c.name) == cname,
                _ => false,
            });
            let Some(item_ix) = item_ix else { continue };
            if let Some((spec, _)) = self.match_impl_target(vim, target, at) {
                best.push((spec, vim.impl_ix, item_ix));
            }
        }
        if best.is_empty() {
            return None;
        }
        let max_spec = best.iter().map(|(s, _, _)| *s).max().unwrap();
        let winners: Vec<_> = best.into_iter().filter(|(s, _, _)| *s == max_spec).collect();
        if winners.len() > 1 {
            self.err_span(
                at,
                format!("ambiguous associated const `{}`: multiple equally specific `impl` blocks match", cname),
            );
            return None;
        }
        Some((winners[0].1, winners[0].2))
    }

    pub fn build_impl_generic_env(
        &mut self,
        target: &ImplTargetKey,
        impl_ix: usize,
        item_ix: Option<usize>,
        method_args: &[MonoArg],
        at: Span,
    ) -> Option<GenericEnv> {
        let vim = self
            .kinds
            .validated_impls
            .iter()
            .find(|v| v.impl_ix == impl_ix)?
            .clone();
        let (_, bindings) = self.match_impl_target(&vim, target, at)?;
        let mut genv = GenericEnv::default();
        for (pname, arg) in bindings {
            match arg {
                MonoArg::Type(mt) => {
                    genv.types.insert(pname, mt);
                }
                MonoArg::Const(v) => {
                    genv.consts.insert(pname, ConstVal::unsized_uint(v));
                }
            }
        }
        // Bind method-local generic params if supplied.
        if !method_args.is_empty()
            && let Some(iix) = item_ix
        {
            let item_param_names: Vec<String> = match &self.prog.impls[impl_ix].items[iix] {
                ImplItem::Fun { decl, .. } | ImplItem::Proc { decl, .. } => decl
                    .generic_params
                    .iter()
                    .map(|p| anumspan_to_str(p).to_string())
                    .collect(),
                ImplItem::Const(_) => Vec::new(),
            };
            for (pname, arg) in item_param_names.into_iter().zip(method_args.iter()) {
                match arg {
                    MonoArg::Type(mt) => {
                        genv.types.insert(pname, mt.clone());
                    }
                    MonoArg::Const(v) => {
                        genv.consts.insert(pname, ConstVal::unsized_uint(*v));
                    }
                }
            }
        }
        // Expose all associated consts declared in this `impl` block unqualified.
        for item in &self.prog.impls[impl_ix].items {
            if let ImplItem::Const(c) = item {
                let cn = anumspan_to_str(&c.name).to_string();
                genv.assoc_consts.insert(cn.clone(), (target.clone(), cn));
            }
        }
        Some(genv)
    }

    pub fn impl_method_param_kinds(
        &self,
        impl_ix: usize,
        item_ix: usize,
    ) -> Vec<(String, ParamKind)> {
        self.kinds
            .validated_impls
            .iter()
            .find(|v| v.impl_ix == impl_ix)
            .and_then(|v| v.method_param_kinds.get(item_ix))
            .cloned()
            .unwrap_or_default()
    }

    // ---- Constant Evaluation Wrappers ------------------------------------

    pub fn eval_const_expr(
        &mut self,
        expr: &PrecResExpr,
        want: Option<&Ty>,
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
        fallback_span: Span,
    ) -> Option<ConstVal> {
        let hir = typeck::check_const_expr(self, expr, want, genv, lconsts, fallback_span)?;
        const_eval::eval_expr(self, &hir, &HashMap::new())
    }

    pub fn eval_const_u128(
        &mut self,
        expr: &PrecResExpr,
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
        fallback_span: Span,
    ) -> Option<u128> {
        let cv = self.eval_const_expr(expr, None, genv, lconsts, fallback_span)?;
        match cv.to_nonneg_u128() {
            Ok(v) => Some(v),
            Err(msg) => {
                self.err_span(fallback_span, msg);
                None
            }
        }
    }

    pub fn eval_const_u128_labeled(
        &mut self,
        expr: &PrecResExpr,
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
        fallback_span: Span,
        label: &str,
    ) -> Option<u128> {
        let mark = self.sink.diags_len();
        let res = self.eval_const_u128(expr, genv, lconsts, fallback_span);
        if res.is_none() {
            for d in self.sink.diags_since_mut(mark) {
                if d.msg.contains("divides by zero") {
                    d.msg = format!("{} divides by zero", label);
                } else if d.msg.contains("is not defined")
                    || d.msg.contains("is not in scope")
                {
                    d.msg = format!("{} must be a constant known at compile time", label);
                }
            }
        }
        res
    }

    pub fn const_val_to_typed_bits(
        &mut self,
        cv: &ConstVal,
        want: &Ty,
        at: Span,
    ) -> Option<BitVal> {
        match cv {
            ConstVal::Typed { ty, bits } => {
                if ty == want {
                    Some(bits.clone())
                } else {
                    self.sink.push(
                        Diag::error(
                            at,
                            format!(
                                "expected `{}` for constant value, found `{}`",
                                want.display(),
                                ty.display()
                            ),
                        )
                        .with_note(crate::ir::cast_hint_pub(ty, want)),
                    );
                    None
                }
            }
            ConstVal::UnsizedInt { .. } => match cv.coerce_unsized_to(want) {
                Some(bits) => Some(bits),
                None => {
                    self.err_span(
                        at,
                        format!("constant value does not fit in `{}`", want.display()),
                    );
                    None
                }
            },
        }
    }

    pub fn eval_static_assert(
        &mut self,
        sa: &StaticAssert,
        genv: &GenericEnv,
        lconsts: &HashMap<String, ConstVal>,
    ) -> Option<()> {
        let at = self.span_of(&sa.anchor);
        let cond = self.eval_const_u128(&sa.cond, genv, lconsts, at)?;
        if cond == 0 {
            let msg = sa
                .message
                .as_ref()
                .map(|m| {
                    m.pieces
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_else(|| "static assertion failed".to_string());
            self.err_span(at, msg);
            return None;
        }
        Some(())
    }

    // ---- Lookup Helpers for `typeck` -------------------------------------

    pub fn lookup_enum_def_by_mangled(&mut self, name: &str, at: Span) -> Option<Rc<HirEnumDef>> {
        let (ix, args) = self.enum_origin.get(name)?.clone();
        self.query_enum_def(ix, &args, at)
    }

    pub fn lookup_struct_def_by_mangled(
        &mut self,
        name: &str,
        at: Span,
    ) -> Option<Rc<HirStructDef>> {
        let (ix, args) = self.struct_origin.get(name)?.clone();
        self.query_struct_def(ix, &args, at)
    }

    pub fn lookup_unique_variant(&mut self, vname: &str, at: Span) -> VariantLookup {
        let Some(owners) = self.variant_owners.get(vname).cloned() else {
            return VariantLookup::NotFound;
        };
        if owners.len() > 1 {
            return VariantLookup::Ambiguous(owners.into_iter().map(|(m, _, _)| m).collect());
        }
        let (_, ix, args) = &owners[0];
        let Some(shell) = self.query_enum_shell(*ix, args, at) else {
            return VariantLookup::NotFound;
        };
        let Some(disc) = shell.discriminant_of(vname) else {
            return VariantLookup::NotFound;
        };
        VariantLookup::Unique {
            enum_ix: *ix,
            args: args.clone(),
            discriminant: disc,
        }
    }

    pub fn is_enum_variant_of(
        &mut self,
        enum_ix: usize,
        args: &[MonoArg],
        vname: &str,
        at: Span,
    ) -> bool {
        self.query_enum_shell(enum_ix, args, at)
            .is_some_and(|sh| sh.discriminant_of(vname).is_some())
    }

    pub fn first_enum_in_ty(&mut self, ty: &Ty, at: Span) -> Option<String> {
        match ty {
            Ty::Enum { name, .. } => Some(name.clone()),
            Ty::Array(elem, _) | Ty::Mem { elem, .. } => self.first_enum_in_ty(elem, at),
            Ty::Struct { name, .. } => {
                let def = self.lookup_struct_def_by_mangled(name, at)?;
                for (_, fty) in &def.fields {
                    if let Some(e) = self.first_enum_in_ty(fty, at) {
                        return Some(e);
                    }
                }
                None
            }
            Ty::UInt(_) | Ty::SInt(_) => None,
        }
    }
}

impl<'a> ConstEvalHost for SemaDb<'a> {
    fn get_fun_hir(&mut self, fun: FunId) -> Option<Rc<HirFun>> {
        let key = self.fun_key_by_id.get(fun.0 as usize)?.clone();
        let sp = self.span_of_fun_key(&key);
        self.query_fun_hir(key, sp)
    }

    fn record_const_call(&mut self, fun: FunId) {
        if let Some(set) = &mut self.const_call_collector {
            set.insert(fun);
        }
    }

    fn max_const_steps(&self) -> usize {
        self.max_const_steps
    }

    fn push_diag(&mut self, diag: Diag) {
        self.sink.push(diag);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitval::DEFAULT_MAX_CONST_STEPS;
    use crate::diag::SourceMap;
    use crate::driver::parse_source;

    fn check_map_with_steps(map: &SourceMap, max_steps: usize) -> Result<HirProgram, String> {
        let parsed = parse_source(map).map_err(|d| map.render_all(&d))?;
        let mut sink = DiagSink::new(map);
        let raw = RawProgram::from_decls(map, &parsed.decls, &mut sink);
        if sink.has_errors() {
            return Err(map.render_all(&sink.into_diags()));
        }
        let mut db = SemaDb::new(map, raw, max_steps);
        let prog = db.check_all();
        if db.sink.has_errors() {
            return Err(map.render_all(&db.sink.into_diags()));
        }
        prog.ok_or_else(|| "sema returned None without diagnostics".to_string())
    }

    fn check_src_with_steps(src: &str, max_steps: usize) -> Result<HirProgram, String> {
        let map = SourceMap::new("t.ddl", src);
        check_map_with_steps(&map, max_steps)
    }

    fn check_src(src: &str) -> Result<HirProgram, String> {
        check_src_with_steps(src, DEFAULT_MAX_CONST_STEPS)
    }

    #[test]
    fn ctfe_fun_in_const_and_register_reset_and_type_level() {
        let src = concat!(
            "fun double_w (x: u8) -> u8\n",
            "  return x + x\n",
            "\n",
            "fun make_mask (n: u8) -> u8\n",
            "  var m: u8 = 8'd0\n",
            "  for i in 0..8\n",
            "    if @zext(i, 8) < n then\n",
            "      m = m | (8'd1 << i)\n",
            "  return m\n",
            "\n",
            "const W = double_w(8'd4)\n",
            "const M = make_mask(8'd5)\n",
            "\n",
            "struct Wide\n",
            "  a: u64\n",
            "  b: u64\n",
            "  c: u64\n",
            "\n",
            "enum St: u2\n",
            "  A = 1\n",
            "  B = 2\n",
            "\n",
            "struct WideEnum\n",
            "  a: u64\n",
            "  b: u64\n",
            "  st: St\n",
            "\n",
            "enum SmallTag: u<double_w(8'd1)>\n",
            "  X = 0\n",
            "  Y = 1\n",
            "\n",
            "process p (inp: buffer in u<double_w(8'd4)>, outp: buffer out [u8; double_w(8'd2)])\n",
            "  var mask_r: u8 = make_mask(8'd3)\n",
            "  var big: Wide = Wide(64'd1, 64'd2, 64'd3)\n",
            "  var we: WideEnum = WideEnum(64'd1, 64'd2, St::A)\n",
            "  var rep130: u130 = @rep(St::A, 65)\n",
            "  var mem: #[impl(lutram)] [St; 65] = St::A\n",
            "  loop\n",
            "    let (x, ok) = @try_rcv(inp)\n",
            "    if ok then\n",
            "      mask_r = x & M\n",
            "      let st_u: u2 = @cast(we.st)\n",
            "      let mem_u: u2 = @cast(mem[0])\n",
            "      let packed: [u8; 4] = @cast({mask_r, @trunc(big.a, 8), @zext(st_u, 8), W ^ @trunc(rep130, 8) ^ @zext(mem_u, 8)})\n",
            "      @try_send(outp, packed)\n",
        );
        let prog = check_src(src).unwrap_or_else(|e| panic!("sema failed:\n{}", e));
        let p = &prog.procs[0];
        assert_eq!(p.regs.len(), 4);
        assert_eq!(p.regs[0].reset, BitVal::from_u128(0b111, 8));
        assert_eq!(p.regs[1].ty.bit_width(), 192);
        assert_eq!(p.regs[1].reset.slice(191, 128).to_u128_lossy(), 1);
        assert_eq!(p.regs[1].reset.slice(127, 64).to_u128_lossy(), 2);
        assert_eq!(p.regs[1].reset.slice(63, 0).to_u128_lossy(), 3);
        assert_eq!(p.regs[2].ty.bit_width(), 130);
        assert_eq!(p.regs[2].reset.slice(1, 0).to_u128_lossy(), 1);
        assert_eq!(p.regs[3].ty.bit_width(), 130);
        assert_eq!(p.regs[3].reset.slice(1, 0).to_u128_lossy(), 1);
        assert_eq!(p.regs[3].reset.slice(129, 128).to_u128_lossy(), 1);
        assert_eq!(p.mems.len(), 1);
        assert_eq!(p.mems[0].reset, Some(BitVal::from_u128(1, 2)));
    }

    #[test]
    fn ctfe_inout_helper_and_assoc_method_and_assert() {
        let src = concat!(
            "struct Pair\n",
            "  x: u8\n",
            "  y: u8\n",
            "\n",
            "impl Pair\n",
            "  fun bump (inout self, d: u8)\n",
            "    self.x = self.x + d\n",
            "    self.y = self.y + d + 8'd1\n",
            "\n",
            "  fun mk () -> Pair\n",
            "    var p = Pair(8'd10, 8'd20)\n",
            "    p.bump(8'd5)\n",
            "    @assert(p.x == 8'd15, \"bad x\")\n",
            "    return p\n",
            "\n",
            "process p (outp: buffer out Pair)\n",
            "  var cur: Pair = Pair::mk()\n",
            "  loop\n",
            "    @try_send(outp, cur)\n",
        );
        let prog = check_src(src).unwrap_or_else(|e| panic!("sema failed:\n{}", e));
        let reset = &prog.procs[0].regs[0].reset;
        // MSB is x (15), LSB is y (26).
        assert_eq!(reset.slice(15, 8).to_u128_lossy(), 15);
        assert_eq!(reset.slice(7, 0).to_u128_lossy(), 26);
    }

    #[test]
    fn ctfe_assert_and_fatal_fail_at_compile_time() {
        let src_assert = concat!(
            "fun bad () -> u8\n",
            "  @assert(1'b0, \"compile boom\")\n",
            "  return 8'd0\n",
            "const X = bad()\n",
        );
        let err = check_src(src_assert).expect_err("expected compile-time assert failure");
        assert!(err.contains("compile boom"), "{}", err);

        let src_fatal = concat!(
            "fun bad () -> u8\n",
            "  @fatal(1'b0, \"fatal boom\")\n",
            "  return 8'd0\n",
            "const X = bad()\n",
        );
        let err = check_src(src_fatal).expect_err("expected compile-time fatal failure");
        assert!(err.contains("fatal boom"), "{}", err);
    }

    #[test]
    fn ctfe_errors_cycles_div_zero_oob_and_fuel() {
        let cyc = "const A = B\nconst B = A\n";
        let err = check_src(cyc).expect_err("expected cycle");
        assert!(err.contains("cycle"), "{}", err);

        let rec = concat!(
            "fun f (x: u8) -> u8\n",
            "  return f(x)\n",
            "const X = f(8'd1)\n",
        );
        let err = check_src(rec).expect_err("expected recursion cycle");
        assert!(err.contains("calls itself") || err.contains("cycle"), "{}", err);

        let div0 = concat!(
            "fun d (x: u8, y: u8) -> u8\n",
            "  return x / y\n",
            "const X = d(8'd10, 8'd0)\n",
        );
        let err = check_src(div0).expect_err("expected div by zero");
        assert!(err.contains("zero"), "{}", err);

        let oob = concat!(
            "fun s (b: u4) -> u4\n",
            "  return @slice(8'hFF, b, 4)\n",
            "const X = s(4'd6)\n",
        );
        let err = check_src(oob).expect_err("expected OOB slice");
        assert!(err.contains("runs past the end"), "{}", err);

        let fuel = concat!(
            "fun spin () -> u8\n",
            "  var s: u8 = 8'd0\n",
            "  for i in 0..50\n",
            "    s = s + 8'd1\n",
            "  return s\n",
            "const X = spin()\n",
        );
        let err = check_src_with_steps(fuel, 10).expect_err("expected fuel error");
        assert!(err.contains("step limit") || err.contains("--const-steps"), "{}", err);
    }

    #[test]
    fn tier_a_eagerly_checks_uncalled_concrete_impl_methods() {
        let src = concat!(
            "struct Box8\n",
            "  v: u8\n",
            "\n",
            "impl Box8\n",
            "  fun broken (self) -> u8\n",
            "    return 16'd0\n",
        );
        let err = check_src(src).expect_err("expected Tier A eager check error");
        assert!(err.contains("u16") && err.contains("u8"), "{}", err);
    }

    #[test]
    fn std_bitset_and_lru_ctfe_constructors_work() {
        let mut src = String::new();
        for p in ["std/option.ddl", "std/bitset.ddl", "std/lru.ddl"] {
            let text = std::fs::read_to_string(p).unwrap();
            for line in text.lines() {
                if !line.trim_start().starts_with("import ") {
                    src.push_str(line);
                }
                src.push('\n');
            }
        }
        src.push_str(concat!(
            "const FULL32 = BitSet::<32>::full()\n",
            "const EMPTY_LRU = Lru::<8>::empty()\n",
            "\n",
            "process p (inp: buffer in u5, outp: buffer out u1)\n",
            "  var busy: BitSet<32> = BitSet::<32>::empty()\n",
            "  var full_r: BitSet<32> = BitSet::<32>::full()\n",
            "  var lru: Lru<8> = Lru::<8>::empty()\n",
            "  loop\n",
            "    let (idx, ok) = @try_rcv(inp)\n",
            "    if ok then\n",
            "      busy.set(idx)\n",
            "      @try_send(outp, busy.test(idx) & full_r.test(idx) & FULL32.test(idx) & (lru.victim() == EMPTY_LRU.victim()))\n",
        ));
        let prog = check_src(&src).unwrap_or_else(|e| panic!("sema:\n{}", e));
        assert_eq!(prog.procs[0].regs[0].reset, BitVal::zero(32));
        assert_eq!(prog.procs[0].regs[1].reset, BitVal::from_u128(0xFFFF_FFFF, 32));
        assert_eq!(prog.procs[0].regs[2].reset, BitVal::zero(64));
    }

    #[test]
    fn all_examples_typecheck_via_sema_db() {
        let dir = std::fs::read_dir("examples").unwrap();
        let mut checked = 0usize;
        for entry in dir {
            let path = entry.unwrap().path();
            if path.extension().and_then(|s| s.to_str()) != Some("ddl") {
                continue;
            }
            let mut loader = crate::source::Loader::new(vec![]);
            loader.add_root(&path).unwrap();
            let (map, load_diags) = loader.finish();
            assert!(load_diags.is_empty(), "load {:?}:\n{}", path, map.render_all(&load_diags));
            check_map_with_steps(&map, DEFAULT_MAX_CONST_STEPS)
                .unwrap_or_else(|e| panic!("sema failed on {:?}:\n{}", path, e));
            checked += 1;
        }
        assert!(checked > 0);
    }
}
