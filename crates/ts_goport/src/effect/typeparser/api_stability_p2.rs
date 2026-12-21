//! Port of Effect-TS/tsgo `internal/typeparser/api_stability.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): the session. It makes the surfaces of
//! symbols, types and signatures, and settles the surfaces that a cycle cut.
//!
//! PORT: Go `apiStabilityAnalysis` keeps `tp *TypeParser`. Here a session lives
//! across rule calls that also use the type parser, so its methods take it.
//!
//! PORT: a Go collector gets the surface to write to. Here there is always one
//! open surface ([`ApiStabilitySession::open`]), and each collector writes to
//! it: `add_*` adds the surface of a part, `record_*` a declared tag.

use crate::effect::typeparser::checker_integration as known;
use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::list::Word;

/// Go `apiStabilityMaxWork`, `apiStabilityMaxSettleRounds` and
/// `apiStabilityMaxSettleSweeps` bound a session. Each round can only add
/// tags, so the rounds end by themselves; the bound is a safety net.
const MAX_WORK: i32 = 100_000;
const MAX_SETTLE_ROUNDS: i32 = 64;
const MAX_SETTLE_SWEEPS: i32 = 4;

/// Go `apiStabilitySurface`: what the surface of a type, symbol or signature
/// exposes. A cycle cut it, or a part is blocked (not known): then it is not
/// complete. `observed_epoch` is the epoch in which a blocked one was made.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApiStabilitySurface {
    /// The tags: a range of `ApiStabilitySession::tags`.
    start: u32,
    end: u32,
    pub cut_cycle: bool,
    pub blocked: bool,
    pub observed_epoch: i32,
}

impl ApiStabilitySurface {
    #[must_use]
    pub fn complete(self) -> bool {
        !self.cut_cycle && !self.blocked
    }
}

/// A list of substitutions, the inner one first: the number of a [`Frame`], 0
/// for none. Two equal lists have the same number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Substitution(pub u32);

goport_cell::word!(Substitution);

/// Go `apiStabilitySubstFrame`: a substitution by a mapper, by the type
/// arguments of a signature, or by `arguments` of the type parameters of the
/// class or interface `target`.
#[derive(Clone, Copy)]
struct Frame {
    outer: Substitution,
    mapper: MapperId,
    signature: SignatureId,
    target: TypeId,
    arguments: Span<TypeId>,
}

impl Frame {
    fn new(outer: Substitution) -> Self {
        Frame {
            outer,
            mapper: MapperId::NIL,
            signature: SignatureId::NIL,
            target: TypeId::NIL,
            arguments: List::NIL.all(),
        }
    }
}

/// Go `apiStabilityAnalysis`: the state of one computed analysis. Only the
/// complete surfaces without a substitution outlive it (`publish`).
#[derive(Default)]
pub struct ApiStabilitySession {
    pub table: LinkTable,
    /// The surfaces in the order in which they were made.
    pub surfaces: Vec<(LinkKey, ApiStabilitySurface)>,
    tags: Vec<u32>,
    /// The surface that is made now. Its tags are `open_tags` from `start`.
    pub open: ApiStabilitySurface,
    /// The tags of the open surfaces, the inner one last, each with the place
    /// of the same tag in an outer one.
    open_tags: Vec<(u32, u32)>,
    /// The last place of each tag in `open_tags`, from 1.
    ///
    /// The lists of the open tags and of the active keys can have thousands of
    /// entries, so nothing looks through them.
    tag_places: Vec<u32>,
    /// What is looked at now, the last one innermost, each with the place of the
    /// same key in an outer scan.
    pub(super) active: Vec<(LinkKey, u32)>,
    /// The last place of each key in `active`, from 1.
    active_places: LinkTable,
    frames: Vec<Frame>,
    pub work: i32,
    pub safety_work: i32,
    /// Counts the reads that can resolve types: a blocked surface can only
    /// grow after one of them.
    pub materialization_epoch: i32,
    pub(super) scan: SafetyScan,
    pub(super) bounds: Vec<Bound>,
}

