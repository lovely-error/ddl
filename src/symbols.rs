// The global symbol table.
//
// Nothing used to populate one. `sema.rs` starts from an empty `HashSet`, so
// every reference to a user-defined type and every call to a user-defined
// function reported "unknown" -- which is why no DDL program with more than
// one declaration could ever have worked.
//
// Built once, after precedence resolution and before lowering, from the whole
// declaration list. That ordering is what makes declarations mutually visible:
// a `fun` may call one declared below it, and may name an enum declared
// anywhere in the file.

use std::collections::HashMap;

use crate::diag::{Diag, DiagSink};
use crate::lex::{AlphanumSpan, ArgTypeQualifier};
use crate::parse::{
    ConstDecl, EnumDecl, FunctionDecl, StaticAssert, StructDecl, TypeAliasDecl, anumspan_to_str,
};
use crate::ty::{Ty, bits_for, const_eval_folded_with, const_eval_with};

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    /// Tag plus payload. A variant's bits are `{tag, payload}` -- the tag in
    /// the HIGH bits, matching the way a struct puts its first field there, so
    /// the layout is the one a reader already knows.
    pub width: u32,
    /// Declared by `enum Name: uN` when no variant carries a payload, and
    /// derived from the largest discriminant when one does -- a tagged union
    /// may not be annotated, because the number would name the tag while
    /// reading as the width of the whole value.
    pub tag_width: u32,
    /// The widest payload any variant carries, and zero when none does. A
    /// variant with a narrower payload leaves the spare bits undefined; only
    /// the tag says which reading is the live one.
    pub payload_width: u32,
    /// In declaration order, which is also the order a `match` must cover.
    pub variants: Vec<(String, u128)>,
    /// Payload type by variant name, for the variants that carry one.
    pub payloads: HashMap<String, Ty>,
}

impl EnumDef {
    /// Whether any variant carries a payload, which is what decides whether a
    /// value of this enum is its own tag or has one inside it.
    pub fn is_tagged_union(&self) -> bool {
        self.payload_width > 0
    }

    /// The payload a variant carries, if it carries one.
    pub fn payload_of(&self, variant: &str) -> Option<&Ty> {
        self.payloads.get(variant)
    }

    /// The whole value a payload-free variant is: the tag, shifted up over the
    /// payload field it does not use.
    ///
    /// `None` when that value has no constant form. `Op::Const` is a `u128`,
    /// and an enum can be declared wider: `A(u128) | B` is 129 bits, so the
    /// tag belongs in bit 128 and the shift ran off the top of the word. Debug
    /// panicked on the overflow; release wrapped and emitted `129'd1`, putting
    /// the tag in the payload's lowest bit -- a wrong value that synthesizes.
    pub fn bare_value(&self, discriminant: u128) -> Option<u128> {
        if self.width > 128 {
            return None;
        }
        let shifted = discriminant.checked_shl(self.payload_width)?;
        // A shift that fits the word can still push the tag out of it.
        (shifted >> self.payload_width == discriminant).then_some(shifted)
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
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    /// Declaration order. The FIRST field occupies the HIGH bits, matching
    /// SystemVerilog packed structs, so a DDL struct and its SV counterpart
    /// have the same bit layout and can cross a module boundary unchanged.
    pub fields: Vec<(String, Ty)>,
}

impl StructDef {
    /// Checked counterpart of `bit_width`, used when the struct is built.
    pub fn checked_bit_width(&self) -> Option<u32> {
        self.fields
            .iter()
            .try_fold(0u32, |acc, (_, t)| acc.checked_add(t.checked_bit_width()?))
    }

    pub fn bit_width(&self) -> u32 {
        self.fields.iter().map(|(_, t)| t.bit_width()).sum()
    }

    /// Inclusive `(hi, lo)` bit range of a field.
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

    pub fn field_ty(&self, field: &str) -> Option<Ty> {
        self.fields.iter().find(|(n, _)| n == field).map(|(_, t)| t.clone())
    }

