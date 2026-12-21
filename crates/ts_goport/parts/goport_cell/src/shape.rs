//! Shapes: the layout of a Rust type as data, so that one function can read,
//! write, make, copy and free the values of all types.
//!
//! The language server protocol and the API have about 900 message types.
//! One JSON reader and one writer for each of them was 0.9 MB of machine
//! code. With shapes, a type is a static table (field name, offset, shape of
//! the field), and the JSON reader and writer are one function each
//! (`goport_util::frontend::json_shape`).
//!
//! - [`Shape`] describes a type. Only this module can make one.
//! - [`Shaped`] gives the shape of a type. The macros [`shape_struct!`],
//!   [`shape_newtype!`] and [`shape_custom!`] implement it; `Option`, `Vec`,
//!   `Box`, `String` and the number types have it here.
//! - [`Ref`] and [`Mut`] are `&T` and `&mut T` with the type as data. `view`
//!   gives the parts of the value with their real types. All of it is safe.
//! - [`Owned`] is a `Box<dyn Any>` that needs no code for the type in it.
//!
//! Why this is sound: a `Ref`, a `Mut` or an `Owned` is made only from a real
//! `T: Shaped`, so its pointer and its shape always fit. A part of a value is
//! reached by an offset that `offset_of!` gave, and its shape is that of the
//! declared field type (the closure in `shape_struct!` checks it). The layout
//! of `Option` and `Vec` is not known, so their shapes hold small typed
//! functions. These are equal machine code for most types, so the linker
//! keeps few of them.

// PERF: the tables are read-only data, so they use thin pointers: a `Field`
// is 24 bytes and a `Shape` 40 bytes (12 and 24 on wasm32).
#![allow(clippy::cast_possible_truncation)]

use std::alloc::{Layout, alloc, dealloc, handle_alloc_error, realloc};
use std::any::TypeId;
use std::borrow::Cow;
use std::marker::PhantomData;
use std::mem::{ManuallyDrop, MaybeUninit};
use std::ops::Deref;
use std::ptr::NonNull;

/// A pointer to a value whose type only the shape knows.
type Raw = NonNull<u8>;

/// The text format that the crate above reads and writes (JSON).
pub trait Format: Sized + 'static {
    /// Where values are written.
    type Out;
    /// Where values are read from.
    type In<'a>;
    type Error: 'static;
    /// What the format knows about a struct besides its fields.
    type Rules: Sync + ?Sized + 'static;
    /// The type of a value whose text has no known type.
    type Any: Shaped<Self> + Send + 'static;
}

/// A type that has a shape.
///
/// # Safety
/// `SHAPE` describes `Self` exactly. Implement it with the macros only.
#[allow(unsafe_code)]
pub unsafe trait Shaped<F: Format>: Sized {
    const SHAPE: ShapeRef<F>;
}

/// The code of a type that has its own text form.
pub trait Custom<F: Format> {
    /// The type name in error texts. The name of `INNER` follows it.
    const NAME: &'static str;
    /// The type of the values in this one, for a container.
    const INNER: Option<ShapeRef<F>> = None;
    /// Writes the text of the value.
    ///
    /// # Errors
    /// The value has no text form.
    fn write(&self, out: &mut F::Out) -> Result<(), F::Error>;
    /// Reads a text into the value.
    ///
    /// # Errors
    /// The text is not one of this type.
    fn read(&mut self, _input: &mut F::In<'_>) -> Result<(), F::Error> {
        unreachable!("{} is never read", Self::NAME)
    }
    fn is_zero(&self) -> bool {
        unreachable!("{} is always written", Self::NAME)
    }
    /// The clone that the shape makes. A container can use the shape of its
    /// items here, so that it needs less code.
    #[must_use]
    fn copy(&self) -> Self
    where
        Self: Clone,
    {
        self.clone()
    }
}

/// The description of a type.
pub struct Shape<F: Format> {
    size: u32,
    align: u8,
    /// The bytes of the type name at `name`.
    name_len: u8,
    /// PERF: a value of numbers owns nothing, so `drop_at` does not look at it.
    needs_drop: bool,
    kind: Kind<F>,
}

enum Kind<F: Format> {
    Bool(Name),
    /// An integer of the shape's size.
    Int(Name),
    Uint(Name),
    Float(Name),
    Str(Name),
    Cow(Name),
    Struct(Name, &'static StructShape<F>),
    /// `get` gives the value or null. `set` writes `None` for `false`; `true`
    /// is only for a type with no niche, and writes `Some` of zero bytes.
    Option {
        some: ShapeRef<F>,
        get: unsafe fn(Raw) -> *mut u8,
        set: unsafe fn(Raw, bool),
    },
    /// `parts` and `set` are `Vec::into_raw_parts` and `from_raw_parts`.
    List {
        item: ShapeRef<F>,
        parts: unsafe fn(Raw) -> Parts,
        set: unsafe fn(Raw, Parts),
    },
    Box(ShapeRef<F>),
    Custom(Name, &'static CustomFns<F>),
}

/// The fields and the rules of a struct.
pub struct StructShape<F: Format> {
    fields: &'static [Field<F>],
    rules: &'static F::Rules,
}

/// One field of a struct.
pub struct Field<F: Format> {
    name: Name,
    shape: ShapeRef<F>,
    offset: u16,
    name_len: u8,
    /// The rules of the format for this field.
    pub flags: u8,
}

#[derive(Clone, Copy)]
struct Parts {
    data: Raw,
    len: usize,
    capacity: usize,
}

struct CustomFns<F: Format> {
    write: unsafe fn(Raw, &mut F::Out) -> Result<(), F::Error>,
    read: unsafe fn(Raw, &mut F::In<'_>) -> Result<(), F::Error>,
    is_zero: unsafe fn(Raw) -> bool,
    init: unsafe fn(Raw),
    drop: unsafe fn(Raw),
    clone: unsafe fn(Raw, Raw),
    inner: Option<ShapeRef<F>>,
}

/// A `&'static Shape` in a table. It is a raw pointer, because the compiler
/// follows a reference when it checks a constant: the shape of a type that
/// contains itself would then need itself.
pub struct ShapeRef<F: Format>(*const Shape<F>);

impl<F: Format> Clone for ShapeRef<F> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<F: Format> Copy for ShapeRef<F> {}
// SAFETY: a shape is read-only and lives as long as the program.
#[allow(unsafe_code)]
unsafe impl<F: Format> Sync for ShapeRef<F> {}

impl<F: Format> ShapeRef<F> {
    #[must_use]
    pub const fn new(shape: &'static Shape<F>) -> ShapeRef<F> {
        ShapeRef(shape)
    }

    #[must_use]
    pub const fn get(self) -> &'static Shape<F> {
        // SAFETY: `new` got the pointer from a `&'static Shape`.
        #[allow(unsafe_code)]
        unsafe {
            &*self.0
        }
    }
}

impl<F: Format> Deref for ShapeRef<F> {
    type Target = Shape<F>;
    fn deref(&self) -> &Shape<F> {
        self.get()
    }
}

/// The start of a `&'static str`. Its length is beside it (`name_len`).
#[derive(Clone, Copy)]
struct Name(*const u8);
// SAFETY: the text is read-only and lives as long as the program.
#[allow(unsafe_code)]
unsafe impl Sync for Name {}

impl Name {
    const fn new(text: &'static str) -> Name {
        assert!(text.len() <= u8::MAX as usize, "a name is too long");
        Name(text.as_ptr())
    }

    fn text(self, len: u8) -> &'static str {
        // SAFETY: `new` got the pointer from a `&'static str`, and each
        // constructor stores the length of the same text.
        #[allow(unsafe_code)]
        unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.0, len as usize))
        }
    }
}

