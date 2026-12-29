#[allow(nonstandard_style)]
mod Letters {
    pub const A: u8 = b'A';
    pub const Z: u8 = b'Z';
    pub const a: u8 = b'a';
    pub const z: u8 = b'z';
    pub const Underscore: u8 = b'_';
    pub const Whitespace: u8 = b' ';
    pub const NewLine: u8 = b'\n';
    pub const CarriageReturn: u8 = b'\r';
    pub const Tab: u8 = b'\t';
    pub const Dash: u8 = b'-';
    pub const ZERO: u8 = 48;
    pub const NINE: u8 = 57;
    pub const AT_SIGN: u8 = b'@';
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BasicInfixOp {
    Plus,              // +
    Minus,             // -
    Star,              // *
    StarStar,          // **
    Slash,             // /
    DoubleBraketLeft,  // <<
    DoubleBraketRight, // >>
    Percent,           // %
    Ampersand,         // &
    VBar,              // |
    Caret,             // ^
    AmpAmp,            // &&
    VBarVBar,          // ||
    EqEq,              // ==
    NotEq,             // !=
    Lt,                // <
    Gt,                // >
    LtEq,              // <=
    GtEq,              // >=
    DotDot,            // ..
    Assign(AssignStmtKind),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AssignStmtKind {
    PlainAssign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    ShlAssign,
    ShrAssign,
    AndAssign,
    OrAssign,
    XorAssign,
    InvertAssign,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnaryOp {
    /// `-x`, two's complement negation.
    Neg,
    /// `~x`, bitwise inversion. Also spelled `x.~` as a postfix.
    BitNot,
    /// `!x`, logical negation, always yields `u1`.
    LogNot,
}

#[derive(Debug, Clone)]
pub enum InfixExprComponent {
    Basic(BasicInfixOp),
    Subexpr(RawExpr),
}
type InfixExpr = Vec<InfixExprComponent>;

#[derive(Debug, Clone, Copy)]
pub enum PostfixOp {
    Tilda,
}

/// A numeric literal as written.
///
/// Width is carried from the source because an HDL cannot infer it: `8'h00`
/// and `16'h0000` are different hardware. An unsized literal has `width: None`
/// and takes its width from context.
#[derive(Debug, Clone)]
pub enum RawNum {
    Int {
        span: AlphanumSpan,
        width: Option<u32>,
        value: u128,
        /// The digits did not fit 128 bits. Carried rather than reported here
        /// because the lexer has no diagnostic sink, and dropped rather than
        /// carried is how `2^128` became a literal `0`.
        overflow: bool,
    },
    Float {
        span: AlphanumSpan,
        whole: u64,
        frac: u64,
    },
}

impl RawNum {
    pub fn span(&self) -> AlphanumSpan {
        match self {
            RawNum::Int { span, .. } => span.clone(),
            RawNum::Float { span, .. } => span.clone(),
        }
    }
}

#[derive(Debug,Clone)]
pub enum RawExpr {
    AnumSpan(AlphanumSpan), // ascii letters
    NumLiteral(RawNum),
    // <op> expr
    Unary {
        op: UnaryOp,
        operand: IndirectRawExpr,
    },
    // .member_name
    MemberAccess {
        base: Box<RawExpr>,
        field_name: AlphanumSpan,
    },
    // expr <op>
    Postfix {
        base: IndirectRawExpr,
        op: PostfixOp,
    },
    // expr (args,*)
    Call {
        base: IndirectRawExpr,
        args: Vec<RawExpr>,
    },
    // [expr]
    SubscriptAccess(Box<SubscriptAccess>),
    // { a, b[hi..lo], c } -- concatenation, high-to-low
    Splice(Vec<RawExpr>),
    // expr <op> expr
    InfixExpr {
        pieces: InfixExpr,
    },
    StmtBlock(StmtBlock),
    /// `if c then a else b` in expression position.
    Ternary {
        cond: Box<RawExpr>,
        then_e: Box<RawExpr>,
        else_e: Box<RawExpr>,
    },
    StrLiteral(StrLiteral),
    Span(Box<Span>), // expr .. expr
    /// `.Variant` (and `.Variant(x)` when wrapped in `Call`) -- type-directed
    /// enum variant shorthand, mirroring `.Variant` in `match` arms.
    DotVariant(AlphanumSpan),
    /// `Enum::Variant` (and `Enum::Variant(x)` when wrapped in `Call`).
    Path {
        base: Box<RawExpr>,
        member: AlphanumSpan,
    },
    /// `Name::<Arg1, Arg2>` -- explicit generic arguments in expression position.
    Turbofish {
        base: Box<RawExpr>,
        args: Vec<RawGenericArg>,
    },
    /// `@width(T)` -- compile-time bit width of a type expression.
    WidthOf(Box<RawTypeExpr>),
    /// `@try_cast(EnumType, expr)` -- fallibly validate raw integer bits into a
    /// unit enum, yielding `(enum_val, valid)`.
    TryCast {
        ty: Box<RawTypeExpr>,
        arg: Box<RawExpr>,
    },
}

/// One argument inside `<...>` at a generic instantiation site.
///
/// A bare identifier like `N`, `u32`, `addr_t`, or `` `T `` may be either a
/// type or a compile-time constant; `mono.rs` resolves `Ident` against the
/// callee's inferred parameter kind.
#[derive(Debug, Clone)]
pub enum RawGenericArg {
    Type(RawTypeExpr),
    Const(RawExpr),
    Ident(AlphanumSpan),
}
type IndirectRawExpr = Box<RawExpr>;

#[derive(Debug, Clone)]
pub struct SubscriptAccess {
    pub base: RawExpr,
    pub index: RawExpr,
}

#[derive(Debug, Clone)]
pub struct Span {
    pub left: RawExpr,
    pub right: RawExpr,
}

#[derive(Debug, Clone)]
pub struct StmtBlock {
    pub components: Vec<InnerStmt>,
}

#[derive(Debug, Clone)]
pub enum InnerStmt {
    VarDecl(VarDeclStmt),
    ConstDecl(RawConstDecl),
    MatchStmt(MatchStmt),
    ExprStmt(RawExpr),
    IfThenElse(ITEStmt),
    Loop(LoopStmt),
    Break,
    ForLoopStmt(ForLoopStmt),
    ReturnStmt(Option<RawExpr>),
}

#[derive(Debug, Clone)]
pub struct ForLoopStmt {
    pub binding: AlphanumSpan,
    pub target: RawExpr,
    pub body: RawExpr,
}

#[derive(Debug, Clone)]
pub struct LoopStmt {
    pub repeat_expr: RawExpr,
}

#[derive(Debug, Clone)]
pub struct ITEStmt {
    pub condition: RawExpr,
    pub then_case: RawExpr,
    pub else_case: Option<RawExpr>,
}

#[derive(Debug, Clone)]
pub struct VarDeclStmt {
    pub is_mutable: bool,
    pub binding: VarBindingKind,
    pub ty_expr: Option<RawTypeExpr>,
    pub assign_val: Option<RawExpr>,
}

/// What a `let` or `var` writes on its left-hand side.
///
/// The two forms are not one form with an optional tail: a parenthesised
/// pattern takes one name per result and an ordinary declaration takes one
/// name for one value, and only the first can be wrong about how many results
/// there are. Keeping them apart is what lets that be a diagnostic rather than
/// an empty vector standing in for "no tuple here".
#[derive(Debug, Clone)]
pub enum VarBindingKind {
    /// `let x = ...`
    PlainName(AlphanumSpan),
    /// `let (val, ok) = ...` -- one name per result, never empty: the parser
    /// demands an identifier after the `(`.
    TuplePattern(Vec<AlphanumSpan>),
}

impl VarBindingKind {
    /// Every name bound, in source order.
    pub fn names(&self) -> &[AlphanumSpan] {
        match self {
            VarBindingKind::PlainName(name) => core::slice::from_ref(name),
            VarBindingKind::TuplePattern(names) => names,
        }
    }

    /// The name a diagnostic about the declaration points at.
    pub fn head(&self) -> AlphanumSpan {
        self.names()[0].clone()
    }
}

#[derive(Debug, Clone)]
pub struct MatchStmt {
    pub scrutinees: Vec<RawExpr>,
    pub cases: Vec<MatchArm>,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub binding_patterns: Vec<BindingPattern>,
    pub rhs: RawExpr,
}

#[derive(Debug, Clone)]
pub enum BindingPattern {
    Alphanum(AlphanumSpan),
    EnumCase {
        base: AlphanumSpan,
        subbinding: Option<AlphanumSpan>,
    },
    /// `.A | .B | .C` -- alternatives for ONE scrutinee position.
    AnyOf(Vec<BindingPattern>),
}

#[derive(Clone)]
pub struct AlphanumSpan {
    /// Source location only; safe text access never dereferences this pointer.
    pub byte_ptr: *const u8,
    pub len: u32,
    text: std::sync::Arc<str>,
}

impl AlphanumSpan {
    pub fn new(text: impl Into<std::sync::Arc<str>>) -> Self {
        let text = text.into();
        Self { byte_ptr: text.as_ptr(), len: text.len() as u32, text }
    }

    /// # Safety
    /// `ptr..ptr+len` must be readable UTF-8 for this call. The text is copied.
    pub(crate) unsafe fn from_raw(ptr: *const u8, len: u32) -> Self {
        let text = core::str::from_raw_parts(ptr, len as usize);
        Self { byte_ptr: ptr, len, text: text.into() }
    }

    pub fn as_str(&self) -> &str { &self.text }
}

/// Prints the identifier, not the pointer.
///
/// Every AST dump goes through this, and a tree of raw addresses says nothing
/// about the source it came from. Text belongs to the span, independently of
/// the source map used to locate it.
impl core::fmt::Debug for AlphanumSpan {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let text = self.as_str();
        write!(f, "`{}`", text)
    }
}

impl core::fmt::Debug for StrSpan {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

#[derive(Debug)]
pub struct RawProcessDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    pub args: RawArgDefTuple,
    pub body: Vec<InnerStmt>,
}
#[derive(Debug)]
pub enum RawSeqInnerStmt {
    SegmentSeparator,
    Stmt(Box<InnerStmt>)
}

#[derive(Debug)]
pub struct RawSequenceDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    pub args: RawArgDefTuple,
    pub body: Vec<RawSeqInnerStmt>,
}

#[derive(Debug, Clone)]
pub struct RawFunctionDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    pub args: RawArgDefTuple,
    pub return_type: Option<RawTypeExpr>,
    pub body: Vec<InnerStmt>,
}

#[derive(Debug, Clone)]
pub struct RawArgTupleEntry {
    pub arg_name: AlphanumSpan,
    pub qualifier: ArgTypeQualifier,
    pub type_expr: RawTypeExpr,
    /// `= <expr>`. A process parameter that is not a pipe is a constant, and
    /// this is where its value comes from.
    pub default: Option<RawExpr>,
}
#[derive(Debug, Clone)]
pub struct RawArgDefTuple {
    pub entries: Vec<RawArgTupleEntry>,
}

#[derive(Debug, Clone)]
pub enum RawTypeExpr {
    Ident(AlphanumSpan), 
    Array(Box<RawTypeExpr>, RawExpr),
    /// `#[impl(lutram)] [T; n]` -- an array that asks for a particular backing
    /// store rather than being a packed vector. desc.md:127.
    ///
    /// The kind is resolved here rather than carried as a span: there are
    /// three of them and they are spelled out in the annotation, so a name
    /// that is not one of them is a malformed type rather than a type whose
    /// meaning is looked up later.
    MemArray { elem: Box<RawTypeExpr>, len: RawExpr, kind: crate::ty::MemKind },
    /// `u<expr>` / `i<expr>` -- computed scalar integer width folded at
    /// compile time.
    IntWidth { signed: bool, width: Box<RawExpr> },
    /// `Option<u32>`, `Cam<`K, `V, `N>` -- generic type application.
    Generic { name: AlphanumSpan, args: Vec<RawGenericArg> },
}
#[derive(Debug, Clone, Copy)]
pub enum ArgTypeQualifier {
    Out,
    In,
    Inout,
    BufferIn,
    BufferOut,
    /// `wire in T` / `wire out T` -- a bare signal of the declared width, with
    /// no handshake of any kind. Legal only on an `extern` or a `graph`: those
    /// are the two declarations that sit at the edge of the program, and a
    /// wire has nothing a body could wait on.
    WireIn,
    WireOut,
}
#[derive(Debug, Clone)]
pub struct RawStructField {
    pub name: AlphanumSpan,
    pub field_type: RawTypeExpr
}
#[derive(Debug, Clone)]
pub struct RawStructDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    pub fields: Vec<RawStructField>,
    pub static_asserts: Vec<RawStaticAssert>,
}

#[derive(Debug, Clone)]
pub struct RawConstDecl {
    pub name: AlphanumSpan,
    pub value: RawExpr,
}

#[derive(Debug, Clone)]
pub struct RawTypeAliasDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    pub target: RawTypeExpr,
}

#[derive(Debug, Clone)]
pub struct RawStaticAssert {
    pub anchor: AlphanumSpan,
    pub cond: RawExpr,
    pub message: Option<StrLiteral>,
}

#[derive(Debug, Clone)]
pub struct RawEnumField {
    pub name: AlphanumSpan,
    /// What the variant carries, if the line says. Absent means a dense
    /// enum's next value: one more than the variant above it, so the common
    /// case needs no numbers at all.
    pub value: Option<RawEnumFieldValueKind>,
}

/// What a variant's name may be followed by.
///
/// The two are alternatives rather than two optional halves: a tag value
/// names the bits the variant IS, and a payload names the bits it carries
/// beside a tag the compiler assigns. A variant that tried to say both would
/// be fixing a number in a layout it does not control.
#[derive(Debug, Clone)]
pub enum RawEnumFieldValueKind {
    /// `= <const>` -- an explicit tag value.
    Numeric(RawExpr),
    /// `(T)` -- a payload, the tagged-union form.
    Datatype(RawTypeExpr),
}
#[derive(Debug, Clone)]
pub struct RawEnumDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    /// `enum Name: u2`. Absent means the width is inferred from the largest
    /// discriminant.
    pub tag_type: Option<RawTypeExpr>,
    pub fields: Vec<RawEnumField>
}

#[derive(Debug, Clone)]
pub enum SelfReceiver {
    Value(AlphanumSpan),
    Inout(AlphanumSpan),
}

#[derive(Debug, Clone)]
pub struct RawStateField {
    pub name: AlphanumSpan,
    pub field_type: RawTypeExpr,
    pub init: Option<RawExpr>,
}

#[derive(Debug, Clone)]
pub struct RawStateDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    pub fields: Vec<RawStateField>,
    pub static_asserts: Vec<RawStaticAssert>,
}

#[derive(Debug, Clone)]
pub enum RawImplItem {
    Const(RawConstDecl),
    Fun {
        receiver: Option<SelfReceiver>,
        decl: RawFunctionDecl,
    },
    Proc {
        receiver: Option<SelfReceiver>,
        decl: RawFunctionDecl,
    },
}

#[derive(Debug, Clone)]
pub struct RawImplDecl {
    pub keyword: AlphanumSpan,
    pub target: RawTypeExpr,
    pub items: Vec<RawImplItem>,
}

#[derive(Debug)]
pub enum TopLevelDecl {
    ProcessStmt(RawProcessDecl),
    FunctionStmt(RawFunctionDecl),
    SequenceDecl(RawSequenceDecl),
    StructDecl(RawStructDecl),
    StateDecl(RawStateDecl),
    EnumDecl(RawEnumDecl),
    GraphDecl(RawGraphDecl),
    ExternDecl(RawExternDecl),
    ConstDecl(RawConstDecl),
    TypeAliasDecl(RawTypeAliasDecl),
    StaticAssert(RawStaticAssert),
    ImplDecl(RawImplDecl),
}

/// `graph Name (ports)` -- structural composition and nothing else.
///
/// A graph body holds no expressions, because a graph computes nothing. It
/// declares internal pipes and instantiates processes and sequences on them,
/// which is why it has its own tiny statement parser rather than reusing the
/// one that knows about arithmetic.
/// 
/// `extern name (pipes)` -- a module DDL did not compile.
///
/// No body: the Verilog is written by hand and lives outside this program.
/// What DDL keeps is the pipe interface, which is enough for a `graph` to
/// instantiate it and enough to check the connections.
#[derive(Debug, Clone)]
pub struct RawExternDecl {
    pub name: AlphanumSpan,
    pub args: RawArgDefTuple,
}

#[derive(Debug)]
pub struct RawGraphDecl {
    pub name: AlphanumSpan,
    pub generic_params: Vec<AlphanumSpan>,
    pub args: RawArgDefTuple,
    pub body: Vec<RawGraphStmt>,
}

#[derive(Debug)]
pub enum RawGraphStmt {
    /// `let name: buffer T`
    Pipe(RawGraphPipe),
    /// `Name(a, b, c)`
    Instance(RawGraphInstance),
}

/// Which word a graph's `let` used to say what kind of pipe it declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeWord {
    Buffer,
    Missing,
}

#[derive(Debug)]
pub struct RawGraphPipe {
    pub name: AlphanumSpan,
    /// Whether the `let` said `buffer`, or said nothing at all.
    ///
    /// A missing word is recorded rather than rejected so that lowering can
    /// name it and point at the line -- the parser has no diagnostics, and
    /// failing here blames the whole `graph` declaration for a typo on one
    /// line of it.
    pub pipe_word: PipeWord,
    pub type_expr: RawTypeExpr,
}

#[derive(Debug)]
pub struct RawGraphInstance {
    /// The `process` or `sequence` being instantiated.
    pub module: AlphanumSpan,
    /// Generic arguments, e.g. `FifoServer<u32, 256>(src, dst)`.
    pub generic_args: Vec<RawGenericArg>,
    /// One name per pipe parameter, in declaration order. Each names either a
    /// port of the enclosing graph or a pipe declared in it.
    pub args: Vec<AlphanumSpan>,
}

fn deref<T>(ptr: *const T) -> T where T:Copy {
    unsafe { ptr.read() }
}

