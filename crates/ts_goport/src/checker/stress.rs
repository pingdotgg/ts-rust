//! A strong test for a type store that several checker threads share: is a
//! lazy value a function of its slot? Not in Go, and only in a build with
//! the feature `stress`.
//!
//! At points where no evaluation is open, the checker asks for random lazy
//! values of the program, as another thread would do, and at the end it
//! writes a hash of the content of each lazy value. Two runs with other
//! random numbers must give the same output and the same values.
//!
//! - `GOPORT_STRESS=seed=1,file=20,statement=100,how=walk`: 20 questions
//!   before each file, and one before each 100th statement (a random one).
//!   `how`: `walk` goes from a declaration that other files can reach from
//!   type to type, `constraint` asks for base constraints of known types.
//!   `skip=FILE`: the numbers of the questions to leave out. `only=N`: only
//!   the question N of each checker, and it prints its steps.
//! - `GOPORT_STRESS_DUMP=FILE`: writes the values, 32 bytes each: the kind
//!   (8 letters), the hash of the key, of the value with and without aliases.
//! - `GOPORT_STRESS_SHOW=FILE`: lines `kind key`. Prints these values as text,
//!   and with `GOPORT_STRESS_TREE=1` the hash of each object below them.
//! - `GOPORT_STRESS_LOG=FILE`: one line for each error, with the question
//!   that found it and the files.

use crate::checker::type_objects::TypeKind;
use crate::prelude::*;
use goport_cell::list::List;
use std::io::Write;
use std::sync::OnceLock;

struct Options {
    seed: u64,
    file: u64,
    statement: u64,
    how: String,
    skip: FxHashSet<u64>,
    only: u64,
    dump: Option<String>,
    log: Option<String>,
    show: FxHashSet<(u64, u64)>,
}

fn options() -> &'static Options {
    static OPTIONS: OnceLock<Options> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        let text = std::env::var("GOPORT_STRESS").unwrap_or_default();
        let get = |name: &str| {
            text.split(',')
                .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
        };
        let number = |name| get(name).and_then(|x| x.parse().ok()).unwrap_or(0);
        let lines = |path: Option<String>| {
            path.and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default()
        };
        Options {
            seed: number("seed"),
            file: number("file"),
            statement: number("statement"),
            how: get("how").unwrap_or("walk").to_string(),
            skip: lines(get("skip").map(str::to_string))
                .lines()
                .filter_map(|line| line.trim().parse().ok())
                .collect(),
            only: number("only"),
            dump: std::env::var("GOPORT_STRESS_DUMP").ok(),
            log: std::env::var("GOPORT_STRESS_LOG").ok(),
            show: lines(std::env::var("GOPORT_STRESS_SHOW").ok())
                .lines()
                .filter_map(|line| {
                    let (kind, key) = line.trim().split_once(' ')?;
                    Some((name_number(kind), u64::from_str_radix(key, 16).ok()?))
                })
                .collect(),
        }
    })
}

/// The first 8 letters of `name` as a number.
fn name_number(name: &str) -> u64 {
    let mut bytes = [b' '; 8];
    for (to, from) in bytes.iter_mut().zip(name.bytes()) {
        *to = from;
    }
    u64::from_le_bytes(bytes)
}

fn mix(a: u64, b: u64) -> u64 {
    let x = u128::from(a ^ 0x9e37_79b9_7f4a_7c15) * u128::from(b ^ 0xe703_7ed1_a0b4_28db);
    (x as u64) ^ (x >> 64) as u64 ^ a.rotate_left(23)
}

fn text_hash(text: &str) -> u64 {
    xxhash_rust::xxh3::xxh3_64(text.as_bytes())
}

/// `Checker::stress`.
#[derive(Default)]
pub struct Stress {
    /// All types, symbols and signatures of the checker.
    pub types: Vec<TypeId>,
    pub symbols: Vec<SymbolId>,
    pub signatures: Vec<SignatureId>,
    /// The types that the program itself made, not a question.
    own_types: Vec<TypeId>,
    /// The declarations and type nodes that other files can reach. The first
    /// `own` are not in a default library file.
    reachable: Vec<Node>,
    own: usize,
    questions: u64,
    /// The number of the open question, or 0.
    open: u64,
    what: String,
    random: u64,
    file: Node,
}

/// The key or the value of a lazy value.
#[derive(Clone)]
enum Part {
    Type(TypeId),
    Symbol(SymbolId),
    Signature(SignatureId),
    Node(Node),
    Types(List<TypeId>),
    /// Symbols by their declarations.
    Names(List<SymbolId>),
    Table(SymbolTable),
    Number(u64),
    Many(Vec<Part>),
}
use Part::{Many, Number as Num, Signature as Sig, Symbol as Sym, Type as Ty};

/// Hashes of the content of objects.
#[derive(Default)]
struct Hasher {
    known: FxHashMap<u32, (u64, u64)>,
    files: FxHashMap<usize, u64>,
    /// The objects that are being hashed, with their depth.
    open: FxHashMap<u32, usize>,
    /// The lowest open object that was met again.
    low: usize,
    /// The objects that this root needed, and the roots that needed too many.
    work: u32,
    too_big: u32,
    /// `GOPORT_STRESS_TREE`: the open objects, each step to an object below,
    /// and the hashes.
    tree: Option<(Vec<u32>, Vec<(u32, u32)>, Vec<(u32, u64)>)>,
}

impl Stress {
    /// The checker made `t`.
    pub(crate) fn add_type(&mut self, t: TypeId) {
        self.types.push(t);
        if self.open == 0 {
            self.own_types.push(t);
        }
    }
}

impl Checker {
    // ── Random questions ──────────────────────────────────────────────

    fn stress_random(&mut self, below: usize) -> usize {
        self.stress.random = mix(self.stress.random, 0x5851_f42d_4c95_7f2d);
        (self.stress.random >> 7) as usize % below.max(1)
    }