impl<F: Format> CustomFns<F> {
    const fn new<T: Custom<F>>(init: unsafe fn(Raw), clone: unsafe fn(Raw, Raw)) -> CustomFns<F> {
        // SAFETY: a `fn(&T, ..)` and an `unsafe fn(NonNull<u8>, ..)` have the
        // same ABI. The table is only reached from the shape of `T`, so the
        // pointer is always one to a `T`.
        #[allow(unsafe_code, clippy::missing_transmute_annotations)]
        unsafe {
            CustomFns {
                write: std::mem::transmute(T::write as fn(&T, &mut F::Out) -> Result<(), F::Error>),
                read: std::mem::transmute(
                    T::read as for<'a> fn(&mut T, &mut F::In<'a>) -> Result<(), F::Error>,
                ),
                is_zero: std::mem::transmute(T::is_zero as fn(&T) -> bool),
                init,
                drop: drop_as::<T>,
                clone,
                inner: T::INNER,
            }
        }
    }
}

impl<F: Format> Field<F> {
    /// The name is printable ASCII with no quote and no backslash, so that a
    /// format can write it with no look at its bytes.
    ///
    /// # Safety
    /// `offset` is the offset of a field whose type has the shape `shape`.
    /// Only `shape_struct!` calls it.
    ///
    /// # Panics
    /// Only while it compiles: the name or the offset does not fit.
    #[allow(unsafe_code)]
    #[must_use]
    pub const unsafe fn new(
        name: &'static str,
        offset: usize,
        shape: ShapeRef<F>,
        flags: u8,
    ) -> Field<F> {
        assert!(offset <= u16::MAX as usize, "a struct is too large");
        let mut rest = name.as_bytes();
        while let [b, after @ ..] = rest {
            assert!(
                matches!(*b, b' '..=b'~') && *b != b'"' && *b != b'\\',
                "a name needs an escape"
            );
            rest = after;
        }
        Field {
            name: Name::new(name),
            shape,
            offset: offset as u16,
            name_len: name.len() as u8,
            flags,
        }
    }

    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name.text(self.name_len)
    }

    #[must_use]
    pub fn shape(&self) -> &'static Shape<F> {
        self.shape.get()
    }
}

/// The shape of the type of a field: `shape_struct!` calls it with a closure
/// that borrows the field, so the compiler finds the type.
#[must_use]
pub const fn shape_of_field<F: Format, S, T: Shaped<F>>(_: fn(&S) -> &T) -> ShapeRef<F> {
    T::SHAPE
}

/// `shape_of_field` for a type that has no text form.
#[must_use]
pub const fn opaque_shape_of_field<F: Format, S, T: Default + Clone>(
    _: fn(&S) -> &T,
) -> ShapeRef<F> {
    ShapeRef::new(const { &Shape::of_custom::<Opaque<T>>() })
}

/// A type that has no text form.
#[derive(Default, Clone)]
#[repr(transparent)]
struct Opaque<T>(T);

impl<F: Format, T> Custom<F> for Opaque<T> {
    const NAME: &'static str = "a type with no text form";
    fn write(&self, _: &mut F::Out) -> Result<(), F::Error> {
        unreachable!("the type has no text form")
    }
}

impl<F: Format> StructShape<F> {
    #[must_use]
    pub const fn new(fields: &'static [Field<F>], rules: &'static F::Rules) -> StructShape<F> {
        StructShape { fields, rules }
    }
}

impl<F: Format> Shape<F> {
    const fn new<T>(name: &'static str, kind: Kind<F>) -> Shape<F> {
        assert!(size_of::<T>() <= u32::MAX as usize);
        Shape {
            size: size_of::<T>() as u32,
            align: align_of::<T>() as u8,
            name_len: name.len() as u8,
            needs_drop: std::mem::needs_drop::<T>(),
            kind,
        }
    }

    /// # Safety
    /// `shape` has every field of `T`. Only `shape_struct!` calls it.
    #[allow(unsafe_code)]
    #[must_use]
    pub const unsafe fn of_struct<T>(
        name: &'static str,
        shape: &'static StructShape<F>,
    ) -> Shape<F> {
        Shape::new::<T>(name, Kind::Struct(Name::new(name), shape))
    }

    /// The shape of `T`, whose only field is an `inner`, with its own name.
    ///
    /// # Safety
    /// The first and only field of `T` has the shape `inner`, at offset 0.
    /// Only `shape_newtype!` calls it.
    ///
    /// # Panics
    /// Only while it compiles: `inner` is not a number, a bool or a string.
    #[allow(unsafe_code)]
    #[must_use]
    pub const unsafe fn of_newtype<T>(name: &'static str, inner: ShapeRef<F>) -> Shape<F> {
        assert!(
            size_of::<T>() == inner.get().size as usize
                && align_of::<T>() == inner.get().align as usize
        );
        let name_ptr = Name::new(name);
        let kind = match &inner.get().kind {
            Kind::Bool(_) => Kind::Bool(name_ptr),
            Kind::Int(_) => Kind::Int(name_ptr),
            Kind::Uint(_) => Kind::Uint(name_ptr),
            Kind::Float(_) => Kind::Float(name_ptr),
            Kind::Str(_) => Kind::Str(name_ptr),
            Kind::Cow(_) => Kind::Cow(name_ptr),
            _ => panic!("a newtype holds a number, a bool or a string"),
        };
        Shape::new::<T>(name, kind)
    }

    /// The shape of a type with its own code.
    #[must_use]
    pub const fn of_custom<T: Custom<F> + Default + Clone>() -> Shape<F> {
        Shape::with_code::<T>(&const { CustomFns::new::<T>(write_default::<T>, copy_as::<F, T>) })
    }

    /// The shape of a type with its own code that has no zero value or no copy.
    #[must_use]
    pub const fn of_text_only<T: Custom<F>>() -> Shape<F> {
        Shape::with_code::<T>(&const { CustomFns::new::<T>(no_default, no_clone) })
    }

    const fn with_code<T: Custom<F>>(fns: &'static CustomFns<F>) -> Shape<F> {
        Shape::new::<T>(T::NAME, Kind::Custom(Name::new(T::NAME), fns))
    }

    fn layout(&self) -> Layout {
        Layout::from_size_align(self.size as usize, self.align as usize)
            .expect("the layout of a real type")
    }

    /// The type name in error texts. The name of `inner` follows it.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match &self.kind {
            Kind::Bool(n)
            | Kind::Int(n)
            | Kind::Uint(n)
            | Kind::Float(n)
            | Kind::Str(n)
            | Kind::Cow(n)
            | Kind::Struct(n, _)
            | Kind::Custom(n, _) => n.text(self.name_len),
            Kind::Option { .. } => "*",
            Kind::List { .. } => "[]",
            Kind::Box(_) => "",
        }
    }

    /// The type in an `Option`, a `Vec`, a `Box` or another container.
    #[must_use]
    pub fn inner(&self) -> Option<&'static Shape<F>> {
        match self.kind {
            Kind::Option { some: inner, .. }
            | Kind::List { item: inner, .. }
            | Kind::Box(inner) => Some(inner.get()),
            Kind::Custom(_, fns) => fns.inner.map(ShapeRef::get),
            _ => None,
        }
    }

    /// The type in a `Box`, or this type.
    #[must_use]
    pub fn unboxed(&self) -> &Shape<F> {
        match &self.kind {
            Kind::Box(inner) => inner,
            _ => self,
        }
    }

    /// The fields of a struct.
    #[must_use]
    pub fn fields(&self) -> &'static [Field<F>] {
        match self.kind {
            Kind::Struct(_, s) => s.fields,
            _ => &[],
        }
    }

    /// The rules of a struct.
    #[must_use]
    pub fn rules(&self) -> Option<&'static F::Rules> {
        match self.kind {
            Kind::Struct(_, s) => Some(s.rules),
            _ => None,
        }
    }
}

// ---- the types of this crate -----------------------------------------------

macro_rules! leaf {
    ($($ty:ty, $name:literal, $kind:ident;)*) => {$(
        // SAFETY: `kind` is the kind of `$ty`.
        #[allow(unsafe_code)]
        unsafe impl<F: Format> Shaped<F> for $ty {
            const SHAPE: ShapeRef<F> =
                ShapeRef::new(const { &Shape::new::<$ty>($name, Kind::$kind(Name::new($name))) });
        }
    )*};
}
leaf! {
    bool, "bool", Bool;
    i32, "int32", Int;
    i64, "int64", Int;
    isize, "int", Int;
    u8, "uint8", Uint;
    u32, "uint32", Uint;
    u64, "uint64", Uint;
    usize, "uint", Uint;
    f64, "float64", Float;
    String, "string", Str;
    Cow<'static, str>, "string", Cow;
}

