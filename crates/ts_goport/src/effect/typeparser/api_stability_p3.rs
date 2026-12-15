//! Port of Effect-TS/tsgo `internal/typeparser/api_stability.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): the surfaces of objects, declarations
//! and signatures, and of the type syntax that they are written with.

use crate::effect::typeparser::checker_integration::{self as known, MappedPart};
use crate::effect::typeparser::*;
use crate::prelude::*;
use smallvec::SmallVec;

impl ApiStabilitySession {
    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectObjectSurface
    pub(super) fn collect_object(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        expand: bool,
        subst: Substitution,
    ) {
        let flags = t.object_flags();
        let symbol = t.symbol();
        let target = target_of(t);
        if flags.intersects(ObjectFlags::REVERSE_MAPPED | ObjectFlags::EVOLVING_ARRAY) {
        } else if flags.intersects(ObjectFlags::INSTANTIATION_EXPRESSION_TYPE) {
            self.collect_function_signatures(tp, t, symbol, subst);
        } else if flags.intersects(ObjectFlags::CLASS_OR_INTERFACE) {
            self.collect_declaration(tp, t, expand, subst);
        } else if flags.intersects(ObjectFlags::ANONYMOUS)
            && symbol.flags().intersects(SymbolFlags::CLASS)
        {
            self.collect_class_static(tp, t, expand, subst);
        } else if symbol.flags().intersects(
            SymbolFlags::MODULE | SymbolFlags::VALUE_MODULE | SymbolFlags::NAMESPACE_MODULE,
        ) {
            self.record_symbol(tp, symbol);
        } else if target != t {
            let is_inspected = should_inspect_symbol(target.symbol());
            if is_inspected {
                self.record_symbol(tp, target.symbol());
            }
            let arguments = reference_arguments(tp.checker, t, target);
            for argument in arguments {
                self.add_type(tp, argument, subst);
            }
            if !is_inspected || !is_class_or_interface(target) {
            } else if expand {
                self.collect_concrete_reference(tp, t);
            } else {
                let inner = self.extend_by_arguments(subst, t, target, arguments);
                self.collect_declaration(tp, target, false, inner);
            }
        } else if flags.intersects(ObjectFlags::MAPPED) {
            self.collect_mapped(tp, t, subst);
        } else {
            let topic = if expand {
                Topic::ExpandedMembers
            } else {
                Topic::Members
            };
            self.add(tp, LinkKey::new(topic, t, subst));
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectConcreteReferenceSurface
    /// The members of a class or interface type with these type arguments.
    pub fn collect_concrete_reference(&mut self, tp: &mut TypeParser<'_>, reference: TypeId) {
        let none = Substitution::default();
        let target = reference.target();
        let owner = reference.symbol();
        let arguments = reference_arguments(tp.checker, reference, target);
        let subst = self.extend_by_arguments(none, reference, target, arguments);
        if let Some(members) = known::members(tp.checker, reference) {
            self.add_members(tp, members, owner, false, none);
        } else if self.member_table_resolution_is_safe(tp, reference, subst) {
            self.materialization_epoch += 1;
            for member in tp.checker.get_properties_of_type(reference) {
                self.add_member(tp, member, owner, true, none);
            }
        } else {
            self.collect_declaration(tp, target, true, subst);
            return;
        }
        self.collect_tagged_heritage_arguments(tp, target, subst, &mut Vec::new());
        // The checker has all of the members now.
        self.collect_function_signatures(tp, reference, owner, none);
        self.collect_index_infos(tp, reference, owner, none, none);
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectResolvedMemberTable, collectClassStaticSurface
    fn add_members(
        &mut self,
        tp: &mut TypeParser<'_>,
        members: SymbolTable,
        owner: SymbolId,
        is_static: bool,
        subst: Substitution,
    ) {
        let mut sorted: Vec<(Name, SymbolId)> = members.iter().collect();
        crate::gostd::slices::stable_sort_by(&mut sorted, |(left, _), (right, _)| {
            crate::scanner_util::compare_go_strings(left, right)
        });
        for (name, member) in sorted {
            let is_visible = !name.starts_with(INTERNAL_SYMBOL_NAME_PREFIX)
                || tp.checker.is_known_symbol(member);
            if is_visible && !(is_static && name == "prototype") {
                self.add_member(tp, member, owner, true, subst);
            }
        }
    }

    /// Adds a member of `owner`, unless it is not public or comes from a base
    /// type: with a tag of its own, that is what is exposed. `skip_optional`
    /// leaves out what comes from a base type with only optional tagged members.
    fn add_member(
        &mut self,
        tp: &mut TypeParser<'_>,
        member: SymbolId,
        owner: SymbolId,
        skip_optional: bool,
        subst: Substitution,
    ) {
        if member.flags().intersects(SymbolFlags::TYPE_PARAMETER)
            || symbol_is_non_public(tp.checker, member)
        {
            return;
        }
        let declaring = declaring_symbol(tp.checker, member);
        if declaring.is_some() && owner.is_some() && declaring != owner {
            if skip_optional && self.optional_tagged_base(tp, declaring) {
                return;
            }
            if has_tag(tp, declaring) {
                self.record_symbol(tp, declaring);
                return;
            }
        }
        self.collect_member(tp, member, subst);
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.memberSurface
    fn collect_member(&mut self, tp: &mut TypeParser<'_>, member: SymbolId, subst: Substitution) {
        self.record_symbol(tp, member);
        if has_tag(tp, member) {
            return;
        }
        let t = self.type_of_symbol(tp, member);
        if self.add_type(tp, t, subst) {
            for declaration in member.declarations() {
                if !has_function_like_data(declaration)
                    || matches!(
                        declaration.kind(),
                        SyntaxKind::GetAccessor | SyntaxKind::SetAccessor
                    )
                {
                    self.collect_declaration_provenance(tp, declaration, t, subst);
                }
            }
            return;
        }
        let mut owner = declaring_symbol(tp.checker, member);
        if owner.is_nil() {
            owner = member;
        }
        let signatures = self.signatures_of_symbol(tp, member);
        if signatures.is_empty() {
            self.block();
        }
        for signature in signatures {
            self.add_signature(tp, signature, owner, subst);
        }
    }

    /// Adds a signature of `owner`, unless a tag says where it ends.
    // Go: typeparser/api_stability.go apiStabilityAnalysis.childSignatureBoundary
    fn add_signature(
        &mut self,
        tp: &mut TypeParser<'_>,
        signature: SignatureId,
        owner: SymbolId,
        subst: Substitution,
    ) {
        let raw = raw_signature(signature);
        let tagged = tp.declared_api_stability_of_signature(raw).declaration;
        let declarations = owner.declarations();
        if tagged.is_some() && !declarations.contains(&tagged) {
            self.record_signature(tp, raw);
            return;
        }
        let declaration = raw.declaration();
        if tagged.is_nil()
            && !declarations.contains(&declaration)
            && self.is_inherited_from_tagged(tp, declaration, owner)
        {
            return;
        }
        if !signature_is_non_public(raw) {
            self.add(tp, LinkKey::new(Topic::Signature, signature, subst));
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.declarationChildBoundary
    fn index_is_tagged(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: Node,
        owner: SymbolId,
    ) -> bool {
        if tp.declared_tag(LinkKey::new(Topic::TagOfDeclaration, declaration, 0)) != 0 {
            self.record_declaration(tp, declaration);
            return true;
        }
        self.is_inherited_from_tagged(tp, declaration, owner)
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.inheritedChildBoundarySymbolForDeclaration
    /// Is `declaration` in a tagged class or interface that is not `owner`?
    /// Then that one is recorded.
    fn is_inherited_from_tagged(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: Node,
        owner: SymbolId,
    ) -> bool {
        let declaring = declaring_symbol_of(tp.checker, declaration);
        if declaring == owner || !has_tag(tp, declaring) {
            return false;
        }
        self.record_symbol(tp, declaring);
        true
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectDeclarationSurface
    /// A class or interface. `expand` adds its members and not only its call
    /// signatures and base types.
    fn collect_declaration(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: TypeId,
        expand: bool,
        subst: Substitution,
    ) {
        let symbol = declaration.symbol();
        if !should_inspect_symbol(symbol) {
            return;
        }
        self.record_symbol(tp, symbol);
        let key = LinkKey::new(Topic::Declaration, symbol, subst);
        if self.is_active(key) {
            self.open.cut_cycle = true;
            return;
        }
        self.enter(key);
        if expand {
            if declaration.kind().is_interface() {
                for parameter in declaration.local_type_parameters() {
                    self.add_type(tp, parameter, subst);
                }
            }
            if !self.collect_member_table(tp, declaration, symbol, subst) {
                self.block();
            }
        }
        self.collect_declared_signatures(tp, symbol, false, subst);
        if expand {
            self.collect_index_infos(tp, declaration, symbol, subst, subst);
        }
        self.collect_heritage(tp, declaration, expand, subst);
        self.leave();
    }

    /// The members of a type of `symbol`. False when there is no member table.
    fn collect_member_table(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        symbol: SymbolId,
        subst: Substitution,
    ) -> bool {
        let mut members = known::members(tp.checker, t);
        if members.is_none() {
            let declared = symbol.members();
            if declared.is_some() {
                self.add_members(tp, declared, symbol, false, subst);
                self.block_late_bound_members(symbol);
                return true;
            }
            if !self.member_table_resolution_is_safe(tp, t, subst) {
                self.block();
                return true;
            }
            members = self.members_of_symbol(tp, symbol);
        }
        if let Some(members) = members {
            self.add_members(tp, members, symbol, false, subst);
        }
        members.is_some()
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.symbolHasLateBoundMembers
    /// The declared members do not show the members with a computed name.
    fn block_late_bound_members(&mut self, symbol: SymbolId) {
        let is_late_bound = symbol.declarations().iter().any(|&declaration| {
            is_member_container(declaration)
                && declaration
                    .members()
                    .iter()
                    .any(|member| member.symbol().name() == INTERNAL_SYMBOL_NAME_COMPUTED)
        });
        if is_late_bound {
            self.block();
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectDeclarationSignatures
    fn collect_declared_signatures(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        with_constructors: bool,
        subst: Substitution,
    ) {
        let names = [
            INTERNAL_SYMBOL_NAME_CALL,
            INTERNAL_SYMBOL_NAME_NEW,
            INTERNAL_SYMBOL_NAME_CONSTRUCTOR,
        ];
        for name in &names[..2 + usize::from(with_constructors)] {
            let member = symbol.members().get(*name);
            self.collect_signatures_of_symbol(tp, member, symbol, subst);
        }
    }

    fn collect_signatures_of_symbol(
        &mut self,
        tp: &mut TypeParser<'_>,
        member: SymbolId,
        owner: SymbolId,
        subst: Substitution,
    ) {
        if member.is_nil() {
            return;
        }
        if !self.signature_member_resolution_is_safe(tp, member, subst) {
            self.block();
            return;
        }
        for signature in self.signatures_of_symbol(tp, member) {
            self.add_signature(tp, signature, owner, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectFunctionSignatures
    /// The signatures of a type that `owner` declares.
    fn collect_function_signatures(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        owner: SymbolId,
        subst: Substitution,
    ) {
        for (kind, name) in [
            (SignatureKind::CALL, INTERNAL_SYMBOL_NAME_CALL),
            (SignatureKind::CONSTRUCT, INTERNAL_SYMBOL_NAME_NEW),
        ] {
            if let Some(signatures) = known::signatures(tp.checker, t, kind) {
                for signature in signatures {
                    self.add_signature(tp, signature, owner, subst);
                }
                continue;
            }
            if owner.is_nil() {
                self.block();
            }
            let mut member = owner.members().get(name);
            if member.is_nil()
                && kind == SignatureKind::CALL
                && owner.flags().intersects(
                    SymbolFlags::FUNCTION
                        | SymbolFlags::METHOD
                        | SymbolFlags::GET_ACCESSOR
                        | SymbolFlags::SET_ACCESSOR
                        | SymbolFlags::ACCESSOR,
                )
            {
                member = owner;
            }
            self.collect_signatures_of_symbol(tp, member, owner, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectIndexInfosOfDeclaration, collectAnonymousIndexInfos
    /// The index signatures of a type that `owner` declares. `resolved` is the
    /// substitution for those that the checker has.
    fn collect_index_infos(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        owner: SymbolId,
        resolved: Substitution,
        subst: Substitution,
    ) {
        if let Some(infos) = known::index_infos(tp.checker, t) {
            for info in infos {
                self.collect_index_info(tp, info, owner, resolved);
            }
            return;
        }
        for declaration in known::index_signatures_of_symbol(owner) {
            self.collect_index_signature(tp, declaration, owner, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectIndexInfoSurface
    fn collect_index_info(
        &mut self,
        tp: &mut TypeParser<'_>,
        info: IndexInfoId,
        owner: SymbolId,
        subst: Substitution,
    ) {
        let declaration = info.declaration();
        if self.index_is_tagged(tp, declaration, owner) {
            return;
        }
        let (mut key_node, mut value_node) = (Node::NIL, Node::NIL);
        if declaration.kind() == SyntaxKind::IndexSignature {
            let parameters = declaration.parameters();
            if parameters.len() == 1 {
                key_node = parameters.at(0).type_();
            }
            value_node = declaration.type_();
        }
        let mut key_type = info.key_type();
        if key_type.is_nil() {
            key_type = self.type_from_node(tp, key_node, subst);
        }
        let mut value_type = info.value_type();
        if value_type.is_nil() {
            value_type = self.type_from_node(tp, value_node, subst);
        }
        self.add_known(tp, key_type, subst);
        self.add_known(tp, value_type, subst);
        self.collect_type_node(tp, value_node, value_type, subst);
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectIndexSignatureSurface
    fn collect_index_signature(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: Node,
        owner: SymbolId,
        subst: Substitution,
    ) {
        if self.index_is_tagged(tp, declaration, owner) {
            return;
        }
        for node in [declaration.parameters().at(0).type_(), declaration.type_()] {
            let t = self.type_from_node(tp, node, subst);
            self.add_known(tp, t, subst);
            self.collect_type_node(tp, node, t, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectHeritage
    fn collect_heritage(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: TypeId,
        expand: bool,
        subst: Substitution,
    ) {
        let bases = if let Some(bases) = known::base_types(tp.checker, declaration) {
            bases
        } else if !symbol_declares_heritage(declaration.symbol()) {
            return;
        } else if self.base_types_resolution_is_safe(tp, declaration, subst) {
            self.materialization_epoch += 1;
            tp.checker.get_base_types_exported(declaration)
        } else {
            self.block();
            return;
        };
        for base in bases {
            self.collect_base(tp, base, expand, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectInheritedBase
    fn collect_base(
        &mut self,
        tp: &mut TypeParser<'_>,
        base: TypeId,
        expand: bool,
        subst: Substitution,
    ) {
        if base.flags().intersects(TypeFlags::INTERSECTION)
            && tagged_symbol_of(tp, base, base).is_nil()
        {
            self.add_type_arguments(tp, base, subst);
            for part in base.types() {
                self.collect_base(tp, part, expand, subst);
            }
            return;
        }
        let target = target_of(base);
        if !is_class_or_interface(target) {
            self.add_type(tp, base, subst);
        } else if let Some(inner) = self.enter_base(tp, base, target, subst) {
            self.collect_declaration(tp, target, expand, inner);
        }
    }

    /// The substitution for the members of the class or interface `target` that
    /// `base` refers to. `None` when its members are not looked at: they are all
    /// optional and tagged, or it has a tag, which is recorded.
    fn enter_base(
        &mut self,
        tp: &mut TypeParser<'_>,
        base: TypeId,
        target: TypeId,
        subst: Substitution,
    ) -> Option<Substitution> {
        if self.optional_tagged_base(tp, target.symbol()) {
            return None;
        }
        let boundary = tagged_symbol_of(tp, base, target);
        if boundary.is_some() {
            self.record_symbol(tp, boundary);
            self.add_type_arguments(tp, base, subst);
            return None;
        }
        let arguments = reference_arguments(tp.checker, base, target);
        Some(self.extend_by_arguments(subst, base, target, arguments))
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectTaggedHeritageArguments
    /// The tagged base types of a declaration at all levels, and their type
    /// arguments. The members of the others are in the member table.
    fn collect_tagged_heritage_arguments(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: TypeId,
        subst: Substitution,
        visited: &mut Vec<TypeId>,
    ) {
        if visited.contains(&declaration) {
            return;
        }
        visited.push(declaration);
        for base in known::base_types(tp.checker, declaration).unwrap_or_default() {
            let target = target_of(base);
            if is_class_or_interface(target)
                && let Some(inner) = self.enter_base(tp, base, target, subst)
            {
                self.collect_tagged_heritage_arguments(tp, target, inner, visited);
            }
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectClassStaticSurface
    fn collect_class_static(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        expand: bool,
        subst: Substitution,
    ) {
        let none = Substitution::default();
        let symbol = t.symbol();
        if !should_inspect_symbol(symbol) {
            return;
        }
        self.record_symbol(tp, symbol);
        if expand {
            let instance = self.declared_type(tp, symbol);
            self.add_expanded(tp, instance, subst);
            if let Some(members) = known::members(tp.checker, t) {
                self.add_members(tp, members, symbol, true, none);
            } else if symbol.exports().is_some() {
                self.add_members(tp, symbol.exports(), symbol, true, none);
                self.block_late_bound_members(symbol);
            }
        }
        self.collect_declared_signatures(tp, symbol, true, subst);
        if known::has_members(tp.checker, t) {
            self.collect_function_signatures(tp, t, symbol, subst);
        }
    }

    /// The type that an instantiated type was made from, and the substitution by
    /// its mapper. Else the type itself.
    fn source_of(&mut self, t: TypeId, subst: Substitution) -> (TypeId, Substitution) {
        if !is_instantiated(t) {
            return (t, subst);
        }
        let mapper = t.mapper();
        if mapper.is_nil() {
            return (t.target(), subst);
        }
        (t.target(), self.extend_by_mapper(subst, t, mapper))
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectObjectComponentSurface, collectAnonymousSurface
    /// The members, index signatures and signatures of an object type that is
    /// not a class, an interface or a reference to one.
    pub(super) fn collect_members(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        expand: bool,
        subst: Substitution,
    ) {
        if t.symbol().flags().intersects(SymbolFlags::CLASS) {
            self.collect_class_static(tp, t, expand, subst);
            return;
        }
        let none = Substitution::default();
        let (source, subst) = self.source_of(t, subst);
        let symbol = source.symbol();
        self.record_symbol(tp, symbol);
        let mut resolved = subst;
        if !is_instantiated(t) {
            if symbol.is_some() {
                self.collect_member_table(tp, t, symbol, subst);
            }
        } else {
            resolved = none;
            if let Some(members) = known::members(tp.checker, t) {
                self.add_members(tp, members, symbol, false, none);
            } else if self.member_table_resolution_is_safe(tp, t, subst) {
                self.materialization_epoch += 1;
                for member in tp.checker.get_properties_of_type(t) {
                    self.add_member(tp, member, symbol, false, none);
                }
            } else if symbol.members().is_some() {
                self.add_members(tp, symbol.members(), symbol, false, subst);
                self.block_late_bound_members(symbol);
            } else {
                self.block();
            }
        }
        self.collect_index_infos(tp, t, symbol, resolved, subst);
        self.collect_function_signatures(tp, t, symbol, subst);
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectMappedSurface
    fn collect_mapped(&mut self, tp: &mut TypeParser<'_>, t: TypeId, subst: Substitution) {
        self.record_symbol(tp, t.symbol());
        let (source, subst) = self.source_of(t, subst);
        if !source.object_flags().intersects(ObjectFlags::MAPPED) {
            return;
        }
        let declarations = source.symbol().declarations();
        let node = declarations
            .iter()
            .copied()
            .find(|declaration| declaration.kind() == SyntaxKind::MappedType)
            .unwrap_or_default();
        for (part, part_node) in [
            (MappedPart::Constraint, node.type_parameter().constraint()),
            (MappedPart::Name, node.name_type()),
            (MappedPart::Template, node.type_()),
        ] {
            let mut represented = known::mapped_part(tp.checker, source, part);
            if represented.is_nil() {
                represented = self.type_from_node(tp, part_node, subst);
            }
            let is_optional = part == MappedPart::Name && part_node.is_nil();
            if !self.add_type(tp, represented, subst) && !is_optional {
                self.block();
            }
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectSignatureSurface
    pub(super) fn collect_signature(
        &mut self,
        tp: &mut TypeParser<'_>,
        signature: SignatureId,
        subst: Substitution,
    ) {
        let raw = raw_signature(signature);
        self.record_signature(tp, raw);
        // The signature with type arguments, or nil when it is the raw one.
        let mut concrete = SignatureId::NIL;
        let mut inner = subst;
        if signature != raw {
            concrete = signature;
            inner = self.extend_by_signature(subst, signature);
            for argument in self.signature_arguments(tp, signature) {
                self.add_type(tp, argument, subst);
            }
        }
        for parameter in raw.type_parameters() {
            if self.substitute(tp, inner, parameter).is_none() {
                self.add_type(tp, parameter, inner);
            }
        }
        let this = raw.this_parameter();
        if this.is_some() {
            self.collect_parameter(tp, this, concrete.this_parameter(), subst, inner);
        }
        let parameters = concrete.parameters();
        for (i, parameter) in raw.parameters().into_iter().enumerate() {
            let bound = parameters.get(i).copied().unwrap_or_default();
            self.collect_parameter(tp, parameter, bound, subst, inner);
        }
        let returned = self.return_type(tp, concrete, inner);
        if !self.add_type(tp, returned, subst) {
            let returned = self.known_return_type(tp, raw, inner);
            self.add_represented(tp, returned, inner);
        }
        let declaration = raw.declaration();
        if has_function_like_data(declaration) {
            self.collect_function_node(tp, declaration, raw, TypeParameters::NotReplaced, inner);
        }
    }

    fn collect_parameter(
        &mut self,
        tp: &mut TypeParser<'_>,
        raw: SymbolId,
        concrete: SymbolId,
        subst: Substitution,
        inner: Substitution,
    ) {
        let bound = self.type_of_symbol(tp, concrete);
        if !self.add_type(tp, bound, subst) {
            let known = self.known_parameter_type(tp, raw);
            self.add_represented(tp, known, inner);
        }
    }

    /// Adds a type of `known_type_of_node`.
    fn add_represented(
        &mut self,
        tp: &mut TypeParser<'_>,
        known: Option<TypeId>,
        subst: Substitution,
    ) {
        match known {
            Some(t) => _ = self.add_type(tp, t, subst),
            None => self.block(),
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.returnRepresentedType
    pub(super) fn known_return_type(
        &mut self,
        tp: &mut TypeParser<'_>,
        signature: SignatureId,
        subst: Substitution,
    ) -> Option<TypeId> {
        let resolved = self.return_type(tp, signature, subst);
        if resolved.is_some() {
            return Some(resolved);
        }
        self.known_type_of_node(tp, return_type_node(signature))
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.parameterRepresentedType
    pub(super) fn known_parameter_type(
        &mut self,
        tp: &mut TypeParser<'_>,
        parameter: SymbolId,
    ) -> Option<TypeId> {
        let resolved = self.type_of_symbol(tp, parameter);
        if resolved.is_some() {
            return Some(resolved);
        }
        let declarations = parameter.declarations();
        declarations.iter().find_map(|declaration| {
            if declaration.kind() != SyntaxKind::Parameter {
                return None;
            }
            self.known_type_of_node(tp, declaration.type_())
        })
    }

    /// The type of type syntax that needs no new work: nil for a keyword, which
    /// has no parts, and `None` when it is not known.
    // Go: typeparser/api_stability.go apiStabilityAnalysis.typeParameterFromAnnotation
    fn known_type_of_node(&mut self, tp: &mut TypeParser<'_>, node: Node) -> Option<TypeId> {
        if node.is_nil() {
            return None;
        }
        let known = tp.checker.linked_type(node);
        if known.is_some() || is_primitive_type_node(node) {
            return Some(known);
        }
        if node.kind() != SyntaxKind::TypeReference || !node.type_arguments().is_empty() {
            return None;
        }
        let symbol = self.symbol_at_type_name_node(tp, node.type_name());
        if !symbol.flags().intersects(SymbolFlags::TYPE_PARAMETER) {
            return None;
        }
        Some(self.read_declared_type(tp, symbol)).filter(|t| t.is_some())
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectDeclarationProvenance
    pub(super) fn collect_declaration_provenance(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: Node,
        represented: TypeId,
        subst: Substitution,
    ) {
        if declaration.kind() != SyntaxKind::Parameter
            && !property_declaration_is_internal(declaration)
        {
            self.collect_type_node(tp, annotation_of(declaration), represented, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectSignatureProvenance, collectFunctionTypeProvenance, collectFunctionSignatureProvenance
    /// The type syntax of the function `node` with the signature `raw`.
    fn collect_function_node(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        raw: SignatureId,
        type_parameters: TypeParameters,
        subst: Substitution,
    ) {
        if type_parameters != TypeParameters::None {
            for (parameter, t) in node.type_parameters().iter().zip(raw.type_parameters()) {
                if type_parameters == TypeParameters::NotReplaced
                    && self.substitute(tp, subst, t).is_some()
                {
                    continue;
                }
                let constraint = known::constraint(tp.checker, t);
                self.collect_type_node(tp, parameter.constraint(), constraint, subst);
                let default_type = known::default_type(tp.checker, t);
                self.collect_type_node(tp, parameter.default_type(), default_type, subst);
            }
        }
        let parameters = raw.parameters();
        for (i, node) in node.parameters().iter().enumerate() {
            if let Some(&parameter) = parameters.get(i)
                && node.kind() == SyntaxKind::Parameter
            {
                let t = self.known_parameter_type(tp, parameter);
                self.collect_type_node(tp, node.type_(), t.unwrap_or_default(), subst);
            }
        }
        let returned = self.known_return_type(tp, raw, subst);
        self.collect_type_node(tp, node.type_(), returned.unwrap_or_default(), subst);
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectTypeNodeProvenance
    /// The names in the type syntax `node` of the type `t`, which can have
    /// aliases and names that the type itself does not show.
    pub(super) fn collect_type_node(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        t: TypeId,
        subst: Substitution,
    ) {
        if node.is_nil() || t.is_nil() {
            return;
        }
        match node.kind() {
            SyntaxKind::ParenthesizedType | SyntaxKind::TypeOperator => {
                self.collect_type_node(tp, node.type_(), t, subst);
            }
            SyntaxKind::TypeReference
            | SyntaxKind::ExpressionWithTypeArguments
            | SyntaxKind::TypeQuery
            | SyntaxKind::ImportType => {
                let symbol = self.symbol_at_type_name_node(tp, entity_name(node));
                self.record_symbol(tp, symbol);
                if node.kind() != SyntaxKind::TypeQuery && accepts_arguments(t) {
                    let types = known::type_arguments(tp.checker, t);
                    let arguments = node.type_argument_list().nodes();
                    self.collect_type_nodes(tp, arguments, &types, subst);
                }
            }
            SyntaxKind::UnionType | SyntaxKind::IntersectionType => {
                for member in node.types().nodes() {
                    let part = self.type_from_node(tp, member, subst);
                    if is_or_has(t, part)
                        || is_union_or_intersection(part)
                            && part.types().into_iter().all(|part| is_or_has(t, part))
                    {
                        self.collect_type_node(tp, member, part, subst);
                    }
                }
            }
            SyntaxKind::ArrayType => {
                let types = known::type_arguments(tp.checker, t);
                let element = types.first().copied().unwrap_or_default();
                self.collect_type_node(tp, node.element_type(), element, subst);
            }
            SyntaxKind::TupleType => {
                let types = known::type_arguments(tp.checker, t);
                self.collect_type_nodes(tp, node.elements(), &types, subst);
            }
            SyntaxKind::IndexedAccessType => {
                if t.flags().intersects(TypeFlags::INDEXED_ACCESS) {
                    let access = t.as_indexed_access_type();
                    self.collect_type_node(tp, node.object_type(), access.object_type(), subst);
                    self.collect_type_node(tp, node.index_type(), access.index_type(), subst);
                }
            }
            SyntaxKind::ConditionalType => {
                if t.flags().intersects(TypeFlags::CONDITIONAL) {
                    let conditional = t.as_conditional_type();
                    self.collect_type_node(tp, node.check_type(), conditional.check_type(), subst);
                    let extends = conditional.extends_type();
                    self.collect_type_node(tp, node.extends_type(), extends, subst);
                }
            }
            SyntaxKind::FunctionType | SyntaxKind::ConstructorType => {
                let raw =
                    first_signature(tp.checker, t, node.kind() == SyntaxKind::ConstructorType);
                if raw.is_some() {
                    self.collect_function_node(tp, node, raw, TypeParameters::All, subst);
                }
            }
            SyntaxKind::TypeLiteral => self.collect_type_literal(tp, node, t, subst),
            SyntaxKind::MappedType => {
                if t.object_flags().intersects(ObjectFlags::MAPPED) {
                    for (part_node, part) in [
                        (node.type_parameter().constraint(), MappedPart::Constraint),
                        (node.name_type(), MappedPart::Name),
                        (node.type_(), MappedPart::Template),
                    ] {
                        let part = known::mapped_part(tp.checker, t, part);
                        self.collect_type_node(tp, part_node, part, subst);
                    }
                }
            }
            _ => {}
        }
    }

    fn collect_type_nodes(
        &mut self,
        tp: &mut TypeParser<'_>,
        nodes: NodeSlice,
        types: &[TypeId],
        subst: Substitution,
    ) {
        for (node, &t) in nodes.iter().zip(types) {
            self.collect_type_node(tp, node, t, subst);
        }
    }

    // Go: typeparser/api_stability.go apiStabilityAnalysis.collectTypeLiteralProvenance
    fn collect_type_literal(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        t: TypeId,
        subst: Substitution,
    ) {
        let mut members = known::members(tp.checker, t);
        if members.is_none() && t.symbol().is_some() {
            members = self.members_of_symbol(tp, t.symbol());
        }
        let Some(members) = members else {
            return;
        };
        for member in node.members() {
            if property_declaration_is_internal(member) {
                continue;
            }
            let mut signature = SignatureId::NIL;
            match member.kind() {
                SyntaxKind::PropertySignature => {
                    let property = symbol_of_member(members, member);
                    let property_type = self.type_of_symbol(tp, property);
                    self.collect_type_node(tp, member.type_(), property_type, subst);
                }
                SyntaxKind::MethodSignature => {
                    let method = symbol_of_member(members, member);
                    if method.is_nil() {
                        continue;
                    }
                    let t = self.type_of_symbol(tp, method);
                    signature = first_signature(tp.checker, t, false);
                    if signature.is_nil()
                        && self.signature_member_resolution_is_safe(tp, method, subst)
                    {
                        let signatures = self.signatures_of_symbol(tp, method);
                        signature = signatures.first().copied().unwrap_or_default();
                    }
                }
                SyntaxKind::CallSignature => signature = first_signature(tp.checker, t, false),
                SyntaxKind::ConstructSignature => signature = first_signature(tp.checker, t, true),
                SyntaxKind::IndexSignature => {
                    let infos = known::index_infos(tp.checker, t).unwrap_or_default();
                    let info = infos.into_iter().find(|info| info.declaration() == member);
                    let value_type = info.unwrap_or_default().value_type();
                    self.collect_type_node(tp, member.type_(), value_type, subst);
                }
                _ => {}
            }
            if signature.is_some() {
                let raw = raw_signature(signature);
                self.collect_function_node(tp, member, raw, TypeParameters::None, subst);
            }
        }
    }
}

/// The type parameters whose constraint and default `collect_function_node`
/// looks at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeParameters {
    None,
    NotReplaced,
    All,
}

/// The class, interface or tuple of a reference; else the type itself.
pub(super) fn target_of(t: TypeId) -> TypeId {
    if t.object_flags().intersects(ObjectFlags::REFERENCE) && t.target().is_some() {
        return t.target();
    }
    t
}

pub(super) fn is_class_or_interface(t: TypeId) -> bool {
    t.object_flags().intersects(ObjectFlags::CLASS_OR_INTERFACE)
}

fn is_instantiated(t: TypeId) -> bool {
    t.object_flags().intersects(ObjectFlags::INSTANTIATED) && t.target().is_some()
}

fn is_union_or_intersection(t: TypeId) -> bool {
    t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION)
}

/// Is `part` the type `t`, or a member of the union or intersection `t`?
fn is_or_has(t: TypeId, part: TypeId) -> bool {
    if is_union_or_intersection(t) {
        return part.is_some() && t.types().contains(&part);
    }
    t == part
}

// Go: typeparser/api_stability.go apiStabilityAnalysis.referenceArguments
/// The type arguments of a reference, in the order of the type parameters of
/// its target; a missing one is the default, or nil.
pub(super) fn reference_arguments(c: &Checker, reference: TypeId, target: TypeId) -> Span<TypeId> {
    let resolved = known::type_arguments(c, reference);
    if !is_class_or_interface(target) {
        return resolved.all();
    }
    let parameters = target.as_interface_type().type_parameters();
    let n = parameters.len();
    if resolved.len() >= n && !resolved[..n].contains(&TypeId::NIL) {
        return resolved.span(0, n);
    }
    let arguments = List::build(&c.heap, n, |i| match resolved.get(i) {
        Some(&argument) if argument.is_some() => argument,
        _ => known::default_type(c, parameters[i]),
    });
    arguments.all()
}

pub(super) fn local_type_parameters(c: &mut Checker, symbol: SymbolId) -> Vec<TypeId> {
    c.get_local_type_parameters_of_class_or_interface_or_type_alias_exported(symbol)
}

/// The raw first signature of a type, or nil.
fn first_signature(c: &Checker, t: TypeId, is_constructor: bool) -> SignatureId {
    let kind = if is_constructor {
        SignatureKind::CONSTRUCT
    } else {
        SignatureKind::CALL
    };
    let signatures = known::signatures(c, t, kind);
    let first = signatures.and_then(|signatures| signatures.first().copied());
    raw_signature(first.unwrap_or_default())
}

pub(super) fn has_tag(tp: &mut TypeParser<'_>, symbol: SymbolId) -> bool {
    tp.declared_tag(LinkKey::new(Topic::TagOfSymbol, symbol, 0)) != 0
}

// Go: typeparser/api_stability.go apiStabilityAnalysis.typeChildBoundarySymbol, heritageChildBoundarySymbol
/// The alias of a type, or the symbol of its target, when it has a tag. Then
/// the parts of the type are not looked at where it is only mentioned.
pub(super) fn tagged_symbol_of(tp: &mut TypeParser<'_>, t: TypeId, target: TypeId) -> SymbolId {
    let alias = t.alias().symbol();
    if has_tag(tp, alias) {
        return alias;
    }
    let mut symbol = target.symbol();
    if symbol.is_nil() {
        symbol = t.symbol();
    }
    if has_tag(tp, symbol) {
        symbol
    } else {
        SymbolId::NIL
    }
}

// Go: typeparser/api_stability.go apiStabilityAnalysis.declarationDeclaringSymbol
/// The class or interface that has the member `declaration`.
fn declaring_symbol_of(c: &mut Checker, declaration: Node) -> SymbolId {
    let parent = declaration.parent();
    if is_heritage_declaration(parent) {
        return c.get_symbol_of_declaration(parent);
    }
    SymbolId::NIL
}

// Go: typeparser/api_stability.go apiStabilityAnalysis.memberDeclaringSymbol
fn declaring_symbol(c: &mut Checker, member: SymbolId) -> SymbolId {
    let mut declarations = member.declarations().into_iter();
    declarations
        .find_map(|declaration| {
            Some(declaring_symbol_of(c, declaration)).filter(|symbol| symbol.is_some())
        })
        .unwrap_or_default()
}

// Go: typeparser/api_stability.go apiStabilityAnalysis.shouldInspectSymbol
/// Is a part of the symbol outside of the default library?
pub(super) fn should_inspect_symbol(symbol: SymbolId) -> bool {
    symbol.declarations().iter().any(|&declaration| {
        let file = get_source_file_of_node(declaration);
        file.is_nil() || !is_source_file_default_library(&source_file_info(file).path())
    })
}

// Go: typeparser/api_stability.go apiStabilitySymbolIsNonPublic
fn symbol_is_non_public(c: &mut Checker, symbol: SymbolId) -> bool {
    c.is_private_identifier_symbol(symbol)
        || symbol_has_only_internal_declarations(symbol)
        || c.get_declaration_modifier_flags_from_symbol(symbol)
            .intersects(ModifierFlags::PRIVATE | ModifierFlags::PROTECTED)
}

// Go: typeparser/api_stability.go apiStabilitySymbolHasOnlyInternalDeclarations
pub(super) fn symbol_has_only_internal_declarations(symbol: SymbolId) -> bool {
    let declarations = symbol.declarations();
    !declarations.is_empty()
        && declarations
            .iter()
            .all(|&declaration| property_declaration_is_internal(declaration))
}

// Go: typeparser/api_stability.go apiStabilityPropertyDeclarationIsInternal
pub(super) fn property_declaration_is_internal(declaration: Node) -> bool {
    matches!(
        declaration.kind(),
        SyntaxKind::PropertySignature
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::MethodSignature
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::Parameter
    ) && internal_tag_of_declaration(declaration)
}

// Go: typeparser/api_stability.go apiStabilitySignatureIsNonPublic
fn signature_is_non_public(signature: SignatureId) -> bool {
    let declaration = signature.declaration();
    declaration.is_some()
        && (is_private_identifier(get_name_of_declaration(declaration))
            || get_combined_modifier_flags(declaration)
                .intersects(ModifierFlags::PRIVATE | ModifierFlags::PROTECTED))
}

// Go: typeparser/api_stability.go apiStabilityMemberSymbolForDeclaration
/// The symbol of the member `declaration` of a type literal.
fn symbol_of_member(members: SymbolTable, declaration: Node) -> SymbolId {
    if let Some(name) = simple_name_text(get_name_of_declaration(declaration)) {
        return members.get(name);
    }
    members
        .iter()
        .map(|(_, member)| member)
        .find(|member| member.declarations().contains(&declaration))
        .unwrap_or_default()
}

pub(super) fn is_heritage_declaration(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::ClassDeclaration
            | SyntaxKind::ClassExpression
            | SyntaxKind::InterfaceDeclaration
    )
}

/// Has the declaration members with a name that the checker can bind late?
pub(super) fn is_member_container(node: Node) -> bool {
    is_heritage_declaration(node)
        || matches!(
            node.kind(),
            SyntaxKind::TypeLiteral | SyntaxKind::EnumDeclaration
        )
}

// Go: typeparser/api_stability.go apiStabilitySymbolDeclaresHeritage
pub(super) fn symbol_declares_heritage(symbol: SymbolId) -> bool {
    let mut declares = false;
    for_each_base_node(symbol, &mut |_| declares = true);
    declares
}

/// Calls `visit` with the type nodes in the heritage clauses of a symbol.
pub(super) fn for_each_base_node(symbol: SymbolId, visit: &mut dyn FnMut(Node)) {
    for declaration in symbol.declarations() {
        if is_heritage_declaration(declaration) {
            for clause in declaration.heritage_clauses().nodes() {
                for node in clause.types().nodes() {
                    visit(node);
                }
            }
        }
    }
}

/// The name in a reference to a type or a value; nil for another node.
pub(super) fn entity_name(node: Node) -> Node {
    match node.kind() {
        SyntaxKind::TypeReference => node.type_name(),
        SyntaxKind::ExpressionWithTypeArguments => node.expression(),
        SyntaxKind::TypeQuery => node.expr_name(),
        SyntaxKind::ImportType => node.qualifier(),
        _ => Node::NIL,
    }
}

// Go: typeparser/api_stability.go apiStabilityTypeAliasDeclaration
pub(super) fn type_alias_declaration(symbol: SymbolId) -> Node {
    let declarations = symbol.declarations();
    let mut aliases = declarations
        .iter()
        .copied()
        .filter(|&node| is_type_alias(node));
    aliases.next().unwrap_or_default()
}

// Go: typeparser/api_stability_safety.go declarationAnnotationNode
/// The type annotation of a variable, property, parameter, type alias or
/// accessor.
pub(super) fn annotation_of(declaration: Node) -> Node {
    match declaration.kind() {
        SyntaxKind::VariableDeclaration
        | SyntaxKind::PropertyDeclaration
        | SyntaxKind::PropertySignature
        | SyntaxKind::Parameter
        | SyntaxKind::TypeAliasDeclaration
        | SyntaxKind::JsTypeAliasDeclaration
        | SyntaxKind::GetAccessor => declaration.type_(),
        SyntaxKind::SetAccessor => declaration.parameters().at(0).type_(),
        _ => Node::NIL,
    }
}

// Go: typeparser/api_stability.go typeParameterAnnotationNode
/// The constraint or the default in the declaration of a type parameter.
pub(super) fn type_parameter_annotation(t: TypeId, is_constraint: bool) -> Node {
    for declaration in t.symbol().declarations() {
        if declaration.kind() == SyntaxKind::TypeParameter {
            if is_constraint {
                return declaration.constraint();
            }
            return declaration.default_type();
        }
    }
    Node::NIL
}

// Go: typeparser/api_stability.go signatureReturnTypeNode
pub(super) fn return_type_node(signature: SignatureId) -> Node {
    let declaration = signature.declaration();
    if has_function_like_data(declaration) {
        return declaration.type_();
    }
    Node::NIL
}

// Go: typeparser/api_stability.go apiStabilityPrimitiveTypeNode
pub(super) fn is_primitive_type_node(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::AnyKeyword
            | SyntaxKind::UnknownKeyword
            | SyntaxKind::NeverKeyword
            | SyntaxKind::VoidKeyword
            | SyntaxKind::UndefinedKeyword
            | SyntaxKind::NullKeyword
            | SyntaxKind::StringKeyword
            | SyntaxKind::NumberKeyword
            | SyntaxKind::BigIntKeyword
            | SyntaxKind::BooleanKeyword
            | SyntaxKind::SymbolKeyword
            | SyntaxKind::ObjectKeyword
    )
}

// Go: typeparser/api_stability.go apiStabilityRepresentedSurfaceAcceptsArguments
/// False for a type that does not keep the type arguments it is written with.
pub(super) fn accepts_arguments(t: TypeId) -> bool {
    !t.flags().intersects(
        TypeFlags::NEVER
            | TypeFlags::STRING
            | TypeFlags::NUMBER
            | TypeFlags::BOOLEAN
            | TypeFlags::BIG_INT
            | TypeFlags::ES_SYMBOL
            | TypeFlags::VOID
            | TypeFlags::UNDEFINED
            | TypeFlags::NULL,
    )
}

/// PORT: Go `node.FunctionLikeData() != nil`. These are the node kinds whose
/// Go data embeds `FunctionLikeBase` (as `has_function_like_data_p4` in
/// `ast/utilities_p4.rs`, which is private).
pub(super) fn has_function_like_data(node: Node) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::FunctionDeclaration
            | SyntaxKind::CallSignature
            | SyntaxKind::ConstructSignature
            | SyntaxKind::Constructor
            | SyntaxKind::IndexSignature
            | SyntaxKind::MethodSignature
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::FunctionType
            | SyntaxKind::ConstructorType
            | SyntaxKind::ArrowFunction
            | SyntaxKind::FunctionExpression
            | SyntaxKind::JsDocSignature
    )
}

// The parts of types and of type syntax.

/// The types that a type is written with: the members of a union, the type
/// arguments of a reference, the operands of the others. A conditional type has
/// its branches somewhere else.
pub(super) fn parts_of_type(c: &Checker, t: TypeId) -> SmallVec<[TypeId; 4]> {
    let flags = t.flags();
    let parts = if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
        t.types()
    } else if flags.intersects(TypeFlags::OBJECT) {
        known::type_arguments(c, t)
    } else if flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
        t.as_template_literal_type().types()
    } else {
        let [first, second] = if flags.intersects(TypeFlags::CONDITIONAL) {
            let t = t.as_conditional_type();
            [t.check_type(), t.extends_type()]
        } else if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            let t = t.as_indexed_access_type();
            [t.object_type(), t.index_type()]
        } else if flags.intersects(TypeFlags::SUBSTITUTION) {
            let t = t.as_substitution_type();
            [t.base_type(), t.constraint()]
        } else if flags.intersects(TypeFlags::INDEX) {
            [t.as_index_type().target(), TypeId::NIL]
        } else if flags.intersects(TypeFlags::STRING_MAPPING) {
            [t.as_string_mapping_type().target(), TypeId::NIL]
        } else {
            return SmallVec::new();
        };
        return [first, second].into_iter().collect();
    };
    parts.into_iter().collect()
}

/// Calls `test` with the parts of type syntax until one passes, as
/// `parts_of_type` does with a type.
pub(super) fn any_type_node(node: Node, test: &mut dyn FnMut(Node) -> bool) -> bool {
    let parts = match node.kind() {
        SyntaxKind::ParenthesizedType
        | SyntaxKind::OptionalType
        | SyntaxKind::RestType
        | SyntaxKind::TypeOperator
        | SyntaxKind::NamedTupleMember => return test(node.type_()),
        SyntaxKind::ArrayType => return test(node.element_type()),
        SyntaxKind::IndexedAccessType => {
            return test(node.object_type()) || test(node.index_type());
        }
        SyntaxKind::ConditionalType => {
            return test(node.check_type()) || test(node.extends_type());
        }
        SyntaxKind::TemplateLiteralType => {
            let mut spans = node.template_spans().nodes().iter();
            return spans.any(|span| test(span.type_()));
        }
        SyntaxKind::TupleType => node.elements(),
        SyntaxKind::UnionType | SyntaxKind::IntersectionType => node.types().nodes(),
        SyntaxKind::TypeReference => node.type_argument_list().nodes(),
        _ => return false,
    };
    parts.iter().any(test)
}