impl ApiStabilitySession {
    // Go: typeparser/api_stability.go ApiStabilitySession.UsedBySymbol, UsedByType, UsedBySignature
    /// What the surface of a symbol, type or signature exposes, without its own
    /// tag: that is the ceiling it is compared with.
    pub fn used_by(&mut self, tp: &mut TypeParser<'_>, key: LinkKey) -> ApiStabilityUsed {
        let first = self.surface(tp, key);
        self.settle(tp);
        let surface = self.stored(key).unwrap_or(first);
        let own = own_declaration(tp, key);
        let mut used = ApiStabilityUsed {
            incomplete: !surface.complete(),
            ..Default::default()
        };
        for i in surface.start..surface.end {
            let dependency = tp.tag(self.tags[i as usize]);
            if dependency.declaration != own {
                used.minimum = used.minimum.max(dependency.level);
                used.dependencies.push(dependency);
            }
        }
        sort_api_stability_dependencies(tp.checker, &mut used.dependencies);
        used
    }

    #[must_use]
    pub fn stored(&self, key: LinkKey) -> Option<ApiStabilitySurface> {
        let &index = self.table.get(&key)?;
        Some(self.surfaces[index as usize].1)
    }

    pub fn store(&mut self, key: LinkKey, surface: ApiStabilitySurface) {
        self.table.insert(key, self.surfaces.len() as u32);
        self.surfaces.push((key, surface));
    }

    /// Is `key` looked at now, in this scan?
    pub(super) fn is_active(&self, key: LinkKey) -> bool {
        let place = self.active_places.get(&key);
        place.is_some_and(|&place| place as usize > self.scan.base)
    }

    /// Looks at `key` until `leave`.
    pub(super) fn enter(&mut self, key: LinkKey) {
        let place = self.active.len() as u32 + 1;
        let outer_place = self.active_places.insert(key, place);
        self.active.push((key, outer_place.unwrap_or(0)));
    }

    pub(super) fn leave(&mut self) {
        if let Some((key, outer_place)) = self.active.pop() {
            self.active_places.insert(key, outer_place);
        }
    }

    /// Opens a surface with nothing in it. `finish` opens the outer one again.
    fn begin(&mut self) -> ApiStabilitySurface {
        let start = self.open_tags.len() as u32;
        let inner = ApiStabilitySurface {
            start,
            ..Default::default()
        };
        std::mem::replace(&mut self.open, inner)
    }

    fn finish(&mut self, outer: ApiStabilitySurface) -> ApiStabilitySurface {
        let mut surface = std::mem::replace(&mut self.open, outer);
        let from = surface.start as usize;
        surface.start = self.tags.len() as u32;
        for (tag, outer_place) in self.open_tags.drain(from..) {
            self.tags.push(tag);
            self.tag_places[tag as usize] = outer_place;
        }
        surface.end = self.tags.len() as u32;
        surface
    }

    fn add_tag(&mut self, tag: u32) {
        let index = tag as usize;
        if self.tag_places.len() <= index {
            self.tag_places.resize(index + 1, 0);
        }
        let place = self.tag_places[index];
        if place <= self.open.start {
            self.open_tags.push((tag, place));
            self.tag_places[index] = self.open_tags.len() as u32;
        }
    }

    // Go: typeparser/api_stability.go apiStabilitySurface.merge
    fn add_surface(&mut self, surface: ApiStabilitySurface) {
        self.open.cut_cycle |= surface.cut_cycle;
        self.open.blocked |= surface.blocked;
        for i in surface.start..surface.end {
            self.add_tag(self.tags[i as usize]);
        }
    }