#[inline(never)]
fn strip_prefix_on_match(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    prefix: &str,
) -> (bool, *const u8) {
    let mut local_char_ptr = char_ptr;
    let ptr_span = prefix.as_bytes().as_ptr_range();
    let mut prefix_pivot_ptr = ptr_span.start;
    let prefix_end_ptr = ptr_span.end;
    loop {
        // Both end conditions are tested BEFORE either dereference. The
        // original tested them after, so probing at char_ptr == char_end_ptr
        // read one byte past the buffer.
        if prefix_pivot_ptr == prefix_end_ptr {
            return (true, local_char_ptr);
        }
        if local_char_ptr == char_end_ptr {
            return (false, char_ptr);
        }
        let chr1 = deref(local_char_ptr);
        let chr2 = deref(prefix_pivot_ptr);
        if chr1 != chr2 {
            return (false, char_ptr);
        }
        local_char_ptr = unsafe { local_char_ptr.byte_add(1) };
        prefix_pivot_ptr = unsafe { prefix_pivot_ptr.byte_add(1) };
    }
}

// Runs to just before the line terminator, leaving it for skip_trivia to
// consume. Stops at EOF, so an unterminated comment on the last line is fine.
fn skip_to_line_end(char_ptr: *const u8, char_end_ptr: *const u8) -> *const u8 {
    let mut ptr = char_ptr;
    loop {
        if ptr == char_end_ptr {
            break;
        }
        let chr = deref(ptr);
        if chr == Letters::NewLine || chr == Letters::CarriageReturn {
            break;
        }
        ptr = unsafe { ptr.add(1) };
    }
    ptr
}

// LF and CRLF. A lone CR is deliberately NOT a line break: it is a stray byte,
// and failing on it beats silently splitting a line somewhere unexpected.
fn strip_line_break(char_ptr: *const u8, char_end_ptr: *const u8) -> (bool, *const u8) {
    let (is_crlf, after) = strip_prefix_on_match(char_ptr, char_end_ptr, "\r\n");
    if is_crlf {
        return (true, after);
    }
    let (is_lf, after) = strip_prefix_on_match(char_ptr, char_end_ptr, "\n");
    if is_lf {
        return (true, after);
    }
    (false, char_ptr)
}

// Horizontal trivia: spaces, plus a `--` comment running to end of line.
//
// Comments are handled here rather than in skip_trivia so that a comment
// trailing actual code is eaten by the ordinary inter-token whitespace skip,
// which every parser already calls. The returned count is the number of
// SPACES before the first significant byte -- a comment contributes nothing to
// it, so a comment-only line is transparent to the indentation logic.
#[inline(never)]
fn skip_whitespaces(char_ptr: *const u8, char_end_ptr: *const u8) -> (u32, *const u8) {
    let mut depth = 0u32;
    let mut local_char_ptr = char_ptr;
    loop {
        if char_end_ptr == local_char_ptr {
            break;
        }
        let chr = deref(local_char_ptr);
        if chr == Letters::Whitespace {
            depth += 1;
            local_char_ptr = unsafe { local_char_ptr.add(1) };
            continue;
        }
        let (is_comment, after) = strip_prefix_on_match(local_char_ptr, char_end_ptr, "--");
        if is_comment {
            local_char_ptr = skip_to_line_end(after, char_end_ptr);
            continue;
        }
        break;
    }
    (depth, local_char_ptr)
}

pub fn skip_trivia(char_ptr: *const u8, char_end_ptr: *const u8) -> (u32, *const u8) {
    let mut depth = 0;
    let mut ptr = char_ptr;
    loop {
        if ptr == char_end_ptr {
            break;
        }
        let (depth_, next_ptr) = skip_whitespaces(ptr, char_end_ptr);
        ptr = next_ptr;
        depth = depth_;
        // The original dereferenced here without re-testing for the end, so a
        // source ending in spaces read past the buffer.
        if ptr == char_end_ptr {
            break;
        }
        let (is_break, after) = strip_line_break(ptr, char_end_ptr);
        if is_break {
            ptr = after;
            continue;
        } else {
            break;
        }
    }
    (depth, ptr)
}

// Scans for a tab anywhere in the source. DDL is indentation-sensitive and
// only counts spaces, so a tab would silently change block membership rather
// than being an error. The driver rejects the file instead.
pub fn find_tab(char_ptr: *const u8, char_end_ptr: *const u8) -> Option<*const u8> {
    let mut ptr = char_ptr;
    loop {
        if ptr == char_end_ptr {
            return None;
        }
        if deref(ptr) == Letters::Tab {
            return Some(ptr);
        }
        ptr = unsafe { ptr.add(1) };
    }
}

// demand delimiter presense, or look silly... (purely cosmetic)
fn any_delimiter_present(char_ptr: *const u8, char_end_ptr: *const u8) -> bool {
    if char_ptr == char_end_ptr {
        return true;
    }
    let char = deref(char_ptr);
    match char {
        Letters::NewLine | Letters::Whitespace | Letters::CarriageReturn | Letters::Tab => true,
        // A trailing comment ends the keyword just as well as a space does.
        Letters::Dash => {
            strip_prefix_on_match(char_ptr, char_end_ptr, "--").0
        }
        _ => false,
    }
}