    /// No evaluation is open. Go leaves an entry on the stack of the type
    /// resolutions after the type of a `module.exports` symbol
    /// (checker.go:17008 returns without the pop). It has its value.
    fn stress_is_clean(&mut self) -> bool {
        let mut left = self.type_resolutions.clone().into_iter();
        left.all(|entry| self.type_resolution_has_property(&entry))
            && self.contextual_infos.is_empty()
            && self.inference_context_infos.is_empty()
            && self.contextual_binding_patterns.is_empty()
            && self.flow_loop_stack.is_empty()
            && self.variance_stack.is_empty()
            && self.awaited_type_stack.is_empty()
            && self.reverse_mapped_source_stack.is_empty()
            && self.call_resolution_stack.is_empty()
            && self.active_mappers.is_empty()
            && self.instantiation_stack.is_empty()
            && self.resolving_explicit_type_of_symbol.is_empty()
            && self.inline_level == 0
            && self.serialization_level == 0
    }

    /// The checker starts with a file.
    pub(crate) fn stress_file(&mut self, file: Node) {
        self.stress.file = file;
        for _ in 0..options().file {
            self.stress_ask();
        }
    }

    /// The checker starts with a statement or a member.
    pub(crate) fn stress_statement(&mut self) {
        let every = options().statement;
        if every != 0 && self.stress.open == 0 {
            self.stress.random = mix(self.stress.random, options().seed);
            if self.stress_random(every as usize) == 0 {
                self.stress_ask();
            }
        }
    }

    fn stress_ask(&mut self) {
        if self.stress.open != 0 || !self.stress_is_clean() {
            return;
        }
        if self.stress.reachable.is_empty() {
            let is_library =
                |file: &Node| is_source_file_default_library(&source_file_info(*file).path());
            let files = crate::program::source_files().into_iter();
            let (library, own): (Vec<Node>, Vec<Node>) = files.partition(is_library);
            let mut found = Vec::new();
            for file in own {
                add_reachable(file, &mut found);
            }
            self.stress.own = found.len();
            for file in library {
                add_reachable(file, &mut found);
            }
            self.stress.reachable = found;
        }
        self.stress.questions += 1;
        let number = self.stress.questions;
        let only = options().only;
        if options().skip.contains(&number) || only != 0 && only != number {
            return;
        }
        let save_random = self.stress.random;
        self.stress.random = mix(options().seed, number);
        self.stress.open = number;
        let save_current_node = self.current_node;
        let save_instantiation_count = self.instantiation_count;
        let resolutions = self.type_resolutions.len();
        self.instantiation_count = 0;
        let node = self.stress_node_to_ask();
        self.current_node = node;
        if options().how == "constraint" {
            self.stress_constraints(node);
        } else {
            self.stress_walk(node);
        }
        self.current_node = save_current_node;
        self.instantiation_count = save_instantiation_count;
        self.stress.open = 0;
        self.stress.random = save_random;
        assert!(self.stress_is_clean(), "question {number} left a stack");
        self.type_resolutions.truncate(resolutions);
    }

    /// A random declaration or type node, 7 of 8 times not of the library.
    fn stress_node_to_ask(&mut self) -> Node {
        let own = self.stress.own;
        let all = self.stress.reachable.len();
        let n = if own != 0 && self.stress_random(8) != 0 {
            own
        } else {
            all
        };
        let i = self.stress_random(n);
        self.stress.reachable[i]
    }

    fn stress_constraints(&mut self, node: Node) {
        if is_type_parameter_declaration(node) {
            let t = self.get_declared_type_of_symbol(node.symbol());
            self.get_base_constraint_of_type(t);
        }
        for _ in 0..4 {
            let i = self.stress_random(self.stress.own_types.len());
            let t = self.stress.own_types[i];
            self.get_base_constraint_of_type(t);
        }
    }

    /// Goes from the declaration or type node `node` from type to type.
    fn stress_walk(&mut self, node: Node) {
        let start = self.stress_start(node);
        if options().only != 0 {
            let text = self.stress_text(&Part::Node(node));
            self.stress_say(&text, start);
        }
        let mut t = start;
        for _ in 0..12 {
            if t.is_nil() || t.kind() == TypeKind::Intrinsic {
                t = start;
                if t.is_nil() {
                    return;
                }
            }
            t = self.stress_step(t);
            self.stress_say("step", t);
        }
    }

    fn stress_say(&mut self, what: &str, t: TypeId) {
        if options().only != 0 {
            let text = self.stress_text(&Ty(t));
            eprintln!("SAY {what} {text}");
        }
    }