    /// A part of the open surface is not known.
    pub(super) fn block(&mut self) {
        self.open.blocked = true;
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.recordSymbol, recordSignatureStability, recordDeclarationStability
    fn record(&mut self, tp: &mut TypeParser<'_>, key: LinkKey) {
        let tag = tp.declared_tag(key);
        if tp.tag(tag).level > ApiStabilityLevel::Stable {
            self.add_tag(tag);
        }
    }

    pub(super) fn record_symbol(&mut self, tp: &mut TypeParser<'_>, symbol: SymbolId) {
        self.record(tp, LinkKey::new(Topic::TagOfSymbol, symbol, 0));
    }

    pub(super) fn record_signature(&mut self, tp: &mut TypeParser<'_>, raw: SignatureId) {
        self.record(tp, LinkKey::new(Topic::TagOfSignature, raw, 0));
    }

    pub(super) fn record_declaration(&mut self, tp: &mut TypeParser<'_>, declaration: Node) {
        let key = LinkKey::new(Topic::TagOfDeclaration, declaration, 0);
        self.record(tp, key);
    }

    pub(super) fn consume_work(&mut self) -> bool {
        self.work += 1;
        self.work <= MAX_WORK
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.symbolSurface, typeSurface, componentSurface, signatureSurface
    /// The surface of `key`: the one of this session, the published one or a
    /// new one.
    fn surface(&mut self, tp: &mut TypeParser<'_>, key: LinkKey) -> ApiStabilitySurface {
        if let Some(surface) = self.stored(key) {
            return surface;
        }
        let mut surface = ApiStabilitySurface::default();
        if let Some(&published) = tp.links().table.get(&key) {
            surface.start = self.tags.len() as u32;
            self.tags
                .extend_from_slice(&List::<u32>::from_bits(published));
            surface.end = self.tags.len() as u32;
            self.store(key, surface);
            return surface;
        }
        if self.is_active(key) {
            surface.cut_cycle = true;
            return surface;
        }
        if key.topic != Topic::Symbol && !self.consume_work() {
            surface.blocked = true;
            return surface;
        }
        let epoch = self.materialization_epoch;
        self.enter(key);
        let outer = self.begin();
        self.collect(tp, key);
        surface = self.finish(outer);
        self.leave();
        surface.observed_epoch = epoch;
        self.store(key, surface);
        surface
    }

    pub(super) fn add(&mut self, tp: &mut TypeParser<'_>, key: LinkKey) {
        let surface = self.surface(tp, key);
        self.add_surface(surface);
    }

    /// Adds the surface of a type that is only mentioned. False for nil.
    pub(super) fn add_type(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        subst: Substitution,
    ) -> bool {
        if t.is_some() {
            self.add(tp, LinkKey::new(Topic::Type, t, subst));
        }
        t.is_some()
    }

    /// As `add_type`, but a nil type is a part that is not known.
    pub(super) fn add_known(&mut self, tp: &mut TypeParser<'_>, t: TypeId, subst: Substitution) {
        if !self.add_type(tp, t, subst) {
            self.block();
        }
    }

    /// Adds the surface of a type that the export shows itself. False for nil.
    pub(super) fn add_expanded(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        subst: Substitution,
    ) -> bool {
        if t.is_some() {
            self.add(tp, LinkKey::new(Topic::ExpandedType, t, subst));
        }
        t.is_some()
    }

    fn collect(&mut self, tp: &mut TypeParser<'_>, key: LinkKey) {
        let subst = Substitution(key.within);
        let t = TypeId::from_bits(key.id);
        match key.topic {
            Topic::Symbol => self.collect_symbol(tp, SymbolId::from_bits(key.id)),
            Topic::Signature => self.collect_signature(tp, SignatureId::from_bits(key.id), subst),
            Topic::Members => self.collect_members(tp, t, false, subst),
            Topic::ExpandedMembers => self.collect_members(tp, t, true, subst),
            _ => self.collect_type(tp, t, key.topic == Topic::ExpandedType, subst),
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.settle
    /// Makes the surfaces again that are not complete until none grows. Then a
    /// surface that only a cycle cut is complete: the tags behind the cut were
    /// collected where the cycle was entered. A blocked surface never is, so a
    /// part that is not known is never reported as stable.
    ///
    /// When the budget of the safety scan is spent, the last round can still
    /// have resolved a part of an earlier surface, so a few more rounds follow.
    pub fn settle(&mut self, tp: &mut TypeParser<'_>) {
        if self.surfaces.iter().any(|(_, surface)| !surface.complete()) {
            let mut rounds = 0;
            while rounds < MAX_SETTLE_ROUNDS && self.settle_round(tp) {
                self.materialization_epoch += 1;
                rounds += 1;
            }
            if rounds < MAX_SETTLE_ROUNDS {
                let mut sweeps = 0;
                while self.safety_budget_exhausted()
                    && sweeps < MAX_SETTLE_SWEEPS
                    && self.settle_round(tp)
                {
                    self.materialization_epoch += 1;
                    sweeps += 1;
                }
                for (_, surface) in &mut self.surfaces {
                    surface.cut_cycle &= surface.blocked;
                }
            }
        }
        self.publish(tp);
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.settleRound
    /// Did a surface grow?
    fn settle_round(&mut self, tp: &mut TypeParser<'_>) -> bool {
        let mut grew = false;
        for topics in [
            [Topic::Type, Topic::ExpandedType],
            [Topic::Members, Topic::ExpandedMembers],
            [Topic::Signature, Topic::Signature],
            [Topic::Symbol, Topic::Symbol],
        ] {
            let mut index = 0;
            while let Some(&(key, old)) = self.surfaces.get(index) {
                if topics.contains(&key.topic)
                    && !old.complete()
                    && !self.settle_cannot_advance(&old)
                {
                    let epoch = self.materialization_epoch;
                    let outer = self.begin();
                    self.add_surface(old);
                    self.collect(tp, key);
                    let mut new = self.finish(outer);
                    new.observed_epoch = epoch;
                    grew |= new.end - new.start != old.end - old.start
                        || (new.cut_cycle, new.blocked) != (old.cut_cycle, old.blocked);
                    self.surfaces[index].1 = new;
                }
                index += 1;
            }
        }
        grew
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.settleCannotAdvance
    /// Is the budget spent, and was nothing resolved since the surface was made?
    #[must_use]
    pub fn settle_cannot_advance(&self, surface: &ApiStabilitySurface) -> bool {
        surface.blocked
            && self.safety_budget_exhausted()
            && surface.observed_epoch == self.materialization_epoch
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.publishCompleteSurfaces
    /// Gives the complete surfaces of types and signatures to the checker.
    ///
    /// PORT: Go publishes a surface without the tag of the component itself,
    /// and each reader adds that tag again. So it is the last one here.
    fn publish(&mut self, tp: &mut TypeParser<'_>) {
        for topics in [
            [Topic::Type, Topic::ExpandedType],
            [Topic::Signature, Topic::Signature],
        ] {
            for &(key, surface) in &self.surfaces {
                if key.within != 0
                    || !topics.contains(&key.topic)
                    || !surface.complete()
                    || tp.links().table.contains_key(&key)
                {
                    continue;
                }
                let own = own_declaration(tp, key);
                let mut published = Grow::<u32>::NIL;
                for is_own in [false, true] {
                    for &tag in &self.tags[surface.start as usize..surface.end as usize] {
                        if (tp.tag(tag).declaration == own) == is_own {
                            published = published.push(&tp.checker.heap, tag);
                        }
                    }
                }
                let table = &mut tp.links().table;
                table.insert(key, published.bits());
            }
        }
    }

    /// Notes a read that can resolve types; only the first one counts.
    // Go: typeparser/api_stability.go apiStabilityAnalysis.noteMaterializingSymbolRead, noteMaterializingNodeRead
    pub(super) fn note_read(&mut self, topic: Topic, of: impl Word) {
        let is_new = self.table.insert(LinkKey::new(topic, of, 0), 1).is_none();
        self.materialization_epoch += i32::from(is_new);
    }

    pub(super) fn read_declared_type(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
    ) -> TypeId {
        self.note_read(Topic::ReadDeclaredType, symbol);
        tp.checker.get_declared_type_of_symbol_exported(symbol)
    }

    pub(super) fn signatures_of_symbol(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
    ) -> Vec<SignatureId> {
        self.note_read(Topic::ReadSignatures, symbol);
        tp.checker.get_signatures_of_symbol(symbol)
    }

    pub(super) fn members_of_symbol(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
    ) -> Option<SymbolTable> {
        self.note_read(Topic::ReadMembers, symbol);
        let members = tp.checker.get_members_of_symbol(symbol);
        members.is_some().then_some(members)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.symbolAtTypeNameNode
    pub fn symbol_at_type_name_node(&mut self, tp: &mut TypeParser<'_>, node: Node) -> SymbolId {
        if node.is_nil() {
            return SymbolId::NIL;
        }
        let key = LinkKey::new(Topic::SymbolOfName, node, 0);
        if let Some(&symbol) = self.table.get(&key) {
            return SymbolId::from_bits(symbol);
        }
        let symbol = tp.checker.get_symbol_at_location_exported(node);
        if symbol.is_some() {
            self.table.insert(key, symbol.to_bits());
        }
        symbol
    }

    // The type of something: the one that the checker has, or a new one when
    // the scan says that the checker can make it safely. Else nil.

    // Go: typeparser/api_stability.go apiStabilityAnalysis.typeOfSymbolSafely
    pub(super) fn type_of_symbol(&mut self, tp: &mut TypeParser<'_>, symbol: SymbolId) -> TypeId {
        let resolved = known::type_of_symbol(tp.checker, symbol);
        if resolved.is_some() || !self.symbol_type_resolution_is_safe(tp, symbol) {
            return resolved;
        }
        self.materialization_epoch += 1;
        tp.checker.get_type_of_symbol_exported(symbol)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.typeFromNodeSafely
    pub(super) fn type_from_node(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        subst: Substitution,
    ) -> TypeId {
        if node.is_nil() {
            return TypeId::NIL;
        }
        let resolved = tp.checker.linked_type(node);
        if resolved.is_some() || !self.annotation_resolution_is_safe(tp, node, subst) {
            return resolved;
        }
        self.materialization_epoch += 1;
        tp.checker.get_type_from_type_node_exported(node)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.declaredTypeSafely
    pub(super) fn declared_type(&mut self, tp: &mut TypeParser<'_>, symbol: SymbolId) -> TypeId {
        let resolved = known::declared_type_of_symbol(tp.checker, symbol);
        if resolved.is_some()
            || symbol.is_nil()
            || !self.declared_type_resolution_is_safe(tp, symbol)
        {
            return resolved;
        }
        self.read_declared_type(tp, symbol)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.returnTypeSafely
    pub(super) fn return_type(
        &mut self,
        tp: &mut TypeParser<'_>,
        signature: SignatureId,
        subst: Substitution,
    ) -> TypeId {
        let resolved = tp.checker.get(signature.resolved_return_type());
        if resolved.is_some()
            || signature.is_nil()
            || !self.signature_return_resolution_is_safe(tp, signature, subst)
        {
            return resolved;
        }
        self.materialization_epoch += 1;
        tp.checker.get_return_type_of_signature_exported(signature)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectSymbolSurface
    fn collect_symbol(&mut self, tp: &mut TypeParser<'_>, symbol: SymbolId) {
        let none = Substitution::default();
        let flags = symbol.flags();
        let mut handled = false;
        for declaration in symbol.declarations() {
            if declaration.kind() == SyntaxKind::ExportAssignment {
                let represented = self.type_from_node(tp, declaration.expression(), none);
                handled |= self.add_expanded(tp, represented, none);
            }
        }
        let is_type = flags.intersects(SymbolFlags::TYPE_ALIAS | SymbolFlags::INTERFACE);
        let is_class = flags.intersects(SymbolFlags::CLASS | SymbolFlags::ENUM);
        if !handled {
            if is_type || is_class {
                let declared = self.declared_type(tp, symbol);
                handled = self.add_expanded(tp, declared, none);
            }
            if !handled && flags.intersects(SymbolFlags::TYPE_ALIAS) {
                let node = type_alias_declaration(symbol).type_();
                let represented = self.type_from_node(tp, node, none);
                handled = self.add_expanded(tp, represented, none);
                if !handled {
                    self.collect_declared_tags(tp, node);
                }
            }
            if !is_type && flags.intersects(SymbolFlags::VALUE) {
                let value = self.type_of_symbol(tp, symbol);
                let has_value = self.add_expanded(tp, value, none);
                handled |= has_value && !is_class;
            }
        }
        if !handled {
            for declaration in symbol.declarations() {
                let annotation = if has_function_like_data(declaration) {
                    declaration.type_()
                } else {
                    annotation_of(declaration)
                };
                self.collect_declared_tags(tp, annotation);
            }
            self.block();
        }
        for declaration in symbol.declarations() {
            if !has_function_like_data(declaration) {
                let represented = self.type_of_declaration(tp, symbol, declaration);
                self.collect_declaration_provenance(tp, declaration, represented, none);
            }
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.declarationRepresentedType
    fn type_of_declaration(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        declaration: Node,
    ) -> TypeId {
        let is_alias = is_type_alias(declaration);
        let resolved = if is_alias {
            self.declared_type(tp, symbol)
        } else {
            known::type_of_symbol(tp.checker, symbol)
        };
        let has_type = is_alias
            || matches!(
                declaration.kind(),
                SyntaxKind::VariableDeclaration
                    | SyntaxKind::PropertyDeclaration
                    | SyntaxKind::PropertySignature
            );
        if resolved.is_some() || !has_type {
            return resolved;
        }
        self.type_from_node(tp, declaration.type_(), Substitution::default())
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectDeclaredTagSurface
    /// The tags in type syntax that has no type.
    fn collect_declared_tags(&mut self, tp: &mut TypeParser<'_>, node: Node) {
        match node.kind() {
            SyntaxKind::TypeLiteral => {
                for member in node.members() {
                    if property_declaration_is_internal(member) {
                        continue;
                    }
                    let is_property = member.kind() == SyntaxKind::PropertySignature;
                    if is_property || has_function_like_data(member) {
                        self.record_declaration(tp, member);
                    }
                    if is_property {
                        self.collect_declared_tags(tp, member.type_());
                    }
                }
            }
            SyntaxKind::FunctionType | SyntaxKind::ConstructorType => {
                self.record_declaration(tp, node);
            }
            SyntaxKind::ConditionalType => {
                if any_type_node(node, &mut |part| {
                    self.syntax_mentions(tp, part, Ask::AnyParameter, Env::default())
                }) {
                    self.collect_declared_tags(tp, node.true_type());
                    self.collect_declared_tags(tp, node.false_type());
                }
            }
            SyntaxKind::TypeReference
            | SyntaxKind::TemplateLiteralType
            | SyntaxKind::IndexedAccessType => {}
            _ => {
                any_type_node(node, &mut |part| {
                    self.collect_declared_tags(tp, part);
                    false
                });
            }
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectTypeSurface
    fn collect_type(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        expand: bool,
        subst: Substitution,
    ) {
        if !self.consume_work() {
            self.block();
            return;
        }
        if !expand {
            let boundary = tagged_symbol_of(tp, t, target_of(t));
            if boundary.is_some() {
                self.record_symbol(tp, boundary);
                self.add_type_arguments(tp, t, subst);
                return;
            }
        }
        let alias = t.alias();
        if alias.is_some() {
            self.record_symbol(tp, alias.symbol());
            self.add_alias_arguments(tp, t, subst);
            let key = LinkKey::new(Topic::Alias, t, subst);
            if self.is_active(key) {
                self.open.cut_cycle = true;
                return;
            }
            self.enter(key);
        }
        let flags = t.flags();
        if flags.intersects(TypeFlags::TYPE_PARAMETER) {
            self.record_symbol(tp, t.symbol());
            match self.substitute(tp, subst, t) {
                Some((mapped, outer)) => self.add_known(tp, mapped, outer),
                None => self.collect_type_parameter(tp, t, subst),
            }
        } else if flags.intersects(TypeFlags::CONDITIONAL) {
            self.collect_conditional(tp, t, subst);
        } else if flags.intersects(TypeFlags::OBJECT) {
            self.collect_object(tp, t, expand, subst);
        } else {
            if flags.intersects(
                TypeFlags::STRING_MAPPING | TypeFlags::UNIQUE_ES_SYMBOL | TypeFlags::ENUM,
            ) {
                self.record_symbol(tp, t.symbol());
            }
            for part in parts_of_type(tp.checker, t) {
                self.add_type(tp, part, subst);
            }
            if flags.intersects(TypeFlags::INDEXED_ACCESS) {
                self.block();
            }
        }
        if alias.is_some() {
            self.leave();
        }
    }

    /// The type arguments of the alias of a type, unless they are its own
    /// type parameters.
    fn add_alias_arguments(&mut self, tp: &mut TypeParser<'_>, t: TypeId, subst: Substitution) {
        let alias = t.alias();
        let arguments = alias.type_arguments();
        if arguments.is_empty() || !accepts_arguments(t) {
            return;
        }
        let symbol = alias.symbol();
        if symbol.is_some() && arguments[..] == local_type_parameters(tp.checker, symbol)[..] {
            return;
        }
        for argument in arguments {
            self.add_type(tp, argument, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectChildTypeArguments
    pub(super) fn add_type_arguments(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        subst: Substitution,
    ) {
        self.add_alias_arguments(tp, t, subst);
        let target = target_of(t);
        if target != t {
            for argument in reference_arguments(tp.checker, t, target) {
                self.add_type(tp, argument, subst);
            }
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectTypeParameterComponents
    fn collect_type_parameter(&mut self, tp: &mut TypeParser<'_>, t: TypeId, subst: Substitution) {
        for is_constraint in [true, false] {
            let node = type_parameter_annotation(t, is_constraint);
            let mut resolved = if is_constraint {
                known::constraint(tp.checker, t)
            } else {
                known::default_type(tp.checker, t)
            };
            if resolved.is_nil() {
                resolved = self.type_from_node(tp, node, subst);
            }
            if !self.add_type(tp, resolved, subst) && node.is_some() {
                self.block();
            }
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectConditionalSurface
    fn collect_conditional(&mut self, tp: &mut TypeParser<'_>, t: TypeId, subst: Substitution) {
        let key = LinkKey::new(Topic::Conditional, t, subst);
        if self.is_active(key) {
            self.open.cut_cycle = true;
            return;
        }
        self.enter(key);
        let env = Env { subst, bounds: 0 };
        // The result of a conditional type is only not known yet when it has a
        // type parameter that nothing replaces.
        let is_deferred = t.mapper().is_nil()
            && !(parts_of_type(tp.checker, t).into_iter())
                .any(|part| self.type_mentions(tp, part, Ask::Substituted, env))
            && (parts_of_type(tp.checker, t).into_iter())
                .any(|part| self.type_mentions(tp, part, Ask::AnyParameter, env));
        if is_deferred {
            for part in parts_of_type(tp.checker, t) {
                self.add_type(tp, part, subst);
            }
            self.collect_conditional_branch(tp, t, true, subst);
            self.collect_conditional_branch(tp, t, false, subst);
        } else {
            self.block();
        }
        self.leave();
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectConditionalBranchSurface
    fn collect_conditional_branch(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        is_true: bool,
        subst: Substitution,
    ) {
        let node = known::conditional_branch_node(t, is_true);
        let mut represented = known::conditional_branch(tp.checker, t, is_true);
        if represented.is_nil() {
            represented = self.type_from_node(tp, node, subst);
        }
        if node.is_some() && self.add_type(tp, represented, subst) {
            self.collect_type_node(tp, node, represented, subst);
        } else if !is_primitive_type_node(node) {
            self.block();
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.internCarrier
    /// The substitution `frame` inside `frame.outer`, which `topic` and `id`
    /// tell from others.
    fn extend(&mut self, topic: Topic, id: impl Word, frame: Frame) -> Substitution {
        let key = LinkKey::new(topic, id, frame.outer);
        if let Some(&number) = self.table.get(&key) {
            return Substitution(number);
        }
        self.frames.push(frame);
        let number = self.frames.len() as u32;
        self.table.insert(key, number);
        Substitution(number)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.extendParametersSubstitution
    /// The substitution of the type parameters of `target` by the arguments of
    /// the reference `owner`.
    pub(super) fn extend_by_arguments(
        &mut self,
        outer: Substitution,
        owner: TypeId,
        target: TypeId,
        arguments: Span<TypeId>,
    ) -> Substitution {
        let mut subst = self.extend(Topic::ByOwner, owner, Frame::new(outer));
        for argument in arguments {
            subst = self.extend(Topic::ByArgument, argument, Frame::new(subst));
        }
        let mut frame = Frame::new(outer);
        frame.target = target;
        frame.arguments = arguments;
        self.frames[subst.0 as usize - 1] = frame;
        subst
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.extendMapperSubstitution
    /// The substitution by the mapper of `owner`, which is nil for the mapper of
    /// a symbol.
    pub(super) fn extend_by_mapper(
        &mut self,
        outer: Substitution,
        owner: TypeId,
        mapper: MapperId,
    ) -> Substitution {
        let mut frame = Frame::new(outer);
        frame.mapper = mapper;
        if owner.is_nil() {
            return self.extend(Topic::ByMapper, mapper, frame);
        }
        self.extend(Topic::ByOwner, owner, frame)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.extendSignatureSubstitution
    pub(super) fn extend_by_signature(
        &mut self,
        outer: Substitution,
        signature: SignatureId,
    ) -> Substitution {
        let mut frame = Frame::new(outer);
        frame.signature = signature;
        self.extend(Topic::BySignature, signature, frame)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.substitute
    /// What a type parameter is replaced by (nil when that is not known), and
    /// the substitution in which that type is written.
    pub(super) fn substitute(
        &mut self,
        tp: &mut TypeParser<'_>,
        subst: Substitution,
        t: TypeId,
    ) -> Option<(TypeId, Substitution)> {
        if !t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
            return None;
        }
        let t = known::non_distributed(tp.checker, t);
        let mut number = subst.0;
        while number != 0 {
            let frame = self.frames[number as usize - 1];
            if frame.mapper.is_some() {
                let mapped = tp.checker.mapper_map(frame.mapper, t);
                if mapped.is_some() && mapped != t {
                    return Some((mapped, frame.outer));
                }
            }
            if frame.signature.is_some()
                && let Some(mapped) = self.type_argument_of_signature(tp, frame.signature, t)
                && mapped != t
            {
                return Some((mapped, frame.outer));
            }
            if is_class_or_interface(frame.target) {
                let parameters = frame.target.as_interface_type().type_parameters();
                for (parameter, mapped) in parameters.into_iter().zip(frame.arguments) {
                    if parameter == t && mapped != t {
                        return Some((mapped, frame.outer));
                    }
                }
            }
            number = frame.outer.0;
        }
        None
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.signatureTypeParameter, signatureBoundTypeParameter
    fn type_argument_of_signature(
        &mut self,
        tp: &mut TypeParser<'_>,
        signature: SignatureId,
        t: TypeId,
    ) -> Option<TypeId> {
        let raw = raw_signature(signature);
        let arguments = self.signature_arguments(tp, signature);
        for (parameter, argument) in raw.type_parameters().into_iter().zip(arguments) {
            if parameter == t {
                return Some(argument);
            }
        }
        if raw == signature {
            return None;
        }
        let key = LinkKey::new(Topic::HasBoundTypes, signature, 0);
        if !self.table.contains_key(&key) {
            self.bind_signature(tp, raw, signature);
            self.table.insert(key, 1);
        }
        self.table
            .get(&LinkKey::new(Topic::BoundType, t, signature))
            .map(|&bound| TypeId::from_bits(bound))
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.signatureArguments
    pub(super) fn signature_arguments(
        &mut self,
        tp: &mut TypeParser<'_>,
        signature: SignatureId,
    ) -> List<TypeId> {
        let key = LinkKey::new(Topic::Arguments, signature, 0);
        if let Some(&arguments) = self.table.get(&key) {
            return List::from_bits(arguments);
        }
        let arguments = type_arguments_of_signature(tp.checker, signature);
        let arguments = List::new(&tp.checker.heap, &arguments);
        self.table.insert(key, arguments.to_bits());
        arguments
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.computeSignatureParameterMap
    /// Finds the type arguments of a signature from its parameters and its
    /// return type that are only a type parameter.
    fn bind_signature(&mut self, tp: &mut TypeParser<'_>, raw: SignatureId, concrete: SignatureId) {
        if raw.parameters().len() == concrete.parameters().len() {
            for (parameter, bound) in raw.parameters().into_iter().zip(concrete.parameters()) {
                self.bind_parameter(tp, parameter, bound, concrete);
            }
        }
        self.bind_parameter(
            tp,
            raw.this_parameter(),
            concrete.this_parameter(),
            concrete,
        );
        let returned = self.known_return_type(tp, raw, Substitution::default());
        self.bind_type(
            returned.unwrap_or_default(),
            tp.checker.get(concrete.resolved_return_type()),
            concrete,
        );
    }

    fn bind_parameter(
        &mut self,
        tp: &mut TypeParser<'_>,
        parameter: SymbolId,
        bound: SymbolId,
        signature: SignatureId,
    ) {
        if parameter.is_nil() || bound.is_nil() {
            return;
        }
        let t = self.known_parameter_type(tp, parameter).unwrap_or_default();
        if !t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
            return;
        }
        let mut to = known::type_of_symbol(tp.checker, bound);
        let mapper = known::mapper_of_symbol(tp.checker, bound);
        if to.is_nil() && mapper.is_some() {
            to = tp.checker.mapper_map(mapper, t);
        }
        self.bind_type(t, to, signature);
    }

    fn bind_type(&mut self, t: TypeId, to: TypeId, signature: SignatureId) {
        if t.flags().intersects(TypeFlags::TYPE_PARAMETER) && to.is_some() && to != t {
            let key = LinkKey::new(Topic::BoundType, t, signature);
            self.table.insert(key, to.to_bits());
        }
    }
}

// Go: typeparser/api_stability.go apiStabilityAnalysis.symbolOwnTag, typeOwnTag, signatureOwnTag
/// The declaration with the tag of `key` itself; nil when it has none.
fn own_declaration(tp: &mut TypeParser<'_>, key: LinkKey) -> Node {
    let symbol = match key.topic {
        Topic::Signature => {
            return tp
                .declared_api_stability_of_signature(SignatureId::from_bits(key.id))
                .declaration;
        }
        Topic::Symbol => SymbolId::from_bits(key.id),
        _ => {
            let t = TypeId::from_bits(key.id);
            let alias = t.alias().symbol();
            if alias.is_some() { alias } else { t.symbol() }
        }
    };
    tp.declared_api_stability_of_symbol(symbol).declaration
}
