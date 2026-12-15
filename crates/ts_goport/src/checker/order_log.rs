//! TRIAL ONLY (not for the merge). GOPORT_ORDER_LOG=<file> writes each pair of
//! types that reaches the last step of `compare_types`, and each answer of
//! `isDeeplyNestedType` that heights change. The order of creation is the order of the handles.

use crate::prelude::*;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::io::Write as _;

#[derive(Default)]
pub struct OrderLog {
    pairs: RefCell<FxHashMap<(TypeId, TypeId), (i32, u32, (TypeId, TypeId))>>,
    decider: std::cell::Cell<(TypeId, TypeId)>,
    deep: RefCell<Vec<(TypeId, &'static str, Vec<TypeId>, bool, bool, bool)>>,
    sums: RefCell<FxHashMap<&'static str, [u64; 6]>>,
    symbols: RefCell<FxHashSet<(SymbolId, SymbolId)>>,
    structure: std::cell::Cell<bool>,
    go_order: std::cell::Cell<bool>,
}

pub fn from_env() -> Option<Box<OrderLog>> {
    std::env::var_os("GOPORT_ORDER_LOG").map(|_| Box::default())
}

impl Checker {
    /// Two types reach the step where Go compares ids.
    pub(crate) fn log_structure(&self) {
        if let Some(log) = &self.order_log {
            log.structure.set(true);
        }
    }

    /// The log asks for the answer of Go: the order of the handles.
    pub(crate) fn log_wants_go_order(&self, t1: TypeId, t2: TypeId) -> bool {
        self.order_log.as_ref().is_some_and(|log| {
            log.decider.set((t1, t2));
            log.go_order.get()
        })
    }

    /// The pairs of one union whose order Go gives by an id, of the two types
    /// or of their parts.
    pub(crate) fn log_union(&self, types: &[TypeId]) {
        let Some(log) = &self.order_log else { return };
        for pair in types.windows(2) {
            let (a, b) = if pair[0].bits() < pair[1].bits() {
                (pair[0], pair[1])
            } else {
                (pair[1], pair[0])
            };
            log.structure.set(false);
            let ours = self.compare_type_parts(a, b);
            if !log.structure.get() {
                continue;
            }
            log.go_order.set(true);
            let go = self.compare_type_parts(a, b);
            log.go_order.set(false);
            // -1: as in Go, 1: turned, 0: only the place decides.
            let step = if ours == 0 {
                0
            } else if ours.signum() == go.signum() {
                -1
            } else {
                1
            };
            let mut pairs = log.pairs.borrow_mut();
            pairs
                .entry((a, b))
                .or_insert((step, 0, log.decider.get()))
                .1 += 1;
        }
    }

    pub(crate) fn log_symbols(&self, s1: SymbolId, s2: SymbolId) {
        let Some(log) = &self.order_log else { return };
        log.symbols.borrow_mut().insert((s1, s2));
    }

    fn log_deep(&self, t: TypeId, what: &'static str, matching: &[TypeId], max_depth: i32) {
        let Some(log) = &self.order_log else { return };
        let count = |is_newer: &dyn Fn(TypeId, TypeId) -> bool| {
            let (mut n, mut last) = (0, None);
            for &t in matching {
                n += i32::from(last.is_none_or(|last| t == last || is_newer(t, last)));
                last = Some(t);
            }
            n >= max_depth
        };
        let start = |t: TypeId| self.start_number(t).is_some();
        let by_id = count(&|t, last| t.bits() > last.bits());
        let by_height = count(&|t, last| self.type_height(t) >= self.type_height(last));
        let by_higher = count(&|t, last| self.type_height(t) > self.type_height(last));
        let by_part = count(&|t, last| {
            !(start(t) && (!start(last) || t.id() < last.id())) && !self.is_part_of(t, last)
        });
        let by_all = matching.len() as i32 >= max_depth;
        let mut sums = log.sums.borrow_mut();
        let sum = sums.entry(what).or_insert([0; 6]);
        sum[0] += 1;
        sum[1] += u64::from(by_id);
        for (i, answer) in [by_height, by_higher, by_part, by_all]
            .into_iter()
            .enumerate()
        {
            sum[i + 2] += u64::from(answer != by_id);
        }
        if by_id != by_height || by_id != by_part {
            log.deep
                .borrow_mut()
                .push((t, what, matching.to_vec(), by_id, by_height, by_part));
        }
    }

    pub(crate) fn log_deep_scan(
        &mut self,
        t: TypeId,
        stack: &[TypeId],
        max_depth: i32,
        what: &'static str,
    ) {
        if self.order_log.is_none() || (stack.len() as i32) < max_depth {
            return;
        }
        let target = self.get_recursion_identity_target(t);
        let probes = if target.flags().intersects(TypeFlags::INTERSECTION) {
            target.types().to_vec()
        } else {
            vec![target]
        };
        for probe in probes {
            let identity = self.get_recursion_identity(probe);
            let mut matching = Vec::new();
            for &s in stack {
                if self.has_matching_recursion_identity(s, identity) {
                    matching.push(s);
                }
            }
            if matching.len() as i32 >= max_depth {
                self.log_deep(t, what, &matching, max_depth);
            }
        }
    }

    fn full_text(&mut self, t: TypeId) -> String {
        let flags = TypeFormatFlags::ALLOW_UNIQUE_ES_SYMBOL_TYPE
            | TypeFormatFlags::USE_ALIAS_DEFINED_OUTSIDE_CURRENT_SCOPE
            | TypeFormatFlags::NO_TRUNCATION;
        self.type_to_string_ex(t, Node::default(), flags, None)
    }

