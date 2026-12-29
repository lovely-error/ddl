# Guide 7: Generics, Stateful Containers, and Standard Data Structures

DDL supports compile-time generics, `impl` methods, local stateful containers (`state`), multi-cycle `proc` methods, balanced hardware synthesis intrinsics, and an external standard library (`std/*.ddl`) of synthesizable bounded data structures. All generics and containers monomorphize and flatten completely into portable Verilog-2005 with zero runtime indirection.

---

## 1. Backtick Generic Parameters

Generic parameters are spelled with a leading backtick (`` `T ``, `` `K ``, `` `V ``, `` `N ``, `` `SETS ``) in both declaration headers and bodies. The compiler infers whether each parameter is a **type** or a **compile-time integer constant** from how it is used—no `const` keyword is needed in generic parameter lists.

```ddl
enum Option<`T>
    None
    Some(`T)

struct BitSet<`N>
    @static_assert(`N >= 1 && `N <= 64, "BitSet size N must be in 1..=64")
    bits: u<`N>
```

- **Type positions and `graph` instantiations** use plain angle brackets: `Option<u32>`, `Cam<u16, u32, 8>`, `CamServer<u16, u32, 8>(req, rsp)`.
- **Expression positions** infer generic arguments whenever possible (`identity(x)`) and use Rust-style turbofish (`Option::<u32>::None`, `hash_index::<`K, `SETS>(key)`) when inference cannot determine them.
- **Scoped variants**: `.None` and `.Some(v)` infer their enum from the surrounding type (binding annotation, return type, `@send`, comparison, or struct constructor), while `Option::<u32>::None` qualifies explicitly.
- **Compile-time queries & computed widths**: `const`, `type`, `u<expr>` / `i<expr>`, `@clog2(N)`, `@bits(N)`, `@width(T)`, `@is_pow2(N)`, and `@static_assert(cond, "msg")` fold before Verilog emission—no `$clog2` or dynamic width casts ever appear in the output.

---

## 2. Return Types, Early `return`, and `impl` Methods

Functions and methods may declare a return type with `-> T` and return early with `return expr`:

```ddl
impl Option<`T>
    fun is_some (self) -> u1
        match self
            .Some _ => return 1'b1
            .None => return 1'b0

    fun unwrap_or (self, fallback: `T) -> `T
        match self
            .Some v => return v
            .None => return fallback
```

- `impl TypeName<`P1, `P2>` binds backtick parameters directly from the target header (no separate `impl<...>` header).
- Methods take optional `self` (read-only) or `inout self` (mutating, statement-position only), or omit `self` for associated constructors (`BitSet::<8>::empty()`) and associated constants (`BitSet::<8>::CAPACITY`).
- Non-void return values must always be explicitly bound (`let ok = table.put(k, v)` or `let _ = table.put(k, v)`) so full-table or full-queue failures cannot be silently ignored.

---

## 3. Balanced Hardware Synthesis Intrinsics

To avoid long ripple chains when synthesizing associative tables, bitmaps, and priority structures, DDL provides four balanced-tree intrinsics accepting either `u<W>` or `[u1; W]` masks:

| Intrinsic | Result | Lowered Hardware |
|---|---|---|
| `let (idx, found) = @first_one(mask)` | `(u<@bits(W-1)>, u1)` | Balanced $O(\log W)$ binary-tree priority encoder (lowest set bit) |
| `let (idx, found) = @last_one(mask)` | `(u<@bits(W-1)>, u1)` | Balanced $O(\log W)$ binary-tree priority encoder (highest set bit) |
| `@onehot_mux(mask, arr)` | Element type `T` | Balanced binary OR-reduction tree of masked packed-array slots |
| `@popcount(mask)` | `u<@bits(W)>` | Balanced $O(\log W)$ minimal-width binary adder tree |

---

## 4. Stateful Containers (`state`) and Multi-Cycle `proc` Methods

A `state` declaration bundles persistent hardware storage (registers, `#[impl(lutram)]` / `#[impl(bram)]` memories, and nested `state` fields) into a reusable local container:

```ddl
state BramRingBuf<`T, `N>
    @static_assert(@is_pow2(`N) && `N >= 2, "BramRingBuf N must be a power of 2 >= 2")
    mem: #[impl(bram)] [`T; `N]
    head: u<@clog2(`N)> = @zeroed()
    tail: u<@clog2(`N)> = @zeroed()
    count: u<@bits(`N)> = @zeroed()