// SAFETY: the two functions work on an `Option<T>`.
#[allow(unsafe_code)]
unsafe impl<F: Format, T: Shaped<F>> Shaped<F> for Option<T> {
    const SHAPE: ShapeRef<F> = ShapeRef::new(
        const {
            &Shape::new::<Option<T>>(
                "",
                Kind::Option {
                    some: T::SHAPE,
                    get: option_get::<T>,
                    set: if size_of::<Option<T>>() == size_of::<T>() {
                        option_none::<T>
                    } else {
                        option_set::<F, T>
                    },
                },
            )
        },
    );
}

// SAFETY: the two functions work on a `Vec<T>`.
#[allow(unsafe_code)]
unsafe impl<F: Format, T: Shaped<F>> Shaped<F> for Vec<T> {
    const SHAPE: ShapeRef<F> = ShapeRef::new(
        const {
            &Shape::new::<Vec<T>>(
                "",
                Kind::List {
                    item: T::SHAPE,
                    parts: vec_parts::<T>,
                    set: vec_set::<T>,
                },
            )
        },
    );
}

// SAFETY: a `Box<T>` of a sized type is a pointer to a `T` of the global
// allocator.
#[allow(unsafe_code)]
unsafe impl<F: Format, T: Shaped<F>> Shaped<F> for Box<T> {
    const SHAPE: ShapeRef<F> =
        ShapeRef::new(const { &Shape::new::<Box<T>>("", Kind::Box(T::SHAPE)) });
}

// The typed functions of the tables. Each gets a pointer to a value of the
// type in its name. `Ref` and `Mut` both call them, so they borrow the value
// only shared, and what they give can write only when `p` can.
#[allow(unsafe_code)]
unsafe fn option_get<T>(p: Raw) -> *mut u8 {
    // SAFETY: `p` is an `Option<T>`.
    match unsafe { p.cast::<Option<T>>().as_ref() } {
        // The place of the value, with the rights of `p`.
        Some(v) => p.as_ptr().with_addr(std::ptr::from_ref(v).addr()),
        None => std::ptr::null_mut(),
    }
}
#[allow(unsafe_code)]
unsafe fn option_none<T>(p: Raw, _some: bool) {
    // SAFETY: `p` is the memory of an `Option<T>`.
    unsafe { p.cast::<Option<T>>().write(None) }
}
#[allow(unsafe_code)]
unsafe fn option_set<F: Format, T: Shaped<F>>(p: Raw, some: bool) {
    if !some {
        // SAFETY: as `option_none`.
        return unsafe { option_none::<T>(p, false) };
    }
    // Not zero bytes: a `Cell` hides that its value has invalid ones.
    let mut value = MaybeUninit::<T>::uninit();
    // SAFETY: as `option_none`. `init_at` makes a whole `T`. The caller makes
    // its value there, so this one ends.
    unsafe {
        T::SHAPE.get().init_at(NonNull::from(&mut value).cast());
        let p = p.cast::<Option<T>>();
        p.write(Some(value.assume_init()));
        if let Some(value) = (*p.as_ptr()).as_mut() {
            std::ptr::from_mut(value).drop_in_place();
        }
    }
}
#[allow(unsafe_code)]
unsafe fn vec_parts<T>(p: Raw) -> Parts {
    // SAFETY: `p` is a `Vec<T>`. The pointer in it is never null.
    unsafe {
        let v = p.cast::<Vec<T>>().as_ref();
        Parts {
            data: NonNull::new_unchecked(v.as_ptr().cast_mut()).cast(),
            len: v.len(),
            capacity: v.capacity(),
        }
    }
}
#[allow(unsafe_code)]
unsafe fn vec_set<T>(p: Raw, v: Parts) {
    // SAFETY: `p` is the memory of a `Vec<T>`, and `v` are the parts of one.
    unsafe {
        p.cast::<Vec<T>>().write(Vec::from_raw_parts(
            v.data.as_ptr().cast(),
            v.len,
            v.capacity,
        ));
    }
}
#[allow(unsafe_code)]
unsafe fn write_default<T: Default>(p: Raw) {
    // SAFETY: `p` is the memory of a `T`.
    unsafe { p.cast::<T>().write(T::default()) }
}
fn no_default(_: Raw) {
    unreachable!("the type has no zero value");
}
fn no_clone(_: Raw, _: Raw) {
    unreachable!("the type has no copy");
}
#[allow(unsafe_code)]
unsafe fn drop_as<T>(p: Raw) {
    // SAFETY: `p` is a `T` that nobody uses after this.
    unsafe { p.cast::<T>().drop_in_place() }
}
#[allow(unsafe_code)]
unsafe fn clone_as<T: Clone>(from: Raw, to: Raw) {
    // SAFETY: `from` is a `T`, and `to` is the memory of a `T`.
    unsafe { to.cast::<T>().write(from.cast::<T>().as_ref().clone()) }
}

#[allow(unsafe_code)]
unsafe fn copy_as<F: Format, T: Custom<F> + Clone>(from: Raw, to: Raw) {
    // SAFETY: as `clone_as`.
    unsafe { to.cast::<T>().write(from.cast::<T>().as_ref().copy()) }
}

// ---- make, copy and free ---------------------------------------------------

/// Ends the process when a zero value or a copy panics while its memory is
/// only half made. Only the `default` or `clone` of a `Custom` type can panic.
struct Whole;
impl Drop for Whole {
    fn drop(&mut self) {
        std::process::abort();
    }
}

impl<F: Format> Shape<F> {
    /// Writes the zero value (`Default`) of this type to `p`.
    #[allow(unsafe_code)]
    unsafe fn init_at(&self, p: Raw) {
        // SAFETY: `p` is memory for a value of this shape.
        unsafe {
            match &self.kind {
                Kind::Bool(_) | Kind::Int(_) | Kind::Uint(_) | Kind::Float(_) => {
                    p.write_bytes(0, self.size as usize);
                }
                Kind::Str(_) => p.cast().write(String::new()),
                Kind::Cow(_) => p.cast().write(Cow::Borrowed("")),
                Kind::Struct(_, s) => {
                    for f in s.fields {
                        f.shape.init_at(p.add(f.offset as usize));
                    }
                }
                Kind::Option { set, .. } => set(p, false),
                Kind::List { item, set, .. } => set(p, Parts::empty(item)),
                Kind::Box(inner) => {
                    let value = inner.allocate();
                    inner.init_at(value);
                    p.cast().write(value);
                }
                Kind::Custom(_, fns) => (fns.init)(p),
            }
        }
    }

    /// Frees what the value at `p` owns, as `drop_in_place`.
    #[allow(unsafe_code)]
    unsafe fn drop_at(&self, p: Raw) {
        if !self.needs_drop {
            return;
        }
        // SAFETY: `p` is a value of this shape that nobody uses after this.
        unsafe {
            match &self.kind {
                Kind::Bool(_) | Kind::Int(_) | Kind::Uint(_) | Kind::Float(_) => {}
                Kind::Str(_) => p.cast::<String>().drop_in_place(),
                Kind::Cow(_) => p.cast::<Cow<'static, str>>().drop_in_place(),
                Kind::Struct(_, s) => {
                    for f in s.fields {
                        f.shape.drop_at(p.add(f.offset as usize));
                    }
                }
                Kind::Option { some, get, .. } => {
                    if let Some(value) = NonNull::new(get(p)) {
                        some.drop_at(value);
                    }
                }
                Kind::List { item, parts, .. } => {
                    let v = parts(p);
                    if item.needs_drop {
                        for i in 0..v.len {
                            item.drop_at(v.data.add(i * item.size as usize));
                        }
                    }
                    v.free(item);
                }
                Kind::Box(inner) => {
                    let value = p.cast::<Raw>().read();
                    inner.drop_at(value);
                    inner.free(value);
                }
                Kind::Custom(_, fns) => (fns.drop)(p),
            }
        }
    }