    pub fn ty(&self) -> Ty {
        Ty::Struct { name: self.name.clone(), width: self.bit_width() }
    }
}

/// Everything the lowering needs to know about a function it is calling.
#[derive(Debug, Clone)]
pub struct FuncSig {
    pub name: String,
    /// `(name, direction, ty)` in declaration order.
    pub params: Vec<(String, ParamDir, Ty)>,
    /// Declared `-> T` return type, if present. Cannot coexist with explicit
    /// `out` parameters, though it coexists freely with `inout` parameters.
    pub return_ty: Option<Ty>,
}

/// How a parameter passes, from desc.md:82-87.
///
/// `In` is by value. `Out` is by reference, write-only -- which is how a
/// function returns more than one thing. `InOut` is by reference and readable:
/// it takes an argument like an input AND updates the caller's variable like
/// an output, so it appears in both lists below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

impl FuncSig {
    /// Parameters that an argument is written for, in declaration order.
    pub fn inputs(&self) -> impl Iterator<Item = &(String, ParamDir, Ty)> {
        self.params.iter().filter(|(_, dir, _)| dir.takes_an_argument())
    }

    /// Parameters that carry a result back out.
    pub fn outputs(&self) -> impl Iterator<Item = &(String, ParamDir, Ty)> {
        self.params.iter().filter(|(_, dir, _)| dir.produces_a_value())
    }

    /// Just the `inout` ones, which are written back to the caller's variable.
    pub fn inouts(&self) -> impl Iterator<Item = &(String, ParamDir, Ty)> {
        self.params.iter().filter(|(_, dir, _)| *dir == ParamDir::InOut)
    }
}

#[derive(Debug, Default)]
pub struct Symbols {
    pub consts: HashMap<String, (u128, Option<u32>)>,
    pub type_aliases: HashMap<String, Ty>,
    pub enums: HashMap<String, EnumDef>,
    pub structs: HashMap<String, StructDef>,
    pub funcs: HashMap<String, FuncSig>,
    /// Variant name to all enums declaring it. A bare variant resolves
    /// unqualified when unique (or guided by an expected enum type); when
    /// several enums share a variant name (e.g. `None` / `Some`), callers use
    /// `.Variant` or `Enum::Variant`.
    variant_owners: HashMap<String, Vec<String>>,
}

impl Symbols {
    pub fn lookup_type(&self, name: &str) -> Option<Ty> {
        if let Some(t) = self.type_aliases.get(name) {
            return Some(t.clone());
        }
        if let Some(e) = self.enums.get(name) {
            return Some(e.ty());
        }
        self.structs.get(name).map(|s| s.ty())
    }

    /// Resolves an unqualified variant name to its enum and discriminant when
    /// exactly one enum declares that variant.
    pub fn lookup_variant(&self, variant: &str) -> Option<(&EnumDef, u128)> {
        let owners = self.variant_owners.get(variant)?;
        if owners.len() != 1 {
            return None;
        }
        let def = self.enums.get(&owners[0])?;
        let discriminant = def.discriminant_of(variant)?;
        Some((def, discriminant))
    }

    /// Resolves a variant specifically on `enum_name`.
    pub fn lookup_variant_in(&self, enum_name: &str, variant: &str) -> Option<(&EnumDef, u128)> {
        let def = self.enums.get(enum_name)?;
        let discriminant = def.discriminant_of(variant)?;
        Some((def, discriminant))
    }