fn try_parse_alphanum(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(AlphanumSpan, *const u8), ()> {
    let mut len = 0;
    let mut ptr = char_ptr;
    // Backtick-prefixed generic parameter identifier (`` `T ``, `` `N ``).
    if ptr != char_end_ptr && deref(ptr) == b'`' {
        let next = unsafe { ptr.add(1) };
        if next == char_end_ptr {
            return Err(());
        }
        let ch = deref(next);
        let starts_ident = (Letters::a..=Letters::z).contains(&ch)
            || (Letters::A..=Letters::Z).contains(&ch)
            || ch == Letters::Underscore;
        if !starts_ident {
            return Err(());
        }
        len = 1;
        ptr = next;
        loop {
            if ptr == char_end_ptr {
                break;
            }
            let ch = deref(ptr);
            let valid = (Letters::a..=Letters::z).contains(&ch)
                || (Letters::A..=Letters::Z).contains(&ch)
                || (Letters::ZERO..=Letters::NINE).contains(&ch)
                || ch == Letters::Underscore;
            if !valid {
                break;
            }
            len += 1;
            ptr = unsafe { ptr.add(1) };
        }
        let ns = unsafe { AlphanumSpan::from_raw(char_ptr, len) };
        return Ok((ns, ptr));
    }
    loop {
        if ptr == char_end_ptr {
            break;
        }
        let ch = deref(ptr);
        let is_lower_case_ascii = (Letters::a..=Letters::z).contains(&ch);
        let is_upper_case_ascii = (Letters::A..=Letters::Z).contains(&ch);
        let is_under_score = ch == Letters::Underscore;
        let is_number = (Letters::ZERO..=Letters::NINE).contains(&ch);
        let is_at_sign = ch == Letters::AT_SIGN;
        let valid_char =
            is_lower_case_ascii || is_upper_case_ascii || is_under_score || is_number || is_at_sign;
        if !valid_char {
            break;
        }
        len += 1;
        ptr = unsafe { ptr.add(1) };
    }
    if len == 0 {
        return Err(());
    }
    let ns = unsafe { AlphanumSpan::from_raw(char_ptr, len) };
    Ok((ns, ptr))
}

fn digit_value(ch: u8) -> Option<u32> {
    match ch {
        b'0'..=b'9' => Some((ch - b'0') as u32),
        b'a'..=b'f' => Some((ch - b'a') as u32 + 10),
        b'A'..=b'F' => Some((ch - b'A') as u32 + 10),
        _ => None,
    }
}

/// Reads digits in `radix`, allowing `_` as a separator between them.
/// Returns the accumulated value, the digit count, and the new cursor.
/// A leading `_` is not a digit, so it will not start a run.
/// Returns the value, how many digits it had, where it stopped, and whether
/// the digits overflowed 128 bits.
fn scan_digits(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    radix: u32,
) -> (u128, u32, *const u8, bool) {
    let mut value: u128 = 0;
    let mut count = 0u32;
    let mut overflow = false;
    let mut ptr = char_ptr;
    loop {
        if ptr == char_end_ptr {
            break;
        }
        let ch = deref(ptr);
        if ch == Letters::Underscore {
            // Only meaningful between digits; a trailing `_` is harmless.
            if count == 0 {
                break;
            }
            ptr = unsafe { ptr.add(1) };
            continue;
        }
        match digit_value(ch) {
            Some(d) if d < radix => {
                // Checked, not wrapping. `2^128` wrapped to 0 here, and 0 is a
                // legal value at every width, so no later check could tell it
                // from a literal `0` -- the width-fit test downstream was
                // handed the already-corrupted number and passed it.
                match value.checked_mul(radix as u128).and_then(|v| v.checked_add(d as u128)) {
                    Some(v) => value = v,
                    // Keep consuming: the span and the tail have to cover the
                    // whole literal even though its value is now unusable.
                    None => overflow = true,
                }
                count += 1;
                ptr = unsafe { ptr.add(1) };
            }
            _ => break,
        }
    }
    (value, count, ptr, overflow)
}

fn radix_of(ch: u8) -> Option<u32> {
    match ch {
        b'h' | b'H' => Some(16),
        b'd' | b'D' => Some(10),
        b'o' | b'O' => Some(8),
        b'b' | b'B' => Some(2),
        _ => None,
    }
}

/// Numeric literals.
///
/// ```text
/// 8'hFF   4'b1010   16'd12   1'b0      -- sized, Verilog spelling
/// 0xFF    0b1010    0o17     123       -- unsized
/// 1_000   0xDEAD_BEEF                  -- `_` separates digits
/// 0.717                                -- float
/// ```
///
/// Before this existed there was no numeric lexer at all: `123` was an
/// identifier that a later pass noticed was all digits, and `0.717` parsed as
/// a member access on `0`. Neither could carry a width, which an HDL requires.
fn try_parse_number(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawNum, *const u8), ()> {
    if char_ptr == char_end_ptr {
        return Err(());
    }
    if digit_value(deref(char_ptr)).filter(|d| *d < 10).is_none() {
        return Err(());
    }

    // `0x` / `0b` / `0o` prefixes.
    let (is_zero, after_zero) = strip_prefix_on_match(char_ptr, char_end_ptr, "0");
    if is_zero && after_zero != char_end_ptr {
        let marker = deref(after_zero);
        let radix = match marker {
            b'x' | b'X' => Some(16),
            b'b' | b'B' => Some(2),
            b'o' | b'O' => Some(8),
            _ => None,
        };
        if let Some(radix) = radix {
            let digits_at = unsafe { after_zero.add(1) };
            let (value, count, tail, overflow) = scan_digits(digits_at, char_end_ptr, radix);
            if count == 0 {
                return Err(());
            }
            return Ok((
                RawNum::Int { span: span_between(char_ptr, tail), width: None, value, overflow },
                tail,
            ));
        }
    }

    // A plain decimal run. It is either the whole literal, the width of a
    // sized literal, or the whole part of a float.
    let (lead, lead_count, after_lead, lead_overflow) = scan_digits(char_ptr, char_end_ptr, 10);
    if lead_count == 0 {
        return Err(());
    }

    // Sized: `<width>'<radix><digits>`.
    let (is_tick, after_tick) = strip_prefix_on_match(after_lead, char_end_ptr, "'");
    if is_tick && after_tick != char_end_ptr {
        let radix = match radix_of(deref(after_tick)) {
            Some(r) => r,
            None => return Err(()),
        };
        let digits_at = unsafe { after_tick.add(1) };
        let (value, count, tail, overflow) = scan_digits(digits_at, char_end_ptr, radix);
        if count == 0 {
            return Err(());
        }
        // An overflowed width has already wrapped, so the bound below would be
        // asking about the wrong number.
        if lead_overflow || lead > u32::MAX as u128 {
            return Err(());
        }
        return Ok((
            RawNum::Int {
                span: span_between(char_ptr, tail),
                width: Some(lead as u32),
                value,
                overflow,
            },
            tail,
        ));
    }

    // Float: `<whole>.<frac>`, and only when a digit actually follows the dot,
    // so that tuple access like `x.0` and ranges like `1..8` are unaffected.
    let (is_dot, after_dot) = strip_prefix_on_match(after_lead, char_end_ptr, ".");
    if is_dot && after_dot != char_end_ptr
        && digit_value(deref(after_dot)).filter(|d| *d < 10).is_some() {
            let (frac, _, tail, _) = scan_digits(after_dot, char_end_ptr, 10);
            return Ok((
                RawNum::Float {
                    span: span_between(char_ptr, tail),
                    whole: lead as u64,
                    frac: frac as u64,
                },
                tail,
            ));
        }

    Ok((
        RawNum::Int {
            span: span_between(char_ptr, after_lead),
            width: None,
            value: lead,
            overflow: lead_overflow,
        },
        after_lead,
    ))
}

fn span_between(start: *const u8, end: *const u8) -> AlphanumSpan {
    let len = (end as usize) - (start as usize);
    unsafe { AlphanumSpan::from_raw(start, len as u32) }
}

fn try_parse_arg_type_qualifier(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(ArgTypeQualifier, *const u8), ()> {
    let qualifier = 'qualifier: {
        let (is_inout, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "inout");
        if is_inout && any_delimiter_present(new_ptr, char_end_ptr) {
            let (_, after_ws) = skip_whitespaces(new_ptr, char_end_ptr);
            char_ptr = after_ws;
            break 'qualifier ArgTypeQualifier::Inout;
        }
        let (is_out, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "out");
        if is_out && any_delimiter_present(new_ptr, char_end_ptr) {
            let (_, after_ws) = skip_whitespaces(new_ptr, char_end_ptr);
            char_ptr = after_ws;
            break 'qualifier ArgTypeQualifier::Out;
        }
        let (is_wire, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "wire");
        if is_wire && any_delimiter_present(new_ptr, char_end_ptr) {
            let (_, after_wire) = skip_whitespaces(new_ptr, char_end_ptr);
            let (is_in, ptr) = strip_prefix_on_match(after_wire, char_end_ptr, "in");
            if is_in && any_delimiter_present(ptr, char_end_ptr) {
                let (_, after_in) = skip_whitespaces(ptr, char_end_ptr);
                char_ptr = after_in;
                break 'qualifier ArgTypeQualifier::WireIn;
            }
            let (is_out, ptr) = strip_prefix_on_match(after_wire, char_end_ptr, "out");
            if is_out && any_delimiter_present(ptr, char_end_ptr) {
                let (_, after_out) = skip_whitespaces(ptr, char_end_ptr);
                char_ptr = after_out;
                break 'qualifier ArgTypeQualifier::WireOut;
            }
            diagnose(
                after_wire,
                "`wire` must be followed by `in` or `out`".to_string(),
                Some("write a wire port as `name: wire in T` or `name: wire out T`".to_string()),
            );
            return Err(());
        }
        let (is_buffer, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "buffer");
        if is_buffer && any_delimiter_present(new_ptr, char_end_ptr) {
            let (_, after_buf) = skip_whitespaces(new_ptr, char_end_ptr);
            let (is_in, ptr) = strip_prefix_on_match(after_buf, char_end_ptr, "in");
            if is_in && any_delimiter_present(ptr, char_end_ptr) {
                let (_, after_in) = skip_whitespaces(ptr, char_end_ptr);
                char_ptr = after_in;
                break 'qualifier ArgTypeQualifier::BufferIn;
            }
            let (is_out, ptr) = strip_prefix_on_match(after_buf, char_end_ptr, "out");
            if is_out && any_delimiter_present(ptr, char_end_ptr) {
                let (_, after_out) = skip_whitespaces(ptr, char_end_ptr);
                char_ptr = after_out;
                break 'qualifier ArgTypeQualifier::BufferOut;
            }
            diagnose(
                after_buf,
                "`buffer` must be followed by `in` or `out`".to_string(),
                Some("write a pipe port as `name: buffer in T` or `name: buffer out T`".to_string()),
            );
            return Err(());
        }
        break 'qualifier ArgTypeQualifier::In;
    };
    Ok((qualifier, char_ptr))
}

/// The note under every `#[impl(...)]` failure.
///
/// The annotation is small enough that spelling the whole of it out is shorter
/// than explaining which part of it went wrong.
fn impl_note() -> Option<String> {
    Some(
        "an annotation is `#[impl(<kind>)] [T; n]`, where <kind> is `lutram`, `bram` or `bkram`"
            .to_string(),
    )
}

unsafe fn try_parse_type_expr(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawTypeExpr, *const u8), ()> {
    let (_, new_ptr) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = new_ptr;

    // `#[impl(lutram)] [T; n]`. The annotation binds to the array that follows,
    // so it is parsed here rather than at the declaration: it is part of what
    // the type IS, not a property of the name it is given.
    let (is_annotated, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "#[");
    if is_annotated {
        // Past the `#[` this is an annotation and can be nothing else, so
        // every failure below is a real mistake rather than "not this
        // construct" -- which is what makes it worth naming. See
        // `ParseDiagnosis`.
        let at = char_ptr;
        let (_, new_ptr) = skip_whitespaces(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (word, new_ptr) = match try_parse_alphanum(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                diagnose(at, "`#[` starts an annotation, which needs a name".to_string(), impl_note());
                return Err(());
            }
        };
        let (_, new_ptr) = skip_whitespaces(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        // `impl` is the only annotation there is; anything else is a typo, and
        // silently ignoring it would silently ignore a memory shape request.
        let word_text = core::str::from_raw_parts(word.byte_ptr, word.len as usize);
        if word_text != "impl" {
            diagnose(
                word.byte_ptr,
                format!("`{}` is not an annotation; `impl` is the only one", word_text),
                impl_note(),
            );
            return Err(());
        }
        let (open, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
        if !open {
            diagnose(char_ptr, "`impl` names its backing store in brackets".to_string(), impl_note());
            return Err(());
        }
        let (_, new_ptr) = skip_whitespaces(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let kind_at = char_ptr;
        let (kind_name, new_ptr) = match try_parse_alphanum(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                diagnose(kind_at, "`impl` needs the name of a backing store".to_string(), impl_note());
                return Err(());
            }
        };
        let (_, new_ptr) = skip_whitespaces(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        // `lutram`, `bram` or `bkram` and nothing else. An unrecognised one is
        // rejected here rather than carried along as a span, because there is
        // no later stage that could give it a meaning.
        let kind_text = core::str::from_raw_parts(kind_name.byte_ptr, kind_name.len as usize);
        let Some(kind) = crate::ty::MemKind::parse(kind_text) else {
            diagnose(
                kind_at,
                format!("`{}` is not a memory implementation", kind_text),
                impl_note(),
            );
            return Err(());
        };
        let (close, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, ")]");
        if !close {
            diagnose(char_ptr, "an `impl` annotation closes with `)]`".to_string(), impl_note());
            return Err(());
        }
        char_ptr = new_ptr;
        let (_, new_ptr) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let arr_at = char_ptr;
        let (inner, new_ptr) = try_parse_type_expr(char_ptr, char_end_ptr)?;
        let (elem, len) = match inner {
            RawTypeExpr::Array(elem, len) => (elem, len),
            // `#[impl(bram)] u32` asks for a memory that holds one thing; the
            // annotation only means anything on an array.
            _ => {
                diagnose(
                    arr_at,
                    format!(
                        "`#[impl({})]` asks for a backing store, so it needs an array",
                        kind.display()
                    ),
                    Some(
                        "write it as `#[impl(<kind>)] [T; n]`; a single value is a register and needs no store"
                            .to_string(),
                    ),
                );
                return Err(());
            }
        };
        return Ok((RawTypeExpr::MemArray { elem, len, kind }, new_ptr));
    }

    let (is_arr_begin, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "[");
    if is_arr_begin {
        let (_, new_ptr) = skip_trivia(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (ete, new_ptr) = try_parse_type_expr(char_ptr, char_end_ptr)?;
        let (_, new_ptr) = skip_trivia(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (is_sep, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ";");
        if !is_sep {
            return Err(())
        }
        let (_, new_ptr) = skip_trivia(tail, char_end_ptr);
        char_ptr = new_ptr;
        let (expr, new_ptr) = try_parse_expr_opts(char_ptr, char_end_ptr, 0, false, true)?;
        let (_, new_ptr) = skip_trivia(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (is_sep, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "]");
        if !is_sep {
            return Err(())
        }
        char_ptr = new_ptr;
        let ty_expr = RawTypeExpr::Array(Box::new(ete), expr);
        return Ok((ty_expr, char_ptr))
    }

    // `u<expr>` / `i<expr>` -- computed scalar integer width.
    let (is_u_width, u_tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "u<");
    let (is_i_width, i_tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "i<");
    if is_u_width || is_i_width {
        let signed = is_i_width;
        char_ptr = if signed { i_tail } else { u_tail };
        let (_, new_ptr) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (width_expr, new_ptr) = try_parse_expr_opts(char_ptr, char_end_ptr, 0, true, true)?;
        let (_, new_ptr) = skip_trivia(new_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (closed, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, ">");
        if !closed {
            return Err(());
        }
        return Ok((
            RawTypeExpr::IntWidth { signed, width: Box::new(width_expr) },
            new_ptr,
        ));
    }

    let (name_span, new_ptr) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    char_ptr = new_ptr;
    // Generic type application: `Option<u32>`, `Cam<`K, `V, `N>`.
    let (_, after_ws) = skip_whitespaces(char_ptr, char_end_ptr);
    if let Ok((args, after_args)) = try_parse_generic_args(after_ws, char_end_ptr) {
        return Ok((RawTypeExpr::Generic { name: name_span, args }, after_args));
    }
    let ty_expr = RawTypeExpr::Ident(name_span);
    Ok((ty_expr, char_ptr))
}

/// Optional `<`P1, `P2, ...>` generic parameter list on a declaration header.
unsafe fn try_parse_opt_generic_params(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(Vec<AlphanumSpan>, *const u8), ()> {
    let (_, after_ws) = skip_whitespaces(char_ptr, char_end_ptr);
    let (is_open, mut ptr) = strip_prefix_on_match(after_ws, char_end_ptr, "<");
    if !is_open {
        return Ok((Vec::new(), char_ptr));
    }
    let mut params = Vec::new();
    loop {
        let (_, next) = skip_trivia(ptr, char_end_ptr);
        ptr = next;
        if !params.is_empty() {
            let (is_close, next) = strip_prefix_on_match(ptr, char_end_ptr, ">");
            if is_close {
                return Ok((params, next));
            }
        }
        let (param, next) = match try_parse_alphanum(ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                diagnose(
                    ptr,
                    "expected a generic parameter (such as `` `T ``) inside `<...>`".to_string(),
                    Some("DDL marks generic parameters with a leading backtick (`T, `N)".to_string()),
                );
                return Err(());
            }
        };
        if !param.as_str().starts_with('`') {
            diagnose(
                param.byte_ptr,
                format!(
                    "generic parameter `{}` must start with a backtick, e.g. `` `{} ``",
                    param.as_str(),
                    param.as_str()
                ),
                Some("DDL marks generic parameters with a leading backtick (`T, `N)".to_string()),
            );
            return Err(());
        }
        params.push(param);
        ptr = next;
        let (_, next) = skip_trivia(ptr, char_end_ptr);
        ptr = next;
        let (is_comma, next) = strip_prefix_on_match(ptr, char_end_ptr, ",");
        if is_comma {
            ptr = next;
            continue;
        }
        let (is_close, next) = strip_prefix_on_match(ptr, char_end_ptr, ">");
        if is_close {
            return Ok((params, next));
        }
        diagnose(
            ptr,
            "expected `,` or `>` in generic parameter list".to_string(),
            None,
        );
        return Err(());
    }
}

/// `<arg1, arg2, ...>` generic argument list at a use site.
unsafe fn try_parse_generic_args(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(Vec<RawGenericArg>, *const u8), ()> {
    let _nesting = match enter_nesting() {
        Some(g) => g,
        None => return Err(()),
    };
    let (is_open, mut ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "<");
    if !is_open {
        return Err(());
    }
    let mut args = Vec::new();
    loop {
        let (_, next) = skip_trivia(ptr, char_end_ptr);
        ptr = next;
        if !args.is_empty() {
            let (is_close, next) = strip_prefix_on_match(ptr, char_end_ptr, ">");
            if is_close {
                return Ok((args, next));
            }
        }
        let (arg, next) = try_parse_generic_arg(ptr, char_end_ptr)?;
        args.push(arg);
        ptr = next;
        let (_, next) = skip_trivia(ptr, char_end_ptr);
        ptr = next;
        let (is_comma, next) = strip_prefix_on_match(ptr, char_end_ptr, ",");
        if is_comma {
            ptr = next;
            continue;
        }
        let (is_close, next) = strip_prefix_on_match(ptr, char_end_ptr, ">");
        if is_close {
            return Ok((args, next));
        }
        return Err(());
    }
}

unsafe fn try_parse_generic_arg(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawGenericArg, *const u8), ()> {
    // 1. Unambiguous compound type prefixes: `#[impl(..)]`, `[T; n]`, `u<..>`, `i<..>`.
    if strip_prefix_on_match(char_ptr, char_end_ptr, "#[").0
        || strip_prefix_on_match(char_ptr, char_end_ptr, "[").0
        || strip_prefix_on_match(char_ptr, char_end_ptr, "u<").0
        || strip_prefix_on_match(char_ptr, char_end_ptr, "i<").0
    {
        let (ty, tail) = try_parse_type_expr(char_ptr, char_end_ptr)?;
        return Ok((RawGenericArg::Type(ty), tail));
    }
    // 2. Nested generic type application `Name<...>`, committed only when
    // followed by `,` or `>`.
    if let Ok((name, after_name)) = try_parse_alphanum(char_ptr, char_end_ptr) {
        let (_, after_ws) = skip_whitespaces(after_name, char_end_ptr);
        if let Ok((nested_args, after_nested)) = try_parse_generic_args(after_ws, char_end_ptr) {
            let (_, after_tail_ws) = skip_trivia(after_nested, char_end_ptr);
            if strip_prefix_on_match(after_tail_ws, char_end_ptr, ",").0
                || strip_prefix_on_match(after_tail_ws, char_end_ptr, ">").0
            {
                return Ok((
                    RawGenericArg::Type(RawTypeExpr::Generic { name, args: nested_args }),
                    after_nested,
                ));
            }
        }
    }
    // 3. Expression stopping at `>`. If it's a lone non-numeric, non-builtin
    // identifier (e.g. `u32`, `addr_t`, `N`, `` `T ``), preserve as `Ident` so
    // `mono.rs` interprets it according to the target parameter's kind.
    let (expr, tail) = try_parse_expr_opts(char_ptr, char_end_ptr, 0, true, true)?;
    if let RawExpr::InfixExpr { pieces } = &expr
        && let [InfixExprComponent::Subexpr(RawExpr::AnumSpan(span))] = &pieces[..]
        && !span.as_str().starts_with('@')
        && !span.as_str().bytes().all(|b| b.is_ascii_digit())
    {
        return Ok((RawGenericArg::Ident(span.clone()), tail));
    }
    Ok((RawGenericArg::Const(expr), tail))
}

unsafe fn parse_arg_tuple(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawArgDefTuple, *const u8), ()> {
    let (_, tuple, tail) = parse_arg_tuple_inner(char_ptr, char_end_ptr, false)?;
    Ok((tuple, tail))
}

unsafe fn parse_method_arg_tuple(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(Option<SelfReceiver>, RawArgDefTuple, *const u8), ()> {
    parse_arg_tuple_inner(char_ptr, char_end_ptr, true)
}

unsafe fn parse_arg_tuple_inner(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    allow_self: bool,
) -> Result<(Option<SelfReceiver>, RawArgDefTuple, *const u8), ()> {
    let (matched, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
    if !matched {
        diagnose(
            char_ptr,
            "expected `(` to start parameter list".to_string(),
            None,
        );
        return Err(());
    }
    char_ptr = new_ptr;
    let mut entries = Vec::new();
    let mut receiver = None;
    let (_, after_open) = skip_trivia(char_ptr, char_end_ptr);
    let (is_empty_tuple, after_close) = strip_prefix_on_match(after_open, char_end_ptr, ")");
    if is_empty_tuple {
        return Ok((None, RawArgDefTuple { entries }, after_close));
    }
    if allow_self {
        let mut probe = after_open;
        let (is_inout, after_inout) = strip_prefix_on_match(probe, char_end_ptr, "inout");
        let is_inout = is_inout && any_delimiter_present(after_inout, char_end_ptr);
        if is_inout {
            let (_, after_ws) = skip_trivia(after_inout, char_end_ptr);
            probe = after_ws;
        }
        let self_start = probe;
        let (is_self, after_self) = strip_prefix_on_match(probe, char_end_ptr, "self");
        let self_delim = after_self == char_end_ptr
            || !(deref(after_self).is_ascii_alphanumeric() || deref(after_self) == b'_');
        if is_self && self_delim {
            let (_, after_ws) = skip_trivia(after_self, char_end_ptr);
            // Only treat as receiver when NOT followed by `:` (a typed param).
            if !strip_prefix_on_match(after_ws, char_end_ptr, ":").0 {
                let self_span = AlphanumSpan::from_raw(self_start, 4);
                receiver = Some(if is_inout {
                    SelfReceiver::Inout(self_span)
                } else {
                    SelfReceiver::Value(self_span)
                });
                let (is_rparen, after_rparen) = strip_prefix_on_match(after_ws, char_end_ptr, ")");
                if is_rparen {
                    return Ok((receiver, RawArgDefTuple { entries }, after_rparen));
                }
                let (is_comma, after_comma) = strip_prefix_on_match(after_ws, char_end_ptr, ",");
                if !is_comma {
                    diagnose(
                        after_ws,
                        "expected `,` or `)` after `self` receiver".to_string(),
                        None,
                    );
                    return Err(());
                }
                char_ptr = after_comma;
                let (_, after_comma_trivia) = skip_trivia(char_ptr, char_end_ptr);
                let (is_rparen2, after_rparen2) =
                    strip_prefix_on_match(after_comma_trivia, char_end_ptr, ")");
                if is_rparen2 {
                    return Ok((receiver, RawArgDefTuple { entries }, after_rparen2));
                }
            }
        }
    }
    loop {
        let (_, new_ptr) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = new_ptr;
        if !entries.is_empty() {
            let (is_rparen, after_rparen) = strip_prefix_on_match(char_ptr, char_end_ptr, ")");
            if is_rparen {
                char_ptr = after_rparen;
                break;
            }
        }
        let (arg_name, new_ptr) = match try_parse_alphanum(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                diagnose(
                    char_ptr,
                    "expected a parameter name or `)`".to_string(),
                    Some("parameters are written `name: [qualifier] Type`, separated by commas".to_string()),
                );
                return Err(());
            }
        };
        char_ptr = new_ptr;
        let (_, new_ptr) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (matched, new_ptr) = strip_prefix_on_match(char_ptr, char_end_ptr, ":");
        if !matched {
            diagnose(
                char_ptr,
                format!("expected `:` after parameter `{}`", arg_name.as_str()),
                Some("parameters are written `name: [qualifier] Type`".to_string()),
            );
            return Err(());
        }
        char_ptr = new_ptr;
        let (_, new_ptr) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (argq, new_ptr) = try_parse_arg_type_qualifier(char_ptr, char_end_ptr)?;
        char_ptr = new_ptr;
        let (_, new_ptr) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = new_ptr;
        let (ty_expr, new_ptr) = match try_parse_type_expr(char_ptr, char_end_ptr) {
            Ok(val) => val,
            Err(_) => {
                diagnose(
                    char_ptr,
                    format!("expected a type for parameter `{}`", arg_name.as_str()),
                    None,
                );
                return Err(());
            }
        };
        // `= <expr>`: the value of a constant parameter.
        let (_, after_ty) = skip_trivia(new_ptr, char_end_ptr);
        let (has_default, after_eq) = strip_prefix_on_match(after_ty, char_end_ptr, "=");
        let mut new_ptr = after_ty;
        let mut default = None;
        if has_default {
            let (_, tail) = skip_trivia(after_eq, char_end_ptr);
            let (expr, tail) = match try_parse_expr_opts(tail, char_end_ptr, 0, false, true) {
                Ok(v) => v,
                Err(()) => {
                    diagnose(
                        tail,
                        format!("expected a default expression after `=` for parameter `{}`", arg_name.as_str()),
                        None,
                    );
                    return Err(());
                }
            };
            default = Some(expr);
            let (_, after_default) = skip_trivia(tail, char_end_ptr);
            new_ptr = after_default;
        }
        // we have everything we need to build arg entry
        let arg_entry = RawArgTupleEntry {
            arg_name,
            qualifier: argq,
            type_expr: ty_expr,
            default,
        };
        entries.push(arg_entry);
        let (is_comma, after_comma) = strip_prefix_on_match(new_ptr, char_end_ptr, ",");
        if is_comma {
            char_ptr = after_comma;
            continue;
        }
        let (is_rparen, after_rparen) = strip_prefix_on_match(new_ptr, char_end_ptr, ")");
        if is_rparen {
            char_ptr = after_rparen;
            break;
        }
        diagnose(
            new_ptr,
            "expected `,` or `)` after parameter".to_string(),
            Some("separate parameters with `,` and close the list with `)`".to_string()),
        );
        return Err(());
    }
    let args = RawArgDefTuple { entries };
    Ok((receiver, args, char_ptr))
}

unsafe fn try_parse_inner_stmt(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    scope_depth: u32,
) -> Result<(InnerStmt, *const u8), ()> {
    // MIND THE ORDER!

    let maybe_var = try_parse_var_decl_stmt(char_ptr, char_end_ptr, scope_depth);
    match maybe_var {
        Ok((var_decl, tail_ptr)) => return Ok((InnerStmt::VarDecl(var_decl), tail_ptr)),
        Err(is_deep_match) => {
            if is_deep_match {
                return Err(());
            }
        }
    }
    match try_parse_const_decl(char_ptr, char_end_ptr, scope_depth) {
        Ok((cdecl, tail_ptr)) => return Ok((InnerStmt::ConstDecl(cdecl), tail_ptr)),
        Err(is_deep_match) => {
            if is_deep_match {
                return Err(());
            }
        }
    }
    match try_parse_match_stmt(char_ptr, char_end_ptr, scope_depth) {
        Ok((match_stmt, tail_ptr)) => return Ok((InnerStmt::MatchStmt(match_stmt), tail_ptr)),
        Err(is_deep_match) => {
            if is_deep_match {
                return Err(());
            }
        }
    };
    match try_parse_ite_stmt(char_ptr, char_end_ptr, scope_depth) {
        Ok((ite, tail)) => return Ok((InnerStmt::IfThenElse(ite), tail)),
        Err(is_deep_match) => {
            if is_deep_match {
                return Err(());
            }
        }
    }
    match try_parse_loop_stmt(char_ptr, char_end_ptr, scope_depth) {
        Ok((loop_stmt, tail)) => return Ok((InnerStmt::Loop(loop_stmt), tail)),
        Err(deep) => {
            if deep {
                return Err(());
            }
        }
    }
    if let Ok(tail) = try_parse_break_stmt(char_ptr, char_end_ptr) {
        return Ok((InnerStmt::Break, tail));
    }
    match try_parse_for_loop(char_ptr, char_end_ptr, scope_depth) {
        Ok((for_loop, tail)) => return Ok((InnerStmt::ForLoopStmt(for_loop), tail)),
        Err(deep) => {
            if deep {
                return Err(());
            }
        }
    }
    match try_parse_return_stmt(char_ptr, char_end_ptr, scope_depth) {
        Ok((return_stmt, tail)) => return Ok((InnerStmt::ReturnStmt(return_stmt), tail)),
        Err(deep) => {
            if deep {
                return Err(());
            }
        }
    }

    // this should be last always
    if let Ok((expr, tail)) = try_parse_expr(char_ptr, char_end_ptr, scope_depth) {
        return Ok((InnerStmt::ExprStmt(expr), tail));
    }

    Err(())
}

unsafe fn try_parse_return_stmt(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    scope_depth: u32,
) -> Result<(Option<RawExpr>, *const u8), bool> {
    let (is_return, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "return");
    if !is_return {
        return Err(false);
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(false);
    }
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    if char_ptr == char_end_ptr
        || strip_line_break(char_ptr, char_end_ptr).0
        || strip_prefix_on_match(char_ptr, char_end_ptr, "--").0
    {
        return Ok((None, char_ptr));
    }
    match try_parse_expr(char_ptr, char_end_ptr, scope_depth) {
        Ok((ret_expr, tail)) => Ok((Some(ret_expr), tail)),
        Err(_) => Err(true),
    }
}

unsafe fn try_parse_const_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    scope_depth: u32,
) -> Result<(RawConstDecl, *const u8), bool> {
    let (is_const, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "const");
    if !is_const {
        return Err(false);
    }
    if !any_delimiter_present(tail, char_end_ptr) {
        return Err(false);
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(
                char_ptr,
                "expected a name after `const`".to_string(),
                Some("constants are written `const NAME = <expr>`".to_string()),
            );
            return Err(true);
        }
    };
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (is_eq, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "=");
    if !is_eq {
        diagnose(
            char_ptr,
            format!("expected `=` after constant `{}`", name.as_str()),
            Some("constants are written `const NAME = <expr>`".to_string()),
        );
        return Err(true);
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (value, tail) = match try_parse_expr(char_ptr, char_end_ptr, scope_depth) {
        Ok(v) => v,
        Err(()) => {
            diagnose(
                char_ptr,
                format!("expected a value expression after `=` for constant `{}`", name.as_str()),
                None,
            );
            return Err(true);
        }
    };
    Ok((RawConstDecl { name, value }, tail))
}

unsafe fn try_parse_type_alias_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawTypeAliasDecl, *const u8), bool> {
    let (is_type, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "type");
    if !is_type {
        return Err(false);
    }
    if !any_delimiter_present(tail, char_end_ptr) {
        return Err(false);
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(
                char_ptr,
                "expected a name after `type`".to_string(),
                Some("type aliases are written `type Name = <Type>`".to_string()),
            );
            return Err(true);
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = match try_parse_opt_generic_params(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => return Err(true),
    };
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (is_eq, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "=");
    if !is_eq {
        diagnose(
            char_ptr,
            format!("expected `=` after type alias `{}`", name.as_str()),
            Some("type aliases are written `type Name = <Type>`".to_string()),
        );
        return Err(true);
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (target, tail) = match try_parse_type_expr(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(
                char_ptr,
                format!("expected a target type after `=` for type alias `{}`", name.as_str()),
                None,
            );
            return Err(true);
        }
    };
    Ok((RawTypeAliasDecl { name, generic_params, target }, tail))
}

unsafe fn try_parse_static_assert(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    scope_depth: u32,
) -> Result<(RawStaticAssert, *const u8), ()> {
    let start = char_ptr;
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "@static_assert");
    if !matched {
        return Err(());
    }
    let anchor = AlphanumSpan::from_raw(start, "@static_assert".len() as u32);
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (open, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
    if !open {
        diagnose(
            char_ptr,
            "expected `(` after `@static_assert`".to_string(),
            Some("write `@static_assert(cond)` or `@static_assert(cond, \"message\")`".to_string()),
        );
        return Err(());
    }
    let (_, tail) = skip_trivia(tail, char_end_ptr);
    char_ptr = tail;
    let (cond, tail) = try_parse_expr_opts(char_ptr, char_end_ptr, scope_depth, false, true)?;
    let (_, tail) = skip_trivia(tail, char_end_ptr);
    char_ptr = tail;
    let (has_comma, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ",");
    let message = if has_comma {
        let (_, tail) = skip_trivia(tail, char_end_ptr);
        char_ptr = tail;
        if strip_prefix_on_match(char_ptr, char_end_ptr, ")").0 {
            None
        } else {
            let (span, tail) = try_parse_line_string(char_ptr, char_end_ptr).map_err(|_| ())?;
            let (_, tail) = skip_trivia(tail, char_end_ptr);
            let (has_trailing, after_trailing) = strip_prefix_on_match(tail, char_end_ptr, ",");
            char_ptr = if has_trailing { after_trailing } else { tail };
            Some(StrLiteral { pieces: vec![span] })
        }
    } else {
        None
    };
    let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (closed, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ")");
    if !closed {
        diagnose(
            char_ptr,
            "expected `)` to close `@static_assert`".to_string(),
            None,
        );
        return Err(());
    }
    Ok((RawStaticAssert { anchor, cond, message }, tail))
}

unsafe fn try_parse_for_loop(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    depth: u32,
) -> Result<(ForLoopStmt, *const u8), bool> {
    let (is_for, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "for");
    if !is_for {
        return Err(false);
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(false);
    };
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (binding, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(val) => val,
        Err(_) => return Err(true),
    };
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (is_in, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "in");
    if !is_in || !any_delimiter_present(tail, char_end_ptr) {
        return Err(true);
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (target, tail) = match try_parse_expr(char_ptr, char_end_ptr, depth) {
        Ok(val) => val,
        Err(_) => return Err(true),
    };
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (body, tail) = match try_parse_expr(char_ptr, char_end_ptr, depth) {
        Ok(val) => val,
        Err(_) => return Err(true),
    };
    char_ptr = tail;
    Ok((
        ForLoopStmt {
            binding,
            target,
            body,
        },
        char_ptr,
    ))
}

fn try_parse_break_stmt(char_ptr: *const u8, char_end_ptr: *const u8) -> Result<*const u8, ()> {
    let (is_break, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "break");
    // Every other keyword statement demands a delimiter; without it here,
    // `breakfast` lexed as `break` followed by the expression `fast`.
    if is_break && any_delimiter_present(tail, char_end_ptr) {
        return Ok(tail);
    }
    Err(())
}

unsafe fn try_parse_loop_stmt(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    depth: u32,
) -> Result<(LoopStmt, *const u8), bool> {
    let (is_loop, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "loop");
    if !is_loop {
        return Err(false);
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(false);
    };
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (body, tail) = match try_parse_expr(char_ptr, char_end_ptr, depth) {
        Ok(val) => val,
        Err(_) => return Err(true),
    };
    char_ptr = tail;
    let rs = LoopStmt { repeat_expr: body };
    Ok((rs, char_ptr))
}

unsafe fn try_parse_ite_stmt(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    depth: u32,
) -> Result<(ITEStmt, *const u8), bool> {
    let (is_ite, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "if");
    if !is_ite {
        return Err(false);
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(false);
    };
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (cond, tail) = match try_parse_expr(char_ptr, char_end_ptr, depth) {
        Ok(val) => val,
        Err(_) => return Err(true),
    };
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    // now we need to check 'then' part
    let (is_linebreak, _) = strip_line_break(char_ptr, char_end_ptr);
    if is_linebreak {
        let (then_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        // on line break we must enforce that 'then' is at the same depth as 'if'
        let at_same_depth = depth == then_depth;
        if !at_same_depth {
            return Err(true);
        }
        char_ptr = tail;
    }
    let (is_then, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "then");
    if !is_then {
        return Err(true);
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(true)
    };
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (true_case, tail) = match try_parse_branch_body(char_ptr, char_end_ptr, depth) {
        Ok(val) => val,
        Err(_) => return Err(true),
    };
    char_ptr = tail;

    // else part
    let mut false_case = None;
    let (_, after_ws) = skip_whitespaces(char_ptr, char_end_ptr);
    let (is_linebreak, _) = strip_line_break(after_ws, char_end_ptr);
    let (else_depth, tail) = skip_trivia(after_ws, char_end_ptr);

    // A token at a different indentation belongs to an enclosing block, so
    // this `if` simply has no `else`.
    let could_be_else = !is_linebreak || else_depth == depth;
    if !could_be_else {
        let rs = ITEStmt {
            condition: cond,
            then_case: true_case,
            else_case: None,
        };
        return Ok((rs, char_ptr));
    }

    let (is_else, tail) = strip_prefix_on_match(tail, char_end_ptr, "else");
    if is_else && any_delimiter_present(tail, char_end_ptr) {
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        // Support `else if ... then ...` chains (both with and without a
        // trailing `else`) directly as a nested statement block.
        let (on_false_expr, tail) = match try_parse_ite_stmt(char_ptr, char_end_ptr, depth) {
            Ok((nested, tail)) => (
                RawExpr::StmtBlock(StmtBlock {
                    components: vec![InnerStmt::IfThenElse(nested)],
                }),
                tail,
            ),
            Err(true) => return Err(true),
            Err(false) => match try_parse_branch_body(char_ptr, char_end_ptr, depth) {
                Ok(val) => val,
                Err(_) => return Err(true),
            },
        };
        char_ptr = tail;
        false_case = Some(on_false_expr);
    }

    let rs = ITEStmt {
        condition: cond,
        then_case: true_case,
        else_case: false_case,
    };
    Ok((rs, char_ptr))
}

unsafe fn parse_proc_inner_stmt(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    depth: u32,
) -> Result<(InnerStmt, *const u8), ()> {
    try_parse_inner_stmt(char_ptr, char_end_ptr, depth)
}

unsafe fn try_parse_match_stmt(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    match_depth: u32,
) -> Result<(MatchStmt, *const u8), bool> {
    let (is_match, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "match");
    if !is_match {
        return Err(false);
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(false);
    };
    let mut scruts = Vec::new();
    let mut after_comma = false;
    loop {
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (scrut, tail) = match try_parse_expr(char_ptr, char_end_ptr, match_depth) {
            Ok(val) => val,
            Err(_) => {
                // Past a `,` the list has to continue, so whatever is here was
                // meant to be a scrutinee. Before one, the whole `match` line
                // is what is wrong and the body error already names it.
                if after_comma {
                    dangling_scrutinee(char_ptr);
                }
                return Err(true);
            }
        };
        char_ptr = tail;
        scruts.push(scrut);
        // Committed to only once the `,` is there: the probe can reach the
        // next line, and the next line is usually the first arm.
        let tail = skip_pattern_continuation(char_ptr, char_end_ptr, match_depth);
        let (another_scrut, tail) = strip_prefix_on_match(tail, char_end_ptr, ",");
        if another_scrut {
            char_ptr = skip_pattern_continuation(tail, char_end_ptr, match_depth);
            // An expression that begins with a line break is read as a
            // statement block, so without this a `,` with nothing after it
            // swallows the arms as its second scrutinee rather than failing.
            let (dangling, _) = strip_line_break(char_ptr, char_end_ptr);
            if dangling || char_ptr == char_end_ptr {
                dangling_scrutinee(char_ptr);
                return Err(true);
            }
            after_comma = true;
            continue;
        }
        break;
    }

    // probe depth
    let (anchore_depth, _) = skip_trivia(char_ptr, char_end_ptr);
    let inbound = match_depth < anchore_depth;
    if !inbound {
        return Err(true);
    } // no arm match

    let mut arms = Vec::new();
    loop {
        let (arm_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        let same_depth = arm_depth == anchore_depth;
        if !same_depth {
            break;
        }
        char_ptr = tail;
        let (arm, tail) = match try_parse_match_arm(char_ptr, char_end_ptr, arm_depth) {
            Ok(val) => val,
            Err(_) => return Err(true),
        };
        char_ptr = tail;
        arms.push(arm)
    }
    let rs = MatchStmt {
        scrutinees: scruts,
        cases: arms,
    };
    Ok((rs, char_ptr))
}

/// A `,` in a `match` header with no scrutinee after it.
fn dangling_scrutinee(at: *const u8) {
    diagnose(
        at,
        "`,` needs another scrutinee after it".to_string(),
        Some("`match a, b` matches a pair, and the list may wrap onto the next line".to_string()),
    );
}

/// Parses the RHS of a `match` arm or `if`/`else` branch: allows inline
/// single-statement `return [expr]` or `break` in addition to any expression
/// or indented block.
unsafe fn try_parse_branch_body(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    depth: u32,
) -> Result<(RawExpr, *const u8), ()> {
    if let Ok((ret, tail)) = try_parse_return_stmt(char_ptr, char_end_ptr, depth) {
        return Ok((
            RawExpr::StmtBlock(StmtBlock {
                components: vec![InnerStmt::ReturnStmt(ret)],
            }),
            tail,
        ));
    }
    if let Ok(tail) = try_parse_break_stmt(char_ptr, char_end_ptr) {
        return Ok((
            RawExpr::StmtBlock(StmtBlock {
                components: vec![InnerStmt::Break],
            }),
            tail,
        ));
    }
    try_parse_expr(char_ptr, char_end_ptr, depth)
}

unsafe fn try_parse_match_arm(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    arm_depth: u32,
) -> Result<(MatchArm, *const u8), ()> {
    let (bindings, tail) = try_parse_match_arm_lhs(char_ptr, char_end_ptr, arm_depth)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (is_lhr_rhs_delim, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "=>");
    if !is_lhr_rhs_delim {
        // An arm whose patterns read and whose `=>` did not is not another
        // construct to try -- it is this one, broken. Unsaid, the body loop
        // reports the `match` keyword as the line that does not belong, which
        // sends the reader looking for a rule against `match` instead.
        diagnose(
            char_ptr,
            "a `match` arm needs `=>` after its pattern".to_string(),
            Some(
                "an arm is `.Variant =>`; alternatives join with `|`, and the list may wrap onto the next line"
                    .to_string(),
            ),
        );
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (rhs, tail) = try_parse_branch_body(char_ptr, char_end_ptr, arm_depth)?;
    if !line_is_finished(tail, char_end_ptr) {
        let (_, bad) = skip_whitespaces(tail, char_end_ptr);
        diagnose(
            bad,
            "unexpected trailing tokens on `match` arm line".to_string(),
            Some("each statement ends at the end of its line".to_string()),
        );
        return Err(());
    }
    char_ptr = tail;

    let rs = MatchArm {
        binding_patterns: bindings,
        rhs,
    };
    Ok((rs, char_ptr))
}

fn try_parse_match_arm_lhs(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    arm_depth: u32,
) -> Result<(Vec<BindingPattern>, *const u8), ()> {
    let mut bindings = Vec::new();
    let mut after_comma = false;
    loop {
        // One scrutinee position, which may offer several alternatives joined
        // by `|`. The list may wrap, on either side of the `|`: six
        // alternatives on one arm is real -- examples/k2g_decode.ddl groups
        // that many opcodes -- and the line it makes is past reading.
        let (first, tail) = match try_parse_case_pattern(char_ptr, char_end_ptr) {
            Ok(val) => val,
            Err(()) => {
                // Only after a `,`. The FIRST pattern of an arm failing is
                // whatever the reader put on the line, and the body error
                // already names the line it is on.
                if after_comma {
                    diagnose(
                        char_ptr,
                        "`,` needs another pattern after it".to_string(),
                        Some(
                            "one pattern per scrutinee, as `.A, .B`, and the list may wrap onto the next line"
                                .to_string(),
                        ),
                    );
                }
                return Err(());
            }
        };
        char_ptr = tail;
        let mut alternatives = vec![first];
        loop {
            let tail = skip_pattern_continuation(char_ptr, char_end_ptr, arm_depth);
            // `||` is the logical operator, never a pattern separator.
            let (is_log_or, _) = strip_prefix_on_match(tail, char_end_ptr, "||");
            if is_log_or {
                break;
            }
            // Only committed to once the `|` is there, so a next line that
            // does not continue the list is left for the arm loop to read.
            let (is_alt, tail) = strip_prefix_on_match(tail, char_end_ptr, "|");
            if !is_alt {
                break;
            }
            char_ptr = skip_pattern_continuation(tail, char_end_ptr, arm_depth);
            let (next, tail) = match try_parse_case_pattern(char_ptr, char_end_ptr) {
                Ok(val) => val,
                Err(()) => {
                    diagnose(
                        char_ptr,
                        "`|` needs another pattern after it".to_string(),
                        Some(
                            "alternatives are `.A | .B`, and the list may wrap onto the next line"
                                .to_string(),
                        ),
                    );
                    return Err(());
                }
            };
            char_ptr = tail;
            alternatives.push(next);
        }
        let has_alternatives = alternatives.len() > 1;
        if has_alternatives {
            bindings.push(BindingPattern::AnyOf(alternatives));
        } else {
            bindings.push(alternatives.pop().expect("at least one pattern"));
        }

        // The next position, if the arm names one. Same rule as the `|`, and
        // the same care: `char_ptr` moves only once the `,` has been found, so
        // a probe that reached the following arm's line leaves it alone.
        let tail = skip_pattern_continuation(char_ptr, char_end_ptr, arm_depth);
        let (more, tail) = strip_prefix_on_match(tail, char_end_ptr, ",");
        if more {
            char_ptr = skip_pattern_continuation(tail, char_end_ptr, arm_depth);
            after_comma = true;
            continue;
        }
        break;
    }
    Ok((bindings, char_ptr))
}

fn try_parse_case_pattern(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(BindingPattern, *const u8), ()> {
    // is enum case ref?
    let (is_leading_dot, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ".");
    if is_leading_dot {
        char_ptr = tail;
        let (case_name, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        // has subbinding?
        if let Ok((bind_name, tail)) = try_parse_alphanum(char_ptr, char_end_ptr) {
            char_ptr = tail;
            return Ok((
                BindingPattern::EnumCase {
                    base: case_name,
                    subbinding: Some(bind_name),
                },
                char_ptr,
            ));
        }
        return Ok((
            BindingPattern::EnumCase {
                base: case_name,
                subbinding: None,
            },
            char_ptr,
        ));
    }

    // gotta be alpha num then
    let (case_name, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    Ok((BindingPattern::Alphanum(case_name), tail))
}

unsafe fn try_parse_var_decl_stmt(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
) -> Result<(VarDeclStmt, *const u8), bool> {
    let is_mutable;
    let (is_imut, tail1) = strip_prefix_on_match(char_ptr, char_end_ptr, "let ");
    let (is_mut, tail2) = strip_prefix_on_match(char_ptr, char_end_ptr, "var ");
    if is_imut {
        char_ptr = tail1;
        is_mutable = false;
    } else if is_mut {
        char_ptr = tail2;
        is_mutable = true;
    } else {
        return Err(false);
    }
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;

    // `let (val, ok) = @try_rcv(p)`. A non-blocking receive answers with the
    // item and whether there was one
    let (is_tuple, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
    let binding;
    if is_tuple {
        char_ptr = tail;
        let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (first, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
            Ok(val) => val,
            Err(_) => return Err(true),
        };
        char_ptr = tail;
        let mut names = vec![first];
        loop {
            let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
            char_ptr = tail;
            let (more, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ",");
            if !more {
                break;
            }
            let (_, tail) = skip_trivia(tail, char_end_ptr);
            char_ptr = tail;
            if strip_prefix_on_match(char_ptr, char_end_ptr, ")").0 {
                break;
            }
            let (next, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
                Ok(val) => val,
                Err(_) => return Err(true),
            };
            names.push(next);
            char_ptr = tail;
        }
        let (closed, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ")");
        if !closed {
            diagnose(
                char_ptr,
                "expected `,` or `)` in tuple binding".to_string(),
                None,
            );
            return Err(true);
        }
        char_ptr = tail;
        binding = VarBindingKind::TuplePattern(names);
    } else {
        let (name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
            Ok(val) => val,
            Err(_) => return Err(true),
        };
        char_ptr = tail;
        binding = VarBindingKind::PlainName(name);
    }
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (is_ty_ascr, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ":");
    let ty_expr: Option<RawTypeExpr>;
    if is_ty_ascr {
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (raw_ty_expr, tail) = match try_parse_type_expr(char_ptr, char_end_ptr) {
            Ok(val) => val,
            Err(_) => return Err(true),
        };
        char_ptr = tail;
        // collect type
        ty_expr = Some(raw_ty_expr);
        //
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
    } else {
        // type is not given, gotta derive it!
        ty_expr = None;
    }
    let (is_assigned, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "=");
    let assign_val;
    if is_assigned {
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (assign_val_, tail) = match try_parse_expr(char_ptr, char_end_ptr, anchor_depth) {
            Ok(val) => val,
            Err(_) => return Err(true),
        };
        char_ptr = tail;
        assign_val = Some(assign_val_);
    } else {
        assign_val = None;
    }
    let result = VarDeclStmt {
        is_mutable,
        binding,
        ty_expr,
        assign_val,
    };
    Ok((result, char_ptr))
}

/// A comma-separated list of expressions between `open` and `close`.
///
/// Two constructs are this shape and neither wants its own copy of the
/// line-continuation rules below: `f(a, b)` and the concatenation `{a, b}`.
/// Inside balanced delimiters, spaces, line breaks, comments, and a trailing
/// comma before `close` are all permitted at any indentation.
unsafe fn try_parse_delimited_tuple(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
    open: &str,
    close: &str,
) -> Result<(Vec<RawExpr>, *const u8), ()> {
    let (is_open, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, open);
    if !is_open {
        return Err(());
    }
    char_ptr = tail;
    let mut args = Vec::new();
    loop {
        let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (is_close, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, close);
        if is_close {
            char_ptr = tail;
            break;
        }
        let (arg, tail) = try_parse_expr_opts(char_ptr, char_end_ptr, parent_depth, false, true)?;
        char_ptr = tail;
        args.push(arg);
        let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (is_comma, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ",");
        if is_comma {
            char_ptr = tail;
            continue;
        }
        let (is_close, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, close);
        if is_close {
            char_ptr = tail;
            break;
        }
        diagnose(
            char_ptr,
            format!("expected `,` or `{}`", close),
            None,
        );
        return Err(());
    }
    Ok((args, char_ptr))
}

unsafe fn parse_indent_guided_block(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
) -> Result<(StmtBlock, *const u8), ()> {
    let _nesting = match enter_nesting() {
        Some(g) => g,
        None => return Err(()),
    };
    // probe depth
    let (anchore_depth, _) = skip_trivia(char_ptr, char_end_ptr);
    let inbound = parent_depth < anchore_depth;
    if !inbound {
        return Err(());
    } // the block must be deeper than parent
    let mut stmts = Vec::new();
    loop {
        let (depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        let same_depth = depth == anchore_depth;
        if !same_depth {
            break;
        }
        char_ptr = tail;
        let (stmt, tail) = try_parse_inner_stmt(char_ptr, char_end_ptr, anchore_depth)?;
        if !line_is_finished(tail, char_end_ptr) {
            let (_, bad) = skip_whitespaces(tail, char_end_ptr);
            diagnose(
                bad,
                "unexpected trailing tokens on statement line".to_string(),
                Some("each statement ends at the end of its line".to_string()),
            );
            return Err(());
        }
        char_ptr = tail;
        stmts.push(stmt);
    }
    let rs = StmtBlock { components: stmts };
    Ok((rs, char_ptr))
}

unsafe fn try_parse_multiline_string(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
) -> Result<(StrLiteral, *const u8), bool> {
    let (ancore_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
    if ancore_depth == 0 {
        return Err(false);
    }
    let indented = ancore_depth > parent_depth;
    if !indented {
        return Err(false);
    }
    char_ptr = tail;
    let mut pieces = Vec::new();
    let (str, tail) = try_parse_line_string(char_ptr, char_end_ptr)?;
    pieces.push(str);
    char_ptr = tail;
    loop {
        let (depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        if depth != ancore_depth {
            break;
        }
        char_ptr = tail;
        if let Ok((str, tail)) = try_parse_line_string(char_ptr, char_end_ptr) {
            pieces.push(str);
            char_ptr = tail;
        } else {
            break;
        }
    }
    if pieces.is_empty() {
        return Err(false);
    }
    Ok((StrLiteral { pieces }, char_ptr))
}
unsafe fn try_parse_line_string(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(StrSpan, *const u8), bool> {
    let (is_str, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "\"");
    if !is_str {
        return Err(false);
    }
    let bytes_start_addr = tail;
    let mut ptr = tail;
    let out;
    loop {
        let text_ended = ptr == char_end_ptr;
        if text_ended {
            return Err(true);
        }
        let str_ended = deref(ptr) == b'\"';
        let len = ptr as usize - bytes_start_addr as usize;
        ptr = ptr.add(1);
        if str_ended {
            out = StrSpan {
                start_ptr: bytes_start_addr,
                len,
                text: core::str::from_raw_parts(bytes_start_addr, len).into(),
            };
            break;
        }
    }
    Ok((out, ptr))
}

#[derive(Debug, Clone)]
pub struct StrLiteral {
    pub pieces: Vec<StrSpan>,
}
#[derive(Clone)]
pub struct StrSpan {
    pub start_ptr: *const u8,
    pub len: usize,
    text: std::sync::Arc<str>,
}

impl StrSpan {
    /// The text between the quotes, borrowed from this owned span.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}


/// `if <cond> then <expr> else <expr>`, all on one logical line.
///
/// Deliberately separate from `try_parse_ite_stmt`: that form takes indented
/// statement blocks and allows the `else` to be absent, neither of which is
/// meaningful for something that has to produce a value.
unsafe fn try_parse_ternary(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
    in_delim: bool,
) -> Result<(RawExpr, *const u8), ()> {
    let (is_if, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "if");
    if !is_if {
        return Err(());
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(());
    }
    char_ptr = if in_delim {
        skip_trivia(char_ptr, char_end_ptr).1
    } else {
        skip_whitespaces(char_ptr, char_end_ptr).1
    };

    let (cond, tail) = try_parse_expr_opts(char_ptr, char_end_ptr, parent_depth, false, in_delim)?;
    char_ptr = tail;

    // A line break before `then` is allowed so a long chain can be wrapped.
    let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
    let (is_then, tail) = strip_prefix_on_match(tail, char_end_ptr, "then");
    if !is_then {
        return Err(());
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(());
    }
    char_ptr = if in_delim {
        skip_trivia(char_ptr, char_end_ptr).1
    } else {
        skip_whitespaces(char_ptr, char_end_ptr).1
    };

    let (then_e, tail) = try_parse_expr_opts(char_ptr, char_end_ptr, parent_depth, false, in_delim)?;
    char_ptr = tail;

    let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
    let (is_else, tail) = strip_prefix_on_match(tail, char_end_ptr, "else");
    if !is_else {
        return Err(());
    }
    char_ptr = tail;
    if !any_delimiter_present(char_ptr, char_end_ptr) {
        return Err(());
    }
    char_ptr = if in_delim {
        skip_trivia(char_ptr, char_end_ptr).1
    } else {
        skip_whitespaces(char_ptr, char_end_ptr).1
    };

    let (else_e, tail) = try_parse_expr_opts(char_ptr, char_end_ptr, parent_depth, false, in_delim)?;
    char_ptr = tail;

    let rs = RawExpr::Ternary {
        cond: Box::new(cond),
        then_e: Box::new(then_e),
        else_e: Box::new(else_e),
    };
    Ok((rs, char_ptr))
}


/// Skips spaces, and a line break too when what follows is indented deeper
/// than the statement being parsed.
///
/// That is what lets a long expression wrap. The rule is unambiguous because
/// a new statement always begins at the statement's own depth, never deeper --
/// so anything deeper can only be a continuation. Used after an infix
/// operator, where an operand must follow and a bare newline would otherwise
/// end the expression mid-way and leave the rest to be misparsed.
fn skip_expr_continuation(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
) -> *const u8 {
    let (_, after_spaces) = skip_whitespaces(char_ptr, char_end_ptr);
    let (is_break, _) = strip_line_break(after_spaces, char_end_ptr);
    if !is_break {
        return after_spaces;
    }
    let (depth, after_break) = skip_trivia(after_spaces, char_end_ptr);
    let is_continuation = depth > parent_depth;
    if is_continuation { after_break } else { after_spaces }
}

/// Skips spaces, and a line break too when what follows continues one of the
/// lists inside a `match`: the scrutinees after a `,`, an arm's positions after
/// a `,`, or its alternatives after a `|`.
///
/// The same job as `skip_expr_continuation` with one difference: the next line
/// may sit at the depth of the line being continued rather than having to be
/// deeper. These lists belong to that line, not to a block under it, so
/// wrapping one does not want an indent -- and where an expression needs the
/// depth rule to tell a continuation from the next statement, these do not,
/// because neither `,` nor `|` begins an arm or a statement. That is also why
/// every caller probes with this and commits to the result only once the
/// separator is actually there: the probe can cross into the next arm.
fn skip_pattern_continuation(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    arm_depth: u32,
) -> *const u8 {
    let (_, after_spaces) = skip_whitespaces(char_ptr, char_end_ptr);
    let (is_break, _) = strip_line_break(after_spaces, char_end_ptr);
    if !is_break {
        return after_spaces;
    }
    let (depth, after_break) = skip_trivia(after_spaces, char_end_ptr);
    let is_continuation = depth >= arm_depth;
    if is_continuation { after_break } else { after_spaces }
}

unsafe fn try_parse_expr_1(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
    in_delim: bool,
) -> Result<(RawExpr, *const u8), ()> {
    // `if c then a else b` as a value.
    //
    // This is also what makes `else if` work: the else branch is an
    // expression, so it can be another `if`.
    if let Ok((expr, tail)) = try_parse_ternary(char_ptr, char_end_ptr, parent_depth, in_delim) {
        return Ok((expr, tail));
    }

    // parened expr?
    let (is_paren_begin, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
    if is_paren_begin {
        let (_, tail) = skip_trivia(tail, char_end_ptr);
        let (expr, tail) = try_parse_expr_opts(tail, char_end_ptr, parent_depth, false, true)?;
        let (_, tail) = skip_trivia(tail, char_end_ptr);
        let (is_paren_end, tail) = strip_prefix_on_match(tail, char_end_ptr, ")");
        if !is_paren_end {
            diagnose(
                tail,
                "expected `)` to close parenthesized expression".to_string(),
                None,
            );
            return Err(());
        }
        return Ok((expr, tail));
    }

    // concatenation?
    //
    // `{a, b, c}` joins its operands high-to-low, the way Verilog spells the
    // same thing. It is punctuation rather than a builtin because it is not a
    // call: there is nothing to name, and a reader coming from the language
    // this compiles to already knows what the braces mean.
    let (is_concat_begin, _) = strip_prefix_on_match(char_ptr, char_end_ptr, "{");
    if is_concat_begin {
        let (parts, tail) =
            try_parse_delimited_tuple(char_ptr, char_end_ptr, parent_depth, "{", "}")?;
        // `{}` is the one shape that parses and cannot mean anything: a value
        // of no bits. Named here rather than left to lowering, because the
        // parser is what knows the braces were empty.
        if parts.is_empty() {
            diagnose(
                char_ptr,
                "`{}` is a concatenation of nothing".to_string(),
                Some("a concatenation joins at least one value, as `{a, b}`".to_string()),
            );
            return Err(());
        }
        return Ok((RawExpr::Splice(parts), tail));
    }

    // unary prefix operator?
    //
    // `-` here is unambiguous: a `--` would already have been eaten as a
    // comment by the whitespace skip that precedes every atom.
    macro prefix_op_rule($sym:expr, $op:expr) {
        let (is_match, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, $sym);
        if is_match {
            char_ptr = if in_delim {
                skip_trivia(tail, char_end_ptr).1
            } else {
                skip_whitespaces(tail, char_end_ptr).1
            };
            let (operand, tail) = try_parse_expr_2(char_ptr, char_end_ptr, parent_depth, in_delim)?;
            return Ok((
                RawExpr::Unary { op: $op, operand: Box::new(operand) },
                tail,
            ));
        }
    }
    // `!=` is an infix operator, so it must not be read as `!` applied to `=`.
    let (is_ne, _) = strip_prefix_on_match(char_ptr, char_end_ptr, "!=");
    if !is_ne {
        prefix_op_rule!("!", UnaryOp::LogNot);
    }
    prefix_op_rule!("~", UnaryOp::BitNot);
    prefix_op_rule!("-", UnaryOp::Neg);

    // line string literal?
    match try_parse_line_string(char_ptr, char_end_ptr) {
        Ok((span, tail)) => {
            char_ptr = tail;
            return Ok((
                RawExpr::StrLiteral(StrLiteral { pieces: vec![span] }),
                char_ptr,
            ));
        }
        Err(deep) => {
            if deep {
                return Err(());
            }
        }
    }

    // `@width(<TypeExpr>)` -- its argument is a type expression rather than a
    // value expression, so it is parsed directly here.
    let (is_width_of, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "@width");
    if is_width_of {
        let (_, after_ws) = skip_whitespaces(tail, char_end_ptr);
        let (has_open, after_open) = strip_prefix_on_match(after_ws, char_end_ptr, "(");
        if has_open {
            let (_, ty_start) = skip_trivia(after_open, char_end_ptr);
            let (ty, after_ty) = try_parse_type_expr(ty_start, char_end_ptr)?;
            let (_, after_ty_ws) = skip_trivia(after_ty, char_end_ptr);
            let (has_close, after_close) = strip_prefix_on_match(after_ty_ws, char_end_ptr, ")");
            if !has_close {
                diagnose(
                    after_ty_ws,
                    "expected `)` to close `@width(...)`".to_string(),
                    None,
                );
                return Err(());
            }
            return Ok((RawExpr::WidthOf(Box::new(ty)), after_close));
        }
    }

    // `@try_cast(<TypeExpr>, <Expr>)` -- its first argument is a type
    // expression, mirroring `@width(<TypeExpr>)`.
    let (is_try_cast, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "@try_cast");
    if is_try_cast {
        let (_, after_ws) = skip_whitespaces(tail, char_end_ptr);
        let (has_open, after_open) = strip_prefix_on_match(after_ws, char_end_ptr, "(");
        if has_open {
            let (_, ty_start) = skip_trivia(after_open, char_end_ptr);
            let (ty, after_ty) = try_parse_type_expr(ty_start, char_end_ptr)?;
            let (_, after_ty_ws) = skip_trivia(after_ty, char_end_ptr);
            let (has_comma, after_comma) = strip_prefix_on_match(after_ty_ws, char_end_ptr, ",");
            if !has_comma {
                diagnose(
                    after_ty_ws,
                    "expected `,` after target type in `@try_cast(Type, expr)`".to_string(),
                    Some("write `let (val, valid) = @try_cast(MyEnum, raw)`".to_string()),
                );
                return Err(());
            }
            let (_, arg_start) = skip_trivia(after_comma, char_end_ptr);
            let (arg, after_arg) =
                try_parse_expr_opts(arg_start, char_end_ptr, parent_depth, false, true)?;
            let (_, after_arg_ws) = skip_trivia(after_arg, char_end_ptr);
            let (_, after_arg_ws) = match strip_prefix_on_match(after_arg_ws, char_end_ptr, ",") {
                (true, after_trailing) => skip_trivia(after_trailing, char_end_ptr),
                (false, p) => (0, p),
            };
            let (has_close, after_close) = strip_prefix_on_match(after_arg_ws, char_end_ptr, ")");
            if !has_close {
                diagnose(
                    after_arg_ws,
                    "expected `)` to close `@try_cast(...)`".to_string(),
                    None,
                );
                return Err(());
            }
            return Ok((
                RawExpr::TryCast {
                    ty: Box::new(ty),
                    arg: Box::new(arg),
                },
                after_close,
            ));
        }
    }

    // `.Variant` -- type-directed enum variant shorthand (`.None`, `.Some(x)`).
    let (is_dot, after_dot) = strip_prefix_on_match(char_ptr, char_end_ptr, ".");
    let (is_dotdot, _) = strip_prefix_on_match(after_dot, char_end_ptr, ".");
    if is_dot && !is_dotdot && after_dot != char_end_ptr {
        let ch = deref(after_dot);
        let starts_ident = (Letters::a..=Letters::z).contains(&ch)
            || (Letters::A..=Letters::Z).contains(&ch)
            || ch == Letters::Underscore;
        if starts_ident {
            let (ident, tail) = try_parse_alphanum(after_dot, char_end_ptr)?;
            return Ok((RawExpr::DotVariant(ident), tail));
        }
    }

    // numeric literal? Probed before identifiers because try_parse_alphanum
    // accepts leading digits, which is how int literals used to be recognised.
    if let Ok((num, tail)) = try_parse_number(char_ptr, char_end_ptr) {
        return Ok((RawExpr::NumLiteral(num), tail));
    }

    // must be identifier, which is the only thing left that can be an expression atom.
    let (ident, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    char_ptr = tail;

    let result = RawExpr::AnumSpan(ident);
    Ok((result, char_ptr))
}

unsafe fn try_parse_expr_2(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
    in_delim: bool,
) -> Result<(RawExpr, *const u8), ()> {
    let mut expr;
    let (head, tail) = try_parse_expr_1(char_ptr, char_end_ptr, parent_depth, in_delim)?;
    char_ptr = tail;
    expr = head;

    'inner: loop {
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let chain_probe = if in_delim {
            skip_trivia(char_ptr, char_end_ptr).1
        } else {
            char_ptr
        };

        // qualified path (`Enum::Variant`) or turbofish (`Name::<u32, 8>`)?
        let (is_path_sep, tail) = strip_prefix_on_match(chain_probe, char_end_ptr, "::");
        if is_path_sep {
            char_ptr = if in_delim {
                skip_trivia(tail, char_end_ptr).1
            } else {
                skip_whitespaces(tail, char_end_ptr).1
            };
            if let Ok((args, tail)) = try_parse_generic_args(char_ptr, char_end_ptr) {
                char_ptr = tail;
                expr = RawExpr::Turbofish {
                    base: Box::new(expr),
                    args,
                };
                continue 'inner;
            }
            let (member, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
            char_ptr = tail;
            expr = RawExpr::Path {
                base: Box::new(expr),
                member,
            };
            continue 'inner;
        }

        // function call?
        let (is_arg_tuple_begin, _) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
        if is_arg_tuple_begin {
            let (args, tail) =
                try_parse_delimited_tuple(char_ptr, char_end_ptr, parent_depth, "(", ")")?;
            expr = RawExpr::Call {
                base: Box::new(expr),
                args,
            };
            char_ptr = tail;
            continue 'inner;
        }

        let (is_dot, tail) = strip_prefix_on_match(chain_probe, char_end_ptr, ".");
        let (is_second_dot, _) = strip_prefix_on_match(tail, char_end_ptr, ".");
        if is_dot && !is_second_dot {
            char_ptr = tail;
            // postfix operator?
            let (is_postfix_bitinverse, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "~");
            if is_postfix_bitinverse {
                char_ptr = tail;
                expr = RawExpr::Postfix {
                    base: Box::new(expr),
                    op: PostfixOp::Tilda,
                };
                continue 'inner;
            }

            // member access
            let (ident, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
            char_ptr = tail;
            expr = RawExpr::MemberAccess {
                base: Box::new(expr),
                field_name: ident,
            };
            continue 'inner;
        }

        // subscript access?
        let (is_subscript_begin, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "[");
        if is_subscript_begin {
            let (_, tail) = skip_trivia(tail, char_end_ptr);
            let (index, tail) = try_parse_expr_opts(tail, char_end_ptr, parent_depth, false, true)?;
            let (_, tail) = skip_trivia(tail, char_end_ptr);
            let (is_subscript_end, tail) = strip_prefix_on_match(tail, char_end_ptr, "]");
            if !is_subscript_end {
                diagnose(
                    tail,
                    "expected `]` to close subscript".to_string(),
                    None,
                );
                return Err(());
            }
            char_ptr = tail;
            expr = RawExpr::SubscriptAccess(Box::new(SubscriptAccess {
                base: expr,
                index,
            }));
            continue 'inner;
        }

        break 'inner;
    }

    Ok((expr, char_ptr))
}

unsafe fn try_parse_expr(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
) -> Result<(RawExpr, *const u8), ()> {
    try_parse_expr_opts(char_ptr, char_end_ptr, parent_depth, false, false)
}

unsafe fn try_parse_expr_opts(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    parent_depth: u32,
    stop_at_gt: bool,
    in_delim: bool,
) -> Result<(RawExpr, *const u8), ()> {
    let _nesting = match enter_nesting() {
        Some(g) => g,
        None => return Err(()),
    };
    if in_delim {
        let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = tail;
    } else {
        // An expression starting at a line break is a statement block.
        //
        // Recognises both LF and CRLF
        let (is_block_start, _) = strip_line_break(char_ptr, char_end_ptr);
        if is_block_start {
            // multiline string?
            match try_parse_multiline_string(char_ptr, char_end_ptr, parent_depth) {
                Ok((str, tail)) => return Ok((RawExpr::StrLiteral(str), tail)),
                Err(deep) => {
                    if deep {
                        return Err(());
                    }
                }
            }
            // stmt block
            let (block, tail) = parse_indent_guided_block(char_ptr, char_end_ptr, parent_depth)?;
            char_ptr = tail;
            return Ok((RawExpr::StmtBlock(block), char_ptr));
        }
    }

    let mut pieces = Vec::new();
    let (head, tail) = try_parse_expr_2(char_ptr, char_end_ptr, parent_depth, in_delim)?;
    char_ptr = tail;
    pieces.push(InfixExprComponent::Subexpr(head));

    loop {
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let op_probe = if in_delim {
            skip_trivia(char_ptr, char_end_ptr).1
        } else {
            char_ptr
        };

        // expr with infix ops?
        macro infix_op_match_rule($sym:expr, $se_kind:expr) {
            let (is_match, tail) = strip_prefix_on_match(op_probe, char_end_ptr, $sym);
            if is_match {
                char_ptr = tail;
                pieces.push(InfixExprComponent::Basic($se_kind));
                char_ptr = if in_delim {
                    skip_trivia(char_ptr, char_end_ptr).1
                } else {
                    skip_expr_continuation(char_ptr, char_end_ptr, parent_depth)
                };
                let (piece, tail) = try_parse_expr_2(char_ptr, char_end_ptr, parent_depth, in_delim)?;
                char_ptr = tail;
                pieces.push(InfixExprComponent::Subexpr(piece));
                continue;
            }
        }
        // STRICTLY LONGEST FIRST. Every operator that is a prefix of another
        // must be probed after it, or the longer one can never match: `<`
        // before `<=` would make `a <= b` parse as `a < (= b)`.
        infix_op_match_rule!("<<=", BasicInfixOp::Assign(AssignStmtKind::ShlAssign));
        if !stop_at_gt {
            infix_op_match_rule!(">>=", BasicInfixOp::Assign(AssignStmtKind::ShrAssign));
        }
        infix_op_match_rule!("+=", BasicInfixOp::Assign(AssignStmtKind::AddAssign));
        infix_op_match_rule!("-=", BasicInfixOp::Assign(AssignStmtKind::SubAssign));
        infix_op_match_rule!("*=", BasicInfixOp::Assign(AssignStmtKind::MulAssign));
        infix_op_match_rule!("/=", BasicInfixOp::Assign(AssignStmtKind::DivAssign));
        infix_op_match_rule!("%=", BasicInfixOp::Assign(AssignStmtKind::ModAssign));
        infix_op_match_rule!("&=", BasicInfixOp::Assign(AssignStmtKind::AndAssign));
        infix_op_match_rule!("|=", BasicInfixOp::Assign(AssignStmtKind::OrAssign));
        infix_op_match_rule!("^=", BasicInfixOp::Assign(AssignStmtKind::XorAssign));
        infix_op_match_rule!("~=", BasicInfixOp::Assign(AssignStmtKind::InvertAssign));
        infix_op_match_rule!("==", BasicInfixOp::EqEq);
        infix_op_match_rule!("!=", BasicInfixOp::NotEq);
        infix_op_match_rule!("<=", BasicInfixOp::LtEq);
        if !stop_at_gt {
            infix_op_match_rule!(">=", BasicInfixOp::GtEq);
        }
        infix_op_match_rule!("&&", BasicInfixOp::AmpAmp);
        infix_op_match_rule!("||", BasicInfixOp::VBarVBar);
        infix_op_match_rule!("<<", BasicInfixOp::DoubleBraketLeft);
        if !stop_at_gt {
            infix_op_match_rule!(">>", BasicInfixOp::DoubleBraketRight);
        }
        infix_op_match_rule!("**", BasicInfixOp::StarStar);
        infix_op_match_rule!("..", BasicInfixOp::DotDot);
        infix_op_match_rule!("+", BasicInfixOp::Plus);
        infix_op_match_rule!("-", BasicInfixOp::Minus);
        infix_op_match_rule!("*", BasicInfixOp::Star);
        infix_op_match_rule!("/", BasicInfixOp::Slash);
        infix_op_match_rule!("%", BasicInfixOp::Percent);
        infix_op_match_rule!("&", BasicInfixOp::Ampersand);
        infix_op_match_rule!("|", BasicInfixOp::VBar);
        infix_op_match_rule!("^", BasicInfixOp::Caret);
        infix_op_match_rule!("<", BasicInfixOp::Lt);
        if !stop_at_gt {
            infix_op_match_rule!(">", BasicInfixOp::Gt);
        }
        infix_op_match_rule!("=", BasicInfixOp::Assign(AssignStmtKind::PlainAssign));

        // no match then
        break;
    }

    Ok((RawExpr::InfixExpr { pieces }, char_ptr))
}

unsafe fn try_parse_sequence_inner_stmt(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
) -> Result<(RawSeqInnerStmt, *const u8), ()> {
    let (separator, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "|||");
    if separator {
        Ok((RawSeqInnerStmt::SegmentSeparator, tail))
    } else {
        let (stmt, tail) = try_parse_inner_stmt(char_ptr, char_end_ptr, anchor_depth)?;
        Ok((RawSeqInnerStmt::Stmt(Box::new(stmt)), tail))
    }
}
/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live buffer, and the
/// returned pointer is into that same buffer -- so it must not outlive the
/// `SourceMap` holding it. Every caller reaches this through
/// `driver::parse_source`, which owns that buffer for as long as the AST.
pub unsafe fn try_parse_enum_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawEnumDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "enum");
    if !matched {
        return Err(())
    }
    let has_separation = any_delimiter_present(tail, char_end_ptr);
    if !has_separation {
        // todo: report error, because `enum` is a keyword and must be followed by whitespace
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (enum_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `enum`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    
    // Optional explicit tag width: `enum arith_e: u2`. A newline stops the
    // whitespace skip, so a plain `enum Name` cannot match this by accident.
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (has_tag_type, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ":");
    let tag_type = if has_tag_type {
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (ty, tail) = match try_parse_type_expr(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                diagnose(
                    char_ptr,
                    format!("expected a tag type after `:` for enum `{}`", enum_name.as_str()),
                    None,
                );
                return Err(());
            }
        };
        char_ptr = tail;
        Some(ty)
    } else {
        None
    };
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, "unexpected token after `enum` header".to_string(), None);
        return Err(());
    }

    let (body_ancore_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    let inbound = anchor_depth < body_ancore_depth;
    if !inbound {
        diagnose(
            body_at,
            format!("`enum` `{}` needs at least one indented variant", enum_name.as_str()),
            None,
        );
        return Err(());
    }

    let mut fields = Vec::new();
    loop {
        let (field_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        let same_depth = field_depth == body_ancore_depth;
        if !same_depth {
            // body ended
            break;
        }
        char_ptr = tail;
        let (f, tail) = match try_parse_enum_field(char_ptr, char_end_ptr, body_ancore_depth) {
            Ok(v) => v,
            Err(()) => {
                note_body_fail(fail, char_ptr, "enum");
                return Err(());
            }
        };
        if !line_is_finished(tail, char_end_ptr) {
            note_body_fail(fail, tail, "enum");
            return Err(());
        }
        char_ptr = tail;
        fields.push(f);
    }
    let rs = RawEnumDecl {
        name: enum_name,
        generic_params,
        tag_type,
        fields,
    };
    Ok((rs, char_ptr))
}
/// One enum variant. Three forms:
///
/// ```text
/// ARITH_ADD              -- variant with no payload or associated value
/// LB_EP1 = 6'b111111     -- variant with explicit associated value
/// Some(u32)              -- variant with payload
/// ```
///
/// The last two are alternatives. A line that writes both is not accepted
/// here, and the caller's end-of-line check reports it against the line.
unsafe fn try_parse_enum_field(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    depth: u32,
) -> Result<(RawEnumField, *const u8), ()>  {
    let (field_name, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;

    // `Read(addr_t)` -- parenthesised, because that is how the value is built
    // (`Read(a)`) and how the pattern reads (`Read(a) =>`). A colon here would
    // be a third spelling of one idea, and would look like the tag width in
    // the line above it.
    let (has_payload, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
    if has_payload {
        let (_, tail) = skip_trivia(tail, char_end_ptr);
        char_ptr = tail;
        let (ty, tail) = try_parse_type_expr(char_ptr, char_end_ptr)?;
        let (_, tail) = skip_trivia(tail, char_end_ptr);
        char_ptr = tail;
        let (closed, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ")");
        if !closed {
            return Err(());
        }
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let f = RawEnumField {
            name: field_name,
            value: Some(RawEnumFieldValueKind::Datatype(ty)),
        };
        return Ok((f, char_ptr));
    }

    // A `=` whose right-hand side is not an expression leaves `char_ptr` on
    // the `=` rather than failing the field. The caller checks the line ended
    // and blames where this stopped, so backtracking points at the `=` -- and
    // failing here would point at the variant name, which is the one part that
    // was fine. `A == B` is the case that matters: the `=` below matches the
    // first half of it, and `= B` is not an expression.
    let (has_value, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "=");
    let value = if has_value {
        let after_eq = tail;
        let (_, tail) = skip_whitespaces(after_eq, char_end_ptr);
        match try_parse_expr(tail, char_end_ptr, depth) {
            Ok((expr, tail)) => {
                char_ptr = tail;
                Some(RawEnumFieldValueKind::Numeric(expr))
            }
            Err(()) => None,
        }
    } else {
        None
    };

    let f = RawEnumField { name: field_name, value };
    Ok((f, char_ptr))
}
/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live buffer, and the
/// returned pointer is into that same buffer -- so it must not outlive the
/// `SourceMap` holding it. Every caller reaches this through
/// `driver::parse_source`, which owns that buffer for as long as the AST.
pub unsafe fn try_parse_struct_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawStructDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "struct ");
    if !matched {
        return Err(())
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (struct_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `struct`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, "unexpected token after `struct` header".to_string(), None);
        return Err(());
    }
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;

    let (body_ancore_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    let inbound = anchor_depth < body_ancore_depth;
    if !inbound {
        diagnose(
            body_at,
            format!("`struct` `{}` needs at least one indented field", struct_name.as_str()),
            None,
        );
        return Err(());
    } 

    let mut fields = Vec::new();
    let mut static_asserts = Vec::new();
    loop {
        let (field_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        let same_depth = field_depth == body_ancore_depth;
        if !same_depth {
            // body ended
            break;
        }
        char_ptr = tail;
        if let Ok((sa, tail)) = try_parse_static_assert(char_ptr, char_end_ptr, body_ancore_depth) {
            if !line_is_finished(tail, char_end_ptr) {
                note_body_fail(fail, tail, "struct");
                return Err(());
            }
            char_ptr = tail;
            static_asserts.push(sa);
            continue;
        }
        let (f, tail) = match try_parse_struct_field(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                note_body_fail(fail, char_ptr, "struct");
                return Err(());
            }
        };
        if !line_is_finished(tail, char_end_ptr) {
            note_body_fail(fail, tail, "struct");
            return Err(());
        }
        char_ptr = tail;
        fields.push(f);
    }
    let rs = RawStructDecl {
        name: struct_name,
        generic_params,
        fields,
        static_asserts,
    };
    Ok((rs, char_ptr))
}

unsafe fn try_parse_state_field(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    depth: u32,
) -> Result<(RawStateField, *const u8), ()> {
    let (name, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (is_colon, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ":");
    if !is_colon {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (field_type, tail) = try_parse_type_expr(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, after_ws) = skip_whitespaces(char_ptr, char_end_ptr);
    let (has_eq, after_eq) = strip_prefix_on_match(after_ws, char_end_ptr, "=");
    let mut init = None;
    if has_eq {
        let (_, tail) = skip_whitespaces(after_eq, char_end_ptr);
        let (expr, tail) = try_parse_expr(tail, char_end_ptr, depth)?;
        init = Some(expr);
        char_ptr = tail;
    }
    Ok((RawStateField { name, field_type, init }, char_ptr))
}

/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live source buffer.
pub unsafe fn try_parse_state_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawStateDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "state ");
    if !matched {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (state_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `state`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, "unexpected token after `state` header".to_string(), None);
        return Err(());
    }
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;

    let (body_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    if anchor_depth >= body_depth {
        diagnose(
            body_at,
            format!("`state` `{}` needs at least one indented field", state_name.as_str()),
            None,
        );
        return Err(());
    }

    let mut fields = Vec::new();
    let mut static_asserts = Vec::new();
    loop {
        let (field_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        if field_depth != body_depth {
            break;
        }
        char_ptr = tail;
        if let Ok((sa, tail)) = try_parse_static_assert(char_ptr, char_end_ptr, body_depth) {
            if !line_is_finished(tail, char_end_ptr) {
                note_body_fail(fail, tail, "state");
                return Err(());
            }
            char_ptr = tail;
            static_asserts.push(sa);
            continue;
        }
        let (f, tail) = match try_parse_state_field(char_ptr, char_end_ptr, body_depth) {
            Ok(v) => v,
            Err(()) => {
                note_body_fail(fail, char_ptr, "state");
                return Err(());
            }
        };
        if !line_is_finished(tail, char_end_ptr) {
            note_body_fail(fail, tail, "state");
            return Err(());
        }
        char_ptr = tail;
        fields.push(f);
    }
    Ok((
        RawStateDecl {
            name: state_name,
            generic_params,
            fields,
            static_asserts,
        },
        char_ptr,
    ))
}
unsafe fn try_parse_struct_field(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawStructField, *const u8), ()>  {
    let (field_name, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (is_colon, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ":");
    if !is_colon {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (ty, tail) = try_parse_type_expr(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let f = RawStructField { name: field_name, field_type: ty };
    Ok((f, char_ptr))
}

/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live buffer, and the
/// returned pointer is into that same buffer -- so it must not outlive the
/// `SourceMap` holding it. Every caller reaches this through
/// `driver::parse_source`, which owns that buffer for as long as the AST.
pub unsafe fn try_parse_sequence_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawSequenceDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "sequence ");
    if !matched {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (proc_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `sequence`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (args, tail) = parse_arg_tuple(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, "unexpected token after `sequence` header".to_string(), None);
        return Err(());
    }
    let (body_ancore_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    let inbound = anchor_depth < body_ancore_depth;
    if !inbound {
        diagnose(
            body_at,
            format!("`sequence` `{}` needs an indented body", proc_name.as_str()),
            None,
        );
        return Err(());
    } 

    let mut stmts = Vec::new();
    loop {
        let (stmt_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        let same_depth = stmt_depth == body_ancore_depth;
        if !same_depth {
            // body ended
            break;
        }
        char_ptr = tail;

        let (inner_stmt, tail) =
            match try_parse_sequence_inner_stmt(char_ptr, char_end_ptr, body_ancore_depth) {
                Ok(v) => v,
                Err(()) => {
                    note_body_fail(fail, char_ptr, "sequence");
                    return Err(());
                }
            };
        if !line_is_finished(tail, char_end_ptr) {
            let (_, bad) = skip_whitespaces(tail, char_end_ptr);
            note_body_fail(fail, bad, "sequence");
            return Err(());
        }
        stmts.push(inner_stmt);
        char_ptr = tail;
    }
    let res = RawSequenceDecl {
        name: proc_name,
        generic_params,
        args,
        body: stmts,
    };
    Ok((res, char_ptr))
}

/// `graph Name (ports)` and its body.
///
/// Shaped like `try_parse_sequence_decl`: header, then statements indented
/// past the header's own column.
/// Whether the rest of this line is blank or a comment.
///
/// A body item that parses but does not reach the end of its line has left
/// something behind: `B ~~ C` in an enum parses `B`, stops, and the leftover
/// falls out of the declaration to be reported as top-level garbage with a
/// note about top-level declarations. Checking here keeps the complaint where
/// the reader is looking.
///
/// Only for line-oriented bodies -- enums, structs, graphs. A statement may
/// legitimately span lines, and this would call the second one leftovers.
unsafe fn line_is_finished(mut char_ptr: *const u8, char_end_ptr: *const u8) -> bool {
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    if char_ptr >= char_end_ptr {
        return true;
    }
    let (is_comment, _) = strip_prefix_on_match(char_ptr, char_end_ptr, "--");
    if is_comment {
        return true;
    }
    let here = deref(char_ptr);
    here == 10 || here == 13
}

// ---- recursion depth ------------------------------------------------------
//
// The parser is recursive descent, so nesting in the source is nesting on the
// stack: `((((a))))` recurses once per parenthesis and an indented block
// recurses once per level. At about 800 levels that overflows the stack, which
// is not a panic -- it is the process dying with no diagnostic, and
// `catch_unwind` cannot see it. The fuzzer found it in a minute; no valid
// program goes anywhere near it, which is why nothing had.
//
// A counter rather than a parameter because the recursion runs through
// twenty-one call sites in two separate cycles (expressions, and statement
// blocks), and threading a depth through all of them to be checked in two
// places is a lot of signature for one number.

use std::cell::{Cell, RefCell};

thread_local! {
    static NESTING: Cell<u32> = const { Cell::new(0) };
    /// Set when the limit is hit, so the failure reports as what it is rather
    /// than as whatever token happened to be next.
    static TOO_DEEP: Cell<bool> = const { Cell::new(false) };
    /// The furthest failure a parser could name. See `ParseDiagnosis`.
    static DIAGNOSED: RefCell<Option<ParseDiagnosis>> = const { RefCell::new(None) };
}

/// A failure a parser could name but could not return.
///
/// The parsers answer `Result<T, ()>`, so a failure carries a position at
/// best and usually not even that. For most of them that is the right trade:
/// they are tried speculatively, most failures are just "not this construct",
/// and a message would be noise. A few are not like that -- once `#[impl(`
/// has been read there is no other construct it could have been, so the
/// parser knows exactly what is wrong and the reader deserves to be told.
///
/// Same shape as `TOO_DEEP`, and for the same reason: threading a diagnostic
/// channel through every parser to carry the handful of failures that can be
/// named would be a lot of signature for three messages.
///
/// Read only when the parse actually failed, and only when it sits at or past
/// the position the parse gave up on -- so a diagnosis left behind by a
/// speculative parse that some other parser went on to succeed at is never
/// reported.
pub struct ParseDiagnosis {
    pub at: *const u8,
    pub message: String,
    pub note: Option<String>,
}

/// Records a named failure, keeping the furthest -- the same rule
/// `note_body_fail` uses, and for the same reason.
fn diagnose(at: *const u8, message: String, note: Option<String>) {
    DIAGNOSED.with(|slot| {
        let mut slot = slot.borrow_mut();
        let is_further = match &*slot {
            None => true,
            Some(d) => at as usize > d.at as usize,
        };
        if is_further {
            *slot = Some(ParseDiagnosis { at, message, note });
        }
    });
}

/// The named failure from the last parse, if one was recorded.
pub fn taken_diagnosis() -> Option<ParseDiagnosis> {
    DIAGNOSED.with(|slot| slot.borrow_mut().take())
}

/// How deep the source may nest.
///
/// Well under where the stack gives out, and far past anything a person
/// writes: the deepest expression in examples/ is six.
pub const NESTING_LIMIT: u32 = 96;

/// Decrements on the way out, which matters because the functions it guards
/// return early from dozens of places.
pub struct Nesting;

impl Drop for Nesting {
    fn drop(&mut self) {
        NESTING.with(|n| n.set(n.get().saturating_sub(1)));
    }
}

/// `None` when the limit is reached; the caller fails the parse.
fn enter_nesting() -> Option<Nesting> {
    NESTING.with(|n| {
        let depth = n.get();
        if depth >= NESTING_LIMIT {
            TOO_DEEP.with(|f| f.set(true));
            return None;
        }
        n.set(depth + 1);
        Some(Nesting)
    })
}

/// Clears any named diagnosis recorded during a declaration that succeeded.
fn clear_diagnosis() {
    DIAGNOSED.with(|slot| *slot.borrow_mut() = None);
}

/// Clears everything the parser carries between calls rather than in its
/// arguments. `parse_top_level` is the only caller, and calls it first.
fn reset_parse_state() {
    NESTING.with(|n| n.set(0));
    TOO_DEEP.with(|f| f.set(false));
    clear_diagnosis();
}

/// Whether the last parse gave up because the source nested too deeply.
pub fn nesting_overflowed() -> bool {
    TOO_DEEP.with(|f| f.get())
}

/// Where a declaration's body stopped making sense, and what kind of
/// declaration it was.
///
/// The parsers answer `Result<T, ()>`: a failure says nothing about why or
/// where. So a declaration whose HEADER parsed and whose body had one bad line
/// failed whole, `parse_top_level` tried every other parser on the same
/// keyword, and the error came out as ``unexpected `fun` `` pointing at the
/// declaration -- which is the one line that was fine.
///
/// Recording the failure at the body-item loop is enough to fix that, because
/// that loop is where a bad line stops the parse. The header is on the
/// declaration's own line, so a failure there already points where it should.
/// What `parse_top_level` could not get past.
pub struct ParseError {
    pub at: *const u8,
    /// The kind of declaration whose body it was, when the failure was inside
    /// one. `None` means nothing matched at the top level at all.
    pub inside: Option<&'static str>,
}

pub struct BodyFail {
    pub at: *const u8,
    pub kind: &'static str,
}

/// Keeps the furthest failure. Several parsers are tried on the same text and
/// only the one whose keyword matched gets into a body at all, but "furthest
/// wins" needs no coordination between them and does the right thing when a
/// construct nests.
fn note_body_fail(slot: &mut Option<BodyFail>, at: *const u8, kind: &'static str) {
    let is_further = match slot {
        None => true,
        Some(f) => at as usize > f.at as usize,
    };
    if is_further {
        *slot = Some(BodyFail { at, kind });
    }
}

/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live buffer, and the
/// returned pointer is into that same buffer -- so it must not outlive the
/// `SourceMap` holding it. Every caller reaches this through
/// `driver::parse_source`, which owns that buffer for as long as the AST.
pub unsafe fn try_parse_graph_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawGraphDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "graph ");
    if !matched {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (graph_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `graph`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (args, tail) = parse_arg_tuple(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, "unexpected token after `graph` header".to_string(), None);
        return Err(());
    }

    let (body_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    if anchor_depth >= body_depth {
        diagnose(
            body_at,
            format!("`graph` `{}` needs an indented body", graph_name.as_str()),
            None,
        );
        return Err(());
    }

    let mut body = Vec::new();
    loop {
        let (stmt_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        if stmt_depth != body_depth {
            break;
        }
        char_ptr = tail;
        let (stmt, tail) = match try_parse_graph_stmt(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                note_body_fail(fail, char_ptr, "graph");
                return Err(());
            }
        };
        if !line_is_finished(tail, char_end_ptr) {
            let (_, bad) = skip_whitespaces(tail, char_end_ptr);
            note_body_fail(fail, bad, "graph");
            return Err(());
        }
        body.push(stmt);
        char_ptr = tail;
    }

    Ok((RawGraphDecl { name: graph_name, generic_params, args, body }, char_ptr))
}

/// `extern name (pipes)`, on one line and with nothing under it.
///
/// # Safety
/// See `try_parse_graph_decl`.
pub unsafe fn try_parse_extern_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawExternDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "extern");
    if !matched  {
        return Err(());
    }
    let has_separation = any_delimiter_present(tail, char_end_ptr);
    if !has_separation {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `extern`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (args, tail) = parse_arg_tuple(char_ptr, char_end_ptr)?;
    if !line_is_finished(tail, char_end_ptr) {
        let (_, bad) = skip_whitespaces(tail, char_end_ptr);
        diagnose(bad, "unexpected token after `extern` declaration".to_string(), None);
        return Err(());
    }
    Ok((RawExternDecl { name, args }, tail))
}

/// One line of a graph body: a pipe declaration or an instantiation.
unsafe fn try_parse_graph_stmt(
    char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawGraphStmt, *const u8), ()> {
    if let Ok((pipe, tail)) = try_parse_graph_pipe(char_ptr, char_end_ptr) {
        return Ok((RawGraphStmt::Pipe(pipe), tail));
    }
    let (inst, tail) = try_parse_graph_instance(char_ptr, char_end_ptr)?;
    Ok((RawGraphStmt::Instance(inst), tail))
}

/// `let name: buffer T`.
///
/// No direction: an internal pipe has both ends inside the graph, and which
/// end is which is decided by the instances wired to it.
///
/// `let` rather than a keyword of its own. A graph body holds two kinds of
/// line and they are already distinguishable -- one ends in a type and the
/// other in an argument list -- so a third word would say nothing the parser
/// or the reader did not already have.
unsafe fn try_parse_graph_pipe(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawGraphPipe, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "let");
    if !matched {
        return Err(());
    }
    let has_separation = any_delimiter_present(tail, char_end_ptr);
    if !has_separation {
        // todo: report a parse error here, because the user wrote `letName` and meant `let Name`.
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (name, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ":");
    if !matched {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;

    let (is_buffer, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "buffer ");
    let pipe_word = if is_buffer {
        char_ptr = tail;
        PipeWord::Buffer
    } else {
        PipeWord::Missing
    };
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (type_expr, tail) = try_parse_type_expr(char_ptr, char_end_ptr)?;
    char_ptr = tail;

    Ok((RawGraphPipe { name, pipe_word, type_expr }, char_ptr))
}

/// `Name(a, b, c)`.
unsafe fn try_parse_graph_instance(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
) -> Result<(RawGraphInstance, *const u8), ()> {
    let (module, tail) = try_parse_alphanum(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, after_ws) = skip_whitespaces(char_ptr, char_end_ptr);
    let (generic_args, tail) = match try_parse_generic_args(after_ws, char_end_ptr) {
        Ok(v) => v,
        Err(()) => (Vec::new(), after_ws),
    };
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "(");
    if !matched {
        return Err(());
    }
    char_ptr = tail;

    let mut args = Vec::new();
    // `Name()` is accepted here and rejected in lowering, where the arity it
    // should have had is known.
    let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
    let (empty, tail) = strip_prefix_on_match(tail, char_end_ptr, ")");
    if empty {
        return Ok((RawGraphInstance { module, generic_args, args }, tail));
    }
    loop {
        let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = tail;
        if !args.is_empty() {
            let (is_rparen, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ")");
            if is_rparen {
                char_ptr = tail;
                break;
            }
        }
        let (arg, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                diagnose(
                    char_ptr,
                    "expected a pipe or port name in graph instantiation".to_string(),
                    None,
                );
                return Err(());
            }
        };
        args.push(arg);
        char_ptr = tail;
        let (_, tail) = skip_trivia(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (is_comma, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ",");
        if is_comma {
            char_ptr = tail;
            continue;
        }
        let (is_rparen, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, ")");
        if is_rparen {
            char_ptr = tail;
            break;
        }
        diagnose(
            char_ptr,
            "expected `,` or `)` in graph instantiation".to_string(),
            None,
        );
        return Err(());
    }
    Ok((RawGraphInstance { module, generic_args, args }, char_ptr))
}

/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live buffer, and the
/// returned pointer is into that same buffer -- so it must not outlive the
/// `SourceMap` holding it. Every caller reaches this through
/// `driver::parse_source`, which owns that buffer for as long as the AST.
pub unsafe fn try_parse_process_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawProcessDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "process");
    if !matched {
        return Err(());
    }
    let has_separation = any_delimiter_present(tail, char_end_ptr);
    if !has_separation {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (proc_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `process`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (args, tail) = parse_arg_tuple(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, "unexpected token after `process` header".to_string(), None);
        return Err(());
    }
    let (body_ancore_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    let inbound = anchor_depth < body_ancore_depth;
    if !inbound {
        diagnose(
            body_at,
            format!("`process` `{}` needs an indented body", proc_name.as_str()),
            None,
        );
        return Err(());
    }

    let mut stmts = Vec::new();
    loop {
        let (stmt_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        let same_depth = stmt_depth == body_ancore_depth;
        if !same_depth {
            // body ended
            break;
        }
        char_ptr = tail;
        let (inner_stmt, tail) =
            match parse_proc_inner_stmt(char_ptr, char_end_ptr, body_ancore_depth) {
                Ok(v) => v,
                Err(()) => {
                    note_body_fail(fail, char_ptr, "process");
                    return Err(());
                }
            };
        if !line_is_finished(tail, char_end_ptr) {
            let (_, bad) = skip_whitespaces(tail, char_end_ptr);
            note_body_fail(fail, bad, "process");
            return Err(());
        }
        stmts.push(inner_stmt);
        char_ptr = tail;
    }
    let res = RawProcessDecl {
        name: proc_name,
        generic_params,
        args,
        body: stmts,
    };
    Ok((res, char_ptr))
}

/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live buffer, and the
/// returned pointer is into that same buffer -- so it must not outlive the
/// `SourceMap` holding it. Every caller reaches this through
/// `driver::parse_source`, which owns that buffer for as long as the AST.
pub unsafe fn try_parse_function_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawFunctionDecl, *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "fun ");
    if !matched {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (func_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a name after `fun`".to_string(), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (args, tail) = parse_arg_tuple(char_ptr, char_end_ptr)?;
    char_ptr = tail;

    // Optional return type
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (has_ret_type, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "->");
    let mut return_type = None;
    if has_ret_type {
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (ty, tail) = match try_parse_type_expr(char_ptr, char_end_ptr) {
            Ok(val) => val,
            Err(_) => {
                diagnose(char_ptr, "expected a return type after `->`".to_string(), None);
                return Err(());
            }
        };
        return_type = Some(ty);
        char_ptr = tail;
    }
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, "unexpected token after `fun` header".to_string(), None);
        return Err(());
    }

    let (body_ancore_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    let inbound = anchor_depth < body_ancore_depth;
    if !inbound {
        diagnose(
            body_at,
            format!("`fun` `{}` needs an indented body", func_name.as_str()),
            None,
        );
        return Err(());
    }

    let mut stmts = Vec::new();
    loop {
        let (stmt_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        let same_depth = stmt_depth == body_ancore_depth;
        if !same_depth {
            // body ended
            break;
        }
        char_ptr = tail;
        let (inner_stmt, tail) =
            match parse_proc_inner_stmt(char_ptr, char_end_ptr, body_ancore_depth) {
                Ok(v) => v,
                Err(()) => {
                    note_body_fail(fail, char_ptr, "fun");
                    return Err(());
                }
            };
        if !line_is_finished(tail, char_end_ptr) {
            let (_, bad) = skip_whitespaces(tail, char_end_ptr);
            note_body_fail(fail, bad, "fun");
            return Err(());
        }
        stmts.push(inner_stmt);
        char_ptr = tail;
    }
    let res = RawFunctionDecl {
        name: func_name,
        generic_params,
        args,
        return_type,
        body: stmts,
    };
    Ok((res, char_ptr))
}

unsafe fn try_parse_impl_method_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    keyword: &'static str,
    fail: &mut Option<BodyFail>,
) -> Result<((Option<SelfReceiver>, RawFunctionDecl), *const u8), ()> {
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, keyword);
    if !matched || !any_delimiter_present(tail, char_end_ptr) {
        return Err(());
    }
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (func_name, tail) = match try_parse_alphanum(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, format!("expected a name after `{}`", keyword), None);
            return Err(());
        }
    };
    char_ptr = tail;
    let (generic_params, tail) = try_parse_opt_generic_params(char_ptr, char_end_ptr)?;
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (receiver, args, tail) = parse_method_arg_tuple(char_ptr, char_end_ptr)?;
    char_ptr = tail;

    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (has_ret_type, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "->");
    let mut return_type = None;
    if has_ret_type {
        char_ptr = tail;
        let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
        char_ptr = tail;
        let (ty, tail) = match try_parse_type_expr(char_ptr, char_end_ptr) {
            Ok(v) => v,
            Err(()) => {
                diagnose(char_ptr, "expected a return type after `->`".to_string(), None);
                return Err(());
            }
        };
        return_type = Some(ty);
        char_ptr = tail;
    }
    if !line_is_finished(char_ptr, char_end_ptr) {
        let (_, bad) = skip_whitespaces(char_ptr, char_end_ptr);
        diagnose(bad, format!("unexpected token after `{}` header", keyword), None);
        return Err(());
    }

    let (body_ancore_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    if anchor_depth >= body_ancore_depth {
        diagnose(
            body_at,
            format!("`{}` `{}` needs an indented body", keyword, func_name.as_str()),
            None,
        );
        return Err(());
    }

    let mut stmts = Vec::new();
    loop {
        let (stmt_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        if stmt_depth != body_ancore_depth {
            break;
        }
        char_ptr = tail;
        let (inner_stmt, tail) =
            match parse_proc_inner_stmt(char_ptr, char_end_ptr, body_ancore_depth) {
                Ok(v) => v,
                Err(()) => {
                    note_body_fail(fail, char_ptr, keyword);
                    return Err(());
                }
            };
        if !line_is_finished(tail, char_end_ptr) {
            let (_, bad) = skip_whitespaces(tail, char_end_ptr);
            note_body_fail(fail, bad, keyword);
            return Err(());
        }
        stmts.push(inner_stmt);
        char_ptr = tail;
    }
    let decl = RawFunctionDecl {
        name: func_name,
        generic_params,
        args,
        return_type,
        body: stmts,
    };
    Ok(((receiver, decl), char_ptr))
}

/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live source buffer.
pub unsafe fn try_parse_impl_decl(
    mut char_ptr: *const u8,
    char_end_ptr: *const u8,
    anchor_depth: u32,
    fail: &mut Option<BodyFail>,
) -> Result<(RawImplDecl, *const u8), ()> {
    let kw_start = char_ptr;
    let (matched, tail) = strip_prefix_on_match(char_ptr, char_end_ptr, "impl");
    if !matched || !any_delimiter_present(tail, char_end_ptr) {
        return Err(());
    }
    let keyword = AlphanumSpan::from_raw(kw_start, 4);
    char_ptr = tail;
    let (_, tail) = skip_whitespaces(char_ptr, char_end_ptr);
    char_ptr = tail;
    let (target, tail) = match try_parse_type_expr(char_ptr, char_end_ptr) {
        Ok(v) => v,
        Err(()) => {
            diagnose(char_ptr, "expected a target type after `impl`".to_string(), None);
            return Err(());
        }
    };
    if !line_is_finished(tail, char_end_ptr) {
        let (_, bad) = skip_whitespaces(tail, char_end_ptr);
        diagnose(bad, "unexpected token after `impl` header".to_string(), None);
        return Err(());
    }
    char_ptr = tail;

    let (body_depth, body_at) = skip_trivia(char_ptr, char_end_ptr);
    if anchor_depth >= body_depth {
        diagnose(body_at, "`impl` block needs an indented body".to_string(), None);
        return Err(());
    }

    let mut items = Vec::new();
    loop {
        let (item_depth, tail) = skip_trivia(char_ptr, char_end_ptr);
        if item_depth != body_depth {
            break;
        }
        char_ptr = tail;
        if let Ok((cdecl, tail)) = try_parse_const_decl(char_ptr, char_end_ptr, body_depth) {
            if !line_is_finished(tail, char_end_ptr) {
                let (_, bad) = skip_whitespaces(tail, char_end_ptr);
                note_body_fail(fail, bad, "impl");
                return Err(());
            }
            items.push(RawImplItem::Const(cdecl));
            char_ptr = tail;
            continue;
        }
        if let Ok(((receiver, decl), tail)) =
            try_parse_impl_method_decl(char_ptr, char_end_ptr, body_depth, "fun", fail)
        {
            items.push(RawImplItem::Fun { receiver, decl });
            char_ptr = tail;
            continue;
        }
        if let Ok(((receiver, decl), tail)) =
            try_parse_impl_method_decl(char_ptr, char_end_ptr, body_depth, "proc", fail)
        {
            items.push(RawImplItem::Proc { receiver, decl });
            char_ptr = tail;
            continue;
        }
        note_body_fail(fail, char_ptr, "impl");
        return Err(());
    }
    Ok((RawImplDecl { keyword, target, items }, char_ptr))
}

/// # Safety
///
/// `char_ptr` and `char_end_ptr` must bracket one live buffer, and the
/// returned pointer is into that same buffer -- so it must not outlive the
/// `SourceMap` holding it. Every caller reaches this through
/// `driver::parse_source`, which owns that buffer for as long as the AST.
pub unsafe fn parse_top_level(
    char_ptr: *const u8,
    length: u32,
) -> Result<Vec<TopLevelDecl>, ParseError> {
    reset_parse_state();
    let mut items = Vec::new();
    let mut char_ptr = char_ptr;
    let end = unsafe { char_ptr.add(length as usize) };

    // Where to blame if nothing matches. `char_ptr` is left sitting on the
    // newline before the next declaration by the block loops, so reporting it
    // would point at the end of the PREVIOUS declaration; the offending token
    // starts after the trivia.
    let mut stuck_at = char_ptr;
    // Where a declaration's body stopped making sense, if one of them got that
    // far. Reported in preference to `stuck_at`, which is the declaration
    // keyword and is the one place that was fine.
    let mut fail: Option<BodyFail> = None;

    loop {
        let (depth, tail) = skip_trivia(char_ptr, end);
        if tail == end {
            char_ptr = tail;
            break;
        }
        stuck_at = tail;

        if let Ok((proc_decl, tail)) = try_parse_process_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::ProcessStmt(proc_decl));
            continue;
        }

        if let Ok((func_decl, tail)) = try_parse_function_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::FunctionStmt(func_decl));
            continue;
        }

        if let Ok((func_decl, tail)) = try_parse_sequence_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::SequenceDecl(func_decl));
            continue;
        }

        // `tail`, not `char_ptr`. Probing the pre-trivia pointer meant a
        // struct could only ever parse as the very first item in a file --
        // after any other declaration, char_ptr sits on a newline.
        if let Ok((struct_decl, tail)) = try_parse_struct_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::StructDecl(struct_decl));
            continue;
        }

        if let Ok((state_decl, tail)) = try_parse_state_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::StateDecl(state_decl));
            continue;
        }

        if let Ok((enum_decl, tail)) = try_parse_enum_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::EnumDecl(enum_decl));
            continue;
        }

        if let Ok((graph_decl, tail)) = try_parse_graph_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::GraphDecl(graph_decl));
            continue;
        }

        if let Ok((extern_decl, tail)) = try_parse_extern_decl(tail, end) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::ExternDecl(extern_decl));
            continue;
        }

        if let Ok((const_decl, tail)) = try_parse_const_decl(tail, end, depth) {
            if !line_is_finished(tail, end) {
                let (_, bad) = skip_whitespaces(tail, end);
                diagnose(bad, "unexpected trailing tokens after `const` declaration".to_string(), None);
                break;
            }
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::ConstDecl(const_decl));
            continue;
        }

        if let Ok((alias_decl, tail)) = try_parse_type_alias_decl(tail, end) {
            if !line_is_finished(tail, end) {
                let (_, bad) = skip_whitespaces(tail, end);
                diagnose(bad, "unexpected trailing tokens after `type` declaration".to_string(), None);
                break;
            }
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::TypeAliasDecl(alias_decl));
            continue;
        }

        if let Ok((sa, tail)) = try_parse_static_assert(tail, end, depth) {
            if !line_is_finished(tail, end) {
                let (_, bad) = skip_whitespaces(tail, end);
                diagnose(bad, "unexpected trailing tokens after `@static_assert`".to_string(), None);
                break;
            }
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::StaticAssert(sa));
            continue;
        }

        if let Ok((impl_decl, tail)) = try_parse_impl_decl(tail, end, depth, &mut fail) {
            char_ptr = tail;
            fail = None;
            clear_diagnosis();
            items.push(TopLevelDecl::ImplDecl(impl_decl));
            continue;
        }

        break;
    }
    let consumed_whole_input = char_ptr == end;
    if !consumed_whole_input {
        // A body failure is always the better location: `stuck_at` is the
        // declaration keyword, which is the one line that parsed.
        if let Some(f) = fail {
            return Err(ParseError { at: f.at, inside: Some(f.kind) });
        }
        return Err(ParseError { at: stuck_at, inside: None });
    }
    Ok(items)
}

#[test]
fn enum_parsing_test() {
    let str = concat!(
        "enum IntOr\n",
        "  left(u1)\n",
        "  right(u1)\n",
    );

    let inp_str = str.as_bytes().as_ptr_range();
    let end_ptr = inp_str.end;
    let (depth, new_ptr) = skip_trivia(inp_str.start, end_ptr);
    let outcome = unsafe { try_parse_enum_decl(new_ptr, end_ptr, depth, &mut None) };

    match outcome {
        Ok((func, _ptr_)) => {
            println!("{:#?}", func);
        }
        Err(_) => panic!("Failed to parse enum"),
    }
}

#[test]
fn struct_parsing_test() {
    let str = concat!(
        "struct IntPair\n",
        "  fst: u1\n",
        "  snd: u1\n",
    );

    let inp_str = str.as_bytes().as_ptr_range();
    let end_ptr = inp_str.end;
    let (depth, new_ptr) = skip_trivia(inp_str.start, end_ptr);
    let outcome = unsafe { try_parse_struct_decl(new_ptr, end_ptr, depth, &mut None) };

    match outcome {
        Ok((func, _ptr_)) => {
            println!("{:#?}", func);
        }
        Err(_) => panic!("Failed to parse struct"),
    }
}

#[test]
fn function_parsing_test() {
    let str = concat!(
        "fun ok_ident(arg1: Ty, arg2: inout Ty2) -> RetTy\n",
        "  var x : [u1;1] = 1\n",
        "  loop\n",
        "    x += 1\n",
        "    break\n",
        "  return x\n"
    );

    let inp_str = str.as_bytes().as_ptr_range();
    let end_ptr = inp_str.end;
    let (depth, new_ptr) = skip_trivia(inp_str.start, end_ptr);
    let outcome = unsafe { try_parse_function_decl(new_ptr, end_ptr, depth, &mut None) };

    match outcome {
        Ok((func, _ptr_)) => {
            println!("{:#?}", func);
        }
        Err(_) => panic!("Failed to parse function"),
    }
}

#[test]
fn seqv_parsing_test() {
    let str = concat!(
        "sequence MyFunc(arg1: Ty, arg2: inout Ty2)\n",
        "  let x : [u1;0] = 1\n",
        "  |||\n",
        "  loop\n",
        "    break\n",
        "  return x\n"
    );
    println!("{}", str);

    let inp_str = str.as_bytes().as_ptr_range();
    let end_ptr = inp_str.end;
    let (depth, new_ptr) = skip_trivia(inp_str.start, end_ptr);
    let outcome = unsafe { try_parse_sequence_decl(new_ptr, end_ptr, depth, &mut None) };

    let (decl, _) = outcome.expect("sequence should parse");
    assert_eq!(crate::parse::anumspan_to_str(&decl.name), "MyFunc");
    // The `|||` stage separator must survive parsing. It is still discarded
    // downstream -- the pipeline scheduler is M4 -- but losing it here would
    // make that impossible to build.
    let separators = decl
        .body
        .iter()
        .filter(|s| matches!(s, RawSeqInnerStmt::SegmentSeparator))
        .count();
    assert_eq!(separators, 1, "the `|||` stage cut should be recorded");
}

#[test]
fn basic_stuff() {
    let str = concat!(
        "process Name (arg1: buffer out Ty)\n",
        "   \n    \n",
        // "  let name: Ty = (x[a | b] << 132) * 172[1 + 2 .. a.b]\n",
        "  for i in 1..0\n",
        "   \n    \n",
        "    let _ = head(i)\n"
    );

    let inp_str = str.as_bytes().as_ptr_range();
    let end_ptr = inp_str.end;
    let (depth, new_ptr) = skip_trivia(inp_str.start, end_ptr);
    let outcome = unsafe { try_parse_process_decl(new_ptr, end_ptr, depth, &mut None) };

    // This used to print "naaah" on failure and pass regardless, so it was
    // not a test.
    let (decl, _) = outcome.expect("process should parse");
    assert_eq!(crate::parse::anumspan_to_str(&decl.name), "Name");
    assert!(matches!(
        decl.args.entries[0].qualifier,
        ArgTypeQualifier::BufferOut
    ));
    assert_eq!(decl.body.len(), 1, "the for-loop is the only statement");
    assert!(matches!(decl.body[0], InnerStmt::ForLoopStmt(_)));
}

#[test]
fn w3() {
    use crate::lex::parse_top_level;
    let str = concat!(
        "sequence Name (smth: buffer in Ty)\n",
        "   \n    \n",
        // "  for i in 1..0\n",
        // "    let _ = \n",
        // "      break\n",
        // "    return\n",
        // "  expr\n",
        // "  let _ : [[u1;2];2] = expr\n",
        // "  |||\n",
        // "  let _ : [[u1;2];2] = expr\n",
        "  let _ = @try_pop(smth) .is_ok\n",
    );
    let inp_str = str.as_bytes().as_ptr_range();
    let start_ptr = inp_str.start;
    let end_ptr = inp_str.end;
    let span = (end_ptr as usize) - (start_ptr as usize);
    let smth = match unsafe { parse_top_level(start_ptr, span as u32) } {
        Ok(val) => val,
        Err(_) => panic!("sequence should parse"),
    };
    assert_eq!(smth.len(), 1);
    assert!(matches!(smth[0], TopLevelDecl::SequenceDecl(_)));
}
// ---- trivia tests --------------------------------------------------------
//
// These are assertion-based on purpose. The pre-existing tests in this file
// are `println!`-only and cannot fail, which is how the inverted arithmetic
// precedence in parse.rs survived.

#[cfg(test)]
fn parse_str(src: &str) -> Result<Vec<TopLevelDecl>, ()> {
    let range = src.as_bytes().as_ptr_range();
    let len = (range.end as usize) - (range.start as usize);
    unsafe { parse_top_level(range.start, len as u32) }.map_err(|_| ())
}

#[test]
fn line_comments_are_trivia() {
    // Every example in desc.md uses `--` comments; none of them parsed before.
    let src = concat!(
        "-- leading comment\n",
        "process Name (arg1: buffer in u1) -- trailing comment\n",
        "  -- comment-only line, indented differently to the body\n",
        "        \n",
        "  let x = arg1 -- comment after code\n",
        "  return\n",
    );
    let decls = parse_str(src).expect("comments should be trivia");
    assert_eq!(decls.len(), 1);
    match &decls[0] {
        TopLevelDecl::ProcessStmt(p) => assert_eq!(p.body.len(), 2),
        other => panic!("expected a process, got {:?}", other),
    }
}

#[test]
fn crlf_parses_the_same_as_lf() {
    let lf = concat!(
        "process Name (arg1: buffer in u1)\n",
        "  let x = arg1\n",
        "  return\n",
    );
    let crlf = lf.replace('\n', "\r\n");

    let a = parse_str(lf).expect("LF source should parse");
    let b = parse_str(&crlf).expect("CRLF source should parse");

    let body_len = |d: &TopLevelDecl| match d {
        TopLevelDecl::ProcessStmt(p) => p.body.len(),
        _ => panic!("expected a process"),
    };
    assert_eq!(a.len(), b.len());
    assert_eq!(body_len(&a[0]), body_len(&b[0]));
    assert_eq!(body_len(&a[0]), 2);
}

#[test]
fn trailing_spaces_at_eof_do_not_read_past_the_buffer() {
    // skip_trivia used to dereference without re-testing for the end here.
    // Under Miri this was UB; in release it read whatever followed the string.
    let src = "process Name (arg1: buffer in u1)\n  return\n   ";
    let _ = parse_str(src);
}

#[test]
fn empty_source_does_not_read_past_the_buffer() {
    // strip_prefix_on_match dereferenced before its end check, so probing a
    // keyword at char_ptr == char_end_ptr read one byte past the buffer.
    let decls = parse_str("").expect("empty source is not an error");
    assert!(decls.is_empty());
}

#[test]
fn break_demands_a_delimiter() {
    let range = "breakfast".as_bytes().as_ptr_range();
    assert!(
        try_parse_break_stmt(range.start, range.end).is_err(),
        "`breakfast` must not lex as `break` followed by `fast`"
    );

    let range = "break\n".as_bytes().as_ptr_range();
    assert!(try_parse_break_stmt(range.start, range.end).is_ok());
}

#[test]
fn tabs_are_detected() {
    let src = "process Name (a: buffer in u1)\n\treturn\n";
    let range = src.as_bytes().as_ptr_range();
    assert!(find_tab(range.start, range.end).is_some());

    let src = "process Name (a: buffer in u1)\n  return\n";
    let range = src.as_bytes().as_ptr_range();
    assert!(find_tab(range.start, range.end).is_none());
}

#[test]
fn a_struct_parses_anywhere_not_only_first() {
    // The top-level loop probed structs with the pre-trivia pointer, which the
    // block loops deliberately leave sitting on a newline -- so a struct only
    // ever matched as the very first item in a file.
    let src = concat!(
        "struct First\n",
        "  a: u1\n",
        "process Name (p: buffer in u1)\n",
        "  return\n",
        "struct Second\n",
        "  b: u1\n",
    );
    let decls = parse_str(src).expect("a struct after a process should parse");
    assert_eq!(decls.len(), 3, "got {:#?}", decls);
    assert!(matches!(decls[0], TopLevelDecl::StructDecl(_)));
    assert!(matches!(decls[1], TopLevelDecl::ProcessStmt(_)));
    assert!(matches!(decls[2], TopLevelDecl::StructDecl(_)));
}