    /// Writes a copy of the value `from` to `to`.
    #[allow(unsafe_code)]
    unsafe fn clone_to(&self, from: Raw, to: Raw) {
        // SAFETY: `from` is a value of this shape, `to` memory for one.
        unsafe {
            match &self.kind {
                Kind::Bool(_) | Kind::Int(_) | Kind::Uint(_) | Kind::Float(_) => {
                    from.copy_to_nonoverlapping(to, self.size as usize);
                }
                Kind::Str(_) => clone_as::<String>(from, to),
                Kind::Cow(_) => clone_as::<Cow<'static, str>>(from, to),
                Kind::Struct(_, s) => {
                    for f in s.fields {
                        let at = f.offset as usize;
                        f.shape.clone_to(from.add(at), to.add(at));
                    }
                }
                Kind::Option { some, get, set } => match NonNull::new(get(from)) {
                    Some(value) => {
                        let place = self.make_some(to, some, *get, *set);
                        some.clone_to(value, place);
                    }
                    None => set(to, false),
                },
                Kind::List { item, parts, set } => {
                    let v = parts(from);
                    let mut copy = Parts::empty(item);
                    copy.reserve(item, v.len);
                    for i in 0..v.len {
                        let at = i * item.size as usize;
                        item.clone_to(v.data.add(at), copy.data.add(at));
                    }
                    copy.len = v.len;
                    set(to, copy);
                }
                Kind::Box(inner) => {
                    let value = inner.allocate();
                    inner.clone_to(from.cast::<Raw>().read(), value);
                    to.cast().write(value);
                }
                Kind::Custom(_, fns) => (fns.clone)(from, to),
            }
        }
    }

    /// Makes the memory `p` of an `Option` a `Some` whose value is not made
    /// yet, and gives the memory of the value.
    ///
    /// When the `Option` is not larger than the value, the value fills it all,
    /// so it starts at offset 0, and any value there makes the `Option` a
    /// `Some`. Else the `Option` has a tag, which `set` writes.
    #[allow(unsafe_code)]
    unsafe fn make_some(
        &self,
        p: Raw,
        some: &Shape<F>,
        get: unsafe fn(Raw) -> *mut u8,
        set: unsafe fn(Raw, bool),
    ) -> Raw {
        if self.size == some.size {
            return p;
        }
        // SAFETY: `get` and `set` are the functions of this `Option` type.
        unsafe {
            set(p, true);
            NonNull::new_unchecked(get(p))
        }
    }

    /// Memory for one value of this type (as `Box`: none for size 0).
    #[allow(unsafe_code)]
    fn allocate(&self) -> Raw {
        let layout = self.layout();
        if layout.size() == 0 {
            return dangling(self.align);
        }
        // SAFETY: the size is not 0.
        NonNull::new(unsafe { alloc(layout) }).unwrap_or_else(|| handle_alloc_error(layout))
    }

    /// Frees the memory that `allocate` or a `Box` gave.
    #[allow(unsafe_code)]
    unsafe fn free(&self, p: Raw) {
        if self.size != 0 {
            // SAFETY: the caller owns `p`, which has this layout.
            unsafe { dealloc(p.as_ptr(), self.layout()) };
        }
    }
}

/// The address that an empty `Vec` or a `Box` of size 0 has.
fn dangling(align: u8) -> Raw {
    NonNull::without_provenance(
        std::num::NonZero::new(align as usize).expect("an alignment is not 0"),
    )
}

impl Parts {
    fn empty<F: Format>(item: &Shape<F>) -> Parts {
        Parts {
            data: dangling(item.align),
            len: 0,
            // As `Vec` does for a type of size 0.
            capacity: if item.size == 0 { usize::MAX } else { 0 },
        }
    }

    fn bytes<F: Format>(capacity: usize, item: &Shape<F>) -> Layout {
        capacity
            .checked_mul(item.size as usize)
            .and_then(|size| Layout::from_size_align(size, item.align as usize).ok())
            .expect("capacity overflow")
    }

    /// Makes room for `capacity` items.
    #[allow(unsafe_code)]
    fn reserve<F: Format>(&mut self, item: &Shape<F>, capacity: usize) {
        if capacity <= self.capacity {
            return;
        }
        let layout = Parts::bytes(capacity, item);
        // SAFETY: the size of the new block is not 0 (the capacity of a type
        // of size 0 is never too small). An old block has the layout of
        // `self.capacity` items, as `Vec` documents it.
        let data = unsafe {
            if self.capacity == 0 {
                alloc(layout)
            } else {
                realloc(
                    self.data.as_ptr(),
                    Parts::bytes(self.capacity, item),
                    layout.size(),
                )
            }
        };
        self.data = NonNull::new(data).unwrap_or_else(|| handle_alloc_error(layout));
        self.capacity = capacity;
    }

    /// Frees the block of a `Vec` whose items are gone.
    #[allow(unsafe_code)]
    unsafe fn free<F: Format>(self, item: &Shape<F>) {
        if self.capacity != 0 && item.size != 0 {
            // SAFETY: the block of a `Vec` has the layout of its capacity.
            unsafe { dealloc(self.data.as_ptr(), Parts::bytes(self.capacity, item)) };
        }
    }
}

// ---- read ------------------------------------------------------------------

/// `&'a T` with the type as data.
pub struct Ref<'a, F: Format> {
    p: Raw,
    shape: &'static Shape<F>,
    life: PhantomData<&'a ()>,
}

impl<F: Format> Clone for Ref<'_, F> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<F: Format> Copy for Ref<'_, F> {}

/// The parts of a value.
pub enum View<'a, F: Format> {
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    Str(&'a str),
    Struct(StructRef<'a, F>),
    Option(Option<Ref<'a, F>>),
    List(ListRef<'a, F>),
    Custom(CustomRef<'a, F>),
}

pub struct StructRef<'a, F: Format> {
    p: Raw,
    shape: &'static StructShape<F>,
    life: PhantomData<&'a ()>,
}

pub struct ListRef<'a, F: Format> {
    parts: Parts,
    item: &'static Shape<F>,
    life: PhantomData<&'a ()>,
}

pub struct CustomRef<'a, F: Format> {
    p: Raw,
    fns: &'static CustomFns<F>,
    life: PhantomData<&'a ()>,
}

impl<'a, F: Format> Ref<'a, F> {
    pub fn new<T: Shaped<F>>(value: &'a T) -> Ref<'a, F> {
        Ref {
            p: NonNull::from(value).cast(),
            shape: T::SHAPE.get(),
            life: PhantomData,
        }
    }

    #[must_use]
    pub fn shape(self) -> &'static Shape<F> {
        self.shape
    }

    // PERF: inlined, so that the match of the caller on the parts is one with
    // the match on the kind.
    #[allow(unsafe_code, clippy::inline_always)]
    #[inline(always)]
    #[must_use]
    pub fn view(self) -> View<'a, F> {
        let Ref {
            mut p,
            mut shape,
            life,
        } = self;
        // SAFETY: `p` is a value of the type that `shape` describes, shared
        // for `'a`. `get` and `parts` only read it.
        unsafe {
            while let Kind::Box(inner) = &shape.kind {
                p = p.cast::<Raw>().read();
                shape = inner.get();
            }
            match &shape.kind {
                Kind::Bool(_) => View::Bool(p.cast().read()),
                Kind::Int(_) => View::Int(if shape.size == 4 {
                    i64::from(p.cast::<i32>().read())
                } else {
                    p.cast().read()
                }),
                Kind::Uint(_) => View::Uint(match shape.size {
                    1 => u64::from(p.read()),
                    4 => u64::from(p.cast::<u32>().read()),
                    _ => p.cast().read(),
                }),
                Kind::Float(_) => View::Float(p.cast().read()),
                Kind::Str(_) => View::Str(p.cast::<String>().as_ref()),
                Kind::Cow(_) => View::Str(p.cast::<Cow<'static, str>>().as_ref()),
                Kind::Struct(_, s) => View::Struct(StructRef { p, shape: s, life }),
                Kind::Option { some, get, .. } => View::Option(NonNull::new(get(p)).map(|p| Ref {
                    p,
                    shape: some.get(),
                    life,
                })),
                Kind::List { item, parts, .. } => View::List(ListRef {
                    parts: parts(p),
                    item,
                    life,
                }),
                Kind::Box(_) => unreachable!("the loop took the value out of the box"),
                Kind::Custom(_, fns) => View::Custom(CustomRef { p, fns, life }),
            }
        }
    }
}

impl<'a, F: Format> StructRef<'a, F> {
    #[must_use]
    pub fn rules(&self) -> &'static F::Rules {
        self.shape.rules
    }

    /// The fields in the order of the declaration.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn fields(
        &self,
    ) -> impl ExactSizeIterator<Item = (&'static Field<F>, Ref<'a, F>)> + use<'a, F> {
        let p = self.p;
        self.shape.fields.iter().map(move |f| {
            // SAFETY: the field is inside the struct at `p`.
            let p = unsafe { p.add(f.offset as usize) };
            (
                f,
                Ref {
                    p,
                    shape: f.shape.get(),
                    life: PhantomData,
                },
            )
        })
    }
}

