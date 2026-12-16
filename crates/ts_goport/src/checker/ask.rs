//! Debug builds: random questions, as another thread of a store asks them. Not
//! in Go.
//!
//! `GOPORT_STORE_ASK=<seed>:<count>`: before the job of each file, a worker of
//! its own asks `count` questions about declarations that the check of another
//! file can reach. A question starts at the type of a declaration and goes on
//! to the type of a member, a return type, a constraint. What it makes final is
//! there for all jobs, with its errors. So the output must be the same as
//! without questions.
//!
//! `GOPORT_STORE_ASK=<seed>:<count>:<number>` asks only this question, and says
//! what it asks.

use crate::checker::type_objects::TypeKind;
use crate::prelude::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// The seed, the count and the only question.
fn settings() -> Option<(u64, u64, Option<u64>)> {
    static SETTINGS: OnceLock<Option<(u64, u64, Option<u64>)>> = OnceLock::new();
    *SETTINGS.get_or_init(|| {
        let text = std::env::var("GOPORT_STORE_ASK").ok()?;
        let mut words = text.split(':').map(|word| word.parse().ok());
        Some((words.next()??, words.next()??, words.next().flatten()))
    })
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ x >> 31) >> 7) as usize % n.max(1)
    }

    fn one_of<T: Copy>(&mut self, all: &[T]) -> Option<T> {
        (!all.is_empty()).then(|| all[self.below(all.len())])
    }
}

/// The declarations and type nodes in `node` that the check of another file can
/// reach: not those in a function body or in an expression.
fn add_reachable(node: Node, found: &mut Vec<Node>) {
    if is_block(node) || is_expression(node) && !is_expression_with_type_arguments(node) {
        return;
    }
    let is_question = if is_type_node(node) {
        !is_expression_with_type_arguments(node) && !is_keyword_kind(node.kind())
    } else {
        node.symbol().is_some() && !is_source_file(node)
    };
    if is_question {
        found.push(node);
    }
    node.for_each_child(|child| {
        add_reachable(child, found);
        false
    });
}