    /// All enums declaring `variant`, if any.
    pub fn variant_owners_of(&self, variant: &str) -> Option<&[String]> {
        self.variant_owners.get(variant).map(|v| v.as_slice())
    }
}

/// Collects every top-level declaration into one table.
///
/// Enums and structs resolve TOGETHER rather than one kind then the other,
/// because a payload may name a struct and a struct field may name an enum:
///
/// ```text
/// struct addr_t
///   page: u8
///   off:  u8
/// enum req_e
///   Read(addr_t)
/// ```
///
/// A fixed order cannot serve both directions. This walks a worklist instead,
/// finishing whatever can be finished and going round again until a pass makes
/// no progress. What is left after that is either a name nobody declared or a
/// cycle -- an enum whose payload contains itself has no finite width -- and
/// the two are told apart by whether the missing name is one of the
/// declarations still waiting.
pub fn build(
    enums: &[EnumDecl],
    structs: &[StructDecl],
    funcs: &[FunctionDecl],
    sink: &mut DiagSink,
) -> Symbols {
    build_all(&[], &[], &[], enums, structs, funcs, sink)
}

pub fn build_all(
    consts: &[ConstDecl],
    type_aliases: &[TypeAliasDecl],
    static_asserts: &[StaticAssert],
    enums: &[EnumDecl],
    structs: &[StructDecl],
    funcs: &[FunctionDecl],
    sink: &mut DiagSink,
) -> Symbols {
    let mut syms = Symbols::default();

    // Consts, type aliases, enum shells, enum payloads, and structs resolve
    // together on one worklist so declarations may reference each other in any
    // order (e.g. `const W = @width(addr_t)` or `struct s { a: [u8; N] }`).
    enum Pending {
        Const(usize),
        TypeAlias(usize),
        EnumShell(usize),
        EnumBody(usize),
        Struct(usize),
    }

    let mut shells: Vec<Option<EnumShell>> = (0..enums.len()).map(|_| None).collect();
    let mut pending: Vec<Pending> = Vec::new();
    for ix in 0..consts.len() {
        pending.push(Pending::Const(ix));
    }
    for ix in 0..type_aliases.len() {
        pending.push(Pending::TypeAlias(ix));
    }
    for ix in 0..enums.len() {
        pending.push(Pending::EnumShell(ix));
    }
    for ix in 0..structs.len() {
        pending.push(Pending::Struct(ix));
    }

    loop {
        let mut progress = false;
        let mut still: Vec<Pending> = Vec::new();
        for item in pending {
            match item {
                Pending::Const(ix) => {
                    let decl = &consts[ix];
                    match const_eval_folded_with(&decl.value, &syms) {
                        Ok(folded) => {
                            let name = anumspan_to_str(&decl.name).to_string();
                            match syms.consts.entry(name.clone()) {
                                std::collections::hash_map::Entry::Occupied(_) => {
                                    sink.err_at(
                                        &decl.name,
                                        format!("const `{}` is declared more than once", name),
                                    );
                                }
                                std::collections::hash_map::Entry::Vacant(v) => {
                                    v.insert(folded);
                                }
                            }
                            progress = true;
                        }
                        Err(_) => still.push(Pending::Const(ix)),
                    }
                }
                Pending::TypeAlias(ix) => {
                    let decl = &type_aliases[ix];
                    match crate::ty::resolve_type_expr(&decl.target, &syms) {
                        Ok(ty) => {
                            register_named(&mut syms, &decl.name, Named::Alias(anumspan_to_str(&decl.name).to_string(), ty), sink);
                            progress = true;
                        }
                        Err(_) => still.push(Pending::TypeAlias(ix)),
                    }
                }
                Pending::EnumShell(ix) => {
                    match build_enum_shell_quiet(&enums[ix], &syms) {
                        Ok(shell) => {
                            register_variants(&mut syms, &enums[ix], &shell, sink);
                            shells[ix] = Some(shell);
                            still.push(Pending::EnumBody(ix));
                            progress = true;
                        }
                        Err(_) => still.push(Pending::EnumShell(ix)),
                    }
                }
                Pending::EnumBody(ix) => {
                    let shell = shells[ix].as_ref().expect("shell built before body");
                    match finish_enum(&enums[ix], shell, &syms) {
                        Ok(def) => {
                            register_named(&mut syms, &enums[ix].name, Named::Enum(def), sink);
                            progress = true;
                        }
                        Err(_) => still.push(Pending::EnumBody(ix)),
                    }
                }
                Pending::Struct(ix) => match build_struct_quiet(&structs[ix], &syms) {
                    Ok(def) => {
                        register_named(&mut syms, &structs[ix].name, Named::Struct(def), sink);
                        progress = true;
                    }
                    Err(_) => still.push(Pending::Struct(ix)),
                },
            }
        }
        pending = still;
        if pending.is_empty() || !progress {
            break;
        }
    }

    // A width annotation on a tagged union would say one thing and mean
    // another: `enum req_e: u2` reads as "two bits wide" and the value is 18,
    // because the payload sits under the tag. Reinterpreting the number as the
    // TAG width is worse still -- the same syntax would mean the whole value
    // for one enum and part of it for the next, and a struct field budgeted
    // from the declaration would be wrong by the width of the payload.
    //
    // So a tagged union is sized by the compiler and the annotation is
    // refused. Reported here rather than from the worklist, which retries and
    // would say it more than once, and after the enum is registered so that
    // everything naming it still resolves and this is the only complaint.
    for decl in enums {
        let name = anumspan_to_str(&decl.name);
        let def = match syms.enums.get(name) {
            Some(d) if d.is_tagged_union() => d,
            _ => continue,
        };
        if decl.tag_type.is_none() {
            continue;
        }
        let natural_tag = bits_for(def.variants.iter().map(|(_, d)| *d).max().unwrap_or(0));
        sink.push(
            Diag::error(
                sink.map().span_of(&decl.name),
                format!("`{}` carries a payload, so its width is not a choice", name),
            )
            .with_note(format!(
                "drop the `:` annotation -- {} variant(s) need a {}-bit tag and the widest payload is {} bits, so a value is {}",
                def.variants.len(),
                natural_tag,
                def.payload_width,
                natural_tag + def.payload_width
            )),
        );
    }

    // Whatever is left cannot be resolved. Report the error each one actually
    // hit, so a typo reads as a typo; a name that IS declared and still will
    // not resolve is a cycle, and says so.
    let stuck: Vec<String> = pending
        .iter()
        .map(|item| match item {
            Pending::Const(ix) => anumspan_to_str(&consts[*ix].name).to_string(),
            Pending::TypeAlias(ix) => anumspan_to_str(&type_aliases[*ix].name).to_string(),
            Pending::EnumShell(ix) | Pending::EnumBody(ix) => {
                anumspan_to_str(&enums[*ix].name).to_string()
            }
            Pending::Struct(ix) => anumspan_to_str(&structs[*ix].name).to_string(),
        })
        .collect();
    for item in &pending {
        match item {
            Pending::EnumShell(ix) => {
                // Report full shell diagnostics (including notes) directly.
                let _ = build_enum_shell(&enums[*ix], &syms, sink);
                continue;
            }
            Pending::Const(ix) => {
                let decl = &consts[*ix];
                let err = const_eval_folded_with(&decl.value, &syms).expect_err("stuck const");
                let missing = err.missing_name();
                if let Some(m) = missing
                    && stuck.contains(&m)
                {
                    let mine = anumspan_to_str(&decl.name);
                    sink.push(
                        Diag::error(
                            sink.map().span_of(&decl.name),
                            format!("const `{}` depends on itself in a cycle", mine),
                        )
                        .with_note(format!("it references `{}`, which depends on `{}`", m, mine)),
                    );
                } else {
                    sink.err_at(
                        &decl.name,
                        format!("const `{}` {}", anumspan_to_str(&decl.name), err.reason()),
                    );
                }
                continue;
            }
            _ => {}
        }
        let (at, err) = match item {
            Pending::TypeAlias(ix) => {
                let decl = &type_aliases[*ix];
                let e = crate::ty::resolve_type_expr(&decl.target, &syms).expect_err("stuck alias");
                (decl.name.clone(), (decl.name.clone(), e.message(), e.missing_type_name()))
            }
            Pending::EnumBody(ix) => {
                let shell = shells[*ix].as_ref().expect("only present shells are pending");
                (
                    enums[*ix].name.clone(),
                    finish_enum(&enums[*ix], shell, &syms).expect_err("it did not finish"),
                )
            }
            Pending::Struct(ix) => (
                structs[*ix].name.clone(),
                build_struct_quiet(&structs[*ix], &syms).expect_err("it did not finish"),
            ),
            Pending::Const(_) | Pending::EnumShell(_) => unreachable!(),
        };
        let (span, message, missing) = err;
        let names_a_stuck_declaration = missing.as_ref().is_some_and(|m| stuck.contains(m));
        // A name that IS declared and still will not resolve is a cycle, not a
        // typo, and "`s_t` is not a type" would send the reader looking for a
        // spelling mistake in a declaration that is right there.
        let diag = if names_a_stuck_declaration {
            let missing = missing.expect("checked");
            let mine = anumspan_to_str(&at).to_string();
            Diag::error(
                sink.map().span_of(&span),
                format!("`{}` cannot be sized", mine),
            )
            .with_note(format!(
                "it contains `{}`, which needs `{}`'s size to know its own -- one of them has to hold the other behind a tag or a fixed width",
                missing, mine
            ))
        } else {
            Diag::error(sink.map().span_of(&span), message)
        };
        sink.push(diag);
    }

    // Evaluate top-level and struct-level `@static_assert`s once all consts and
    // types are known.
    for sa in static_asserts {
        check_static_assert(sa, &syms, sink);
    }
    for st in structs {
        for sa in &st.static_asserts {
            check_static_assert(sa, &syms, sink);
        }
    }

    for decl in funcs {
        if let Some(sig) = build_func(decl, &syms, sink) {
            let name_is_taken = syms.funcs.contains_key(&sig.name);
            if name_is_taken {
                sink.err_at(&decl.name, format!("`{}` is declared more than once", sig.name));
                continue;
            }
            syms.funcs.insert(sig.name.clone(), sig);
        }
    }
    syms
}

fn check_static_assert(sa: &StaticAssert, syms: &Symbols, sink: &mut DiagSink) {
    match const_eval_with(&sa.cond, syms) {
        Ok(0) => {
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
            sink.err_at(&sa.anchor, msg);
        }
        Ok(_) => {}
        Err(e) => {
            sink.err_at(
                &sa.anchor,
                format!("`@static_assert` condition {}", e.reason()),
            );
        }
    }
}

/// An enum's tag, before its payloads are known.
struct EnumShell {
    name: String,
    variants: Vec<(String, u128)>,
    tag_width: u32,
}

enum Named {
    Enum(EnumDef),
    Struct(StructDef),
    Alias(String, Ty),
}

fn register_named(syms: &mut Symbols, at: &AlphanumSpan, def: Named, sink: &mut DiagSink) {
    let name = match &def {
        Named::Enum(e) => e.name.clone(),
        Named::Struct(s) => s.name.clone(),
        Named::Alias(n, _) => n.clone(),
    };
    let name_is_taken = syms.enums.contains_key(&name)
        || syms.structs.contains_key(&name)
        || syms.type_aliases.contains_key(&name);
    if name_is_taken {
        sink.err_at(at, format!("`{}` is declared more than once", name));
        return;
    }
    match def {
        Named::Enum(e) => {
            syms.enums.insert(name, e);
        }
        Named::Struct(s) => {
            syms.structs.insert(name, s);
        }
        Named::Alias(n, t) => {
            syms.type_aliases.insert(n, t);
        }
    }
}

/// Registers every variant under its owning enum. Duplicate variant names
/// within the SAME enum are rejected; distinct enums may share variant names
/// (e.g. `None` / `Some`), resolved via `.Variant` or `Enum::Variant`.
fn register_variants(
    syms: &mut Symbols,
    decl: &EnumDecl,
    shell: &EnumShell,
    sink: &mut DiagSink,
) {
    let mut local_seen = std::collections::HashSet::new();
    for (variant, _) in &shell.variants {
        if !local_seen.insert(variant.as_str()) {
            sink.err_at(
                &decl.name,
                format!("variant `{}` is declared more than once in `{}`", variant, shell.name),
            );
            continue;
        }
        syms.variant_owners
            .entry(variant.clone())
            .or_default()
            .push(shell.name.clone());
    }
}

/// What a declaration could not resolve: where to blame, what to say, and the
/// type name it was missing if it was missing one.
type ResolveFailure = (AlphanumSpan, String, Option<String>);

/// The payload types, and the width they add.
fn finish_enum(
    decl: &EnumDecl,
    shell: &EnumShell,
    syms: &Symbols,
) -> Result<EnumDef, ResolveFailure> {
    let mut payloads: HashMap<String, Ty> = HashMap::new();
    let mut payload_width = 0u32;

    for variant in &decl.variants {
        let payload = match variant.payload() {
            Some(p) => p,
            None => continue,
        };
        let ty = crate::ty::resolve_type_expr(payload, syms).map_err(|e| {
            (variant.name.clone(), e.message(), e.missing_type_name())
        })?;
        if ty.contains_memory() {
            return Err((
                variant.name.clone(),
                "a memory cannot be an enum payload: it is storage rather than a value"
                    .to_string(),
                None,
            ));
        }
        payload_width = payload_width.max(ty.bit_width());
        payloads.insert(anumspan_to_str(&variant.name).to_string(), ty);
    }

    let Some(width) = shell.tag_width.checked_add(payload_width) else {
        return Err((decl.name.clone(), crate::ty::TyError::WidthOutOfRange.message(), None));
    };
    Ok(EnumDef {
        name: shell.name.clone(),
        width,
        tag_width: shell.tag_width,
        payload_width,
        variants: shell.variants.clone(),
        payloads,
    })
}

fn build_struct_quiet(decl: &StructDecl, syms: &Symbols) -> Result<StructDef, ResolveFailure> {
    let name = anumspan_to_str(&decl.name).to_string();
    let mut fields: Vec<(String, Ty)> = Vec::new();

    for field in &decl.fields {
        let fname = anumspan_to_str(&field.name).to_string();
        let is_duplicate = fields.iter().any(|(n, _)| *n == fname);
        if is_duplicate {
            return Err((field.name.clone(), format!("field `{}` is declared twice", fname), None));
        }
        let ty = crate::ty::resolve_type_expr(&field.field_type, syms)
            .map_err(|e| (field.name.clone(), e.message(), e.missing_type_name()))?;
        // A struct is a packed value. Storage inside one used to be accepted
        // and then flattened: the field became ordinary bits and the
        // `#[impl(...)]` that asked for a BRAM meant nothing. An enum payload
        // already refused this, so the two aggregates now agree.
        if ty.contains_memory() {
            return Err((
                field.name.clone(),
                format!(
                    "field `{}` is storage, and a struct is a packed value rather than a place to keep one",
                    fname
                ),
                None,
            ));
        }
        fields.push((fname, ty));
    }

    if fields.is_empty() {
        return Err((decl.name.clone(), "a struct needs at least one field".to_string(), None));
    }
    let def = StructDef { name, fields };
    // Each field fits; the sum still need not.
    if def.checked_bit_width().is_none() {
        return Err((
            decl.name.clone(),
            crate::ty::TyError::WidthOutOfRange.message(),
            None,
        ));
    }
    Ok(def)
}

fn build_enum_shell_quiet(decl: &EnumDecl, syms: &Symbols) -> Result<EnumShell, ()> {
    let name = anumspan_to_str(&decl.name).to_string();
    let mut variants: Vec<(String, u128)> = Vec::new();
    let mut next_discriminant: Option<u128> = Some(0);

    for variant in &decl.variants {
        let vname = anumspan_to_str(&variant.name).to_string();
        let discriminant = match variant.discriminant() {
            None => next_discriminant.ok_or(())?,
            Some(expr) => const_eval_with(expr, syms).map_err(|_| ())?,
        };
        if variants.iter().any(|(_, d)| *d == discriminant) {
            return Err(());
        }
        variants.push((vname, discriminant));
        next_discriminant = discriminant.checked_add(1);
    }
    if variants.is_empty() {
        return Err(());
    }
    let largest = variants.iter().map(|(_, d)| *d).max().unwrap_or(0);
    let needed_width = bits_for(largest);
    let width = match &decl.tag_type {
        None => needed_width,
        Some(t) => {
            let declared = crate::ty::resolve_type_expr(t, syms).map_err(|_| ())?;
            let Ty::UInt(declared_width) = declared else {
                return Err(());
            };
            if declared_width < needed_width {
                return Err(());
            }
            declared_width
        }
    };
    Ok(EnumShell { name, variants, tag_width: width })
}

fn build_enum_shell(decl: &EnumDecl, syms: &Symbols, sink: &mut DiagSink) -> Option<EnumShell> {
    let name = anumspan_to_str(&decl.name).to_string();
    let mut variants: Vec<(String, u128)> = Vec::new();
    // `None` once the previous discriminant was `u128::MAX`. A maximal value
    // on the LAST variant is legal -- nothing follows it -- so the successor
    // is computed lazily rather than eagerly: computing it anyway panicked in
    // debug and wrapped to 0 in release, on an enum that was perfectly valid.
    let mut next_discriminant: Option<u128> = Some(0);

    for variant in &decl.variants {
        let vname = anumspan_to_str(&variant.name).to_string();
        let discriminant = match variant.discriminant() {
            None => match next_discriminant {
                Some(d) => d,
                None => {
                    sink.err_at(
                        &variant.name,
                        format!(
                            "there is no discriminant after {}; give this variant one explicitly",
                            u128::MAX
                        ),
                    );
                    return None;
                }
            },
            Some(expr) => match const_eval_with(expr, syms) {
                Ok(v) => v,
                Err(e) => {
                    sink.err_at(&variant.name, format!("discriminant {}", e.reason()));
                    return None;
                }
            },
        };
        // SystemVerilog rejects duplicate labels but happily accepts duplicate
        // VALUES, which is the dangerous direction -- the same trap
        // emu/src/sv_gen.rs validates against before emitting k2g_pkg.
        let value_already_used = variants.iter().any(|(_, d)| *d == discriminant);
        if value_already_used {
            sink.err_at(
                &variant.name,
                format!("discriminant {} is already used in `{}`", discriminant, name),
            );
            return None;
        }
        variants.push((vname, discriminant));
        next_discriminant = discriminant.checked_add(1);
    }

    if variants.is_empty() {
        sink.err_at(&decl.name, "an enum needs at least one variant");
        return None;
    }

    let largest = variants.iter().map(|(_, d)| *d).max().unwrap_or(0);
    let needed_width = bits_for(largest);
    let width = match &decl.tag_type {
        None => needed_width,
        Some(t) => {
            let declared = match crate::ty::resolve_type_expr(t, syms) {
                Ok(ty) => ty,
                Err(e) => {
                    sink.err_at(&decl.name, e.message());
                    return None;
                }
            };
            let Ty::UInt(declared_width) = declared else {
                let span = sink.map().span_of(&decl.name);
                sink.push(
                    Diag::error(
                        span,
                        format!(
                            "enum `{}` tag type must be unsigned (`uN`), found `{}`",
                            name,
                            declared.display()
                        ),
                    )
                    .with_note("use an unsigned width like `u2` or `u8`, or omit the tag type to infer it"),
                );
                return None;
            };
            let holds_every_variant = declared_width >= needed_width;
            if !holds_every_variant {
                let span = sink.map().span_of(&decl.name);
                sink.push(
                    Diag::error(
                        span,
                        format!(
                            "`{}` is {} bits wide but its largest discriminant needs {}",
                            name, declared_width, needed_width
                        ),
                    )
                    .with_note("widen the tag, or lower the discriminant"),
                );
                return None;
            }
            declared_width
        }
    };

    Some(EnumShell { name, variants, tag_width: width })
}

fn build_func(decl: &FunctionDecl, syms: &Symbols, sink: &mut DiagSink) -> Option<FuncSig> {
    let name = anumspan_to_str(&decl.name).to_string();
    let mut params = Vec::new();
    let mut has_explicit_out = false;

    for arg in &decl.args.entries {
        let pname = anumspan_to_str(&arg.arg_name).to_string();
        let ty = match crate::ty::resolve_type_expr(&arg.type_expr, syms) {
            Ok(t) => t,
            Err(e) => {
                sink.err_at(&arg.arg_name, e.message());
                return None;
            }
        };
        let dir = match arg.qualifier {
            ArgTypeQualifier::In => ParamDir::In,
            ArgTypeQualifier::Out => {
                has_explicit_out = true;
                ParamDir::Out
            }
            ArgTypeQualifier::Inout => ParamDir::InOut,
            _ => {
                sink.err_at(
                    &arg.arg_name,
                    "pipe parameters need a `process` or `sequence`, not a `fun`",
                );
                return None;
            }
        };
        params.push((pname, dir, ty));
    }
    let return_ty = match &decl.return_type {
        Some(ret) => {
            let ty = match crate::ty::resolve_type_expr(ret, syms) {
                Ok(t) => t,
                Err(e) => {
                    sink.err_at(&decl.name, e.message());
                    return None;
                }
            };
            if ty.contains_memory() {
                sink.err_at(&decl.name, "a function cannot return storage (`#[impl(...)]`)");
                return None;
            }
            if has_explicit_out {
                sink.push(
                    Diag::error(
                        sink.map().span_of(&decl.name),
                        format!("`{}` declares both a `->` return type and an `out` parameter", name),
                    )
                    .with_note("use `-> T` for a single returned value (with optional `inout` parameters), or `out` parameters for multiple results"),
                );
                return None;
            }
            Some(ty)
        }
        None => None,
    };
    Some(FuncSig { name, params, return_ty })
}