impl<'a, F: Format> ListRef<'a, F> {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.parts.len == 0
    }

    #[allow(unsafe_code)]
    #[must_use]
    pub fn items(&self) -> impl ExactSizeIterator<Item = Ref<'a, F>> + use<'a, F> {
        let (data, item) = (self.parts.data, self.item);
        (0..self.parts.len).map(move |i| Ref {
            // SAFETY: `i` is less than the length of the `Vec`.
            p: unsafe { data.add(i * item.size as usize) },
            shape: item,
            life: PhantomData,
        })
    }
}

impl<F: Format> CustomRef<'_, F> {
    /// [`Custom::write`] of the value.
    ///
    /// # Errors
    /// As the method.
    #[allow(unsafe_code)]
    pub fn write(&self, out: &mut F::Out) -> Result<(), F::Error> {
        // SAFETY: `fns` are the functions of the type of the value at `p`.
        unsafe { (self.fns.write)(self.p, out) }
    }

    #[allow(unsafe_code)]
    #[must_use]
    pub fn is_zero(&self) -> bool {
        // SAFETY: as `write`.
        unsafe { (self.fns.is_zero)(self.p) }
    }
}

// ---- change ----------------------------------------------------------------

/// `&'a mut T` with the type as data.
pub struct Mut<'a, F: Format> {
    p: Raw,
    shape: &'static Shape<F>,
    life: PhantomData<&'a mut ()>,
}

/// The parts of a value that can change.
pub enum ViewMut<'a, F: Format> {
    Bool(&'a mut bool),
    Number(NumberMut<'a>),
    Float(&'a mut f64),
    Str(&'a mut String),
    Cow(&'a mut Cow<'static, str>),
    Struct(StructMut<'a, F>),
    Option(OptionMut<'a, F>),
    List(ListMut<'a, F>),
    Custom(CustomMut<'a, F>),
}

/// An integer of 1, 4 or 8 bytes.
pub struct NumberMut<'a> {
    p: Raw,
    size: u32,
    pub signed: bool,
    life: PhantomData<&'a mut ()>,
}

pub struct StructMut<'a, F: Format> {
    p: Raw,
    shape: &'static StructShape<F>,
    life: PhantomData<&'a mut ()>,
}

pub struct OptionMut<'a, F: Format> {
    value: Mut<'a, F>,
}

pub struct ListMut<'a, F: Format> {
    list: Mut<'a, F>,
}

pub struct CustomMut<'a, F: Format> {
    p: Raw,
    fns: &'static CustomFns<F>,
    life: PhantomData<&'a mut ()>,
}

impl<'a, F: Format> Mut<'a, F> {
    pub fn new<T: Shaped<F>>(value: &'a mut T) -> Mut<'a, F> {
        Mut {
            p: NonNull::from(value).cast(),
            shape: T::SHAPE.get(),
            life: PhantomData,
        }
    }

    #[must_use]
    pub fn shape(&self) -> &'static Shape<F> {
        self.shape
    }

    pub fn reborrow(&mut self) -> Mut<'_, F> {
        Mut {
            p: self.p,
            shape: self.shape,
            life: PhantomData,
        }
    }

    #[must_use]
    pub fn as_ref(&self) -> Ref<'_, F> {
        Ref {
            p: self.p,
            shape: self.shape,
            life: PhantomData,
        }
    }

    /// Sets the zero value: `*v = T::default()`.
    #[allow(unsafe_code)]
    pub fn reset(&mut self) {
        let whole = Whole;
        // SAFETY: the value is freed and then made again. A panic between the
        // two stops the process (`Whole`).
        unsafe {
            self.shape.drop_at(self.p);
            self.shape.init_at(self.p);
        }
        std::mem::forget(whole);
    }

    #[allow(unsafe_code)]
    #[must_use]
    pub fn view(self) -> ViewMut<'a, F> {
        let Mut { p, shape, life } = self;
        // SAFETY: `p` is a value of the type that `shape` describes, borrowed
        // for `'a` by this `Mut` alone.
        unsafe {
            match &shape.kind {
                Kind::Bool(_) => ViewMut::Bool(p.cast().as_mut()),
                Kind::Int(_) | Kind::Uint(_) => ViewMut::Number(NumberMut {
                    p,
                    size: shape.size,
                    signed: matches!(shape.kind, Kind::Int(_)),
                    life,
                }),
                Kind::Float(_) => ViewMut::Float(p.cast().as_mut()),
                Kind::Str(_) => ViewMut::Str(p.cast().as_mut()),
                Kind::Cow(_) => ViewMut::Cow(p.cast().as_mut()),
                Kind::Struct(_, s) => ViewMut::Struct(StructMut { p, shape: s, life }),
                Kind::Option { .. } => ViewMut::Option(OptionMut {
                    value: Mut { p, shape, life },
                }),
                Kind::List { .. } => ViewMut::List(ListMut {
                    list: Mut { p, shape, life },
                }),
                Kind::Box(inner) => Mut {
                    p: p.cast::<Raw>().read(),
                    shape: inner,
                    life,
                }
                .view(),
                Kind::Custom(_, fns) => ViewMut::Custom(CustomMut { p, fns, life }),
            }
        }
    }
}

impl NumberMut<'_> {
    #[must_use]
    pub fn bits(&self) -> u32 {
        self.size * 8
    }

    /// Stores the low bytes of `value`.
    #[allow(unsafe_code)]
    pub fn set(self, value: u64) {
        // SAFETY: `p` is an integer of `size` bytes.
        unsafe {
            match self.size {
                1 => self.p.write(value as u8),
                4 => self.p.cast().write(value as u32),
                _ => self.p.cast().write(value),
            }
        }
    }
}

impl<'a, F: Format> StructMut<'a, F> {
    #[must_use]
    pub fn rules(&self) -> &'static F::Rules {
        self.shape.rules
    }

    #[must_use]
    pub fn fields(&self) -> &'static [Field<F>] {
        self.shape.fields
    }

    pub fn reborrow(&mut self) -> StructMut<'_, F> {
        StructMut {
            p: self.p,
            shape: self.shape,
            life: PhantomData,
        }
    }

    /// The field with this index in `fields`.
    pub fn field(&mut self, index: usize) -> Mut<'_, F> {
        self.reborrow().into_field(index)
    }

    #[allow(unsafe_code)]
    #[must_use]
    pub fn into_field(self, index: usize) -> Mut<'a, F> {
        let f = &self.shape.fields[index];
        // SAFETY: the field is inside the struct at `p`.
        let p = unsafe { self.p.add(f.offset as usize) };
        Mut {
            p,
            shape: f.shape.get(),
            life: PhantomData,
        }
    }
}