impl BramRingBuf<`T, `N>
    fun push (inout self, val: `T) -> u1
        if self.count == `N then
            return 1'b0
        self.mem[self.tail] = val
        self.tail = self.tail + 1
        self.count = self.count + 1
        return 1'b1

    proc pop (inout self) -> Option<`T>
        if self.count == @zeroed() then
            return .None
        let v = self.mem[self.head]
        self.head = self.head + 1
        self.count = self.count - 1
        return .Some(v)
```

Key rules enforced by the compiler:
- **Value vs. storage separation**: `state` types cannot be placed in `struct` fields, `enum` payloads, arrays, `buffer`/`wire` pipes, `fun` parameters, or copied with `let`. Declare them with `var` at the top of a `process`, `sequence`, or enclosing `state`.
- **`fun` vs. `proc` methods**:
  - `fun` methods on `state` are combinational (single cycle, no `loop`/`break`, no internal `bram` reads). They work in both `process` and `sequence`.
  - `proc` methods may read `bram` (1 cycle per read) and execute `loop`/`break`. They are allowed only in statement position inside a `process` (or another `proc`) and are refused inside `sequence`.
- **Using `state` inside a `sequence`**:
  - Mutable register and `lutram` fields of a `state` follow single-stage ownership (all reads and writes sit in one stage $k$, updating strictly when stage $k$ is live and shifting).
  - For 1-cycle BRAM lookups in a `sequence`, a `fun` method whose sole tail `return` reads `self.mem[idx]` (such as `BramSetAssocMap::read_set`) inlines directly to a `let raw = mem[addr]` before `|||`, followed by `match_set` after `|||`.

---

## 5. External Standard Library (`std/*.ddl`)

The standard library ships as external `.ddl` files under `std/`. Imports like `import "std/cam.ddl"` resolve against the importing file's directory, `-I <dir>`, the `DDL_STD_PATH` environment variable, and (as fallback) `std/` beside the `ddl` binary or current working directory.

| File | Types & Containers | Hardware Backing |
|---|---|---|
| `std/option.ddl` | `Option<`T>`, `Result<`T, `E>`, `Pair<`A, `B>` | Packed tagged unions / struct |
| `std/bitset.ddl` | `BitSet<`N>` (1..=64) | Packed `u<`N>` + `@first_one`/`@popcount` |
| `std/lru.ddl` | `Lru<`N>` (2..=8), `TreePlru<`N>` (pow2 2..=64) | Age matrix / binary-tree pseudo-LRU |
| `std/cam.ddl` | `Cam<`K, `V, `N>` (1..=64), `CamServer<`K, `V, `N>` | Parallel registers + `@first_one`/`@onehot_mux` |
| `std/direct_map.ddl` | `hash_index<`K, `N>`, `LutDirectMap`, `BramDirectMap`, `DirectMapServer` | LUTRAM or 1-cycle BRAM + LUTRAM valid bits |
| `std/set_assoc_map.ddl` | `LutSetAssocMap`, `BramSetAssocMap`, `SetAssocServer` | LUTRAM or wide-row BRAM + `TreePlru` |
| `std/ringbuf.ddl` | `LutRingBuf`, `BramRingBuf`, `FifoServer` | LUTRAM or BRAM circular FIFO |
| `std/stack.ddl` | `LutStack`, `BramStack`, `StackServer` | LUTRAM or BRAM LIFO stack |
| `std/deque.ddl` | `LutDeque`, `BramDeque` | LUTRAM or BRAM double-ended queue |
| `std/freelist.ddl` | `BitmapFreeList<`N>`, `BramFreeList<`N>` | `BitSet` or high-watermark + nested `BramStack` |
| `std/pqueue.ddl` | `ParallelPQueue<`K, `V, `N>`, `BramHeap<`K, `V, `N>`, `HeapServer` | Sorted shift array or BRAM binary min-heap + shadow root |

### Compiling an Example

```bash
ddl build examples/cam_lookup.ddl -o examples/cam_lookup.v
ddl build examples/set_assoc_cache.ddl -o examples/set_assoc_cache.v
ddl build examples/priority_scheduler.ddl -o examples/priority_scheduler.v
```