    fn stress_start(&mut self, node: Node) -> TypeId {
        if is_type_node(node) {
            return self.get_type_from_type_node(node);
        }
        let symbol = self.get_merged_symbol(node.symbol());
        if symbol.is_nil() {
            return TypeId::NIL;
        }
        let flags = symbol.flags();
        if flags.intersects(SymbolFlags::ALIAS) {
            let target = self.resolve_alias(symbol);
            if target == self.unknown_symbol || target.flags().intersects(SymbolFlags::MODULE) {
                return TypeId::NIL;
            }
            return self.get_type_of_symbol(symbol);
        }
        if flags.intersects(SymbolFlags::MODULE) && self.stress_random(2) == 0 {
            self.get_exports_of_symbol(symbol);
        }
        if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE)
            && self.stress_random(3) == 0
        {
            self.get_members_of_symbol(symbol);
        }
        let is_type = flags.intersects(SymbolFlags::TYPE);
        if is_type && (!flags.intersects(SymbolFlags::VALUE) || self.stress_random(2) == 0) {
            return self.get_declared_type_of_symbol(symbol);
        }
        if flags.intersects(SymbolFlags::ACCESSOR) && self.stress_random(2) == 0 {
            return self.get_write_type_of_symbol(symbol);
        }
        self.get_type_of_symbol(symbol)
    }

    fn stress_step(&mut self, t: TypeId) -> TypeId {
        let step = self.stress_random(18);
        if options().only != 0 {
            eprintln!("SAY   {step}");
        }
        match step {
            0..=3 => {
                let apparent = self.get_apparent_type(t);
                let properties = self.get_properties_of_type(apparent);
                if properties.is_empty() {
                    return apparent;
                }
                let i = self.stress_random(properties.len());
                self.get_type_of_symbol(properties[i])
            }
            4..=6 => {
                let kind = if self.stress_random(4) == 0 {
                    SignatureKind::CONSTRUCT
                } else {
                    SignatureKind::CALL
                };
                let signatures = self.get_signatures_of_type(t, kind);
                if signatures.is_empty() {
                    return t;
                }
                let i = self.stress_random(signatures.len());
                let signature = signatures[i];
                let n = signature.parameters().len();
                if n != 0 && self.stress_random(3) == 0 {
                    let i = self.stress_random(n);
                    return self.get_type_of_symbol(signature.parameters()[i]);
                }
                self.get_type_predicate_of_signature(signature);
                self.get_return_type_of_signature(signature)
            }
            7 => self.get_base_constraint_of_type(t),
            8 => {
                let c = self.get_constraint_of_type(t);
                if t.kind() == TypeKind::TypeParameter {
                    self.get_default_from_type_parameter(t);
                }
                c
            }
            9 | 10 => {
                if !t.kind().is_reference() {
                    return t;
                }
                let target = t.target();
                if target.kind() == TypeKind::Interface {
                    self.get_variances(target);
                    self.get_base_types(target);
                }
                let arguments = self.get_type_arguments(t);
                if arguments.is_empty() {
                    return t;
                }
                let i = self.stress_random(arguments.len());
                arguments[i]
            }
            11 => {
                let t = self.get_reduced_type(t);
                if t.kind().is_union_or_intersection() {
                    let i = self.stress_random(t.types().len());
                    return t.types()[i];
                }
                t
            }
            12 => self.get_widened_type(t),
            13 => self.get_index_type(t),
            14 => {
                if t.kind() == TypeKind::Conditional {
                    let yes = self.get_true_type_from_conditional_type(t);
                    let no = self.get_false_type_from_conditional_type(t);
                    return if self.stress_random(2) == 0 { yes } else { no };
                }
                self.get_awaited_type_no_alias(t)
            }
            _ => {
                let node = self.stress_node_to_ask();
                let other = self.stress_start(node);
                if options().only != 0 {
                    let text = self.stress_text(&Part::Node(node));
                    self.stress_say(&text, other);
                }
                if other.is_some() {
                    self.is_type_assignable_to(t, other);
                }
                t
            }
        }
    }

    /// The checker reports `diagnostic`.
    pub(crate) fn stress_error(&mut self, diagnostic: &Diagnostic) {
        let Some(path) = &options().log else { return };
        let file = diagnostic.file();
        let name = |file: Node| {
            if file.is_some() {
                source_file_file_name(file)
            } else {
                ""
            }
        };
        let checked = file.is_some()
            && self
                .find_source_file_links(file)
                .is_some_and(|links| links.type_checked);
        let line = format!(
            "TS{} {} {} question {} checked {} during {}\n",
            diagnostic.code(),
            name(file),
            diagnostic.pos(),
            self.stress.open,
            u8::from(checked),
            if file == self.stress.file {
                "="
            } else {
                name(self.stress.file)
            },
        );
        if let Ok(mut out) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = out.write_all(line.as_bytes());
        }
    }

    // ── Content hashes ────────────────────────────────────────────────

    /// The hash of the object `bits`, by `compute` once. An object that is
    /// open gives `shallow`, and no object that saw this keeps its hash but
    /// the open one: so a hash does not depend on where the walk began.
    fn stress_once(
        &self,
        h: &mut Hasher,
        bits: u32,
        shallow: u64,
        compute: impl FnOnce(&Self, &mut Hasher) -> (u64, u64),
    ) -> (u64, u64) {
        if let Some((open, steps, _)) = &mut h.tree {
            steps.push((open.last().copied().unwrap_or(0), bits));
        }
        if let Some(&x) = h.known.get(&bits) {
            return x;
        }
        if let Some(&depth) = h.open.get(&bits) {
            h.low = h.low.min(depth);
            return (shallow, shallow);
        }
        let depth = h.open.len();
        if depth == 0 {
            h.work = 0;
        }
        h.work += 1;
        if depth > 60 || h.work > 20_000 {
            h.too_big += u32::from(h.work == 20_001);
            h.low = 0;
            return (shallow, shallow);
        }
        h.open.insert(bits, depth);
        let outer = std::mem::replace(&mut h.low, usize::MAX);
        if let Some((open, ..)) = &mut h.tree {
            open.push(bits);
        }
        let x = compute(self, h);
        if let Some((open, _, hashes)) = &mut h.tree {
            open.pop();
            hashes.push((bits, x.0));
        }
        h.open.remove(&bits);
        if h.low >= depth {
            h.known.insert(bits, x);
            h.low = outer;
        } else {
            h.low = h.low.min(outer);
        }
        x
    }

    fn stress_node(&self, h: &mut Hasher, node: Node) -> u64 {
        if node.is_nil() {
            return 7;
        }
        let file = *h.files.entry(node.file_index()).or_insert_with(|| {
            let root = get_source_file_of_node(node);
            if root.is_nil() {
                return 3;
            }
            // The lib files are next to the binary.
            let name = source_file_file_name(root);
            let lib = name.rfind("/lib.").map_or(0, |at| at + 1);
            text_hash(&name[lib..])
        });
        let place = u64::from(node.pos() as u32) << 32 | u64::from(node.end() as u32);
        mix(mix(file, place), node.kind().0 as u64)
    }

    /// The name of a unique symbol ends with a number that is not the same
    /// in each run.
    fn stress_name(name: Name) -> u64 {
        let s = name.as_str();
        let text = s.trim_end_matches(|c: char| c.is_ascii_digit());
        text_hash(if text.ends_with('@') { text } else { s })
    }

    /// A symbol by its declarations and its name.
    fn stress_declaration(&self, h: &mut Hasher, s: SymbolId) -> u64 {
        if s.is_nil() {
            return 5;
        }
        let mut x = Self::stress_name(s.name());
        for &d in s.declarations().iter().take(8) {
            x = mix(x, self.stress_node(h, d));
        }
        if s.declarations().is_empty() && s.parent().is_some() {
            x = mix(x, Self::stress_name(s.parent().name()));
        }
        x
    }

    fn stress_symbol(&self, h: &mut Hasher, s: SymbolId) -> u64 {
        let declared = self.stress_declaration(h, s);
        if s.is_nil()
            || !s.flags().intersects(SymbolFlags::TRANSIENT) && s.check_flags() == CheckFlags::NONE
        {
            return declared;
        }
        self.stress_once(h, s.bits(), declared, |c, h| {
            let links = c.value_symbol_links_without_id(s);
            let mapped = c.find_mapped_symbol_links(s);
            let resolved = links.resolved_type();
            let mut x = declared;
            if links.target().is_some() && s.check_flags().intersects(CheckFlags::INSTANTIATED) {
                // `instantiate_symbol` gives the target itself when its type
                // is known and has no type variables. Such a copy counts as
                // the target.
                let of_target = c
                    .value_symbol_links_without_id(links.target())
                    .resolved_type();
                x = c.stress_symbol(h, links.target());
                let flags = of_target.object_flags();
                let same = of_target.is_some()
                    && (of_target == resolved
                        || resolved.is_nil()
                            && flags
                                .intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED)
                            && !flags.intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES));
                if !same {
                    x = mix(x, c.stress_mapper(h, links.mapper()));
                }
            } else if mapped.is_some() && mapped.containing_type().is_some() {
                x = mix(mix(x, 11), c.stress_type(h, mapped.containing_type()).0);
            } else if s.check_flags().intersects(CheckFlags::REVERSE_MAPPED) {
                let r = c.find_reverse_mapped_symbol_links(s);
                for t in [r.property_type(), r.mapped_type(), r.constraint_type()] {
                    x = mix(x, c.stress_type(h, t).0);
                }
            } else if resolved.is_some()
                && !s.check_flags().intersects(CheckFlags::LATE)
                && !s.flags().intersects(
                    SymbolFlags::TYPE
                        | SymbolFlags::MODULE
                        | SymbolFlags::FUNCTION
                        | SymbolFlags::BLOCK_SCOPED_VARIABLE
                        | SymbolFlags::ALIAS,
                )
            {
                // Made with its type. The others are merged symbols.
                x = mix(mix(x, 13), c.stress_type(h, resolved).0);
            }
            (x, x)
        })
        .0
    }

    fn stress_mapper(&self, h: &mut Hasher, m: MapperId) -> u64 {
        use crate::checker::mapper::MapperData;
        if m.is_nil() {
            return 9;
        }
        self.stress_once(h, m.bits(), 10, |c, h| {
            let mut pair = |s: TypeId, t: TypeId| {
                if s == t {
                    0
                } else {
                    mix(c.stress_type(h, s).0, c.stress_type(h, t).0)
                }
            };
            let x = match m.data() {
                MapperData::Simple => pair(m.source(), m.target()),
                MapperData::Array => m
                    .sources()
                    .iter()
                    .zip(m.targets().iter())
                    .fold(0u64, |x, (&s, &t)| x.wrapping_add(pair(s, t))),
                MapperData::ArrayToSingle => m
                    .sources()
                    .iter()
                    .fold(0u64, |x, &s| x.wrapping_add(pair(s, m.target()))),
                MapperData::Merged | MapperData::Composite => {
                    let x = mix(m.data() as u64, c.stress_mapper(h, m.m1()));
                    mix(x, c.stress_mapper(h, m.m2()))
                }
                other => other as u64,
            };
            (x, x)
        })
        .0
    }

    /// The mapper of a copied type parameter without the part that maps the
    /// originals to the copies.
    fn stress_copy_mapper(&self, h: &mut Hasher, t: TypeId) -> u64 {
        use crate::checker::mapper::MapperData;
        let m = t.mapper();
        match if m.is_nil() {
            MapperData::Base
        } else {
            m.data()
        } {
            MapperData::Merged | MapperData::Composite => self.stress_mapper(h, m.m2()),
            MapperData::Simple if m.target() == t => 9,
            MapperData::Array if m.targets().contains(&t) => 9,
            _ => self.stress_mapper(h, m),
        }
    }

    fn stress_signature(&self, h: &mut Hasher, s: SignatureId) -> u64 {
        if s.is_nil() {
            return 6;
        }
        let shallow = mix(
            self.stress_node(h, s.declaration()),
            (s.flags().bits() as u64) << 8 | s.min_argument_count() as u64,
        );
        self.stress_once(h, s.bits(), shallow, |c, h| {
            let mut x = shallow;
            if s.composite().is_some() {
                x = mix(x, 31 + u64::from(s.composite().is_union()));
                for &part in &s.composite().signatures() {
                    x = mix(x, c.stress_signature(h, part));
                }
            }
            if s.target().is_some() {
                x = mix(x, c.stress_signature(h, s.target()));
                x = mix(x, c.stress_mapper(h, s.mapper()));
            } else if s.declaration().is_nil() {
                for &p in &s.parameters() {
                    x = mix(x, c.stress_symbol(h, p));
                }
                x = mix(x, c.stress_type(h, s.resolved_return_type()).0);
            }
            (x, x)
        })
        .0
    }

    fn stress_index_info(&self, h: &mut Hasher, i: IndexInfoId) -> (u64, u64) {
        let (k, v) = (
            self.stress_type(h, i.key_type()),
            self.stress_type(h, i.value_type()),
        );
        let r = u64::from(i.is_readonly());
        (mix(mix(k.0, v.0), r), mix(mix(k.1, v.1), r))
    }

    fn stress_types(&self, h: &mut Hasher, tag: u64, types: &[TypeId]) -> (u64, u64) {
        types.iter().fold((tag, tag), |x, &t| {
            let e = self.stress_type(h, t);
            (mix(x.0, e.0), mix(x.1, e.1))
        })
    }

    /// The content of a type: with aliases, and without.
    fn stress_type(&self, h: &mut Hasher, t: TypeId) -> (u64, u64) {
        if t.is_nil() {
            return (4, 4);
        }
        let tag = mix(41 + t.kind() as u64, t.flags().bits() as u64);
        let shallow = mix(tag, self.stress_declaration(h, t.symbol()));
        self.stress_once(h, t.bits(), shallow, |c, h| {
            let (mut a, b) = c.stress_type_parts(h, t, tag, shallow);
            if t.alias().is_some() {
                let x = c.stress_declaration(h, t.alias().symbol());
                a = mix(
                    mix(a, 67),
                    c.stress_types(h, x, &t.alias().type_arguments()).0,
                );
            }
            (a, b)
        })
    }

    fn stress_type_parts(&self, h: &mut Hasher, t: TypeId, tag: u64, shallow: u64) -> (u64, u64) {
        let same = |x: u64| (mix(tag, x), mix(tag, x));
        let both = |x: (u64, u64), y: u64| (mix(x.0, y), mix(x.1, y));
        match t.kind() {
            TypeKind::Intrinsic => {
                // Two intrinsic types can have one name.
                let known = t.id() < 200;
                same(mix(
                    text_hash(t.name().as_str()),
                    if known { u64::from(t.id()) } else { 0 },
                ))
            }
            TypeKind::Literal => {
                let value = text_hash(&format!("{:?}", t.literal_value()));
                same(mix(mix(value, shallow), u64::from(t.fresh_type() == t)))
            }
            TypeKind::UniqueESSymbol => (shallow, shallow),
            TypeKind::TypeParameter => {
                if t.target().is_some() {
                    let target = self.stress_type(h, t.target()).0;
                    same(mix(mix(target, 43), self.stress_copy_mapper(h, t)))
                } else {
                    let declared = t.symbol().is_some()
                        && self.find_declared_type_links(t.symbol()).declared_type() == t;
                    let made = if declared || t.is_this_type() {
                        1
                    } else if t.constraint() == self.no_constraint_type {
                        // Asked, and there is none.
                        self.stress_type(h, TypeId::NIL).0
                    } else {
                        self.stress_type(h, t.constraint()).0
                    };
                    same(mix(mix(shallow, u64::from(t.is_this_type())), made))
                }
            }
            TypeKind::Index => both(
                self.stress_types(h, tag, &[t.target()]),
                t.index_flags().bits() as u64,
            ),
            TypeKind::IndexedAccess => both(
                self.stress_types(h, tag, &[t.object_type(), t.index_type()]),
                t.access_flags().bits() as u64,
            ),
            TypeKind::TemplateLiteral => {
                let texts = t
                    .texts()
                    .iter()
                    .fold(tag, |x, s| mix(x, text_hash(s.as_str())));
                self.stress_types(h, texts, &t.types())
            }
            TypeKind::StringMapping => self.stress_types(h, shallow, &[t.target()]),
            TypeKind::Substitution => self.stress_types(h, tag, &[t.base_type(), t.constraint()]),
            TypeKind::Conditional => {
                let node = self.stress_node(h, t.root().node());
                let mapper = self.stress_mapper(h, t.mapper());
                let combined = t.combined_mapper().is_some() && t.combined_mapper() != t.mapper();
                let x = self.stress_types(h, tag, &[t.check_type(), t.extends_type()]);
                both(both(both(x, node), mapper), u64::from(combined))
            }
            TypeKind::Union => {
                let (mut x, mut y) = (0u64, 0u64);
                for &u in &t.types() {
                    let e = self.stress_type(h, u);
                    x = x.wrapping_add(mix(47, e.0));
                    y = y.wrapping_add(mix(47, e.1));
                }
                (
                    mix(mix(tag, x), self.stress_type(h, t.origin()).0),
                    mix(tag, y),
                )
            }
            TypeKind::Intersection => self.stress_types(h, tag, &t.types()),
            TypeKind::Tuple if t.target() == t => {
                let mut x = mix(tag, u64::from(t.readonly()));
                for &e in &t.element_infos() {
                    x = mix(x, e.flags().bits() as u64);
                    x = mix(x, self.stress_node(h, e.labeled_declaration()));
                }
                (x, x)
            }
            TypeKind::ReverseMapped => {
                self.stress_types(h, 59, &[t.source(), t.mapped_type(), t.constraint_type()])
            }
            TypeKind::EvolvingArray => self.stress_types(h, 61, &[t.element_type()]),
            _ if t.kind().is_reference() && t.target().is_some() && t.target() != t => {
                let x = self.stress_types(h, tag, &[t.target()]);
                if t.node().is_some() {
                    let node = self.stress_node(h, t.node());
                    both(both(x, node), self.stress_mapper(h, t.mapper()))
                } else {
                    let y = self.stress_types(h, 0, &t.resolved_type_arguments());
                    (mix(x.0, y.0), mix(x.1, y.1))
                }
            }
            kind => {
                if t.target().is_some() && t.target() != t {
                    let x = self.stress_types(h, tag, &[t.target()]);
                    return both(x, self.stress_mapper(h, t.mapper()));
                }
                let mut x = shallow;
                if kind == TypeKind::Mapped {
                    x = mix(x, self.stress_node(h, t.declaration()));
                }
                if kind == TypeKind::InstantiationExpression {
                    x = mix(x, self.stress_node(h, t.node()));
                }
                x = mix(
                    x,
                    t.object_flags()
                        .intersects(ObjectFlags::FRESH_LITERAL)
                        .into(),
                );
                let lazy = t.symbol().is_some()
                    && t.symbol().flags().intersects(
                        SymbolFlags::FUNCTION
                            | SymbolFlags::METHOD
                            | SymbolFlags::CLASS
                            | SymbolFlags::INTERFACE
                            | SymbolFlags::ENUM
                            | SymbolFlags::VALUE_MODULE
                            | SymbolFlags::TYPE_LITERAL,
                    );
                if !lazy
                    && t.object_flags().intersects(ObjectFlags::ANONYMOUS)
                    && t.object_flags().intersects(ObjectFlags::MEMBERS_RESOLVED)
                {
                    let m = self.stress_members(h, t, true);
                    return (mix(x, m.0), mix(x, m.1));
                }
                (x, x)
            }
        }
    }

    /// The resolved members of `t`. `with_types`: also the types of the
    /// properties, for a type that is made with its members.
    fn stress_members(&self, h: &mut Hasher, t: TypeId, with_types: bool) -> (u64, u64) {
        let mut a = 0u64;
        for p in t.layout_properties().declared() {
            let flags =
                p.flags() & (SymbolFlags::OPTIONAL | SymbolFlags::METHOD | SymbolFlags::ACCESSOR);
            let mut x = mix(self.stress_declaration(h, p), flags.bits() as u64);
            x = mix(x, p.check_flags().intersects(CheckFlags::READONLY).into());
            if with_types {
                x = mix(x, self.stress_symbol(h, p));
            }
            a = a.wrapping_add(x);
        }
        for &s in &t.signatures() {
            a = mix(
                a,
                if with_types {
                    self.stress_signature(h, s)
                } else {
                    self.stress_node(h, s.declaration())
                },
            );
        }
        let mut b = a;
        for &i in &t.index_infos() {
            let x = self.stress_index_info(h, i);
            (a, b) = (mix(a, x.0), mix(b, x.1));
        }
        (mix(71, a), mix(71, b))
    }

    fn stress_part(&self, h: &mut Hasher, part: &Part) -> (u64, u64) {
        let one = |x| (x, x);
        match part {
            Part::Type(t) => self.stress_type(h, *t),
            Part::Symbol(s) => one(self.stress_symbol(h, *s)),
            Part::Signature(s) => one(self.stress_signature(h, *s)),
            Part::Node(n) => one(self.stress_node(h, *n)),
            Part::Number(n) => one(*n),
            Part::Types(list) => self.stress_types(h, 2, list),
            Part::Names(list) => one(list
                .iter()
                .fold(2, |x, &s| mix(x, self.stress_declaration(h, s)))),
            Part::Table(table) => one((0..table.slots()).fold(2, |x: u64, i| {
                let s = table.symbol_at(i);
                if s.is_nil() {
                    x
                } else {
                    x.wrapping_add(mix(3, self.stress_declaration(h, s)))
                }
            })),
            Part::Many(parts) => parts.iter().fold((2, 2), |x, part| {
                let y = self.stress_part(h, part);
                (mix(x.0, y.0), mix(x.1, y.1))
            }),
        }
    }

    fn stress_text(&mut self, part: &Part) -> String {
        let cut = |s: String| s.chars().take(300).collect::<String>().replace('\n', " ");
        let place = |node: Node| {
            if node.is_nil() {
                return String::new();
            }
            let file = get_source_file_of_node(node);
            format!(
                "{:?} at {}:{}",
                node.kind(),
                source_file_file_name(file),
                node.pos()
            )
        };
        match part {
            Part::Type(t) if t.is_nil() => "nil".into(),
            Part::Type(t) => {
                let text = cut(self.type_to_string_exported(*t));
                format!("[{:?} #{} {text}]", t.kind(), t.id())
            }
            Part::Symbol(s) if s.is_nil() => "nil".into(),
            Part::Symbol(s) => {
                let d = s.declarations().first().copied().unwrap_or(Node::NIL);
                format!("<{} {}>", s.name().as_str(), place(d))
            }
            Part::Signature(s) if s.is_nil() => "nil".into(),
            Part::Signature(s) => format!("({})", place(s.declaration())),
            Part::Node(n) => place(*n),
            Part::Number(n) => n.to_string(),
            Part::Types(list) => {
                let parts: Vec<_> = list
                    .iter()
                    .take(8)
                    .map(|&t| self.stress_text(&Ty(t)))
                    .collect();
                format!("{} types {}", list.len(), parts.join(" "))
            }
            Part::Names(list) => {
                let names: Vec<_> = list.iter().take(12).map(|s| s.name().as_str()).collect();
                format!("{} symbols {}", list.len(), names.join(" "))
            }
            Part::Table(table) => format!("table of {}", table.len()),
            Part::Many(parts) => {
                let parts: Vec<_> = parts.iter().map(|part| self.stress_text(part)).collect();
                parts.join(" , ")
            }
        }
    }

    // ── All lazy values ───────────────────────────────────────────────

    /// The end of the run of this checker.
    pub(crate) fn stress_end(&mut self) {
        let options = options();
        if options.dump.is_none() && options.show.is_empty() {
            return;
        }
        let mut all: Vec<(&'static str, Part, Part)> = Vec::new();
        self.stress_type_values(&mut all);
        self.stress_symbol_values(&mut all);
        self.stress_node_values(&mut all);
        self.stress_table_values(&mut all);
        let mut h = Hasher::default();
        let mut out = Vec::with_capacity(all.len() * 32);
        for (kind, key, value) in &all {
            let kind_number = name_number(kind);
            let k = self.stress_part(&mut h, key).0;
            if options.show.contains(&(kind_number, k)) {
                let (key, text) = (self.stress_text(key), self.stress_text(value));
                let v = self.stress_part(&mut h, value);
                eprintln!(
                    "SHOW {kind} {k:016x} {:016x} {:016x} | {key} | {key} => {text}",
                    v.0, v.1
                );
                if std::env::var_os("GOPORT_STRESS_TREE").is_some() {
                    self.stress_tree(value);
                }
            }
            if options.dump.is_some() {
                let v = self.stress_part(&mut h, value);
                for x in [kind_number, k, v.0, v.1] {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
        }
        if let Some(path) = &options.dump {
            std::fs::write(path, &out).expect("GOPORT_STRESS_DUMP");
        }
        eprintln!(
            "STRESS checker {} questions {} types {} values {} too big {}",
            self.id,
            self.stress.questions,
            self.stress.types.len(),
            all.len(),
            h.too_big
        );
    }

    fn stress_tree(&mut self, value: &Part) {
        let mut h = Hasher {
            tree: Some(Default::default()),
            ..Hasher::default()
        };
        self.stress_part(&mut h, value);
        let (_, steps, hashes) = h.tree.unwrap_or_default();
        let mut objects: FxHashMap<u32, Part> = FxHashMap::default();
        let stress = &self.stress;
        objects.extend(stress.types.iter().map(|&t| (t.bits(), Ty(t))));
        objects.extend(stress.symbols.iter().map(|&s| (s.bits(), Sym(s))));
        objects.extend(stress.signatures.iter().map(|&s| (s.bits(), Sig(s))));
        for (bits, hash) in hashes {
            let text = match objects.get(&bits).cloned() {
                Some(part) => self.stress_text(&part),
                None => "?".into(),
            };
            eprintln!("TREE {bits} {hash:016x} {text}");
        }
        for (from, to) in steps {
            eprintln!("STEP {from} {to}");
        }
    }

    fn stress_type_values(&mut self, all: &mut Vec<(&'static str, Part, Part)>) {
        for i in 0..self.stress.types.len() {
            let t = self.stress.types[i];
            let mut add = |kind: &'static str, value: TypeId| {
                if value.is_some() {
                    all.push((kind, Ty(t), Ty(value)));
                }
            };
            let kind = t.kind();
            if matches!(
                kind,
                TypeKind::Nil | TypeKind::Intrinsic | TypeKind::Literal | TypeKind::UniqueESSymbol
            ) {
                continue;
            }
            add("BaseConstr", t.resolved_base_constraint());
            match kind {
                TypeKind::TypeParameter => {
                    add("Constraint", t.constraint());
                    add("DefaultTP", t.resolved_default_type());
                }
                TypeKind::Conditional => {
                    add("CTrue", t.resolved_true_type());
                    add("CFalse", t.resolved_false_type());
                    add("CInfer", t.resolved_inferred_true_type());
                    add("CDefault", t.resolved_default_constraint());
                    add("CDistrib", t.resolved_constraint_of_distributive());
                }
                TypeKind::Mapped => {
                    add("MapConstr", t.constraint_type());
                    add("MapName", t.name_type());
                    add("MapTempl", t.template_type());
                    add("MapModif", t.modifiers_type());
                    add("Apparent", t.resolved_apparent_type());
                }
                TypeKind::Union | TypeKind::Intersection => {
                    if kind == TypeKind::Union {
                        add("Reduced", t.resolved_reduced_type());
                    } else {
                        add("Apparent", t.resolved_apparent_type());
                    }
                    if !t.resolved_properties().is_nil() {
                        all.push(("UProps", Ty(t), Part::Names(t.resolved_properties())));
                    }
                    for i in 0..t.property_cache().slots() {
                        let s = t.property_cache().symbol_at(i);
                        if s.is_some() {
                            let name = Num(Self::stress_name(s.name()));
                            let ty = self.value_symbol_links_without_id(s).resolved_type();
                            // Not the bits that are computed later.
                            let flags = Num((s.check_flags().bits() & 0xfffffe) as u64);
                            let names = Part::Names(self.list(&[s]));
                            all.push((
                                "UProp",
                                Many(vec![Ty(t), name.clone()]),
                                Many(vec![names, flags]),
                            ));
                            if ty.is_some() {
                                all.push(("UPropType", Many(vec![Ty(t), name]), Ty(ty)));
                            }
                        }
                    }
                }
                TypeKind::Interface => {
                    add("BaseCtor", t.resolved_base_constructor_type());
                    if t.base_types_resolved() {
                        all.push(("BaseTypes", Ty(t), Part::Types(t.resolved_base_types())));
                    }
                }
                _ => {}
            }
            if kind.is_reference() && t.node().is_some() && !t.resolved_type_arguments().is_nil() {
                all.push(("TypeArgs", Ty(t), Part::Types(t.resolved_type_arguments())));
            }
            if kind.is_structured() && t.object_flags().intersects(ObjectFlags::MEMBERS_RESOLVED) {
                let mut h = Hasher::default();
                let m = self.stress_members(&mut h, t, false);
                all.push(("Members", Ty(t), Num(m.0)));
                if !t.index_infos().is_empty() {
                    let mut parts = Vec::new();
                    for &i in &t.index_infos() {
                        parts.push(Ty(i.key_type()));
                        parts.push(Ty(i.value_type()));
                    }
                    all.push(("IndexInfo", Ty(t), Many(parts)));
                }
            }
        }
        for i in 0..self.stress.signatures.len() {
            let s = self.stress.signatures[i];
            if s.resolved_return_type().is_some() {
                all.push(("RetType", Sig(s), Ty(s.resolved_return_type())));
            }
            let p = s.resolved_type_predicate();
            if p.is_some() {
                let value = if p == self.no_type_predicate {
                    vec![Num(0)]
                } else {
                    vec![
                        Num(1 + p.kind().0 as u64),
                        Num(p.parameter_index() as u64),
                        Ty(p.type_()),
                    ]
                };
                all.push(("Predicate", Sig(s), Many(value)));
            }
        }
    }

    fn stress_symbol_values(&mut self, all: &mut Vec<(&'static str, Part, Part)>) {
        let mut symbols: Vec<SymbolId> = Vec::new();
        for file in crate::program::source_files() {
            each_node(file, &mut |node| {
                if node.symbol().is_some() {
                    symbols.push(node.symbol());
                }
                true
            });
        }
        symbols.extend_from_slice(&self.stress.symbols);
        let mut seen = FxHashSet::default();
        for s in symbols {
            if !seen.insert(s) {
                continue;
            }
            let links = self.value_symbol_links_without_id(s);
            let made = s.flags().intersects(SymbolFlags::TRANSIENT)
                && s.declarations().is_empty()
                && links.target().is_nil();
            if links.resolved_type().is_some() && !made {
                all.push(("SymType", Sym(s), Ty(links.resolved_type())));
            }
            let mapped = self.find_mapped_symbol_links(s);
            if mapped.is_some() && mapped.write_type().is_some() {
                all.push(("SymWrite", Sym(s), Ty(mapped.write_type())));
            }
            let declared = self.find_declared_type_links(s);
            if declared.is_some() && declared.declared_type().is_some() {
                all.push(("DeclType", Sym(s), Ty(declared.declared_type())));
            }
            let alias = self.find_type_alias_links(s);
            if alias.is_some() && alias.declared_type().is_some() {
                all.push(("DeclAlias", Sym(s), Ty(alias.declared_type())));
                all.push(("AliasPar", Sym(s), Part::Types(alias.type_parameters())));
            }
            let target = self.find_alias_symbol_links(s);
            if target.is_some() && target.alias_target().is_some() {
                let value = vec![
                    Sym(target.alias_target()),
                    Part::Node(target.type_only_declaration()),
                ];
                all.push(("AliasTgt", Sym(s), Many(value)));
            }
            let module = self.find_module_symbol_links(s);
            if module.is_some() && module.resolved_exports().is_some() {
                all.push(("ModExport", Sym(s), Part::Table(module.resolved_exports())));
            }
            let members = self.find_members_and_exports_links(s);
            if members.is_some() {
                if members.exports().is_some() {
                    all.push(("SymExport", Sym(s), Part::Table(members.exports())));
                }
                if members.members().is_some() {
                    all.push(("SymMember", Sym(s), Part::Table(members.members())));
                }
            }
            let variances = self.find_variance_links(s);
            if variances.is_some() && !variances.variances().is_nil() {
                let value = variances
                    .variances()
                    .iter()
                    .fold(1, |x, v| mix(x, v.bits() as u64));
                all.push(("Variances", Sym(s), Num(value)));
            }
        }
    }

    fn stress_node_values(&mut self, all: &mut Vec<(&'static str, Part, Part)>) {
        for file in crate::program::source_files() {
            each_node(file, &mut |node| {
                let t = self.linked_type(node);
                if t.is_some() {
                    let kind = if is_type_node(node) {
                        "NodeType"
                    } else {
                        "ExprType"
                    };
                    all.push((kind, Part::Node(node), Ty(t)));
                }
                let s = self.linked_symbol(node);
                if s.is_some() {
                    all.push(("NodeSym", Part::Node(node), Sym(s)));
                }
                let s = self.linked_signature(node);
                if s.is_some() {
                    let kind = if is_function_like(node) {
                        "SigDecl"
                    } else {
                        "CallSig"
                    };
                    all.push((kind, Part::Node(node), Sig(s)));
                }
                true
            });
        }
    }

    fn stress_table_values(&mut self, all: &mut Vec<(&'static str, Part, Part)>) {
        for (key, &t) in &self.cached_types {
            all.push((
                "Cached",
                Many(vec![Ty(key.type_id), Num(key.kind.0 as u64)]),
                Ty(t),
            ));
        }
        for (key, &t) in &self.narrowed_types {
            let flags = u64::from(key.assume_true) << 1 | u64::from(key.check_derived);
            all.push((
                "Narrowed",
                Many(vec![Ty(key.t), Ty(key.candidate), Num(flags)]),
                Ty(t),
            ));
        }
        for (key, &t) in &self.assignment_reduced_types {
            all.push(("AssignRed", Many(vec![Ty(key.id1), Ty(key.id2)]), Ty(t)));
        }
        for (key, v) in &self.iteration_types_cache {
            all.push((
                "IterType",
                Many(vec![Ty(key.type_id), Num(key.use_.bits() as u64)]),
                Many(vec![Ty(v.yield_type), Ty(v.return_type), Ty(v.next_type)]),
            ));
        }
        let relations = [
            ("RelSubtype", &self.subtype_relation),
            ("RelXstrict", &self.strict_subtype_relation),
            ("RelAssign", &self.assignable_relation),
            ("RelCompar", &self.comparable_relation),
            ("RelIdent", &self.identity_relation),
        ];
        let types: FxHashMap<u32, TypeId> =
            self.stress.types.iter().map(|&t| (t.id(), t)).collect();
        for (kind, relation) in relations {
            relation
                .borrow()
                .plain
                .each(|source, target, state, result| {
                    let raw = result;
                    let result = result & RelationComparisonResult::SUCCEEDED.bits();
                    let (Some(&s), Some(&t)) = (types.get(&source), types.get(&target)) else {
                        return;
                    };
                    if raw & 3 != 1 && raw & 3 != 2 {
                        eprintln!("RAW {kind} {raw} {source} {target}");
                    }
                    all.push((
                        kind,
                        Many(vec![Ty(s), Ty(t), Num(state.into())]),
                        Num(result.into()),
                    ));
                });
        }
    }
}

/// Calls `f` for `node` and all nodes in it, when `f` gives true.
fn each_node(node: Node, f: &mut dyn FnMut(Node) -> bool) {
    if f(node) {
        node.for_each_child(|child| {
            each_node(child, f);
            false
        });
    }
}

/// The declarations and type nodes in `file` that the check of another file
/// can reach: not those in a function body or in an expression.
fn add_reachable(file: Node, found: &mut Vec<Node>) {
    each_node(file, &mut |node| {
        if is_block(node) || is_expression(node) && !is_expression_with_type_arguments(node) {
            return false;
        }
        if is_type_node(node) {
            if !is_expression_with_type_arguments(node) && !is_keyword_kind(node.kind()) {
                found.push(node);
            }
        } else if node.symbol().is_some() && !is_source_file(node) {
            found.push(node);
        }
        true
    });
}