impl<'a, F: Format> OptionMut<'a, F> {
    /// Sets `None`.
    pub fn clear(mut self) {
        self.value.reset();
    }

    /// The value. `None` becomes `Some` of the zero value first.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn get_or_default(self) -> Mut<'a, F> {
        let Mut { p, shape, life } = self.value;
        let Kind::Option { some, get, set } = shape.kind else {
            unreachable!("an OptionMut holds an Option");
        };
        // SAFETY: `p` is this `Option`. A `None` owns nothing, so it can be
        // written over. A panic while the value is made stops the process.
        unsafe {
            let value = NonNull::new(get(p)).unwrap_or_else(|| {
                let whole = Whole;
                let value = shape.make_some(p, &some, get, set);
                some.init_at(value);
                std::mem::forget(whole);
                value
            });
            Mut {
                p: value,
                shape: some.get(),
                life,
            }
        }
    }
}

impl<F: Format> ListMut<'_, F> {
    pub fn clear(&mut self) {
        self.list.reset();
    }

    /// Adds a zero value and gives it.
    #[allow(unsafe_code)]
    pub fn push_default(&mut self) -> Mut<'_, F> {
        let Kind::List { item, parts, set } = self.list.shape.kind else {
            unreachable!("a ListMut holds a Vec");
        };
        let p = self.list.p;
        // SAFETY: `p` is this `Vec`. Its block can move, and `set` stores the
        // new parts when the new last item is made. A panic before that stops
        // the process.
        unsafe {
            let whole = Whole;
            let mut v = parts(p);
            if v.len == v.capacity {
                v.reserve(&item, (v.capacity * 2).max(4));
            }
            let last = v.data.add(v.len * item.size as usize);
            item.init_at(last);
            v.len += 1;
            set(p, v);
            std::mem::forget(whole);
            Mut {
                p: last,
                shape: item.get(),
                life: PhantomData,
            }
        }
    }
}

impl<F: Format> CustomMut<'_, F> {
    /// [`Custom::read`] of the value.
    ///
    /// # Errors
    /// As the method.
    #[allow(unsafe_code)]
    pub fn read(self, input: &mut F::In<'_>) -> Result<(), F::Error> {
        // SAFETY: `fns` are the functions of the type of the value at `p`.
        unsafe { (self.fns.read)(self.p, input) }
    }
}

// ---- own -------------------------------------------------------------------

/// A value on the heap whose type is data: `Box<dyn Any>` with one drop
/// function for all types.
pub struct Owned<F: Format> {
    p: Raw,
    shape: &'static Shape<F>,
    id: TypeId,
}

// SAFETY: `Owned::new` takes only `Send` values, and the shape is read-only.
#[allow(unsafe_code)]
unsafe impl<F: Format> Send for Owned<F> {}

impl<F: Format> Owned<F> {
    pub fn new<T: Shaped<F> + Send + 'static>(value: T) -> Owned<F> {
        let value = ManuallyDrop::new(value);
        let from = NonNull::from(&value).cast();
        // SAFETY: the value moves: nobody uses `value` after this.
        #[allow(unsafe_code)]
        unsafe {
            Owned::take(from, T::SHAPE.get(), TypeId::of::<T>())
        }
    }

    /// The zero value of `T`.
    #[must_use]
    pub fn default_of<T: Shaped<F> + Send + 'static>() -> Owned<F> {
        OwnedType::of::<T>().default_value()
    }

    #[allow(unsafe_code)]
    fn zero(shape: &'static Shape<F>, id: TypeId) -> Owned<F> {
        let p = shape.allocate();
        // SAFETY: `p` is memory for this shape. A panic only leaks it.
        unsafe { shape.init_at(p) };
        Owned { p, shape, id }
    }

    /// Moves the value `from` to the heap.
    #[allow(unsafe_code)]
    #[inline(never)]
    unsafe fn take(from: Raw, shape: &'static Shape<F>, id: TypeId) -> Owned<F> {
        let p = shape.allocate();
        // SAFETY: both are memory for this shape.
        unsafe { from.copy_to_nonoverlapping(p, shape.size as usize) };
        Owned { p, shape, id }
    }

    /// Go type assertion `v.(T)`.
    #[allow(unsafe_code)]
    #[must_use]
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        // SAFETY: `id` is the type of the value.
        (self.id == TypeId::of::<T>()).then(|| unsafe { self.p.cast::<T>().as_ref() })
    }

    #[allow(unsafe_code)]
    #[must_use]
    pub fn downcast_mut<T: 'static>(&mut self) -> Option<&mut T> {
        // SAFETY: as `downcast_ref`.
        (self.id == TypeId::of::<T>()).then(|| unsafe { self.p.cast::<T>().as_mut() })
    }

    /// The value, if it is a `T`.
    #[must_use]
    pub fn into_value<T: Default + 'static>(mut self) -> Option<T> {
        self.downcast_mut().map(std::mem::take)
    }

    #[must_use]
    pub fn as_ref(&self) -> Ref<'_, F> {
        Ref {
            p: self.p,
            shape: self.shape,
            life: PhantomData,
        }
    }

    pub fn as_mut(&mut self) -> Mut<'_, F> {
        Mut {
            p: self.p,
            shape: self.shape,
            life: PhantomData,
        }
    }
}

/// A type that an [`Owned`] can hold, as data.
pub struct OwnedType<F: Format> {
    shape: ShapeRef<F>,
    id: TypeId,
}

impl<F: Format> OwnedType<F> {
    #[must_use]
    pub const fn of<T: Shaped<F> + Send + 'static>() -> OwnedType<F> {
        OwnedType {
            shape: T::SHAPE,
            id: TypeId::of::<T>(),
        }
    }

    #[must_use]
    pub fn is<T: 'static>(&self) -> bool {
        self.id == TypeId::of::<T>()
    }

    /// The zero value of the type.
    #[must_use]
    pub fn default_value(&self) -> Owned<F> {
        Owned::zero(self.shape.get(), self.id)
    }
}

impl<F: Format> Default for Owned<F> {
    fn default() -> Self {
        Owned::default_of::<F::Any>()
    }
}

impl<F: Format> Clone for Owned<F> {
    #[allow(unsafe_code)]
    fn clone(&self) -> Self {
        let p = self.shape.allocate();
        // SAFETY: `p` is memory for a value of the same shape. A panic only
        // leaks it.
        unsafe { self.shape.clone_to(self.p, p) };
        Owned { p, ..*self }
    }
}

/// The name of the type.
impl<F: Format> std::fmt::Debug for Owned<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.shape.name())
    }
}

impl<F: Format> Drop for Owned<F> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: this is the only owner of the value and of its memory.
        unsafe {
            self.shape.drop_at(self.p);
            self.shape.free(self.p);
        }
    }
}

/// A copy of `value`, made by its shape: `Clone` with no code for the type.
#[allow(unsafe_code)]
#[must_use]
pub fn clone_shaped<F: Format, T: Shaped<F>>(value: &T) -> T {
    let mut copy = MaybeUninit::<T>::uninit();
    // SAFETY: `clone` makes a whole value of the type that the shape
    // describes. A panic leaves `copy`, which has no drop.
    unsafe {
        T::SHAPE
            .get()
            .clone_to(NonNull::from(value).cast(), NonNull::from(&mut copy).cast());
        copy.assume_init()
    }
}

/// Copies each field of `from` for which `copy` is true to `to`.
#[allow(unsafe_code)]
pub fn copy_fields<F: Format, T: Shaped<F>>(
    to: &mut T,
    from: &T,
    mut copy: impl FnMut(&'static Field<F>, Ref<'_, F>) -> bool,
) {
    let (View::Struct(from), ViewMut::Struct(mut to)) =
        (Ref::new(from).view(), Mut::new(to).view())
    else {
        unreachable!("a struct has fields");
    };
    for (i, (field, value)) in from.fields().enumerate() {
        if copy(field, value) {
            let to = to.field(i);
            let whole = Whole;
            // SAFETY: both are the same field of a `T`, so `shape` describes
            // both. The old value is freed and then made again. A panic
            // between the two stops the process (`Whole`).
            unsafe {
                to.shape.drop_at(to.p);
                to.shape.clone_to(value.p, to.p);
            }
            std::mem::forget(whole);
        }
    }
}

