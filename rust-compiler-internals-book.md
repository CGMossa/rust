# The Rust You Don't See

## What the Reference Won't Tell You About How Rust Actually Works

---

*A book about the implementation details behind the Rust programming language
that are useful to know, even though they live outside the language specification.
Grounded in the rustc source code as of March 2026.*

---

# Table of Contents

- [Preface: Why This Book Exists](#preface-why-this-book-exists)
- [Chapter 1: Type Layout and Memory Representation](#chapter-1-type-layout-and-memory-representation)
- [Chapter 2: Enum Layout and Niche Optimization](#chapter-2-enum-layout-and-niche-optimization)
- [Chapter 3: Trait Objects and Vtable Layout](#chapter-3-trait-objects-and-vtable-layout)
- [Chapter 4: Closures Under the Hood](#chapter-4-closures-under-the-hood)
- [Chapter 5: Async/Await and the State Machine Within](#chapter-5-asyncawait-and-the-state-machine-within)
- [Chapter 6: Drop Semantics and Destruction Order](#chapter-6-drop-semantics-and-destruction-order)
- [Chapter 7: Monomorphization and Code Generation](#chapter-7-monomorphization-and-code-generation)
- [Chapter 8: Calling Conventions and the Rust ABI](#chapter-8-calling-conventions-and-the-rust-abi)
- [Chapter 9: Symbol Mangling and Linkage](#chapter-9-symbol-mangling-and-linkage)
- [Chapter 10: Program Layout and Binary Structure](#chapter-10-program-layout-and-binary-structure)
- [Chapter 11: Tutorials](#chapter-11-tutorials)
  - [11.1: Building the Rust Compiler from Source](#111-building-the-rust-compiler-from-source)
  - [11.2: Registering Your Custom Compiler with Rustup](#112-registering-your-custom-compiler-with-rustup)
  - [11.3: Creating a Custom Target](#113-creating-a-custom-target)
  - [11.4: Inspecting Compiler Internals Without Recompiling](#114-inspecting-compiler-internals-without-recompiling)
  - [11.5: Modifying the Standard Library](#115-modifying-the-standard-library)
  - [11.6: Writing a Custom Lint Pass](#116-writing-a-custom-lint-pass)
  - [11.7: Building a Tool on Top of rustc (Like Clippy or Miri)](#117-building-a-tool-on-top-of-rustc-like-clippy-or-miri)
  - [11.8: Debugging MIR Transformations](#118-debugging-mir-transformations)
  - [11.9: Profiling the Compiler Itself](#119-profiling-the-compiler-itself)
- [Appendix A: Tools for Inspecting Internals](#appendix-a-tools-for-inspecting-internals)

---

# Preface: Why This Book Exists

The Rust Reference tells you what the language *is*. The Rustonomicon tells you
how to write unsafe code correctly. The Rust compiler dev guide tells you how to
hack on rustc. But none of these answer a question that working programmers
constantly have:

**What is actually happening when I compile this?**

Not in the "a thousand passes transform your code" sense. In the concrete,
physical sense: How big is this struct, actually? Where do the fields go? When I
call a method on a trait object, what assembly does that turn into? When I write
`async fn`, what does the resulting state machine look like, and why does it
sometimes balloon to 10KB?

These aren't academic questions. Understanding them changes how you write code.
You stop guessing at performance characteristics and start reasoning about them.
You can look at a `dyn Trait` call and know exactly how many pointer
dereferences it costs. You can structure your async functions to produce smaller
futures. You can arrange your struct fields knowing the compiler will rearrange
them anyway -- or knowing when it won't.

This book documents the implementation decisions that rustc makes, grounded in
the actual compiler source code. Where the language spec says "implementation
defined," this book says what the implementation actually defines.

**A caveat**: These details can change between compiler versions. The Rust ABI
is explicitly unstable. Niche optimizations may improve. Layout algorithms may
be refined. This book describes rustc as it exists today, not as a contract for
the future. But the fundamental architecture has been stable for years, and
understanding it remains valuable even as details shift.

---

# Chapter 1: Type Layout and Memory Representation

## 1.1 The Layout of a Type

Every type in Rust has a *layout* -- a complete description of how values of
that type are represented in memory. A layout consists of:

- **Size**: Total number of bytes the type occupies
- **Alignment**: The byte boundary values must be placed on (always a power of 2)
- **Field offsets**: Where each field begins within the type
- **Backend representation**: How the type is passed through the ABI (registers vs. memory)
- **Niche information**: Unused bit patterns that can be exploited for optimization

In rustc, this is captured by the `LayoutData` structure
(`compiler/rustc_abi/src/lib.rs`):

```
LayoutData {
    fields: FieldsShape,     // where fields are placed
    variants: Variants,      // how variants (for enums) are encoded
    backend_repr: BackendRepr,  // Scalar, ScalarPair, SimdVector, or Memory
    largest_niche: Option<Niche>,  // biggest exploitable unused range
    align: AbiAlign,         // required alignment
    size: Size,              // total size in bytes
}
```

## 1.2 Primitive Type Sizes

These are platform-dependent but predictable:

```
Type        Size (bytes)   Alignment (bytes)
----        ------------   -----------------
bool        1              1
u8 / i8     1              1
u16 / i16   2              2
u32 / i32   4              4
u64 / i64   8              8  (4 on some 32-bit targets)
u128 / i128 16             16 (varies by target)
usize/isize pointer-sized  pointer-sized
f32         4              4
f64         8              8
char        4              4  (stores a Unicode scalar value)
```

`usize` and `isize` are the width of a pointer on the target platform: 4 bytes
on 32-bit, 8 bytes on 64-bit.

The unit type `()` and the never type `!` are zero-sized types (ZSTs) with
alignment 1.

## 1.3 Struct Layout: Field Reordering

This is where things get interesting. The default `repr(Rust)` layout does
**not** guarantee field order in memory matches declaration order.

### The Algorithm

The compiler sorts fields to minimize padding. The strategy
(`compiler/rustc_abi/src/layout.rs`, function `univariant_biased`):

1. **Group fields by alignment** (largest alignment first)
2. **Within each group**, sort by niche properties
3. **Place fields** in the sorted order, aligning each to its requirement
4. **Track the largest niche** across all fields for enum optimization

The primary sort key is the *alignment group*: fields requiring 8-byte alignment
come before fields requiring 4-byte alignment, which come before 1-byte fields.
This is the classic strategy for minimizing padding in C structures, but in C
you have to do it manually.

### Example: The Compiler Saves You Space

```rust
// You write:
struct Wasteful {
    a: u8,      // 1 byte
    b: u64,     // 8 bytes
    c: u8,      // 1 byte
    d: u32,     // 4 bytes
}

// In repr(C), this would be laid out as:
//   offset 0: a (1 byte) + 7 bytes padding
//   offset 8: b (8 bytes)
//   offset 16: c (1 byte) + 3 bytes padding
//   offset 20: d (4 bytes)
//   Total: 24 bytes

// In repr(Rust), the compiler reorders to:
//   offset 0: b (8 bytes)     -- 8-byte aligned field first
//   offset 8: d (4 bytes)     -- 4-byte aligned field next
//   offset 12: a (1 byte)     -- 1-byte fields fill the gaps
//   offset 13: c (1 byte)
//   offset 14: 2 bytes padding to align to 8
//   Total: 16 bytes
```

That's a 33% size reduction, completely automatic.

### The Niche Bias

Within alignment groups, the compiler also considers *niche placement*. It has
two strategies:

- **Start bias**: Push fields with large niches toward the beginning of the
  struct. This is used when the struct might be the "largest variant" of an
  enum, and the niche needs to be at a predictable location.
- **End bias**: Push niches toward the end. Used in other contexts.

This matters because enum discriminants are encoded *inside* niches (see
Chapter 2), and the niche's position in the largest variant determines where the
discriminant lives.

### When Reordering Is Disabled

Field reordering is **not** performed for:

- `#[repr(C)]` structs (C-compatible layout, fields in declaration order)
- `#[repr(transparent)]` structs (same layout as the single non-ZST field)
- Structs marked with internal attributes that inhibit reordering
- SIMD types (`#[repr(simd)]`)

### Practical Implications

- **Don't manually sort your fields for padding** in `repr(Rust)` structs.
  The compiler does it better than you can, and it has information you don't
  (like niche placement for enum optimization).

- **Do use `#[repr(C)]` when you need predictable layout** -- for FFI, for
  memory-mapped structures, for `transmute` targets.

- **`std::mem::size_of::<T>()`** tells you the real size. Use it in tests if
  layout matters.

## 1.4 Tuple Layout

Tuples follow the same rules as structs with unnamed fields. The compiler is
free to reorder tuple elements. A `(u8, u64, u8)` gets the same optimization
as the struct example above.

## 1.5 Array and Slice Layout

Arrays `[T; N]` have a simple layout: `N` copies of `T` placed contiguously
with stride equal to `size_of::<T>()` (which includes `T`'s trailing padding
for alignment). No additional padding between elements, no header.

```
[u32; 3] layout:
  offset 0:  element 0  (4 bytes)
  offset 4:  element 1  (4 bytes)
  offset 8:  element 2  (4 bytes)
  Total: 12 bytes, alignment 4
```

Slices `[T]` are unsized types that can only exist behind a pointer. A `&[T]`
is a fat pointer: `(data_ptr, length)`, each pointer-sized. Total: 16 bytes on
64-bit.

## 1.6 The BackendRepr: How Types Are Seen by Codegen

The backend representation determines how values are passed through function
calls and stored in registers:

- **`Scalar`**: A single value that fits in one register. Integers, floats,
  pointers, `bool`, `char`. The most efficient representation.

- **`ScalarPair`**: Exactly two scalar values. This is the representation for
  fat pointers (`&[T]`, `&dyn Trait`, `&str`), `Range<usize>`, and any struct
  with exactly two scalar fields. Both values can be passed in registers.

- **`SimdVector`**: SIMD vector types. Passed in vector registers.

- **`Memory`**: Everything else. Passed through memory (stack), possibly via
  pointer indirection.

This distinction matters enormously for performance. A function returning a
`ScalarPair` returns two register values. A function returning a three-field
struct must use memory.

```rust
// ScalarPair -- returned in 2 registers:
struct Efficient {
    ptr: *const u8,
    len: usize,
}

// Memory -- returned via hidden pointer:
struct LessEfficient {
    ptr: *const u8,
    len: usize,
    cap: usize,
}
```

## 1.7 Zero-Sized Types

ZSTs occupy no space and require no alignment beyond 1. They are completely
erased at the machine level:

```rust
size_of::<()>()           == 0
size_of::<[u8; 0]>()      == 0
size_of::<PhantomData<T>>() == 0
```

A `Vec<()>` stores no data -- it's just a counter. The compiler never allocates
memory for ZST values, never reads or writes them, and never passes them as
function arguments (they use `PassMode::Ignore` in the ABI).

A struct containing only ZST fields is itself a ZST:

```rust
struct AllPhantom<T, U> {
    _t: PhantomData<T>,
    _u: PhantomData<U>,
}
// size_of::<AllPhantom<String, Vec<u8>>>() == 0
```

## 1.8 Union Layout

Unions place all fields at offset 0. The union's size is the maximum of all
field sizes, and its alignment is the maximum of all field alignments:

```rust
union Example {
    a: u8,    // 1 byte
    b: u32,   // 4 bytes
    c: u16,   // 2 bytes
}
// size = 4 (max field size), alignment = 4 (max field alignment)
```

---

# Chapter 2: Enum Layout and Niche Optimization

Enums are Rust's most interesting layout challenge. A `Result<T, E>` needs to
store either a `T` or an `E`, plus a *discriminant* indicating which variant is
active. The compiler uses two strategies to encode this, and the choice between
them can dramatically affect size.

## 2.1 Direct Discriminant Layout

The straightforward approach: prepend a tag field.

```rust
enum Color {
    Red,
    Green,
    Blue,
}
```

This gets a 1-byte discriminant (since 3 variants fit in a `u8`), and since
there are no fields, the total size is 1 byte.

For enums with data:

```rust
enum Shape {
    Circle(f64),        // variant 0
    Rectangle(f64, f64), // variant 1
}
```

Layout:
```
offset 0: discriminant (1 byte, but padded to 8 for alignment)
offset 8: variant data
  Circle:    f64 at offset 8 (8 bytes)
  Rectangle: f64 at offset 8, f64 at offset 16 (16 bytes)
Total: 24 bytes (8 tag + 16 largest variant)
```

The discriminant type is chosen as the smallest integer that fits all variant
indices:

| Variants | Discriminant type |
|----------|------------------|
| 0-1      | could be optimized away or `u8` |
| 2-256    | `u8`   |
| 257-65536 | `u16` |
| etc.     | `u32`, `u64`, `u128` |

## 2.2 Niche Optimization: The Disappearing Discriminant

This is where rustc gets clever. Many types have *niches* -- bit patterns that
are never valid values. The compiler can repurpose these invalid patterns to
encode the discriminant, eliminating the need for a separate tag field entirely.

### What Is a Niche?

A niche is a range of bit patterns that a type's valid values never occupy.
In rustc (`compiler/rustc_abi/src/lib.rs`):

```
Niche {
    offset: Size,              // byte offset within the type
    value: Primitive,          // the scalar type (Int, Float, Pointer)
    valid_range: WrappingRange, // inclusive range of valid values
}
```

The niche is everything *outside* the valid range.

### Common Types with Niches

```
Type                Valid Range        Niche Values
----                -----------        ------------
bool                0..=1              2..=255 (254 niches)
&T                  1..=usize::MAX     0 (null, 1 niche)
NonZero<u32>        1..=u32::MAX       0 (1 niche)
char                0..=0x10FFFF       0x110000..=0xFFFFFFFF (big niche)
Ordering            -1..=1 (as i8)     lots of niches
```

### The Classic: `Option<&T>`

```rust
// This:
let x: Option<&String> = Some(&my_string);

// Has size 8 (on 64-bit), NOT 16.
// Because &T has a niche at value 0 (null pointer).
// None is encoded as the null pointer.
// Some(&val) is encoded as the pointer itself.
assert_eq!(size_of::<Option<&String>>(), size_of::<&String>());
```

No discriminant field. No extra bytes. The null pointer *is* the `None`
discriminant.

### The Algorithm

Niche optimization (`compiler/rustc_abi/src/layout.rs`, `layout_of_enum`):

1. **Find the largest variant** (by size)
2. **Find the largest niche** within that variant
3. **Count how many other variants** need encoding (the "tagged" variants)
4. **Check if the niche has enough unused values** to represent all tagged
   variants
5. If yes: encode the tagged variants' discriminants as values in the niche.
   The largest variant keeps its normal representation.
6. If no: fall back to direct discriminant layout.

The discriminant encoding formula:
```
tag_value = (variant_index - niche_variants.start).wrapping_add(niche_start)
```

Where `niche_start` is the first invalid value in the niche range.

### Nested Niche Optimization

Niches propagate through composition. If `T` has a niche, then `struct Wrapper(T)`
also has a niche (at the same offset within `T`). This means:

```rust
// All of these are the same size as a raw pointer (8 bytes on 64-bit):
size_of::<Option<&T>>()                    == 8
size_of::<Option<Box<T>>>()                == 8
size_of::<Option<NonNull<T>>>()            == 8
size_of::<Option<Option<&T>>>()            == 8  // Uses niche value 1!
size_of::<Option<NonZero<usize>>>()        == 8
```

Wait -- `Option<Option<&T>>`? Yes. `Option<&T>` uses null for `None`, but its
`Some` variant still has the niche at all other values. The outer `Option` uses
value `1` (or another unused value) for *its* `None`. This chains until the
niche runs out.

### Multi-Variant Niche Filling

Niche optimization isn't limited to `Option`. Any enum where one variant is
large and the others are small can benefit:

```rust
enum SmallVec<T> {
    Inline([T; 4]),     // Large variant: 4 * size_of::<T>()
    Heap(Vec<T>),       // Uses niche in Vec's pointer
}
// If T has alignment > 1, the Inline variant may have niches too.
```

The compiler tries to fit all non-largest variants into the niche space of the
largest variant. If there aren't enough niche values, it falls back to a
discriminant field.

## 2.3 Bool-Enum Optimization

`bool` has 254 niche values (2..=255). This means:

```rust
enum ManySmallVariants {
    A(bool),
    B,
    C,
    D,
    // ... up to 254 additional fieldless variants
}
// Still just 1 byte! The bool's niche encodes all the other variants.
```

## 2.4 Result Layout

`Result<T, E>` benefits from niche optimization when either `T` or `E` has
a niche:

```rust
// Result<&T, SomeError> -- if &T is the larger variant, None encodes Err
size_of::<Result<&str, ()>>()  == size_of::<&str>()  // 16 bytes (fat ptr)
size_of::<Result<(), &str>>()  == size_of::<&str>()  // 16 bytes
```

But when neither type has a niche:

```rust
size_of::<Result<u32, u32>>()  == 8  // 4 discriminant + 4 data
```

## 2.5 Discriminant Elision for Single-Variant Enums

An enum with a single variant needs no discriminant at all:

```rust
enum Wrapper {
    Only(u64),
}
// Same layout as u64: 8 bytes, no discriminant
```

Uninhabited enums (no variants) have zero size:

```rust
enum Void {}
// Size: 0, like the never type
```

## 2.6 `repr(C)` Enums

With `#[repr(C)]`, enums get a predictable layout: a `repr(C)` discriminant
followed by a `repr(C)` union of the variant fields. No niche optimization.

```rust
#[repr(C)]
enum CStyle {
    A(u32),
    B(u64),
}
// Always: discriminant (u32 by default) + padding + union(u32, u64)
// Niche optimization is NOT applied.
```

## 2.7 Practical Implications

- **Prefer `Option<NonZero<T>>` over `Option<T>`** for numeric IDs. You
  get niche optimization for free (zero becomes `None`).

- **Know that `Option<Box<T>>` is free**. There's no overhead compared to
  a raw `Box<T>`. The null pointer encodes `None`.

- **Be aware of niche exhaustion**. `Option<Option<Option<...>>>` eventually
  runs out of niches and adds a discriminant byte. But for practical nesting
  depths, this rarely matters.

- **Enum size = discriminant + largest variant + padding**. If you have one
  huge variant and many small ones, consider boxing the huge variant:

  ```rust
  // Before: size dominated by LargeData
  enum Command {
      Quit,
      Move { x: f64, y: f64 },
      ProcessData(LargeData),  // 1KB struct
  }
  // size_of::<Command>() ≈ 1008 bytes

  // After: all variants are pointer-sized
  enum Command {
      Quit,
      Move { x: f64, y: f64 },
      ProcessData(Box<LargeData>),
  }
  // size_of::<Command>() ≈ 24 bytes
  ```

---

# Chapter 3: Trait Objects and Vtable Layout

When you write `dyn Trait`, you're opting into dynamic dispatch. This chapter
explains exactly what that means at the machine level.

## 3.1 Fat Pointers

A trait object pointer (`&dyn Trait`, `Box<dyn Trait>`, `*const dyn Trait`)
is a *fat pointer* -- two machine words:

```
&dyn Trait:
  ┌─────────────────┬──────────────────┐
  │   data pointer   │  vtable pointer  │
  │   (points to     │  (points to      │
  │    concrete       │   static vtable  │
  │    value)         │   in .rodata)    │
  └─────────────────┴──────────────────┘
  word 0              word 1
```

This is a `ScalarPair` in rustc's backend representation -- both halves fit
in registers.

The data pointer points to the actual concrete value (the `T` in
`&T as &dyn Trait`). The vtable pointer points to a static, read-only table
of function pointers and metadata.

## 3.2 Vtable Layout

Every vtable begins with three metadata entries, followed by method pointers:

```
Vtable for `T as dyn Trait`:
  ┌──────────────────────────────────┐
  │ [0] drop_in_place::<T>           │  fn pointer (or null if T: !Drop)
  │ [1] size_of::<T>                 │  usize
  │ [2] align_of::<T>                │  usize
  │ [3] Trait::method_0              │  fn pointer
  │ [4] Trait::method_1              │  fn pointer
  │ [5] ...                          │
  └──────────────────────────────────┘
```

From `compiler/rustc_middle/src/ty/vtable.rs`:
```rust
pub const COMMON_VTABLE_ENTRIES_DROPINPLACE: usize = 0;
pub const COMMON_VTABLE_ENTRIES_SIZE: usize = 1;
pub const COMMON_VTABLE_ENTRIES_ALIGN: usize = 2;
```

Each entry is one pointer-sized value (8 bytes on 64-bit). The vtable itself
is allocated as read-only static data in the binary.

### The Entries in Detail

**Slot 0: `drop_in_place`**

A function pointer to the concrete type's destructor. When you drop a
`Box<dyn Trait>`, the runtime calls this function pointer to run `T`'s `Drop`
implementation and recursively drop all fields. If `T` doesn't need dropping
(e.g., `T = u32`), this is a null pointer.

**Slot 1: `size_of`**

The concrete type's size in bytes. This is essential for `Box<dyn Trait>`:
when deallocating, the allocator needs to know how many bytes to free.

**Slot 2: `align_of`**

The concrete type's alignment. Also needed for deallocation and for
`ptr::write`/`ptr::read` through trait objects.

**Slots 3+: Methods**

One entry per *dispatchable* method, in the order they appear in the trait
definition. A method is dispatchable if it:

- Takes `self`, `&self`, `&mut self`, `self: Box<Self>`, `self: Pin<&Self>`,
  etc. (has a receiver)
- Does not have `where Self: Sized` (which opts out of dynamic dispatch)
- Does not use `impl Trait` in return position (not object-safe)

Methods that are *not* dispatchable (e.g., those with `where Self: Sized`) do
not get a vtable slot. In rustc, these are represented as `VtblEntry::Vacant`,
which is skipped during vtable allocation.

## 3.3 A Concrete Example

```rust
trait Animal {
    fn name(&self) -> &str;
    fn legs(&self) -> u32;
    fn can_fly(&self) -> bool;
    fn describe(&self) where Self: Sized;  // NOT in vtable
}

struct Dog;
impl Animal for Dog {
    fn name(&self) -> &str { "Dog" }
    fn legs(&self) -> u32 { 4 }
    fn can_fly(&self) -> bool { false }
    fn describe(&self) { /* ... */ }
}
```

The vtable for `Dog as dyn Animal`:

```
[0] drop_in_place::<Dog>    (null -- Dog is ZST, no drop)
[1] 0                       (size of Dog = 0 bytes)
[2] 1                       (alignment of Dog = 1)
[3] <Dog as Animal>::name   (fn pointer)
[4] <Dog as Animal>::legs   (fn pointer)
[5] <Dog as Animal>::can_fly (fn pointer)
```

Note: `describe` is absent because of the `Self: Sized` bound.

## 3.4 Calling Through a Vtable

When you call `animal.legs()` on a `&dyn Animal`, the generated code:

1. Loads the vtable pointer from the fat pointer's second word
2. Indexes into the vtable at the method's known offset (slot 4, so offset
   `4 * 8 = 32` bytes on 64-bit)
3. Loads the function pointer from that slot
4. Calls the function, passing the data pointer as `self`

In pseudo-assembly:
```
    ; rdi = data pointer, rsi = vtable pointer (from fat ptr)
    mov  rax, [rsi + 32]   ; load fn pointer from vtable[4]
    mov  rdi, rdi           ; data pointer becomes &self
    call rax                ; indirect call
```

This is one load + one indirect call more than a static dispatch. The indirect
call is the expensive part -- it defeats branch prediction and prevents inlining.

## 3.5 Supertraits and Vtable Inheritance

When a trait has supertraits, the vtable includes entries for all supertraits:

```rust
trait Base {
    fn base_method(&self);
}

trait Derived: Base {
    fn derived_method(&self);
}
```

The vtable for `dyn Derived`:

```
[0] drop_in_place
[1] size
[2] align
[3] Base::base_method       ← supertrait methods first
[4] Derived::derived_method ← own methods after
```

**Key insight**: The first supertrait's methods form a *prefix* of the derived
trait's vtable. This means upcasting from `dyn Derived` to `dyn Base` is
**zero-cost** -- you just reuse the same vtable pointer, because the `Base`
entries are already at the beginning.

## 3.6 Multi-Trait Inheritance and VPtrs

When a trait has multiple supertraits, only the *first* supertrait gets the
prefix optimization. Other supertraits require a **vtable pointer (VPtr)** entry:

```rust
trait A { fn a(&self); }
trait B { fn b(&self); }
trait C: A + B { fn c(&self); }
```

Vtable for `dyn C`:
```
[0] drop_in_place
[1] size
[2] align
[3] A::a           ← first supertrait (prefix)
[4] B::b           ← second supertrait methods
[5] VPtr for B     ← pointer to B's vtable (for upcasting)
[6] C::c           ← own methods
```

- Upcasting `dyn C` → `dyn A`: **free** (vtable is a prefix)
- Upcasting `dyn C` → `dyn B`: **one pointer load** (read VPtr at slot 5)

The `supertrait_vtable_slot()` query in rustc returns `None` for free upcasts
(prefix) and `Some(index)` for upcasts that require loading a VPtr.

### Diamond Inheritance

```rust
trait A { fn a(&self); }
trait B: A { fn b(&self); }
trait C: A { fn c(&self); }
trait D: B + C { fn d(&self); }
```

Vtable for `dyn D`:
```
[0] drop_in_place
[1] size
[2] align
[3] A::a            ← A's methods (via B, first supertrait path)
[4] B::b            ← B's own methods
[5] C::c            ← C's own methods
[6] VPtr for C      ← pointer to C's vtable
[7] D::d            ← D's own methods
```

## 3.7 Auto Traits and Marker Traits

Auto traits like `Send` and `Sync` have no methods, so they add zero vtable
entries. `dyn Trait + Send` has the same vtable size as `dyn Trait`.

Marker traits (traits with no methods) similarly add nothing to the vtable.
A `VPtr` is only emitted when the supertrait has actual dispatchable methods
(`has_own_existential_vtable_entries()`).

## 3.8 Practical Implications

- **`dyn Trait` costs exactly two words** per pointer. Always. No matter how
  many methods the trait has.

- **Vtable calls have one extra indirection** compared to static dispatch.
  The CPU must load the function pointer before calling it. This prevents
  inlining and can cause branch mispredictions.

- **Prefer trait generics (`impl Trait` / `<T: Trait>`) in hot paths.** The
  compiler can monomorphize and inline. Reserve `dyn Trait` for heterogeneous
  collections and plugin architectures.

- **Upcasting to the first supertrait is free.** Design your trait hierarchy
  so the most commonly upcasted supertrait is listed first.

- **The vtable stores size and alignment**, which means `Box<dyn Trait>` can
  correctly deallocate without knowing `T`. This is also how
  `std::mem::size_of_val()` works on trait objects -- it reads from the vtable.

---

# Chapter 4: Closures Under the Hood

Closures in Rust look like magic syntax but compile to perfectly ordinary
structs. Understanding their representation explains why they behave the way
they do.

## 4.1 The Generated Struct

Every closure literal produces a unique, anonymous struct containing its
captured variables. The struct implements one or more of the `Fn`, `FnMut`, or
`FnOnce` traits.

```rust
let x = 42u32;
let y = String::from("hello");
let closure = |z: u32| x + z + y.len() as u32;
```

The compiler generates something conceptually equivalent to:

```rust
struct __closure_at_line_3 {
    x: u32,           // captured by copy (small Copy type)
    y: &String,       // captured by shared reference (only .len() needed)
}

impl FnOnce<(u32,)> for __closure_at_line_3 {
    type Output = u32;
    fn call_once(self, (z,): (u32,)) -> u32 {
        self.x + z + self.y.len() as u32
    }
}

impl FnMut<(u32,)> for __closure_at_line_3 {
    fn call_mut(&mut self, args: (u32,)) -> u32 { self.call_once(args) }
}

impl Fn<(u32,)> for __closure_at_line_3 {
    fn call(&self, args: (u32,)) -> u32 { self.call_once(args) }
}
```

## 4.2 Capture Modes

The compiler performs *minimal capture analysis* to determine exactly what each
closure needs and how it captures it. From
`compiler/rustc_middle/src/ty/closure.rs`:

```rust
pub enum UpvarCapture {
    ByValue,              // Move the value into the closure
    ByRef(BorrowKind),    // Borrow the value
}

pub enum BorrowKind {
    Immutable,            // &T
    UniqueImmutable,      // &T but with unique access (internal)
    Mutable,              // &mut T
}
```

The rules:

1. **Read-only access** → capture by `&T` (shared reference)
2. **Mutation** → capture by `&mut T` (mutable reference)
3. **Consuming** (move, drop, or pass by value) → capture by value
4. **`move` keyword** → capture everything by value regardless

### Partial Captures (Edition 2021+)

Since Rust 2021, closures capture *fields* rather than whole variables:

```rust
let tuple = (String::new(), String::new());

// Only captures tuple.0, not the whole tuple
let closure = || drop(tuple.0);

// tuple.1 is still usable!
println!("{}", tuple.1);
```

The closure struct only contains the specific paths that are used, not entire
variables.

## 4.3 Closure Kinds

The closure kind determines which `Fn*` trait it implements, and it's inferred
from the *most demanding* capture:

| Capture usage | Closure kind | Trait | Self type |
|--------------|-------------|-------|-----------|
| All reads | `Fn` | `Fn(&self)` | `&self` |
| Any mutation | `FnMut` | `FnMut(&mut self)` | `&mut self` |
| Any move/consume | `FnOnce` | `FnOnce(self)` | `self` |

A `Fn` closure also implements `FnMut` and `FnOnce`. A `FnMut` closure also
implements `FnOnce`. The hierarchy is: `Fn ⊂ FnMut ⊂ FnOnce`.

### Internal Encoding

In rustc, closure kinds are encoded as integer types (a clever hack for type
inference):

```
Fn     → i8
FnMut  → i16
FnOnce → i32
```

This allows the closure kind to participate in type inference as a type variable
that gets resolved later.

## 4.4 Closure Size

A closure's size is the sum of its captures (with struct layout optimization
applied):

```rust
let x: u64 = 1;
let y: u8 = 2;
let z: u32 = 3;

let c = move || x + y as u64 + z as u64;
// Closure captures: u64, u8, u32
// With field reordering: u64 (8) + u32 (4) + u8 (1) + padding (3) = 16 bytes
// (Or possibly 16 bytes due to alignment)
```

**Zero-capture closures** (or closures that capture only ZSTs) are ZSTs:

```rust
let c = || 42;
// size_of_val(&c) == 0
// This is why closures can be cast to fn pointers when they capture nothing
```

A non-capturing closure can coerce to a function pointer (`fn() -> i32`)
precisely because it has no state.

## 4.5 Closures as Trait Objects

When you create a `Box<dyn Fn()>`, the closure struct is heap-allocated and
a vtable is generated for its `Fn` implementation. This is the same vtable
mechanism described in Chapter 3.

```rust
let x = 42;
let boxed: Box<dyn Fn() -> i32> = Box::new(move || x);
// boxed is a fat pointer:
//   data: heap pointer to closure struct (containing x: i32)
//   vtable: pointer to vtable with Fn::call, drop_in_place, size, align
```

## 4.6 Practical Implications

- **Closures are just structs.** There's no hidden allocation, no runtime
  overhead for creation. They're stack-allocated by default.

- **Every closure has a unique type.** Two closures with identical code are
  different types. This is why you need `dyn Fn` or generics to store them in
  collections.

- **`move` doesn't mean allocation.** It means captures are moved into the
  struct by value. The struct itself is still on the stack.

- **Use `move` for `'static` closures.** When sending closures to threads or
  storing them in structs with `'static` bounds, `move` ensures the closure
  owns its captures.

- **Watch closure sizes in async code.** Closures captured by async tasks
  become part of the future's state machine (see Chapter 5). Large captures
  mean large futures.

---

# Chapter 5: Async/Await and the State Machine Within

`async fn` is syntactic sugar for a function that returns a state machine
implementing `Future`. This chapter explains exactly what that state machine
looks like.

## 5.1 The Transformation

When you write:

```rust
async fn fetch_data(url: &str) -> Vec<u8> {
    let response = http_get(url).await;
    let body = response.read_body().await;
    body.to_vec()
}
```

The compiler generates (conceptually):

```rust
fn fetch_data(url: &str) -> impl Future<Output = Vec<u8>> {
    __FetchDataFuture {
        state: 0,           // discriminant: which await point
        url: url,           // captured argument
        response: MaybeUninit::uninit(),  // live across first await
        body: MaybeUninit::uninit(),      // live across second await
        __future_0: MaybeUninit::uninit(), // the awaited future
    }
}
```

The actual implementation uses rustc's *coroutine* transform
(`compiler/rustc_mir_transform/src/coroutine.rs`).

## 5.2 Coroutine Layout

In rustc, async functions are lowered to *coroutines* (formerly called
generators). The coroutine layout (`compiler/rustc_middle/src/mir/query.rs`):

```rust
pub struct CoroutineLayout<'tcx> {
    /// Types of each saved local variable
    pub field_tys: IndexVec<CoroutineSavedLocal, CoroutineSavedTy<'tcx>>,

    /// Debug names for saved locals
    pub field_names: IndexVec<CoroutineSavedLocal, Option<Symbol>>,

    /// Which saved locals are in each suspension-point variant
    pub variant_fields: IndexVec<VariantIdx, IndexVec<FieldIdx, CoroutineSavedLocal>>,

    /// Which saved locals can share memory (never live simultaneously)
    pub storage_conflicts: BitMatrix<CoroutineSavedLocal, CoroutineSavedLocal>,
}
```

The coroutine struct is organized as:

```
┌─────────────────────────────────────────┐
│ Upvars (captured variables from closure) │
│ State discriminant (u32)                 │
│ Saved locals (variables live across      │
│   suspension points)                     │
└─────────────────────────────────────────┘
```

## 5.3 The State Discriminant

Each coroutine has a `u32` discriminant tracking its current state:

| Value | State | Meaning |
|-------|-------|---------|
| 0 | `Unresumed` | Created but never polled |
| 1 | `Returned` | Completed (returned a value) |
| 2 | `Poisoned` | Panicked during execution |
| 3 | `Suspend0` | Suspended at first `.await` |
| 4 | `Suspend1` | Suspended at second `.await` |
| N+3 | `SuspendN` | Suspended at Nth `.await` |

When `poll()` is called, the generated code switches on this discriminant to
jump to the correct resume point.

## 5.4 Which Variables Are Saved

Not every local variable is stored in the coroutine struct -- only those that
are *live across a suspension point*. The compiler performs dataflow analysis
to determine this:

```rust
async fn example() {
    let x = compute_x();       // x is created
    let y = compute_y();       // y is created
    first_await().await;       // x and y are live across this await
    use_x(x);                 // x is still needed
    second_await().await;      // only y is live here (x was consumed)
    use_y(y);
}
```

The compiler identifies:
- At `Suspend0` (first await): `x` and `y` are live → both stored in variant 0
- At `Suspend1` (second await): only `y` is live → only `y` stored in variant 1

Variables that don't cross an await point (created and consumed between awaits)
are stored on the regular stack frame, not in the coroutine struct.

## 5.5 Storage Conflict Optimization

The coroutine struct is laid out as a Rust enum, where each variant corresponds
to a suspension point. Variables in different variants that are never live at
the same time can *overlap* in memory:

```rust
async fn optimized() {
    {
        let big_buffer = [0u8; 1024];
        first_await().await;    // big_buffer live here
        process(&big_buffer);
    }
    // big_buffer dropped
    {
        let another_buffer = [0u8; 1024];
        second_await().await;   // another_buffer live here
        process(&another_buffer);
    }
}
```

Since `big_buffer` and `another_buffer` are never live simultaneously, the
compiler's `storage_conflicts` analysis determines they can share the same
memory in the coroutine struct. The future's size is ~1024 + overhead, not
~2048 + overhead.

This is computed via `compute_storage_conflicts()` in the coroutine transform,
using dataflow analysis (`MaybeStorageLive`, `MaybeRequiresStorage`,
`MaybeLiveLocals`).

## 5.6 Why Async Functions Can Get Large

Despite the optimization above, async function futures can still be
surprisingly large. Here's why:

### The "All Variants" Problem

The coroutine is an enum. Its size is the *maximum* variant size plus the
discriminant. If one suspension point has many live variables, the entire
coroutine is at least that large:

```rust
async fn big_future() {
    let a = [0u8; 256];
    let b = [0u8; 256];
    let c = [0u8; 256];
    let d = [0u8; 256];
    some_await().await;  // a, b, c, d all live here
    use_all(&a, &b, &c, &d);
}
// Future size: at least 1024 bytes + discriminant + padding
```

### Nested Futures Are Inlined

When you `.await` a future, the awaited future becomes a field of the outer
future's coroutine struct. This is *not* a heap allocation -- it's inline
storage:

```rust
async fn inner() -> u32 { /* 1KB future */ }

async fn outer() {
    let x = inner().await;  // inner()'s future is stored inside outer()'s!
}
// outer's future size >= inner's future size
```

This is actually a feature -- it avoids the heap allocation that languages like
JavaScript make for every promise. But it means deeply nested async call chains
can produce large futures.

### Temporaries Across Await Points

Temporary values that span an `.await` are also saved:

```rust
async fn sneaky() {
    // The HashMap is a temporary that lives across the await!
    hash_map.entry(key).or_insert_with(|| async_compute().await);
}
```

The `entry()` return value borrows from `hash_map`, and the borrow must live
across the `.await` in `or_insert_with`. This forces the HashMap borrow (and
potentially the entry itself) into the coroutine struct.

## 5.7 Strategies for Smaller Futures

1. **Scope variables tightly.** Drop large values before `.await` points:

   ```rust
   async fn better() {
       let result = {
           let big = compute_big_thing();
           extract_result(&big)
           // big dropped here, before the await
       };
       some_await().await;
       use_result(result);
   }
   ```

2. **Box large sub-futures** when nesting is deep:

   ```rust
   async fn recursive(n: u32) {
       if n > 0 {
           // Without boxing, this is infinite size!
           Box::pin(recursive(n - 1)).await;
       }
   }
   ```

3. **Avoid holding borrows across await points.** Clone or own data instead
   when the borrow would inflate the future.

4. **Use `tokio::task::spawn` to cut the chain.** Spawned tasks go on the
   heap, breaking the inline nesting.

## 5.8 Pin and Self-Referential State

After the first `poll()`, a coroutine may contain self-referential pointers --
local variables that reference other local variables in the same struct. This is
why futures must be `Pin`ned before polling:

```rust
async fn self_referential() {
    let data = vec![1, 2, 3];
    let reference = &data;  // points into the same coroutine struct!
    some_await().await;
    println!("{:?}", reference);
}
```

After suspension, `reference` is a pointer into the coroutine struct itself.
Moving the struct would invalidate this pointer. `Pin` prevents the move.

This is also why `async fn` returns `impl Future` (which must be pinned to
poll) rather than directly returning a movable value.

---

# Chapter 6: Drop Semantics and Destruction Order

Drop order in Rust is deterministic, but the rules are spread across several
different contexts. This chapter consolidates them.

## 6.1 Drop Order Rules

### Local Variables: Reverse Declaration Order

Local variables are dropped in **reverse order** of their declaration (LIFO,
like a stack):

```rust
fn example() {
    let a = String::from("first declared");  // dropped LAST
    let b = String::from("second declared"); // dropped SECOND
    let c = String::from("third declared");  // dropped FIRST
}
// Drop order: c, b, a
```

This matches the intuition that later-declared variables may reference
earlier-declared ones.

### Struct Fields: Declaration Order

Struct fields are dropped in **forward declaration order**:

```rust
struct S {
    first: String,   // dropped FIRST
    second: String,  // dropped SECOND
    third: String,   // dropped THIRD
}
```

This is true regardless of field reordering for layout optimization. The
compiler separates *layout order* (which is optimized) from *drop order* (which
follows source order).

### Tuple Fields: Index Order

Tuple fields drop in index order: `.0`, then `.1`, then `.2`, etc.

```rust
let tuple = (String::from("0"), String::from("1"), String::from("2"));
// Drop order: .0, .1, .2
```

### Enum Variants: Fields in Declaration Order

When an enum value is dropped, the active variant's fields are dropped in their
declaration order, just like struct fields.

### Function Parameters: Reverse Declaration Order

Function parameters are dropped like local variables -- in reverse order.
In practice, this rarely matters, but it's defined.

### Temporaries: End of Statement

Temporaries created in a statement are typically dropped at the end of that
statement:

```rust
let x = f(&String::from("temp"));
// The temporary String is dropped after this statement
```

Exception: temporaries in `let` bindings live for the entire scope.

## 6.2 Drop Flags

What happens when a value *might* have been moved?

```rust
fn conditional_move(v: Vec<u8>, condition: bool) {
    let x = v;
    if condition {
        drop(x);  // x moved here
    }
    // At scope end: should x be dropped? Depends on `condition`!
}
```

The compiler inserts **drop flags** -- boolean values that track whether a
value is initialized (`Present`) or has been moved away (`Absent`). From
`compiler/rustc_mir_dataflow/src/drop_flag_effects.rs`:

```rust
pub enum DropFlagState {
    Present,  // value is initialized, needs dropping
    Absent,   // value was moved or already dropped
}
```

### When Drop Flags Are Inserted

- **Simple cases (no conditional moves)**: No flag needed. The compiler
  statically knows whether the value is live. This is the common case.

- **Conditional moves**: A runtime boolean is inserted to track the state.
  This is a single byte on the stack.

- **Partial moves**: When a struct field is moved but the struct isn't
  destroyed, each independently-movable field gets its own flag.

### The Drop Ladder

When dropping a struct with conditionally-initialized fields, the compiler
generates a *drop ladder* -- a chain of conditional drops:

```
Block d0: if flag(field_0) { drop(field_0) }; goto d1
Block d1: if flag(field_1) { drop(field_1) }; goto d2
Block d2: if flag(field_2) { drop(field_2) }; goto done
```

Each step in the ladder has an unwind path for panic safety:

```
Block c0: if flag(field_1) { drop(field_1) }; goto c1  (unwind from d0)
Block c1: if flag(field_2) { drop(field_2) }; goto unwind (unwind from d1)
```

This ensures that even if a destructor panics, remaining fields are still
cleaned up (unless there's a double panic, which aborts).

## 6.3 Drop Elaboration

Before code generation, the MIR pass `elaborate_drops`
(`compiler/rustc_mir_transform/src/elaborate_drop.rs`) transforms all `Drop`
statements into one of four styles:

```rust
pub(crate) enum DropStyle {
    Dead,         // Value is already dead, nothing to do
    Static,       // Always initialized, unconditional drop
    Conditional,  // Check drop flag at runtime
    Open,         // Drop individual fields (for structs/enums)
}
```

**`Dead`**: The value has been moved. The drop is a no-op. This is eliminated
entirely.

**`Static`**: The value is provably initialized at this point. An unconditional
call to `drop_in_place` is generated.

**`Conditional`**: The drop flag must be checked at runtime. A branch is
generated: check flag, call `drop_in_place` if present, skip if absent.

**`Open`**: For composite types, drop each field individually rather than
calling the type's drop glue. This is used when the compiler needs fine-grained
control over which fields to drop (e.g., partial initialization).

## 6.4 Drop Glue

*Drop glue* is the compiler-generated function that drops a value and all of
its fields. For a type `T`:

1. If `T` implements `Drop`: call `T::drop(&mut self)`, then drop all fields
2. If `T` does not implement `Drop`: just drop all fields

Drop glue is generated as a `drop_in_place::<T>` function, which is what gets
stored in vtable slot 0 (Chapter 3) and called when dropping `Box<dyn Trait>`.

### Special cases:

- **`ManuallyDrop<T>`**: No drop glue is generated. The compiler treats it
  like a union -- the contained value is never automatically dropped.

- **`Box<T>`**: Special handling -- the *contents* are dropped first (via
  `drop_in_place::<T>`), then the box's memory is deallocated.

- **Enums**: The discriminant is read to determine which variant is active,
  then that variant's fields are dropped.

- **Unions**: No fields are dropped (the compiler doesn't know which field
  is active). Only the union's own `Drop` impl (if any) runs.

## 6.5 Panic During Drop

If a destructor panics during stack unwinding (a "double panic"), the process
aborts. The compiler generates unwind tables that ensure this is handled
correctly.

During normal (non-unwinding) execution, if a destructor panics, the panic
propagates normally and remaining drops are performed during unwinding.

The compiler uses *landing pads* (on Unix-like platforms) or *structured
exception handling / funclets* (on MSVC Windows) to handle this:

```
// Simplified MIR unwind handling:
match unwind_action {
    Cleanup(target) => jump_to_cleanup_block(target),
    Continue        => normal_unwinding(),
    Unreachable     => undefined_behavior_if_reached(),
    Terminate       => abort_process(),
}
```

## 6.6 `ManuallyDrop` Internals

`ManuallyDrop<T>` is a `#[repr(transparent)]` wrapper that tells the compiler
to skip automatic drop. In `elaborate_drops`, the compiler checks
`adt.is_manually_drop()` and treats it identically to a union:

```rust
let skip_contents = adt.is_union() || adt.is_manually_drop();
```

No drop flags are allocated, no drop glue is generated for the inner value.
The value *leaks* unless you explicitly call `ManuallyDrop::drop()`.

## 6.7 Practical Implications

- **Drop order is deterministic but sometimes surprising.** Struct fields
  drop forward (first to last), but local variables drop backward (last to
  first).

- **Drop flags have minimal overhead.** One byte per conditionally-moved
  value. In most code, values are unconditionally moved or kept, and no flag
  is needed.

- **Destructors should not panic.** A panic in `Drop::drop()` during
  unwinding aborts the process. Keep destructors infallible.

- **`ManuallyDrop` is the escape hatch.** Use it when you need to control
  drop timing precisely, especially in unsafe code.

- **Drop order matters for lock guards.** `MutexGuard` drops (releasing the
  lock) at the end of the scope. Be careful about the order when holding
  multiple locks:

  ```rust
  let _guard_a = lock_a.lock();  // dropped second (releases second)
  let _guard_b = lock_b.lock();  // dropped first (releases first)
  ```

---

# Chapter 7: Monomorphization and Code Generation

Generics in Rust are compiled by *monomorphization*: the compiler generates a
separate copy of each generic function for every concrete type it's used with.
This chapter explains what that means in practice.

## 7.1 How Monomorphization Works

When you write:

```rust
fn max<T: Ord>(a: T, b: T) -> T {
    if a >= b { a } else { b }
}

fn main() {
    max(1u32, 2u32);
    max(1i64, 2i64);
    max("hello", "world");
}
```

The compiler generates three separate functions:

```
max::<u32>    -- optimized for u32 comparisons
max::<i64>    -- optimized for i64 comparisons
max::<&str>   -- optimized for &str comparisons
```

Each is independently optimized by LLVM. The generic `max` itself is *not*
present in the final binary -- only the concrete instantiations.

## 7.2 The Collection Phase

Monomorphization happens in two phases
(`compiler/rustc_monomorphize/src/collector.rs`):

### Phase 1: Root Discovery

The compiler walks the crate's HIR and identifies *root* mono items:

- All public non-generic functions
- `#[no_mangle]` functions
- Functions called from inlinable code
- Static items
- The entry point (`main`)

### Phase 2: Transitive Collection

Starting from roots, the compiler walks each function's MIR (Mid-level
Intermediate Representation) to find all concrete function calls, including
those that result from generic instantiation:

```
main
 ├── max::<u32>
 │    └── <u32 as Ord>::cmp
 ├── max::<i64>
 │    └── <i64 as Ord>::cmp
 └── max::<&str>
      └── <&str as Ord>::cmp
```

Each discovered function is itself walked, recursively, until the entire
call graph of concrete functions is known.

### What Triggers Mono Item Collection

- **Direct function calls**: `foo::<T>()` in the MIR
- **Method calls**: Resolved to concrete functions via trait dispatch
- **Virtual dispatch**: Casting to `dyn Trait` forces all dispatchable
  methods to be instantiated (they might be called through the vtable)
- **Drop glue**: Dropping a `Vec<String>` requires `drop_in_place::<String>`
- **Function pointers**: Taking a function reference (`fn_name as fn(...)`)

## 7.3 Instantiation Modes

Not every mono item is compiled the same way. The compiler chooses between
two instantiation modes (`compiler/rustc_middle/src/mir/mono.rs`):

```rust
pub enum InstantiationMode {
    GloballyShared { may_conflict: bool },
    LocalCopy,
}
```

**`GloballyShared`**: One copy with external linkage, shared across all
codegen units. Used for:
- Non-generic functions
- `#[inline(never)]` generic functions
- Everything at optimization level 0 (debug builds)
- Static items

**`LocalCopy`**: Each codegen unit gets its own private copy with internal
linkage. Used for:
- `#[inline]` functions
- Generic functions at optimization levels > 0
- This enables LLVM to inline across module boundaries

The choice between these modes directly affects binary size and compile time.

## 7.4 Codegen Units and Parallelism

The compiler partitions mono items into *codegen units* (CGUs) for parallel
LLVM compilation (`compiler/rustc_monomorphize/src/partitioning.rs`):

- Each source-level module typically gets **two CGUs**: one for stable
  (non-generic) code and one for volatile (monomorphized) code
- Stable CGUs change less often, benefiting incremental compilation
- The number of CGUs is controlled by `-C codegen-units=N`

More CGUs = faster compilation (more parallelism) but potentially worse
optimization (LLVM can't optimize across CGU boundaries). Fewer CGUs = better
optimization but slower compilation.

`-C codegen-units=1` forces everything into a single CGU, enabling maximal
optimization at the cost of compile time.

## 7.5 The Monomorphization Explosion

Because every combination of type parameters creates a new function, generic
code can lead to massive binary sizes:

```rust
fn process<A, B, C>(a: A, b: B, c: C) { ... }

// Used with 10 types for each parameter = 10 * 10 * 10 = 1000 functions
```

Real examples:
- `serde::Deserialize` creates a deserialization function for every type you
  derive it on
- `Iterator::collect` is monomorphized for every (iterator, collection) pair
- Tower middleware stacks create deeply nested generic types, each producing
  unique instantiations

### Mitigation strategies:

1. **Use `dyn Trait` for non-hot-path code.** Dynamic dispatch produces one
   function instead of N:

   ```rust
   // One function, not N:
   fn process(items: &[Box<dyn Display>]) { ... }

   // N functions:
   fn process<T: Display>(items: &[T]) { ... }
   ```

2. **Factor out non-generic inner functions.** If only part of a function
   depends on the generic parameter, extract the rest:

   ```rust
   // Before: entire function is monomorphized
   fn parse<T: FromStr>(input: &str) -> Result<T, Error> {
       let trimmed = input.trim();
       let validated = validate(trimmed)?;
       let normalized = normalize(validated);
       normalized.parse::<T>().map_err(Into::into)
   }

   // After: only the parse line is generic
   fn parse<T: FromStr>(input: &str) -> Result<T, Error> {
       let prepared = prepare_input(input)?;  // not generic
       prepared.parse::<T>().map_err(Into::into)
   }

   fn prepare_input(input: &str) -> Result<&str, Error> { ... }
   ```

3. **Avoid deep generic nesting.** Types like
   `Map<Filter<Map<Chain<Iter<'_, T>, Iter<'_, T>>, fn(...)>, fn(...)>, fn(...)>`
   create huge unique type names and unique function instantiations.

## 7.6 Polymorphization

Rustc has an optimization called *polymorphization* that detects when a type
parameter doesn't actually affect the generated code:

```rust
fn ignore_type<T>() -> usize {
    42  // T is never used!
}

// Ideally, only one version is generated, not one per T
```

The system uses `Instance::non_erasable_generics()` to identify only type
parameters that actually matter for code generation. Unused parameters can be
erased, reducing the number of distinct instantiations.

This optimization is conservative -- it only applies when the compiler can prove
the parameter is truly unused.

## 7.7 Practical Implications

- **Generic code is fast at runtime** because each instantiation is
  specialized and optimized. The cost is paid at compile time and in binary
  size.

- **Profile your binary size.** Tools like `cargo-bloat` and
  `twiggy` show which generic instantiations contribute most to binary size.

- **`-C codegen-units=1` enables LTO-like optimization** across modules.
  Use it for release builds when performance matters more than compile time.

- **`#[inline(never)]` on generic functions** reduces binary size by sharing
  a single copy across codegen units. Use it on large generic functions that
  aren't performance-critical.

---

# Chapter 8: Calling Conventions and the Rust ABI

The Rust ABI determines how function arguments and return values are passed
between caller and callee. It's explicitly *unstable* -- it can change between
compiler versions.

## 8.1 PassMode: How Arguments Travel

The compiler assigns each argument a `PassMode`
(`compiler/rustc_target/src/callconv/mod.rs`):

```rust
pub enum PassMode {
    Ignore,     // ZST -- don't pass anything
    Direct,     // Pass in register(s)
    Pair,       // Two scalars, each in a register
    Cast,       // Cast to a different type for ABI purposes
    Indirect,   // Pass a pointer to the value
}
```

### The Decision Algorithm

For each argument, the compiler checks the type's `BackendRepr`:

```
Is the type zero-sized?
  → Ignore (don't pass anything)

Is it a single scalar (integer, float, pointer)?
  → Direct (one register)

Is it a ScalarPair (two scalars)?
  → Pair (two registers)

Is it a SIMD vector?
  → Direct (vector register)

Is it a memory type (struct, array, etc.)?
  → Indirect or Cast (depends on size and target)
```

For memory types, the target-specific rules kick in:

**On x86_64** (System V ABI for `extern "C"`, similar for Rust ABI):
- Structs ≤ 128 bits: classified into "eightbytes" (Int or SSE class),
  passed in up to 2 registers
- Structs > 128 bits (not homogeneous aggregates): passed indirectly via
  pointer

**On AArch64**:
- Structs ≤ 128 bits: cast to register-sized chunks, passed in registers
- Homogeneous float/vector aggregates: passed in float/vector registers
- Structs > 128 bits: passed indirectly via pointer

## 8.2 Return Values

Return values follow similar rules, with one critical addition:

**Large returns use a hidden pointer parameter.** When the return value is
larger than two registers (typically >128 bits on 64-bit platforms) and isn't
a vector type, the compiler transforms the function:

```rust
// What you write:
fn make_big() -> BigStruct { ... }

// What the compiler generates (roughly):
fn make_big(sret: *mut BigStruct) {
    // Write result directly to caller's memory
    *sret = BigStruct { ... };
}
```

The caller allocates space for the return value and passes a pointer as a
hidden first argument. The callee writes directly to that memory, avoiding a
copy.

The threshold from `compiler/rustc_target/src/callconv/mod.rs`:

```rust
if ret.layout.size > Pointer::size * 2
    && !matches!(ret.layout.backend_repr, BackendRepr::SimdVector { .. })
{
    ret.make_indirect();  // Use sret pointer
}
```

## 8.3 The Rust ABI vs. the C ABI

```rust
fn rust_abi(x: u32, y: u64) -> bool { ... }
extern "C" fn c_abi(x: u32, y: u64) -> bool { ... }
```

**C ABI (`extern "C"`)**: Stable, documented, follows the platform's C ABI
specification. Required for FFI.

**Rust ABI (default)**: Unstable, optimized for Rust's type system. The
compiler has freedom to:

- Reorder parameters for better register usage
- Pass ZSTs as `Ignore` (C ABI might still allocate a register)
- Use Rust-specific calling convention optimizations
- Change behavior between compiler versions

**Critical rule**: Never use the default Rust ABI for FFI. Always use
`extern "C"`.

## 8.4 FnAbi: The Complete Picture

Each function's ABI is described by `FnAbi`
(`compiler/rustc_target/src/callconv/mod.rs`):

```rust
pub struct FnAbi<'a, Ty> {
    pub args: Box<[ArgAbi<'a, Ty>]>,  // each argument's ABI
    pub ret: ArgAbi<'a, Ty>,          // return value's ABI
    pub c_variadic: bool,             // accepts `...` args?
    pub fixed_count: u32,             // count of non-variadic args
    pub conv: CanonAbi,               // calling convention
    pub can_unwind: bool,             // can this function unwind?
}
```

The `can_unwind` field is important: it tells the compiler whether to generate
landing pads for the call. `extern "C"` functions are assumed to not unwind
by default (unless `extern "C-unwind"`), while Rust functions can always unwind.

## 8.5 Practical Implications

- **Small structs are cheap to pass and return.** A struct with two `u64`
  fields is a `ScalarPair` -- passed and returned in registers, just like
  two separate `u64` arguments.

- **Three-field structs hit the "memory" path.** A struct with three `u64`
  fields must be passed via memory/pointer. Consider whether your function
  signature can use two-field alternatives.

- **Return large values through out-pointers.** When a function returns a
  large struct, the compiler already does this via `sret`. But you can make
  it explicit with `&mut` parameters to give the caller control over where
  the result goes (e.g., pre-allocated buffer).

- **`extern "C-unwind"` for FFI callbacks.** If a C library calls back into
  Rust code that might panic, use `extern "C-unwind"` to allow the unwind to
  propagate safely.

---

# Chapter 9: Symbol Mangling and Linkage

Every function and static in a Rust binary gets a *mangled name* -- a
machine-readable encoding of its full path and type parameters.

## 9.1 The v0 Mangling Scheme

Rust uses the "v0" symbol mangling scheme
(`compiler/rustc_symbol_mangling/src/v0.rs`). All Rust symbols start with `_R`:

```
_R         → Rust symbol prefix
  N        → Nested path
  v        → Crate path
  Cs4_core → Crate "core" with disambiguator
  ...
```

### Basic Type Encoding

Each primitive type has a single-character code:

```
Code  Type        Code  Type
----  ----        ----  ----
b     bool        a     i8
c     char        s     i16
e     str         l     i32
u     ()          x     i64
z     !           n     i128
                  i     isize

h     u8          f     f32
t     u16         d     f64
m     u32
y     u64
o     u128
j     usize
```

### Complex Type Encoding

```
R<type>           → &T (shared reference)
Q<type>           → &mut T (mutable reference)
P<type>           → *const T
O<type>           → *mut T
A<type><const>    → [T; N]
S<type>           → [T]
T<types...>E      → (T1, T2, ...) tuple
F<fn-sig>E        → fn(...) -> ...
D<trait>E         → dyn Trait
```

### Backreferences

To avoid repeating long type names, the v0 scheme uses *backreferences*.
Previously-emitted paths and types get indexed, and subsequent references use
`B<offset>_` to refer back.

### Base-62 Numbers

Numbers in the mangling are encoded in base 62 (digits + lowercase + uppercase):
- `0` → `_`
- `1` → `0_`
- `62` → `Z_`
- `63` → `10_`

### Example

```rust
// crate: my_crate
fn my_crate::module::process<Vec<String>>(x: Vec<String>) -> bool
```

Mangled (simplified):
```
_RNvNtCs<hash>_8my_crate6module7processINtNtCs<hash>_5alloc3vec3VecNtCs<hash>_5alloc6string6StringEEB<ref>_
```

In practice, you'd use `rustfilt` or `c++filt` to demangle these.

## 9.2 Special Symbol Names

Some items get special treatment:

- **`#[no_mangle]`**: The function gets its literal name, unmangled.
  `#[no_mangle] fn my_function()` → symbol `my_function`.

- **`#[export_name = "..."]`**: Custom symbol name.
  `#[export_name = "custom_name"] fn f()` → symbol `custom_name`.

- **`#[rustc_std_internal_symbol]`**: Name derived from a version hash,
  used internally by std.

## 9.3 Hash Suffixes for Disambiguation

Exported symbols include a hash suffix to prevent conflicts when the same
generic function is instantiated in multiple crates:

```
<mangled_name>.<hash>
```

The hash incorporates:
- Type parameters (different instantiations → different hashes)
- DefPath disambiguators
- Crate metadata (`-C metadata` flag)
- The instantiating crate's identity

## 9.4 Practical Implications

- **Use `rustfilt`** to demangle symbols when reading `nm`, `objdump`, or
  profiler output: `nm target/release/my_binary | rustfilt`

- **`#[no_mangle]` is required for FFI exports.** Without it, your C code
  can't find your Rust functions by name.

- **Mangled names can be very long** for deeply generic code. PDB (Windows
  debug info) has a 65KB limit per symbol -- the compiler falls back to a
  hashed scheme if the mangled name exceeds 65000 bytes.

- **Symbol names are stable for a given compiler version** but can change
  across versions. Don't hardcode mangled names in external tools.

---

# Chapter 10: Program Layout and Binary Structure

What does a compiled Rust binary actually look like on disk and in memory?

## 10.1 Binary Sections

A Rust binary contains the standard ELF/Mach-O/PE sections, plus some
Rust-specific additions:

### Standard Sections

```
Section     Contents                      Permissions
-------     --------                      -----------
.text       Executable code (functions)   Read + Execute
.rodata     Read-only data (constants,    Read
            string literals, vtables)
.data       Initialized mutable globals   Read + Write
            (statics)
.bss        Zero-initialized globals      Read + Write
            (statics initialized to 0)
.tdata      Initialized thread-local      Read + Write (per-thread)
            storage
.tbss       Zero-initialized thread-local Read + Write (per-thread)
            storage
```

### Rust-Specific Sections

```
.rmeta      Rust metadata (in rlib archives)
.rustc      Rust metadata (in dylibs)
```

The metadata section contains serialized information about the crate's types,
traits, and function signatures. This is what `rustc` reads when you
`use some_crate;` -- it doesn't re-parse source files.

## 10.2 Where Things Live

### Functions

All compiled functions go in `.text`. This includes:
- Your functions
- Monomorphized generic instantiations
- Drop glue (`drop_in_place::<T>`)
- Vtable shims
- Closure bodies
- Async state machine `poll` functions
- Standard library functions (if statically linked)

### Constants and Statics

```rust
const X: u32 = 42;            // Inlined at use sites, or in .rodata
static Y: u32 = 42;           // .data (mutable) or .rodata (if never mutated)
static mut Z: u32 = 0;        // .bss (zero-initialized)
static W: Mutex<Vec<u8>>      // .data (complex initialization via
    = Mutex::new(Vec::new()); //  const evaluation)
```

**`const` vs `static`**: `const` values are conceptually inlined -- the
compiler may duplicate them at each use site. `static` values have a single
address in memory.

### String Literals

String literals go in `.rodata`:

```rust
let s = "hello world";  // "hello world" is in .rodata
                         // s is a &str (fat pointer) on the stack
```

### Vtables

Vtables (Chapter 3) live in `.rodata` -- they're read-only static data
containing function pointers and metadata.

## 10.3 Thread-Local Storage

`thread_local!` and `#[thread_local]` variables use the platform's TLS
mechanism:

```rust
thread_local! {
    static COUNTER: Cell<u32> = Cell::new(0);
}
```

The underlying implementation depends on the target:

| TLS Model | Use Case | Mechanism |
|-----------|----------|-----------|
| General Dynamic | Shared libraries | Call `__tls_get_addr` |
| Local Dynamic | Multiple TLS vars in same module | One call + offsets |
| Initial Exec | Main executable | Fixed offset from TP register |
| Local Exec | Main executable (fastest) | Direct TP offset |

The `thread_local!` macro in the standard library wraps the platform-specific
details and provides lazy initialization. On targets without native TLS
support, rustc generates a *thread-local shim* function that provides access.

## 10.4 The Stack

Rust functions use the system stack. Each function call creates a *stack frame*
containing:

```
High addresses
  ┌──────────────────────┐
  │ Return address        │ (pushed by call instruction)
  │ Saved frame pointer   │ (if frame pointer is used)
  │ Saved callee-saved    │ (registers the function must preserve)
  │   registers           │
  │ Local variables       │ (including temporaries and spills)
  │ Drop flags            │ (if needed for conditional drops)
  │ Outgoing arguments    │ (for calls this function makes)
  └──────────────────────┘
Low addresses (stack grows down)
```

Stack frame sizes are computed at compile time. The compiler allocates space
for all local variables, temporaries, and spill slots in one `sub rsp, N`
instruction at function entry.

### Stack Overflow

Rust checks for stack overflow using guard pages:

- The OS maps a guard page at the bottom of each thread's stack
- If a function's stack frame extends into the guard page, a segfault occurs
- Rust's runtime catches this and prints a "thread has overflowed its stack"
  message instead of crashing silently

The default stack size is 8MB on most platforms (2MB on some). It can be
configured with `std::thread::Builder::stack_size()`.

## 10.5 The Heap

Rust uses the system allocator (or a custom `#[global_allocator]`) for heap
allocation. Heap-allocated types include:

- `Box<T>`: single heap allocation of `size_of::<T>()` bytes
- `Vec<T>`: contiguous buffer, grows by doubling
- `String`: `Vec<u8>` internally
- `HashMap<K, V>`: hash table with Robin Hood probing (hashbrown)
- `Arc<T>`: reference-counted heap allocation with atomic counters

All heap allocations go through the `GlobalAlloc` trait:

```rust
pub unsafe trait GlobalAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8;
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout);
    // ...
}
```

The `Layout` specifies size and alignment -- the same layout information from
Chapter 1.

## 10.6 Panic Handling

Rust supports two panic strategies:

### `panic = "unwind"` (default)

Uses platform unwinding mechanisms (DWARF `.eh_frame` on Unix, SEH on Windows):

1. When a panic occurs, the runtime walks the call stack
2. At each frame, it runs *landing pads* (cleanup code) for drop glue
3. Each frame's destructors execute (in reverse order)
4. If a `catch_unwind` boundary is reached, the panic is caught
5. Otherwise, the thread terminates

The compiler generates unwind tables in the `.eh_frame` section mapping
program counter ranges to cleanup actions. These tables add to binary size
even if panics never occur.

### `panic = "abort"`

The process immediately aborts on panic. No unwinding, no destructors, no
cleanup. Benefits:
- Smaller binary (no unwind tables)
- Slightly faster (no need to maintain unwind invariants)
- Simpler codegen

## 10.7 Static Linking vs Dynamic Linking

By default, Rust statically links everything except libc:

```
your_binary:
  ├── your code (.text)
  ├── std library code (.text)     ← statically linked
  ├── core library code (.text)    ← statically linked
  ├── alloc library code (.text)   ← statically linked
  ├── dependency crate code (.text)← statically linked
  └── dynamically linked: libc, libpthread, libm, etc.
```

This is why Rust binaries are self-contained but can be larger than C binaries
that dynamically link to shared libraries.

You can request dynamic linking of the standard library with
`-C prefer-dynamic`, but this requires the Rust standard library `.so`/`.dylib`
to be present on the target system.

## 10.8 Practical Implications

- **Strip your release binaries.** Debug symbols and unwind tables can be
  large. Use `strip = true` in `Cargo.toml`'s `[profile.release]`.

- **`panic = "abort"` reduces binary size** significantly if you don't need
  catch_unwind. Add to `[profile.release]` in `Cargo.toml`.

- **Watch stack usage in deeply recursive or async code.** Each stack frame
  consumes space, and large local variables make frames bigger. Async futures
  are stored inline (Chapter 5), not on the stack, so deeply nested async
  code doesn't overflow the stack -- it overflows the heap instead.

- **TLS has overhead.** Accessing a `thread_local!` variable requires at
  least one extra indirection. In hot loops, consider caching the value in
  a local.

---

# Appendix A: Tools for Inspecting Internals

## A.1 Layout Inspection

### `std::mem::size_of` / `std::mem::align_of`

```rust
println!("Size: {}", std::mem::size_of::<MyType>());
println!("Align: {}", std::mem::align_of::<MyType>());
```

### `#[rustc_layout]` attribute (nightly)

Add `#![feature(rustc_attrs)]` and annotate a type:

```rust
#[rustc_layout(debug)]
struct MyType { ... }
```

The compiler prints the full layout at compile time.

### `-Zprint-type-sizes` (nightly)

```bash
RUSTFLAGS="-Zprint-type-sizes" cargo build
```

Prints the size of every type, including enum variant sizes and padding:

```
print-type-size type: `MyEnum`: 24 bytes, alignment: 8 bytes
print-type-size     discriminant: 1 bytes
print-type-size     variant `A`: 23 bytes
print-type-size         padding: 7 bytes
print-type-size         field `.0`: 16 bytes, alignment: 8 bytes
print-type-size     variant `B`: 7 bytes
print-type-size         field `.0`: 4 bytes
print-type-size         field `.1`: 1 bytes
print-type-size         padding: 2 bytes
```

## A.2 Assembly and MIR Inspection

### Compiler Explorer (godbolt.org)

Paste Rust code and see the generated assembly, MIR, LLVM IR, or even the
AST/HIR/MIR.

### `cargo-show-asm`

```bash
cargo install cargo-show-asm
cargo asm my_crate::my_function
```

### `--emit=mir`

```bash
rustc --emit=mir my_file.rs
```

Outputs the MIR, which shows drop elaboration, coroutine transforms, and
other intermediate representations.

### `--emit=llvm-ir`

```bash
rustc --emit=llvm-ir my_file.rs
```

Shows the LLVM IR, which is closer to what LLVM optimizes and generates
machine code from.

## A.3 Binary Inspection

### `nm` (symbol listing)

```bash
nm -C target/release/my_binary    # -C demangles C++ style
nm target/release/my_binary | rustfilt  # Rust-specific demangling
```

### `objdump` (disassembly)

```bash
objdump -d target/release/my_binary | rustfilt
```

### `cargo-bloat` (binary size analysis)

```bash
cargo install cargo-bloat
cargo bloat --release
cargo bloat --release --crates  # per-crate breakdown
```

### `twiggy` (binary size profiling)

```bash
cargo install twiggy
twiggy top target/release/my_binary
twiggy dominators target/release/my_binary
```

## A.4 Runtime Inspection

### `std::mem::discriminant`

```rust
let x: Option<u32> = Some(42);
println!("{:?}", std::mem::discriminant(&x));
```

### Pointer inspection

```rust
let x = 42u32;
let p = &x as *const u32;
println!("Address: {:p}", p);
println!("Address: {:#x}", p as usize);
```

### Miri (runtime UB detection)

```bash
cargo +nightly miri run
cargo +nightly miri test
```

Miri interprets MIR directly and catches undefined behavior, including layout
violations, invalid discriminants, and dangling pointers.

---

# Chapter 11: Tutorials

This chapter is a hands-on guide. Each section walks you through a concrete task
involving the Rust compiler -- from building it, to modifying it, to building
tools on top of it.

---

## 11.1 Building the Rust Compiler from Source

### Why Build Rustc?

You need to build rustc from source if you want to:
- Modify the compiler or standard library
- Test a bug fix or new feature
- Use a custom target not in the official distribution
- Experiment with compiler internals

### Prerequisites

```bash
# You need:
# - Python 3
# - A C/C++ compiler (gcc, clang, or MSVC)
# - cmake, ninja (for LLVM)
# - git
# - ~30GB disk space (LLVM is large)
# - ~8GB RAM minimum (16GB+ recommended)

# On Debian/Ubuntu:
sudo apt install build-essential python3 cmake ninja-build curl git

# On macOS:
xcode-select --install
brew install cmake ninja python3
```

### Step 1: Clone the Repository

```bash
git clone https://github.com/rust-lang/rust.git
cd rust
```

### Step 2: Configure with `./x setup`

The interactive setup creates a `bootstrap.toml` tailored to your use case:

```bash
./x setup
```

It will ask what you're working on:

```
Welcome to the Rust project! What do you want to do with x.py?

a) library: Contribute to the standard library
b) compiler: Contribute to the compiler itself
c) codegen: Contribute to the compiler, and target LLVM or GCC
d) tools: Contribute to tools which depend on compiler internals
e) dist: Install Rust from source
```

Pick the one that matches your intent. For most of this chapter, choose
**b) compiler** or **a) library**.

### Step 3: Understanding the Bootstrap Stages

Rust compiles itself. This requires a *bootstrap* process with three stages:

```
Stage 0:  A pre-built beta compiler (downloaded automatically)
          ↓ compiles your source code
Stage 1:  First compiler built from YOUR code, using Stage 0's std
          ↓ compiles the standard library
Stage 1 + std:  Your compiler with your standard library
          ↓ compiles itself again (optional, for verification)
Stage 2:  The "real" compiler -- built by Stage 1, fully self-hosted
```

**For development, Stage 1 is almost always sufficient.** Stage 2 is for
distribution and verification.

### Step 4: Build

```bash
# Build Stage 1 compiler + standard library (recommended for development)
./x build library

# This takes 10-30 minutes the first time (mostly LLVM).
# Subsequent builds are incremental and much faster.
```

The build artifacts land in `build/host/stage1/`.

### Speed Tips

**Download pre-built LLVM** (saves 10-20 minutes):

```toml
# bootstrap.toml
[llvm]
download-ci-llvm = true   # Use pre-built LLVM from CI
```

**Download pre-built rustc** (only rebuild what you changed):

```toml
# bootstrap.toml
[rust]
download-rustc = "if-unchanged"   # Only rebuild if compiler/ changed
```

**Use incremental compilation**:

```toml
# bootstrap.toml
[rust]
incremental = true
```

**Minimal bootstrap.toml for fast compiler development**:

```toml
# bootstrap.toml -- fast iteration on compiler changes
[llvm]
download-ci-llvm = true

[rust]
download-rustc = "if-unchanged"
incremental = true
lld = true                  # Faster linking

[build]
build-dir = "build"
```

### Step 5: Verify Your Build

```bash
# Check that your compiler works:
build/host/stage1/bin/rustc --version
# rustc 1.XX.0-dev

# Compile a test program:
echo 'fn main() { println!("Hello from custom rustc!"); }' > /tmp/test.rs
build/host/stage1/bin/rustc /tmp/test.rs -o /tmp/test
/tmp/test
```

### Running Tests

```bash
# Run the full test suite (takes a while):
./x test

# Run tests for a specific compiler crate:
./x test compiler/rustc_mir_transform

# Run a specific test file:
./x test tests/ui/borrowck/borrowck-move-out.rs

# Run only the UI tests:
./x test tests/ui

# Check that everything compiles without running tests:
./x check
```

---

## 11.2 Registering Your Custom Compiler with Rustup

Once you've built the compiler, you don't want to type
`build/host/stage1/bin/rustc` every time. Rustup can manage your custom build
as a named toolchain.

### Automatic Linking

When you run `./x build library`, the bootstrap system automatically attempts
to register your Stage 1 build with rustup as the `stage1` toolchain. You'll
see:

```
Added `stage1` rustup toolchain; try `cargo +stage1 build` on a separate
rust project to run a newly-built toolchain
```

### Manual Linking

If automatic linking didn't work, or you want a custom name:

```bash
# Link Stage 1:
rustup toolchain link mystage1 build/host/stage1

# Link Stage 2 (if you built it):
rustup toolchain link mystage2 build/host/stage2

# Verify:
rustup toolchain list
# stable-x86_64-unknown-linux-gnu (default)
# nightly-x86_64-unknown-linux-gnu
# mystage1
# mystage2
```

### Using Your Custom Toolchain

```bash
# With cargo (the +toolchain syntax):
cargo +mystage1 build
cargo +mystage1 test
cargo +mystage1 check

# With rustc directly:
rustc +mystage1 my_file.rs

# Check the version:
rustc +mystage1 -vV
# rustc 1.XX.0-dev
# binary: rustc
# commit-hash: unknown
# host: x86_64-unknown-linux-gnu
# release: 1.XX.0-dev
```

### Setting as Default for a Project

```bash
# Set your custom toolchain as default for a specific directory:
cd my-project/
rustup override set mystage1

# Now `cargo build` in this directory uses your custom compiler.
# To undo:
rustup override unset
```

### The Toolchain Directory Structure

Rustup expects this layout (which `./x build` creates automatically):

```
build/host/stage1/
├── bin/
│   └── rustc              # The compiler binary
├── lib/
│   ├── librustc_driver-*.so    # Compiler shared libraries
│   ├── libstd-*.so             # Standard library
│   └── rustlib/
│       └── x86_64-unknown-linux-gnu/
│           └── lib/
│               ├── libcore-*.rlib
│               ├── libstd-*.rlib
│               ├── liballoc-*.rlib
│               └── ...         # All standard library crates
```

### Rebuilding After Changes

After modifying the compiler source:

```bash
./x build library   # Rebuild
# Your rustup link still points to the same directory,
# so `cargo +mystage1 build` immediately uses the new version.
# No need to re-link.
```

---

## 11.3 Creating a Custom Target

Rust's target system is fully extensible. You can define entirely new platforms
by writing a JSON target specification file.

### Step 1: Start from an Existing Target

The easiest way to create a custom target is to export an existing one and
modify it:

```bash
# Export an existing target spec as JSON:
rustc +nightly -Z unstable-options \
    --target=x86_64-unknown-linux-gnu \
    --print target-spec-json > my-custom-target.json
```

This produces a JSON file with every field the compiler knows about.

### Step 2: Understand the Key Fields

Here's an annotated minimal target spec:

```json
{
    "llvm-target": "x86_64-unknown-none",
    "arch": "x86_64",
    "data-layout": "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128",
    "pointer-width": 64,
    "target-endian": "little",
    "target-os": "none",
    "target-env": "",
    "target-vendor": "unknown",

    "linker-flavor": "gnu-lld",
    "linker": "rust-lld",

    "executables": true,
    "panic-strategy": "abort",
    "disable-redzone": true,
    "features": "-mmx,-sse,+soft-float"
}
```

**Required fields:**

| Field | Meaning |
|-------|---------|
| `llvm-target` | The LLVM target triple |
| `arch` | Architecture: `x86_64`, `aarch64`, `riscv64`, `arm`, `wasm32`, etc. |
| `data-layout` | LLVM data layout string (get this from LLVM docs or an existing target) |
| `pointer-width` | 16, 32, or 64 |

**Common optional fields:**

| Field | Default | Meaning |
|-------|---------|---------|
| `target-os` | `"none"` | OS name (`linux`, `windows`, `macos`, `none`) |
| `target-env` | `""` | Environment (`gnu`, `musl`, `msvc`) |
| `target-vendor` | `"unknown"` | Vendor name |
| `target-family` | `[]` | Family: `["unix"]`, `["windows"]`, or `[]` |
| `linker` | platform default | Path to linker |
| `linker-flavor` | platform default | `gnu-cc`, `gnu-lld`, `msvc-lld`, `em-cc`, etc. |
| `panic-strategy` | `"unwind"` | `"unwind"` or `"abort"` |
| `executables` | `false` | Whether the target can produce executables |
| `dynamic-linking` | `false` | Whether dynamic libraries are supported |
| `relocation-model` | `"pic"` | `"static"`, `"pic"`, `"dynamic-no-pic"` |
| `code-model` | `"small"` | LLVM code model |
| `tls-model` | `"general-dynamic"` | Thread-local storage model |
| `disable-redzone` | `false` | Important for kernel/embedded code |
| `features` | `""` | CPU features to enable/disable |
| `cpu` | `"generic"` | Target CPU for LLVM |
| `max-atomic-width` | 0 | Maximum atomic operation width in bits |
| `position-independent-executables` | `false` | PIE support |
| `has-thread-local` | `false` | `#[thread_local]` attribute support |
| `pre-link-args` | `{}` | Arguments to pass before user objects |
| `post-link-args` | `{}` | Arguments to pass after user objects |

### Step 3: Use Your Custom Target

```bash
# Compile with your custom target:
rustc +nightly -Z unstable-options \
    --target my-custom-target.json \
    my_file.rs

# Or with cargo (place the JSON in the project root):
cargo +nightly build \
    -Z build-std=core,alloc \
    --target my-custom-target.json
```

Note: Custom targets require `-Z build-std` because there are no pre-built
standard library artifacts for your target.

### Step 4: Set Up RUST_TARGET_PATH (Optional)

Instead of specifying the full path each time, you can put target specs in
a directory:

```bash
export RUST_TARGET_PATH=/home/user/my-targets/
# Now you can use just the name (without .json):
rustc +nightly --target my-custom-target my_file.rs
```

The compiler searches for `$RUST_TARGET_PATH/my-custom-target.json`.

### Example: A Bare-Metal x86_64 Kernel Target

```json
{
    "llvm-target": "x86_64-unknown-none",
    "arch": "x86_64",
    "data-layout": "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128",
    "pointer-width": 64,
    "target-endian": "little",
    "target-os": "none",
    "target-env": "",
    "target-vendor": "unknown",

    "linker-flavor": "gnu-lld",
    "linker": "rust-lld",

    "executables": true,
    "panic-strategy": "abort",
    "disable-redzone": true,
    "features": "-mmx,-sse,+soft-float",

    "pre-link-args": {
        "gnu-lld": [
            "--script=linker.ld",
            "--gc-sections"
        ]
    },

    "position-independent-executables": false,
    "relocation-model": "static",
    "code-model": "kernel",
    "max-atomic-width": 64,
    "frame-pointer": "always"
}
```

Use it:

```bash
cargo +nightly build \
    -Z build-std=core,alloc \
    --target x86_64-kernel.json
```

### Example: A Custom Embedded ARM Target

```json
{
    "llvm-target": "thumbv7em-none-eabihf",
    "arch": "arm",
    "data-layout": "e-m:e-p:32:32-Fi8-i64:64-v128:64:128-a:0:32-n32-S64",
    "pointer-width": 32,
    "target-endian": "little",
    "target-os": "none",
    "target-env": "eabihf",
    "target-vendor": "unknown",

    "linker": "arm-none-eabi-gcc",
    "linker-flavor": "gnu-cc",

    "executables": true,
    "panic-strategy": "abort",
    "max-atomic-width": 32,
    "cpu": "cortex-m4",
    "features": "+vfp4,-d32,+thumb2",

    "pre-link-args": {
        "gnu-cc": ["-nostartfiles", "-Tlink.x"]
    }
}
```

### Adding a Target to the Compiler Itself

If you want your target built-in to rustc (for upstreaming), you add a Rust
file to the compiler:

1. Create `compiler/rustc_target/src/spec/targets/your_target_name.rs`:

```rust
use crate::spec::{base, Arch, Target, TargetMetadata};

pub(crate) fn target() -> Target {
    let mut base = base::linux_gnu::opts();
    base.cpu = "generic".into();
    base.max_atomic_width = Some(64);

    Target {
        llvm_target: "x86_64-unknown-linux-gnu".into(),
        metadata: TargetMetadata {
            description: Some("My custom target".into()),
            tier: Some(3),
            host_tools: Some(false),
            std: Some(true),
        },
        pointer_width: 64,
        data_layout: "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128".into(),
        arch: Arch::X86_64,
        options: base,
    }
}
```

2. Register it in `compiler/rustc_target/src/spec/mod.rs` by adding to the
   target list.

3. Rebuild the compiler: `./x build library`

---

## 11.4 Inspecting Compiler Internals Without Recompiling

You can learn a tremendous amount about what the compiler is doing without
modifying a single line of source code. These flags and tools work with
nightly rustc.

### Print Type Sizes and Layout

```bash
# Show size, alignment, and field layout of every type:
RUSTFLAGS="-Zprint-type-sizes" cargo +nightly build 2>&1 | head -50
```

Output looks like:

```
print-type-size type: `Option<Box<String>>`: 8 bytes, alignment: 8 bytes
print-type-size     variant `None`: 0 bytes
print-type-size     variant `Some`: 8 bytes
print-type-size         field `.0`: 8 bytes
print-type-size type: `MyStruct`: 24 bytes, alignment: 8 bytes
print-type-size     field `.name`: 16 bytes
print-type-size     field `.id`: 4 bytes
print-type-size     padding: 4 bytes
```

This is invaluable for finding padding waste and understanding niche
optimization (Chapter 2).

### View Intermediate Representations

```bash
# Pretty-print expanded macros:
cargo +nightly rustc -- -Zunpretty=expanded

# View the HIR (type-resolved AST):
cargo +nightly rustc -- -Zunpretty=hir

# View the HIR with type annotations:
cargo +nightly rustc -- -Zunpretty=hir,typed

# View the THIR (Typed High-level IR):
cargo +nightly rustc -- -Zunpretty=thir-tree

# View MIR (Mid-level IR):
cargo +nightly rustc -- -Zunpretty=mir

# View MIR as a control flow graph (graphviz):
cargo +nightly rustc -- -Zunpretty=mir-cfg > cfg.dot
dot -Tsvg cfg.dot -o cfg.svg
```

### Emit Specific Outputs

```bash
# Emit LLVM IR (readable text):
cargo +nightly rustc -- --emit=llvm-ir
# Output: target/debug/deps/my_crate-*.ll

# Emit assembly:
cargo +nightly rustc -- --emit=asm
# Output: target/debug/deps/my_crate-*.s

# Emit MIR to a file:
cargo +nightly rustc -- --emit=mir
# Output: target/debug/deps/my_crate-*.mir

# Emit multiple formats at once:
cargo +nightly rustc -- --emit=llvm-ir,asm,mir
```

### Dump MIR for Specific Functions

```bash
# Dump MIR for ALL functions at ALL optimization stages:
RUSTFLAGS="-Zdump-mir=all" cargo +nightly build
ls mir_dump/   # Hundreds of files

# Dump MIR only for functions containing "my_func":
RUSTFLAGS="-Zdump-mir=my_func" cargo +nightly build

# Dump MIR for a function at a specific pass:
RUSTFLAGS="-Zdump-mir='my_func & ConstProp'" cargo +nightly build

# Dump with graphviz visualization:
RUSTFLAGS="-Zdump-mir=my_func -Zdump-mir-graphviz" cargo +nightly build
dot -Tsvg mir_dump/*.dot -o mir.svg

# Change dump directory:
RUSTFLAGS="-Zdump-mir=my_func -Zdump-mir-dir=/tmp/mir" cargo +nightly build
```

### Control MIR Optimization Level

```bash
# No MIR optimizations (see unoptimized MIR):
RUSTFLAGS="-Zmir-opt-level=0" cargo +nightly build

# Default debug MIR optimizations:
RUSTFLAGS="-Zmir-opt-level=1" cargo +nightly build

# Full MIR optimizations (release-like):
RUSTFLAGS="-Zmir-opt-level=2" cargo +nightly build

# Enable or disable specific MIR passes:
RUSTFLAGS="-Zmir-enable-passes=+Inline,-ConstProp" cargo +nightly build
```

### View Monomorphization Decisions

```bash
# Print which mono items are collected:
RUSTFLAGS="-Zprint-mono-items=lazy" cargo +nightly build 2>&1 | head -30

# Dump monomorphization statistics:
RUSTFLAGS="-Zdump-mono-stats=mono-stats.txt" cargo +nightly build
cat mono-stats.txt
```

### Enable Debug Logging

The compiler uses the `tracing` crate internally. You can enable verbose
logging for any compiler module:

```bash
# Log everything (very noisy):
RUSTC_LOG=debug cargo +nightly build

# Log a specific module:
RUSTC_LOG=rustc_mir_transform=debug cargo +nightly build

# Log the borrow checker:
RUSTC_LOG=rustc_borrowck=debug cargo +nightly build

# Log type inference:
RUSTC_LOG=rustc_hir_typeck=info cargo +nightly build

# Log trait resolution:
RUSTC_LOG=rustc_trait_selection=debug cargo +nightly build

# Combine filters:
RUSTC_LOG=rustc_mir_transform::inline=debug,rustc_monomorphize=info \
    cargo +nightly build
```

### Pass Flags to LLVM

```bash
# Pass arbitrary arguments to LLVM:
RUSTFLAGS="-C llvm-args=--inline-threshold=200" cargo +nightly build

# Print LLVM optimization passes:
RUSTFLAGS="-Zprint-llvm-passes" cargo +nightly build

# Time LLVM passes:
RUSTFLAGS="-Ztime-llvm-passes" cargo +nightly build

# Generate LLVM time trace (viewable in chrome://tracing):
RUSTFLAGS="-Zllvm-time-trace" cargo +nightly build
```

### Randomize Layout (For Testing)

```bash
# Randomize struct field layout (to catch layout-dependent bugs):
RUSTFLAGS="-Zrandomize-layout" cargo +nightly build

# With a specific seed (reproducible):
RUSTFLAGS="-Zrandomize-layout -Zlayout-seed=42" cargo +nightly build
```

### Quick Reference Card

```bash
# Layout inspection:
-Zprint-type-sizes              # Print size/alignment of all types

# IR dumps:
-Zunpretty=expanded             # Expanded macros
-Zunpretty=hir,typed            # HIR with types
-Zunpretty=mir                  # MIR
--emit=llvm-ir                  # LLVM IR
--emit=asm                      # Assembly

# MIR debugging:
-Zdump-mir=<selector>           # Dump MIR to files
-Zmir-opt-level=<0-4>           # MIR optimization level
-Zmir-enable-passes=+X,-Y      # Toggle specific MIR passes
-Zvalidate-mir                  # Validate MIR after each pass

# LLVM debugging:
-C llvm-args=<args>             # Pass args to LLVM
-Zprint-llvm-passes             # Print LLVM passes
-Ztime-llvm-passes              # Time LLVM passes

# Logging:
RUSTC_LOG=<filters>             # Internal debug logging

# Other:
-Ztime-passes                   # Time each compiler pass
-Zprint-mono-items              # Print monomorphization items
-Zrandomize-layout              # Randomize struct layout
```

---

## 11.5 Modifying the Standard Library

You don't always need to modify the compiler itself. Sometimes you want to
change `core`, `alloc`, or `std`.

### Method 1: Build from Source (Full Control)

If you've already set up the compiler build (Section 11.1):

```bash
# Edit the standard library source:
vim library/std/src/collections/hash_map.rs

# Rebuild just the library (fast):
./x build library

# Your linked toolchain now has the modified std.
# Test it:
cargo +stage1 build  # Uses your modified standard library
```

### Method 2: `-Z build-std` (No Compiler Build Required)

Cargo can rebuild the standard library from source without building the whole
compiler:

```bash
# Install the rust-src component:
rustup component add rust-src --toolchain nightly

# Build your project with a recompiled std:
cargo +nightly build -Z build-std

# Build only core and alloc (for no_std targets):
cargo +nightly build -Z build-std=core,alloc --target thumbv7em-none-eabihf
```

### Patching std with `-Z build-std`

To actually modify the std source:

```bash
# Find where rustup stores the source:
rustc +nightly --print sysroot
# e.g., /home/user/.rustup/toolchains/nightly-x86_64-unknown-linux-gnu/

# The source is at:
# <sysroot>/lib/rustlib/src/rust/library/

# Edit it (you may want to copy it first):
cp -r $(rustc +nightly --print sysroot)/lib/rustlib/src/rust/library /tmp/my-std
vim /tmp/my-std/std/src/lib.rs

# Point cargo at your modified source:
# In .cargo/config.toml:
# [unstable]
# build-std = ["std"]
#
# [env]
# __CARGO_TESTS_ONLY_SRC_ROOT = "/tmp/my-std/../"
```

A simpler approach: clone the rust repo, modify `library/`, build with
`./x build library`, and use the linked toolchain.

### What You Can Do

With a modified standard library, you can:

- Add new methods to existing types
- Modify collection implementations
- Change the default allocator behavior
- Add debug instrumentation
- Prototype new APIs before upstreaming
- Test performance changes to core algorithms

### Running Standard Library Tests

```bash
# Test the standard library:
./x test library/std

# Test a specific module:
./x test library/core --test-args "num::tests"

# Test alloc:
./x test library/alloc
```

---

## 11.6 Writing a Custom Lint Pass

You can add your own compiler warnings by writing a lint pass. There are two
approaches: adding to rustc itself, or building a tool like Clippy.

### Approach 1: Adding a Lint to Clippy (Recommended)

Clippy is the standard place for application-level lints. It's easier to add
lints here than to the compiler itself.

```bash
# From the rust repo root:
cd src/tools/clippy

# Use the lint creation helper:
cargo dev new_lint --name my_custom_lint --pass late --category correctness
```

This creates a template in `clippy_lints/src/my_custom_lint.rs`:

```rust
use clippy_utils::diagnostics::span_lint;
use rustc_hir::*;
use rustc_lint::{LateContext, LateLintPass};
use rustc_session::declare_lint_pass;

declare_clippy_lint! {
    /// ### What it does
    /// Describe what this lint checks for.
    ///
    /// ### Why is this bad?
    /// Explain why the detected pattern is problematic.
    ///
    /// ### Example
    /// ```rust
    /// // Bad:
    /// let x = bad_pattern();
    ///
    /// // Good:
    /// let x = good_pattern();
    /// ```
    #[clippy::version = "1.XX.0"]
    pub MY_CUSTOM_LINT,
    correctness,
    "description of what the lint detects"
}

declare_lint_pass!(MyCustomLint => [MY_CUSTOM_LINT]);

impl<'tcx> LateLintPass<'tcx> for MyCustomLint {
    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx Expr<'_>) {
        // Your lint logic here.
        // Example: warn on any use of `unwrap()`:
        if let ExprKind::MethodCall(method, receiver, args, span) = &expr.kind {
            if method.ident.name.as_str() == "unwrap" {
                span_lint(
                    cx,
                    MY_CUSTOM_LINT,
                    *span,
                    "consider using `expect()` instead of `unwrap()`",
                );
            }
        }
    }
}
```

### Approach 2: Adding a Lint to the Compiler

For lints that belong in the compiler itself (language-level concerns):

**Step 1:** Define the lint in the appropriate module under
`compiler/rustc_lint/src/`. For example, to add a type-related lint, edit
`compiler/rustc_lint/src/types.rs`:

```rust
declare_lint! {
    /// The `my_new_lint` lint detects [something].
    ///
    /// ### Example
    ///
    /// ```rust
    /// // code that triggers the lint
    /// ```
    ///
    /// ### Explanation
    ///
    /// [Why this is worth warning about]
    pub MY_NEW_LINT,
    Warn,  // Default level: Allow, Warn, Deny, or Forbid
    "description of the lint"
}
```

**Step 2:** Create a lint pass struct and implement the appropriate trait:

```rust
// For lints that need type information (most lints):
pub struct MyNewLint;

impl_lint_pass!(MyNewLint => [MY_NEW_LINT]);

impl<'tcx> LateLintPass<'tcx> for MyNewLint {
    fn check_item(&mut self, cx: &LateContext<'tcx>, item: &'tcx hir::Item<'tcx>) {
        // Lint logic here
        // cx gives you access to type information via cx.tcx
    }
}
```

Available `check_*` methods for **late** (type-aware) lint passes:

```rust
fn check_body(&mut self, cx: &LateContext<'tcx>, body: &'tcx Body<'tcx>);
fn check_crate(&mut self, cx: &LateContext<'tcx>);
fn check_item(&mut self, cx: &LateContext<'tcx>, item: &'tcx Item<'tcx>);
fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>);
fn check_fn(&mut self, cx: &LateContext<'tcx>, kind: FnKind<'tcx>, ...);
fn check_stmt(&mut self, cx: &LateContext<'tcx>, stmt: &'tcx Stmt<'tcx>);
fn check_pat(&mut self, cx: &LateContext<'tcx>, pat: &'tcx Pat<'tcx>);
fn check_ty(&mut self, cx: &LateContext<'tcx>, ty: &'tcx hir::Ty<'tcx>);
fn check_struct_def(&mut self, cx: &LateContext<'tcx>, ...);
fn check_variant(&mut self, cx: &LateContext<'tcx>, ...);
fn check_impl_item(&mut self, cx: &LateContext<'tcx>, ...);
fn check_trait_item(&mut self, cx: &LateContext<'tcx>, ...);
// ... and more
```

For **early** (AST-level, before type checking) lint passes, use
`EarlyLintPass` with similar `check_*` methods that take AST types instead
of HIR types.

**Step 3:** Register the pass in `compiler/rustc_lint/src/lib.rs`:

Add your pass to the appropriate combined pass macro:

```rust
late_lint_methods!(
    declare_combined_late_lint_pass,
    [
        BuiltinCombinedModuleLateLintPass,
        [
            // ... existing passes ...
            MyNewLint: MyNewLint,     // Add your pass here
        ]
    ]
);
```

**Step 4:** Rebuild and test:

```bash
./x build library
./x test tests/ui/lint/my_new_lint.rs
```

### Lint Levels

When declaring a lint, you choose its default severity:

| Level | Meaning |
|-------|---------|
| `Allow` | Off by default, user must opt-in with `#[warn(my_lint)]` |
| `Warn` | On by default, produces a warning |
| `Deny` | On by default, produces a hard error |
| `Forbid` | Always an error, cannot be suppressed |

Users control lint levels with:

```rust
#[allow(my_lint)]        // Suppress
#[warn(my_lint)]         // Show warning
#[deny(my_lint)]         // Make it an error
#[forbid(my_lint)]       // Error, can't be overridden
```

---

## 11.7 Building a Tool on Top of rustc (Like Clippy or Miri)

The Rust compiler is designed to be used as a library. Tools like Clippy,
Miri, and rust-analyzer demonstrate this. Here's how to build your own.

### The Architecture

Your tool is a Rust binary that:

1. Links to `rustc_driver` (the compiler's main entry point)
2. Implements the `Callbacks` trait to hook into compilation
3. Calls `rustc_driver::run_compiler()` with your callbacks

```
Your Tool Binary
    │
    ├── main() parses args
    ├── Creates MyCallbacks struct
    └── Calls rustc_driver::run_compiler(args, &mut callbacks)
            │
            ├── Compiler parses code
            ├── Calls callbacks.config()         ← you configure here
            ├── Compiler expands macros
            ├── Calls callbacks.after_expansion() ← you can inspect AST
            ├── Compiler type-checks
            ├── Calls callbacks.after_analysis()  ← you get full TyCtxt
            │   └── Your tool does its work here
            └── Compiler generates code (or stops if you say so)
```

### The Callbacks Trait

From `compiler/rustc_driver_impl/src/lib.rs`:

```rust
pub trait Callbacks {
    /// Called before creating the compiler. Configure it here.
    fn config(&mut self, config: &mut interface::Config) {}

    /// Called after parsing the crate root (submodules not yet parsed).
    fn after_crate_root_parsing(
        &mut self,
        compiler: &interface::Compiler,
        krate: &mut ast::Crate,
    ) -> Compilation {
        Compilation::Continue
    }

    /// Called after macro expansion.
    fn after_expansion<'tcx>(
        &mut self,
        compiler: &interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> Compilation {
        Compilation::Continue
    }

    /// Called after type checking and analysis. Most tools hook in here.
    fn after_analysis<'tcx>(
        &mut self,
        compiler: &interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> Compilation {
        Compilation::Continue
    }
}
```

Return `Compilation::Continue` to let the compiler continue to codegen, or
`Compilation::Stop` to halt (like Miri does, since it interprets rather than
compiles).

### Example: A Minimal Analysis Tool

```rust
// my_tool/src/main.rs
#![feature(rustc_private)]

extern crate rustc_driver;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_hir;

use rustc_driver::Callbacks;
use rustc_interface::interface;
use rustc_middle::ty::TyCtxt;

struct MyTool;

impl Callbacks for MyTool {
    fn after_analysis<'tcx>(
        &mut self,
        _compiler: &interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> rustc_driver::Compilation {
        // Walk all items in the crate
        for item_id in tcx.hir_free_items() {
            let item = tcx.hir_item(item_id);
            if let rustc_hir::ItemKind::Fn { .. } = item.kind {
                let name = item.ident.name;
                let def_id = item.owner_id.def_id;
                let ty = tcx.type_of(def_id).skip_binder();
                println!("Function: {} with type: {:?}", name, ty);
            }
        }

        rustc_driver::Compilation::Continue
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut callbacks = MyTool;
    rustc_driver::run_compiler(&args, &mut callbacks);
}
```

### Example: Registering Custom Lints (Like Clippy)

```rust
struct MyLinter;

impl Callbacks for MyLinter {
    fn config(&mut self, config: &mut interface::Config) {
        // Register custom lints at configuration time
        config.register_lints = Some(Box::new(|_sess, lint_store| {
            lint_store.register_lints(&[&MY_CUSTOM_LINT]);
            lint_store.register_late_pass(|_tcx| {
                Box::new(MyCustomLintPass)
            });
        }));
    }
}
```

### Example: A Custom Interpreter (Like Miri)

```rust
struct MyInterpreter {
    // configuration
}

impl Callbacks for MyInterpreter {
    fn config(&mut self, config: &mut interface::Config) {
        // Use a dummy codegen backend -- we won't generate code
        config.make_codegen_backend = Some(Box::new(|_, _| {
            Box::new(DummyCodegenBackend)
        }));
    }

    fn after_analysis<'tcx>(
        &mut self,
        _compiler: &interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> rustc_driver::Compilation {
        // Find the entry point
        let (entry_def_id, _) = tcx.entry_fn(()).unwrap();

        // Get the MIR for the entry function
        let mir = tcx.optimized_mir(entry_def_id);

        // Interpret the MIR (your custom logic here)
        interpret_mir(tcx, mir);

        // Don't continue to codegen
        rustc_driver::Compilation::Stop
    }
}
```

### What `TyCtxt` Gives You

The `TyCtxt<'tcx>` handle (short for "type context") is your gateway to
everything the compiler knows. Through it you can:

```rust
fn explore(tcx: TyCtxt<'_>) {
    // Get the type of any definition:
    let ty = tcx.type_of(def_id);

    // Get the MIR for a function:
    let mir = tcx.optimized_mir(def_id);

    // Walk the HIR:
    for item_id in tcx.hir_free_items() { /* ... */ }

    // Resolve trait implementations:
    let impls = tcx.all_impls(trait_def_id);

    // Query layout:
    let layout = tcx.layout_of(param_env_and_ty);

    // Get the crate's entire type tree, call graph, etc.
}
```

### Building Your Tool

Your `Cargo.toml` needs to reference rustc's crates:

```toml
[package]
name = "my-tool"

[dependencies]
# These come from the nightly sysroot, not crates.io
# You need to build with the nightly toolchain
```

Build with:

```bash
# Point to the sysroot so cargo can find rustc crates:
cargo +nightly build
```

You'll also need `#![feature(rustc_private)]` to use the compiler's internal
crates.

---

## 11.8 Debugging MIR Transformations

MIR (Mid-level Intermediate Representation) is where most of the compiler's
interesting work happens: borrow checking, optimization, and codegen
preparation. Here's how to see exactly what each pass does.

### Viewing MIR Before and After a Specific Pass

```bash
# Dump MIR for function `process` before and after the Inline pass:
RUSTFLAGS="-Zdump-mir='process & Inline'" cargo +nightly build

# The dump directory will contain files like:
# mir_dump/my_crate.process.003-000.Inline.before.mir
# mir_dump/my_crate.process.003-000.Inline.after.mir
```

Compare them:

```bash
diff mir_dump/*.Inline.before.mir mir_dump/*.Inline.after.mir
```

### Validating MIR Correctness

```bash
# Validate MIR after every transformation (catches compiler bugs):
RUSTFLAGS="-Zvalidate-mir" cargo +nightly build

# Even more aggressive: lint MIR for common mistakes:
RUSTFLAGS="-Zlint-mir" cargo +nightly build
```

### Understanding MIR Syntax

A MIR dump looks like this:

```
fn process(_1: &[u32]) -> u32 {
    debug input => _1;
    let mut _0: u32;         // return place
    let _2: u32;
    let mut _3: usize;

    bb0: {
        _3 = Len((*_1));    // Get slice length
        _2 = (*_1)[_3];     // Index into slice
        _0 = Add(_2, const 1_u32);  // Add 1
        return;
    }
}
```

Key elements:
- `_0` is always the return place
- `_1`, `_2`, ... are local variables
- `bb0`, `bb1`, ... are basic blocks
- Statements end with `;`
- The last statement in a block is a *terminator* (return, goto, call, etc.)

### Bisecting MIR Optimization Passes

If an optimization introduces a bug, you can binary-search for it:

```bash
# Only run the first N MIR optimization passes:
RUSTFLAGS="-Zmir-opt-bisect-limit=10" cargo +nightly build
# Try different values of N to find which pass introduces the bug.
```

### A Practical Debugging Workflow

Suppose a function produces wrong results at optimization level 2 but works at
level 0:

```bash
# Step 1: Confirm it works at opt-level 0
RUSTFLAGS="-Zmir-opt-level=0" cargo +nightly test

# Step 2: Confirm it fails at opt-level 2
RUSTFLAGS="-Zmir-opt-level=2" cargo +nightly test

# Step 3: Dump the MIR for the broken function at both levels
RUSTFLAGS="-Zmir-opt-level=0 -Zdump-mir=broken_function" \
    cargo +nightly build
mv mir_dump mir_dump_opt0

RUSTFLAGS="-Zmir-opt-level=2 -Zdump-mir=broken_function" \
    cargo +nightly build
mv mir_dump mir_dump_opt2

# Step 4: Diff the final MIR
diff mir_dump_opt0/*after.mir mir_dump_opt2/*after.mir

# Step 5: Find which pass introduced the difference
RUSTFLAGS="-Zmir-opt-bisect-limit=5 -Zdump-mir=broken_function" \
    cargo +nightly build
# Adjust the limit until you find the culprit pass
```

### NLL and Borrow Checker Debugging

```bash
# Dump NLL (Non-Lexical Lifetime) analysis facts:
RUSTFLAGS="-Znll-facts" cargo +nightly build
ls nll-facts/

# Change the dump directory:
RUSTFLAGS="-Znll-facts -Znll-facts-dir=/tmp/nll" cargo +nightly build

# Use the Polonius borrow checker (experimental alternative):
RUSTFLAGS="-Zpolonius=next" cargo +nightly build
```

### Constant Evaluation Debugging

```bash
# Get backtraces from compile-time function evaluation:
RUSTC_CTFE_BACKTRACE=immediate cargo +nightly build

# This shows where const-eval panics or hits errors,
# useful for debugging const fn or const generics issues.
```

---

## 11.9 Profiling the Compiler Itself

When compilation is slow, you can profile the compiler to find bottlenecks.

### Time Each Compiler Pass

```bash
# Print time spent in each pass:
RUSTFLAGS="-Ztime-passes" cargo +nightly build

# Output (example):
#   time:   0.012; rss:   67MB   parse_crate
#   time:   0.108; rss:  120MB   expand_crate
#   time:   0.453; rss:  208MB   type_check_crate
#   time:   1.204; rss:  356MB   LLVM_passes
#   time:   0.892; rss:  356MB   link_crate
```

### JSON Format (For Tooling)

```bash
RUSTFLAGS="-Ztime-passes -Ztime-passes-format=json" cargo +nightly build 2> passes.json
```

### Self-Profiling (Detailed)

The self-profiler records fine-grained events:

```bash
# Generate profiling data:
RUSTFLAGS="-Zself-profile=my_profile" cargo +nightly build

# This creates:
#   my_profile.events
#   my_profile.string_data
#   my_profile.string_index

# Analyze with measureme tools:
cargo install measureme

# Summary of time spent:
summarize my_profile

# Generate a Chrome-compatible trace:
crox my_profile
# Open chrome://tracing and load the generated JSON

# Flamegraph:
flamegraph my_profile
```

### Profile with Hardware Counters

```bash
# Count instructions instead of wall time (more deterministic):
RUSTFLAGS="-Zself-profile=prof -Zself-profile-counter=instructions:u" \
    cargo +nightly build
```

### LLVM Time Trace

```bash
# Generate LLVM's own time trace (per-function optimization time):
RUSTFLAGS="-Zllvm-time-trace" cargo +nightly build

# Look for chrome_profiler.json in the output directory
# Open it in chrome://tracing
```

### Macro Expansion Statistics

```bash
# See which macros expand the most:
RUSTFLAGS="-Zmacro-stats" cargo +nightly build

# Output includes expansion counts and sizes per macro
```

### Print Codegen Statistics

```bash
# Monomorphization statistics:
RUSTFLAGS="-Zprint-mono-items=lazy" cargo +nightly build 2>&1 | \
    sort | uniq -c | sort -rn | head -20

# Codegen unit information:
RUSTFLAGS="-Zprint-codegen-stats" cargo +nightly build
```

### Input Statistics

```bash
# How large is your crate's AST/HIR?
RUSTFLAGS="-Zinput-stats" cargo +nightly build
```

### Incremental Compilation Analysis

```bash
# See what's being reused and what's rebuilt:
RUSTFLAGS="-Zincremental-info" cargo +nightly build

# Verify incremental compilation hashes:
RUSTFLAGS="-Zincremental-verify-ich" cargo +nightly build

# Dump the dependency graph:
RUSTFLAGS="-Zdump-dep-graph" cargo +nightly build
# Produces /tmp/dep_graph.gv -- view with graphviz
```

### A Practical Profiling Workflow

```bash
# 1. Get a high-level picture:
RUSTFLAGS="-Ztime-passes" cargo +nightly build 2>&1 | tail -20

# 2. If LLVM is slow, find which functions:
RUSTFLAGS="-Zllvm-time-trace" cargo +nightly build

# 3. If type-checking is slow, profile queries:
RUSTFLAGS="-Zself-profile=prof" cargo +nightly build
summarize prof | head -30

# 4. If monomorphization is slow, check for explosion:
RUSTFLAGS="-Zdump-mono-stats=mono.txt -Zprint-mono-items=lazy" \
    cargo +nightly build
sort -t$'\t' -k2 -rn mono.txt | head -20

# 5. If macros are slow:
RUSTFLAGS="-Zmacro-stats" cargo +nightly build
```

---

# Afterword

This book covered the implementation details of rustc that affect how you write
Rust code. To summarize the key themes:

1. **The compiler optimizes layout aggressively.** Struct fields are reordered,
   enum discriminants are hidden in niches, and ZSTs are erased entirely. Trust
   the compiler -- but verify with `size_of` and `-Zprint-type-sizes`.

2. **Dynamic dispatch has a known, fixed cost.** One vtable load, one indirect
   call. The vtable layout is simple and predictable: three metadata entries
   followed by method pointers.

3. **Closures and async are syntactic transformations.** Closures become
   structs. Async functions become enum state machines. Understanding this
   lets you reason about their size and performance.

4. **Drop order is deterministic.** Fields forward, locals backward. Drop flags
   handle conditional cases with minimal overhead.

5. **Monomorphization trades compile time and binary size for runtime speed.**
   Use `dyn Trait` when you want to make the opposite trade.

6. **The Rust ABI is unstable but predictable.** Small types fit in registers.
   Large types get pointer-indirected. The boundary is roughly "two machine
   words."

None of this is guaranteed by any specification. But all of it is how the
compiler actually works, and understanding it makes you a better Rust
programmer.

---

*Generated from analysis of the rustc source code (commit tree as of March 2026).*
*Source references point to `compiler/rustc_abi/`, `compiler/rustc_middle/`,
`compiler/rustc_mir_transform/`, `compiler/rustc_codegen_ssa/`,
`compiler/rustc_target/`, `compiler/rustc_monomorphize/`, and
`compiler/rustc_symbol_mangling/`.*