    fn log_text(&mut self, t: TypeId) -> String {
        let text = self.full_text(t);
        self.log_part(t, &text, 0)
    }

    fn class(&self, t: TypeId) -> &'static str {
        let flags = t.object_flags();
        match t.kind() {
            TypeKind::Object if t.has_given_members() => {
                let from = t.made_from();
                if from.is_some() && from.pattern().is_some() {
                    "pattern"
                } else if from.is_some() && from.right().is_some() {
                    "spread"
                } else if from.is_some() && flags.intersects(ObjectFlags::OBJECT_REST_TYPE) {
                    "rest"
                } else if from.is_some() && flags.intersects(ObjectFlags::OBJECT_LITERAL) {
                    "regular"
                } else if from.is_some() {
                    "widened"
                } else if !t.signatures().is_empty() {
                    "signature"
                } else if flags.intersects(ObjectFlags::JSX_ATTRIBUTES) {
                    "jsx"
                } else {
                    "literal"
                }
            }
            TypeKind::Object if t.target().is_some() => "instantiated",
            TypeKind::Object => "declared",
            TypeKind::TypeReference if flags.intersects(ObjectFlags::ARRAY_LITERAL) => {
                "arrayliteral"
            }
            TypeKind::TypeReference if self.is_tuple_type(t) => "tuple",
            TypeKind::TypeReference if t.node().is_some() => "deferred",
            TypeKind::TypeReference => "reference",
            TypeKind::Literal if t.regular_type() != t => "fresh",
            TypeKind::TypeParameter if t.is_restrictive() => "restrictive",
            TypeKind::TypeParameter if t.is_distributed() => "distributed",
            TypeKind::TypeParameter if t.symbol().is_nil() => "nosymbol",
            TypeKind::TypeParameter if t.target().is_some() => "copy",
            _ => "plain",
        }
    }

    /// The chain of sources of an object type.
    fn chain(&self, t: TypeId, depth: u32) -> String {
        if t.is_nil() || depth > 5 {
            return "-".to_owned();
        }
        let mut text = format!("{}{}", self.class(t), t.bits());
        if t.kind() == TypeKind::Object && t.has_given_members() && t.made_from().is_some() {
            let from = t.made_from();
            let _ = write!(
                text,
                "@{}({},{})",
                from.place(),
                self.chain(from.left(), depth + 1),
                self.chain(from.right(), depth + 1)
            );
        }
        text
    }

    fn log_part(&self, t: TypeId, text: &str, from: usize) -> String {
        let mut text: String = text.chars().skip(from).take(160).collect();
        let _ = write!(
            text,
            " #{:?}:{} f{:x} o{:x} h{} s{}",
            t.kind(),
            self.class(t),
            t.flags().0,
            t.object_flags().0,
            t.id(),
            t.symbol().bits(),
        );
        let _ = write!(text, " chain {}", self.chain(t, 0));
        text
    }

    pub(crate) fn flush_order_log(&mut self, file: &str) {
        let Some(log) = self.order_log.take() else {
            return;
        };
        let mut out = String::new();
        let pairs = std::mem::take(&mut *log.pairs.borrow_mut());
        let mut pairs: Vec<_> = pairs.into_iter().collect();
        pairs.sort_by_key(|p| (p.0.0.bits(), p.0.1.bits()));
        for ((a, b), (step, n, (d1, d2))) in pairs {
            let (ta, tb) = (self.full_text(a), self.full_text(b));
            let same = ta == tb;
            let from = ta
                .chars()
                .zip(tb.chars())
                .take_while(|(a, b)| a == b)
                .count();
            let from = if same || from < 60 { 0 } else { from - 40 };
            let (ta, tb) = (self.log_part(a, &ta, from), self.log_part(b, &tb, from));
            let by = if step == -1 || same || d1 == a || d1 == b {
                "itself".to_owned()
            } else {
                let (t1, t2) = (self.full_text(d1), self.full_text(d2));
                format!(
                    "{} || {}",
                    self.log_part(d1, &t1, 0),
                    self.log_part(d2, &t2, 0)
                )
            };
            let start = |t: TypeId| self.start_number(t).is_some();
            let _ = writeln!(
                out,
                "PAIR {} {} n={n} {} {:?} | {ta} | {tb} | BY {by} @{file}",
                if start(a) && start(b) {
                    "start"
                } else {
                    "later"
                },
                match step {
                    0 => "place",
                    -1 => "agrees",
                    _ => "TURNED",
                },
                if same { "sametext" } else { "OTHERTEXT" },
                a.kind(),
            );
        }
        let deep = std::mem::take(&mut *log.deep.borrow_mut());
        for (t, what, matching, by_id, by_height, by_part) in deep {
            let _ = write!(
                out,
                "DEEP {what} id={by_id} height={by_height} part={by_part} n={} | {}",
                matching.len(),
                self.log_text(t)
            );
            for m in matching {
                let _ = write!(out, " <- {}", self.log_text(m));
            }
            let _ = writeln!(out, " @{file}");
        }
        for (what, sum) in std::mem::take(&mut *log.sums.borrow_mut()) {
            let _ = writeln!(out, "SUM {what} {sum:?}");
        }
        let symbols = std::mem::take(&mut *log.symbols.borrow_mut());
        for (a, b) in symbols {
            let _ = writeln!(
                out,
                "SYMBOL {:?} {:?} f{:x} {:x} @{file}",
                &*a.name(),
                &*b.name(),
                a.flags().0,
                b.flags().0
            );
        }
        self.order_log = Some(log);
        let path = std::env::var("GOPORT_ORDER_LOG").unwrap_or_default();
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(out.as_bytes());
        }
    }
}