impl Checker {
    /// Before the job of `next`, one of `files`. Gives back the job of the
    /// questions: its public errors are for the files.
    pub(crate) fn ask_random(&self, next: Node, files: &[Node]) -> Option<FileJob> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let (seed, count, only) = settings()?;
        // Its job is one of a file that has no nodes for later and no errors.
        let all = crate::program::source_files();
        let is_declaration =
            |file: &&Node| with_source_file_info(**file, |i| i.is_declaration_file);
        let library = all.iter().find(|file| !files.contains(file));
        let library = *library.or_else(|| all.iter().find(is_declaration))?;
        let mut other = Box::new(self.worker());
        other.begin_file(library);
        other.checking_file = library;
        for _ in 0..count {
            let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
            if only.is_some_and(|only| only != number) {
                continue;
            }
            other.run_statement(|c| {
                let mut random = Random(seed.wrapping_mul(0x5851_f42d_4c95_7f2d) ^ number);
                let file = if random.below(2) == 0 {
                    next
                } else {
                    files[random.below(files.len())]
                };
                c.ask(file, files, &mut random, only.is_some());
            });
        }
        other.produce_deferred_diagnostics();
        let job = std::mem::take(&mut other.job);
        other.end_file();
        // Its heap holds objects that the others use.
        std::mem::forget(other);
        Some(job)
    }

    fn ask(&mut self, file: Node, files: &[Node], random: &mut Random, says: bool) {
        let start = self.ask_start(file, random, says);
        let mut t = start;
        for _ in 0..10 {
            if t.is_nil() || t.kind() == TypeKind::Intrinsic {
                t = start;
                if t.is_nil() {
                    return;
                }
            }
            if random.below(6) == 0 {
                let file = files[random.below(files.len())];
                let other = self.ask_start(file, random, says);
                if other.is_some() {
                    self.is_type_assignable_to(t, other);
                }
            } else {
                t = self.ask_next(t, random, says);
            }
        }
    }

    fn ask_start(&mut self, file: Node, random: &mut Random, says: bool) -> TypeId {
        let mut found = Vec::new();
        add_reachable(file, &mut found);
        let Some(node) = random.one_of(&found) else {
            return TypeId::NIL;
        };
        if says {
            let text = get_text_of_node(node);
            let text: String = text.chars().take(70).collect();
            eprintln!(
                "ASK {}:{} {text:?}",
                source_file_file_name(file),
                node.pos()
            );
        }
        self.current_node = node;
        if is_type_node(node) {
            return self.get_type_from_type_node(node);
        }
        let symbol = self.get_merged_symbol(node.symbol());
        let flags = symbol.flags();
        if flags.intersects(SymbolFlags::ALIAS) {
            let target = self.resolve_alias(symbol);
            if target == self.unknown_symbol || target.flags().intersects(SymbolFlags::MODULE) {
                return TypeId::NIL;
            }
            return self.get_type_of_symbol(symbol);
        }
        if flags.intersects(SymbolFlags::MODULE) && random.below(2) == 0 {
            self.get_exports_of_symbol(symbol);
        }
        let is_type = flags.intersects(SymbolFlags::TYPE);
        if is_type && (!flags.intersects(SymbolFlags::VALUE) || random.below(2) == 0) {
            return self.get_declared_type_of_symbol(symbol);
        }
        if flags.intersects(SymbolFlags::ACCESSOR) && random.below(2) == 0 {
            return self.get_write_type_of_symbol(symbol);
        }
        self.get_type_of_symbol(symbol)
    }

    /// A type that is near `t`.
    fn ask_next(&mut self, t: TypeId, random: &mut Random, says: bool) -> TypeId {
        let step = random.below(15);
        if says {
            eprintln!("ASK   {step} of {}", self.type_to_string_exported(t));
        }
        match step {
            0..=3 => {
                let apparent = self.get_apparent_type(t);
                let properties = self.get_properties_of_type(apparent);
                match random.one_of(&properties) {
                    Some(property) => self.get_type_of_symbol(property),
                    None => apparent,
                }
            }
            4..=7 => {
                let kinds = [
                    SignatureKind::CALL,
                    SignatureKind::CALL,
                    SignatureKind::CONSTRUCT,
                ];
                let kind = kinds[random.below(3)];
                let signatures = self.get_signatures_of_type(t, kind);
                let Some(signature) = random.one_of(&signatures) else {
                    return t;
                };
                if random.below(3) == 0
                    && let Some(parameter) = random.one_of(&signature.parameters())
                {
                    return self.get_type_of_symbol(parameter);
                }
                self.get_type_predicate_of_signature(signature);
                self.get_return_type_of_signature(signature)
            }
            8 => self.get_base_constraint_of_type(t),
            9 => {
                if t.kind() == TypeKind::TypeParameter {
                    self.get_default_from_type_parameter(t);
                }
                self.get_constraint_of_type(t)
            }
            10 if t.object_flags().intersects(ObjectFlags::REFERENCE) => {
                let target = t.target();
                if (target.object_flags()).intersects(ObjectFlags::CLASS_OR_INTERFACE) {
                    self.get_variances(target);
                    self.get_base_types(target);
                }
                let arguments = self.get_type_arguments(t);
                random.one_of(&arguments).unwrap_or(t)
            }
            11 => {
                let t = self.get_reduced_type(t);
                if t.kind().is_union_or_intersection() {
                    return random.one_of(&t.types()).unwrap_or(t);
                }
                t
            }
            12 => self.get_widened_type(t),
            13 if t.kind() == TypeKind::Conditional => {
                if random.below(2) == 0 {
                    self.get_true_type_from_conditional_type(t)
                } else {
                    self.get_false_type_from_conditional_type(t)
                }
            }
            _ => self.get_awaited_type_no_alias(t),
        }
    }
}