// ---- macros ----------------------------------------------------------------

/// Implements [`Shaped`] for a struct. Each field has its text name and its
/// flags; the list must have every field. `(opaque FLAGS)` is for a field
/// whose type has no shape: it only needs `Default` and `Clone`.
///
/// `shape_struct!(Json, Position, "Position", &RULES, { line: ("line" 0),
/// character: ("character" 0) });`
///
/// The expressions of the caller are outside the `unsafe` blocks of the
/// macros, so they cannot do an unsafe operation:
///
/// ```compile_fail,E0133
/// # use goport_cell::shape::{Format, Shaped};
/// # enum Text {}
/// # impl Format for Text {
/// #     type Out = String;
/// #     type In<'a> = &'a str;
/// #     type Error = ();
/// #     type Rules = ();
/// #     type Any = String;
/// # }
/// struct Id(String);
/// goport_cell::shape_newtype!(Text, Id, std::str::from_utf8_unchecked(b"Id"));
/// ```
#[macro_export]
macro_rules! shape_struct {
    ($format:ty, $ty:ty, $name:expr, $rules:expr, { $($field:tt : $form:tt),* $(,)? }) => {
        // SAFETY: each entry has the offset and the shape of its field, and
        // the pattern below does not compile when a field is missing.
        unsafe impl $crate::shape::Shaped<$format> for $ty {
            const SHAPE: $crate::shape::ShapeRef<$format> = {
                const _: fn(&$ty) = |v| {
                    type Same<T> = T;
                    let Same::<$ty> { $($field: _),* } = v;
                };
                static FIELDS: $crate::shape::StructShape<$format> =
                    $crate::shape::StructShape::new(
                        &[$($crate::shape_struct!(@field $ty, $field, $form)),*],
                        $rules,
                    );
                static SHAPE: $crate::shape::Shape<$format> = {
                    const __NAME: &str = $name;
                    // SAFETY: `FIELDS` has every field: the pattern above
                    // does not compile when one is missing.
                    unsafe { $crate::shape::Shape::of_struct::<$ty>(__NAME, &FIELDS) }
                };
                $crate::shape::ShapeRef::new(&SHAPE)
            };
        }
    };
    (@field $ty:ty, $field:tt, (opaque $flags:expr)) => {{
        const __FLAGS: u8 = $flags;
        // SAFETY: the offset and the shape are of the same field.
        unsafe {
            $crate::shape::Field::new(
                "",
                ::std::mem::offset_of!($ty, $field),
                $crate::shape::opaque_shape_of_field(|v: &$ty| &v.$field),
                __FLAGS,
            )
        }
    }};
    (@field $ty:ty, $field:tt, ($text:literal $flags:expr)) => {{
        const __TEXT: &str = $text;
        const __FLAGS: u8 = $flags;
        // SAFETY: the offset and the shape are of the same field.
        unsafe {
            $crate::shape::Field::new(
                __TEXT,
                ::std::mem::offset_of!($ty, $field),
                $crate::shape::shape_of_field(|v: &$ty| &v.$field),
                __FLAGS,
            )
        }
    }};
}

/// Implements [`Shaped`] for `struct Name(pub Inner)`, where `Inner` is a
/// number, a bool or a string.
#[macro_export]
macro_rules! shape_newtype {
    ($format:ty, $ty:ty, $name:expr) => {
        // SAFETY: the pattern does not compile when the type has another
        // field, and `of_newtype` checks the size.
        unsafe impl $crate::shape::Shaped<$format> for $ty {
            const SHAPE: $crate::shape::ShapeRef<$format> = {
                const _: fn(&$ty) = |v| {
                    type Same<T> = T;
                    let Same::<$ty> { 0: _ } = v;
                };
                static SHAPE: $crate::shape::Shape<$format> = {
                    const __NAME: &str = $name;
                    assert!(::std::mem::offset_of!($ty, 0) == 0);
                    // SAFETY: the only field of the type is at offset 0.
                    unsafe {
                        $crate::shape::Shape::of_newtype::<$ty>(
                            __NAME,
                            $crate::shape::shape_of_field(|v: &$ty| &v.0),
                        )
                    }
                };
                $crate::shape::ShapeRef::new(&SHAPE)
            };
        }
    };
}

/// Implements [`Shaped`] for a type that has its own code ([`Custom`]):
/// `shape_custom!(Json, Name)`, or `shape_custom!(Json, {T: Bound} Name<T>)`.
/// `shape_custom!(Json, text_only {'a} Name<'a>)` is for a type that the
/// engine never makes or copies.
#[macro_export]
macro_rules! shape_custom {
    ($format:ty, text_only $({$($gen:tt)*})? $ty:ty) => {
        // SAFETY: `of_text_only` describes any `Custom` type.
        unsafe impl $(<$($gen)*>)? $crate::shape::Shaped<$format> for $ty {
            const SHAPE: $crate::shape::ShapeRef<$format> =
                $crate::shape::ShapeRef::new(const { &$crate::shape::Shape::of_text_only::<$ty>() });
        }
    };
    ($format:ty, $({$($gen:tt)*})? $ty:ty) => {
        // SAFETY: `of_custom` describes any `Custom` type.
        unsafe impl $(<$($gen)*>)? $crate::shape::Shaped<$format> for $ty {
            const SHAPE: $crate::shape::ShapeRef<$format> =
                $crate::shape::ShapeRef::new(const { &$crate::shape::Shape::of_custom::<$ty>() });
        }
    };
}

#[cfg(test)]
// The macros write `unsafe` here. In another crate the lint does not see it.
#[allow(unsafe_code)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::fmt::Write;

    /// A format that writes debug text.
    enum Text {}
    impl Format for Text {
        type Out = String;
        type In<'a> = &'a str;
        type Error = ();
        type Rules = ();
        type Any = String;
    }

    thread_local! {
        /// The number of live `Counted` values.
        static LIVE: Cell<i32> = const { Cell::new(0) };
    }

    /// A type with its own code that counts its values.
    #[derive(Debug, PartialEq)]
    struct Counted(u8);
    impl Counted {
        fn new(n: u8) -> Counted {
            LIVE.set(LIVE.get() + 1);
            Counted(n)
        }
    }
    impl Default for Counted {
        fn default() -> Self {
            Counted::new(0)
        }
    }
    impl Clone for Counted {
        fn clone(&self) -> Self {
            Counted::new(self.0)
        }
    }
    impl Drop for Counted {
        fn drop(&mut self) {
            LIVE.set(LIVE.get() - 1);
        }
    }
    impl Custom<Text> for Counted {
        const NAME: &'static str = "Counted";
        fn write(&self, out: &mut String) -> Result<(), ()> {
            write!(out, "#{}", self.0).map_err(drop)
        }
        fn read(&mut self, input: &mut &str) -> Result<(), ()> {
            self.0 = input.len() as u8;
            Ok(())
        }
    }
    shape_custom!(Text, Counted);

    /// A type with no shape.
    #[derive(Clone, Debug, Default, PartialEq)]
    struct Unknown(Vec<Counted>);

    #[derive(Debug, Default, PartialEq)]
    struct Name(String);
    shape_newtype!(Text, Name, "a.Name");

    #[derive(Debug, Default, PartialEq)]
    struct Empty;
    shape_struct!(Text, Empty, "Empty", &(), {});

    /// Every kind of field, with an `Option` that has a tag, one that has a
    /// niche, types of size 0 and a type that contains itself.
    #[derive(Debug, Default, PartialEq)]
    struct Node {
        flag: bool,
        byte: u8,
        int: i32,
        long: i64,
        float: f64,
        text: Name,
        shared: Cow<'static, str>,
        maybe_int: Option<u32>,
        maybe_flag: Option<bool>,
        maybe_text: Option<String>,
        #[allow(clippy::option_option)]
        maybe_maybe: Option<Option<u64>>,
        maybe_empty: Option<Empty>,
        empties: Vec<Empty>,
        numbers: Vec<i32>,
        boxed_empty: Box<Empty>,
        counted: Counted,
        counteds: Vec<Option<Counted>>,
        unknown: Unknown,
        next: Option<Box<Node>>,
        nodes: Vec<Node>,
    }
    shape_struct!(Text, Node, "Node", &(), {
        flag: ("flag" 0), byte: ("byte" 0), int: ("int" 0), long: ("long" 0), float: ("float" 0),
        text: ("text" 0), shared: ("shared" 0), maybe_int: ("maybeInt" 0),
        maybe_flag: ("maybeFlag" 0), maybe_text: ("maybeText" 0), maybe_maybe: ("maybeMaybe" 0),
        maybe_empty: ("maybeEmpty" 0), empties: ("empties" 0), numbers: ("numbers" 0),
        boxed_empty: ("boxedEmpty" 0),
        counted: ("counted" 0), counteds: ("counteds" 0), unknown: (opaque 1), next: ("next" 0),
        nodes: ("nodes" 0),
    });

    fn show(v: Ref<'_, Text>, out: &mut String) {
        match v.view() {
            View::Bool(v) => write!(out, "{v} ").unwrap(),
            View::Int(v) => write!(out, "{v} ").unwrap(),
            View::Uint(v) => write!(out, "{v}u ").unwrap(),
            View::Float(v) => write!(out, "{v:.1} ").unwrap(),
            View::Str(v) => write!(out, "{v:?} ").unwrap(),
            View::Struct(v) => {
                out.push('{');
                for (f, v) in v.fields().filter(|(f, _)| f.flags == 0) {
                    out.push_str(f.name());
                    out.push(':');
                    show(v, out);
                }
                out.push('}');
            }
            View::Option(None) => out.push_str("- "),
            View::Option(Some(v)) => show(v, out),
            View::List(v) => {
                out.push('[');
                v.items().for_each(|v| show(v, out));
                out.push(']');
            }
            View::Custom(v) => v.write(out).unwrap(),
        }
    }

    /// Gives every part of `v` a value, `depth` nodes deep.
    fn fill(v: Mut<'_, Text>, depth: usize) {
        match v.view() {
            ViewMut::Bool(v) => *v = true,
            ViewMut::Number(v) => {
                let n = if v.signed { u64::MAX - 1 } else { 250 };
                assert!(matches!(v.bits(), 8 | 32 | 64));
                v.set(n);
            }
            ViewMut::Float(v) => *v = 0.5,
            ViewMut::Str(v) => v.push_str("text"),
            ViewMut::Cow(v) => *v = Cow::Owned("shared".to_string()),
            ViewMut::Struct(mut v) => {
                for i in 0..v.fields().len() {
                    let f = &v.fields()[i];
                    let node = matches!(f.name(), "next" | "nodes");
                    if f.flags == 0 && (!node || depth > 0) {
                        fill(v.field(i), depth - usize::from(node));
                    }
                }
            }
            ViewMut::Option(v) => fill(v.get_or_default(), depth),
            // Enough items to move the block.
            ViewMut::List(mut v) => (0..5).for_each(|_| fill(v.push_default(), depth)),
            ViewMut::Custom(v) => {
                let _ = v.read(&mut "seven77");
            }
        }
    }

    fn node(depth: usize) -> Node {
        Node {
            flag: true,
            byte: 250,
            int: -2,
            long: -2,
            float: 0.5,
            text: Name("text".to_string()),
            shared: Cow::Borrowed("shared"),
            maybe_int: Some(250),
            maybe_flag: Some(true),
            maybe_text: Some("text".to_string()),
            maybe_maybe: Some(Some(250)),
            maybe_empty: Some(Empty),
            empties: vec![Empty, Empty, Empty, Empty, Empty],
            numbers: vec![-2; 5],
            boxed_empty: Box::new(Empty),
            counted: Counted::new(7),
            counteds: (0..5).map(|_| Some(Counted::new(7))).collect(),
            unknown: Unknown::default(),
            next: (depth > 0).then(|| Box::new(node(depth - 1))),
            nodes: (0..5 * depth.min(1)).map(|_| node(depth - 1)).collect(),
        }
    }

    #[test]
    fn a_shape_reads_writes_copies_and_frees_as_the_type_does() {
        {
            let mut v = Node::default();
            assert_eq!(
                Owned::<Text>::default_of::<Empty>().into_value(),
                Some(Empty)
            );
            fill(Mut::new(&mut v), 2);
            // `fill` cannot see into a type with no shape.
            v.unknown.0.push(Counted::new(1));
            let mut want = node(2);
            want.unknown.0.push(Counted::new(1));
            assert_eq!(v, want);

            let (mut got_text, mut want_text) = (String::new(), String::new());
            show(Ref::new(&v), &mut got_text);
            show(Ref::new(&want), &mut want_text);
            assert_eq!(got_text, want_text);
            assert!(got_text.starts_with(
                "{flag:true byte:250u int:-2 long:-2 float:0.5 text:\"text\" shared:\"shared\" \
                 maybeInt:250u maybeFlag:true maybeText:\"text\" maybeMaybe:250u maybeEmpty:{}\
                 empties:[{}{}{}{}{}]numbers:[-2 -2 -2 -2 -2 ]boxedEmpty:{}counted:#7counteds:[#7#7#7#7#7]next:{flag:true"
            ));

            assert_eq!(clone_shaped::<Text, _>(&v), v);
            // Copied fields free the old value; the others stay.
            let mut copy = Node::default();
            copy_fields::<Text, _>(&mut copy, &v, |field, _| field.name() == "nodes");
            assert_eq!(copy.nodes, v.nodes);
            copy.nodes.clear();
            assert_eq!(copy, Node::default());
            copy_fields::<Text, _>(&mut copy, &node(1), |_, _| true);
            assert_eq!(copy, node(1));
            // The parts of a value that a typed change made, and `reset`.
            v.nodes.truncate(1);
            v.nodes.shrink_to_fit();
            v.next = None;
            fill(Mut::new(&mut v.nodes), 0);
            assert_eq!(v.nodes.len(), 6);
            Mut::<Text>::new(&mut v).reset();
            assert_eq!(v, Node::default());
        }
        assert_eq!(LIVE.get(), 0);
    }

    #[test]
    fn an_owned_value_keeps_its_type() {
        const TYPE: OwnedType<Text> = OwnedType::of::<Node>();
        {
            let mut any = Owned::<Text>::new(node(1));
            assert!(any.downcast_ref::<Name>().is_none());
            assert_eq!(any.downcast_ref::<Node>(), Some(&node(1)));
            let copy = any.clone();
            any.downcast_mut::<Node>().unwrap().next = None;
            assert_eq!(copy.into_value::<Node>(), Some(node(1)));
            assert_eq!(format!("{any:?}"), "Node");
            any.as_mut().reset();
            assert_eq!(any.into_value::<Node>(), Some(Node::default()));
            assert_eq!(
                Owned::<Text>::default().into_value::<String>(),
                Some(String::new())
            );

            assert!(TYPE.is::<Node>() && !TYPE.is::<Name>());
            let zero = TYPE.default_value();
            assert_eq!(zero.into_value::<Node>(), Some(Node::default()));
        }
        assert_eq!(LIVE.get(), 0);
    }

    #[test]
    fn an_option_goes_back_to_none() {
        let mut v = Some(Name("a".to_string()));
        let ViewMut::Option(option) = Mut::<Text>::new(&mut v).view() else {
            unreachable!()
        };
        option.clear();
        assert_eq!(v, None);
        let name = <Vec<Option<Box<Name>>> as Shaped<Text>>::SHAPE;
        let inner = name.inner().unwrap().inner().unwrap();
        assert_eq!((name.name(), inner.name()), ("[]", ""));
        assert_eq!(inner.unboxed().name(), "a.Name");
    }
}
