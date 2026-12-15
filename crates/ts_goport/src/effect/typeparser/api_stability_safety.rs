//! Port of Effect-TS/tsgo `internal/typeparser/api_stability_safety.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): the scan before the checker is asked for
//! something new. It says if the checker can resolve it without unbounded
//! work: a recursive alias or conditional type can be without end.
//!
//! PORT: Go makes a scan struct with its own maps and lists of bindings. Here
//! the scans are nested parts of `active` and `bounds` in the session.

use crate::effect::typeparser::checker_integration::{self as known, MappedPart};
use crate::effect::typeparser::*;
use crate::prelude::*;
use ApiStabilitySafety::{Recursive, Safe, Unknown};
use goport_cell::list::Word;

/// Go `apiStabilitySafetyMaxWork`: the work of all scans of a session.
pub const API_STABILITY_SAFETY_MAX_WORK: i32 = 16_384;
/// Go `apiStabilitySafetyMaxDepth`: aliases inside of each other.
const MAX_DEPTH: usize = 64;

/// Go `apiStabilitySafety`, sorted: the later one wins (Go `combineSafety`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ApiStabilitySafety {
    #[default]
    Safe,
    Unknown,
    Recursive,
}

/// What the type parameters are replaced by where a type or type syntax is
/// looked at: a substitution of the session, and the [`Bound`]s of the scan
/// (the place of the inner one, from 1).
#[derive(Clone, Copy, Default)]
pub(super) struct Env {
    pub subst: Substitution,
    pub bounds: u32,
}

/// The type argument of a type parameter, as a type or as type syntax in
/// `env`. Without both it is not known. `next` is the bound around it.
#[derive(Clone, Copy)]
pub(super) struct Bound {
    parameter: TypeId,
    t: TypeId,
    node: Node,
    env: Env,
    next: u32,
}

/// Go `apiStabilitySafetyScan`. The operands of a conditional type are related
/// to each other, so the checker looks at all of their members.
#[derive(Clone, Copy, Default)]
pub(super) struct SafetyScan {
    relation_operands: bool,
    /// Where the part of this scan starts in `ApiStabilitySession::active`.
    base: usize,
}

/// What `type_mentions` and `syntax_mentions` look for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    /// A type parameter or an `infer` type.
    AnyParameter,
    /// A type parameter that the substitution of the session replaces.
    Substituted,
    /// A type parameter that something or nothing replaces.
    Replaced,
    Unbound,
    /// An `infer` type.
    Infer,
}

impl ApiStabilitySession {
    #[must_use]
    pub fn safety_budget_exhausted(&self) -> bool {
        self.safety_work > API_STABILITY_SAFETY_MAX_WORK
    }

    fn exceeded(&mut self) -> bool {
        self.safety_work += 1;
        self.safety_budget_exhausted()
    }

    /// Is `key` looked at now, in this scan?
    pub(super) fn is_active(&self, key: StabilityKey) -> bool {
        self.active[self.scan.base..].contains(&key)
    }

    // Go: typeparser/api_stability_safety.go symbolTypeResolutionIsSafe
    pub(super) fn symbol_type_resolution_is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
    ) -> bool {
        if symbol.declarations().is_empty() {
            return false;
        }
        let mut subst = Substitution::default();
        let mapper = known::mapper_of_symbol(tp.checker, symbol);
        if mapper.is_some() {
            subst = self.extend_by_mapper(subst, TypeId::NIL, mapper);
        }
        self.is_safe(tp, Topic::SafeSymbolType, symbol, subst)
    }

    // Go: typeparser/api_stability_safety.go signatureMemberResolutionIsSafe
    pub(super) fn signature_member_resolution_is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        member: SymbolId,
        subst: Substitution,
    ) -> bool {
        self.is_safe(tp, Topic::SafeSignatures, member, subst)
    }

    // Go: typeparser/api_stability_safety.go annotationResolutionIsSafe
    pub fn annotation_resolution_is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        subst: Substitution,
    ) -> bool {
        self.is_safe(tp, Topic::SafeAnnotation, node, subst)
    }

    // Go: typeparser/api_stability_safety.go declaredTypeResolutionIsSafe
    pub(super) fn declared_type_resolution_is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
    ) -> bool {
        if symbol.flags().intersects(SymbolFlags::ALIAS) {
            let target = api_stability_immediate_aliased_symbol(tp.checker, symbol);
            return target.is_nil()
                || target == symbol
                || self.declared_type_resolution_is_safe(tp, target);
        }
        if !symbol.flags().intersects(SymbolFlags::TYPE_ALIAS) {
            return true;
        }
        type_alias_declaration(symbol).is_some()
            && self.is_safe(tp, Topic::SafeDeclaredType, symbol, Substitution::default())
    }

    // Go: typeparser/api_stability_safety.go signatureReturnResolutionIsSafe
    pub(super) fn signature_return_resolution_is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        signature: SignatureId,
        subst: Substitution,
    ) -> bool {
        if return_type_node(signature).is_nil() {
            return inferred_type_is_safe(tp.checker, signature.declaration());
        }
        self.is_safe(tp, Topic::SafeReturnType, signature, subst)
    }

    // Go: typeparser/api_stability_safety.go baseTypesResolutionIsSafe
    pub(super) fn base_types_resolution_is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: TypeId,
        subst: Substitution,
    ) -> bool {
        self.is_safe(tp, Topic::SafeBaseTypes, declaration, subst)
    }

    // Go: typeparser/api_stability_safety.go memberTableResolutionIsSafe
    pub fn member_table_resolution_is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        subst: Substitution,
    ) -> bool {
        if t.is_some() && !t.flags().intersects(TypeFlags::OBJECT) {
            return true;
        }
        self.is_safe(tp, Topic::SafeMembers, t, subst)
    }

    /// Can the checker resolve this? Only a yes is kept: the answer for another
    /// one can change when more is resolved.
    fn is_safe(
        &mut self,
        tp: &mut TypeParser<'_>,
        topic: Topic,
        of: impl Word,
        subst: Substitution,
    ) -> bool {
        let key = StabilityKey::new(topic, of, subst);
        if key.id == 0 {
            return false;
        }
        if self.table.contains_key(&key) {
            return true;
        }
        let is_safe = !self.safety_budget_exhausted()
            && self.scan(false, &mut |session| session.scan_key(tp, key));
        if is_safe {
            self.table.insert(key, 1);
        }
        is_safe
    }

    /// Runs `visit` as a scan of its own.
    fn scan(
        &mut self,
        relation_operands: bool,
        visit: &mut dyn FnMut(&mut Self) -> ApiStabilitySafety,
    ) -> bool {
        let inner = SafetyScan {
            relation_operands,
            base: self.active.len(),
        };
        let outer = std::mem::replace(&mut self.scan, inner);
        let bounds = self.bounds.len();
        let safety = visit(self);
        self.bounds.truncate(bounds);
        self.scan = outer;
        safety == Safe
    }

    fn scan_key(&mut self, tp: &mut TypeParser<'_>, key: StabilityKey) -> ApiStabilitySafety {
        let env = Env {
            subst: Substitution(key.within),
            bounds: 0,
        };
        let t = TypeId::from_bits(key.id);
        let symbol = SymbolId::from_bits(key.id);
        let node = match key.topic {
            Topic::SafeMembers => return self.member_table(tp, t, env),
            Topic::SafeBaseTypes => return self.heritage(tp, t.symbol(), env, false),
            Topic::SafeAnnotation => Node::from_bits(key.id),
            Topic::SafeDeclaredType => type_alias_declaration(symbol).type_(),
            Topic::SafeReturnType => return_type_node(SignatureId::from_bits(key.id)),
            _ => {
                let is_type = key.topic == Topic::SafeSymbolType;
                for declaration in symbol.declarations() {
                    let safety = self.scan_declaration(tp, declaration, is_type, env);
                    if safety != Safe {
                        return safety;
                    }
                }
                return Safe;
            }
        };
        self.type_node(tp, node, env, false)
    }

    /// A declaration of a symbol, for its type or only for its signatures.
    fn scan_declaration(
        &mut self,
        tp: &mut TypeParser<'_>,
        declaration: Node,
        is_type: bool,
        env: Env,
    ) -> ApiStabilitySafety {
        let is_function = has_function_like_data(declaration);
        let annotation = annotation_of(declaration);
        let is_inferred = if is_function {
            matches!(
                declaration.kind(),
                SyntaxKind::GetAccessor | SyntaxKind::SetAccessor
            )
        } else {
            annotation.is_nil()
        };
        if is_type && is_inferred && !inferred_type_is_safe(tp.checker, declaration) {
            Unknown
        } else if is_function {
            self.function(tp, declaration, env)
        } else if is_type {
            self.type_node(tp, annotation, env, false)
        } else {
            Safe
        }
    }

    // Go: typeparser/api_stability_safety.go typeNode
    /// Type syntax. `project` says that the checker will look at the members of
    /// the type, and not only at the type.
    fn type_node(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        if node.is_nil() {
            return Safe;
        }
        if self.exceeded() {
            return Unknown;
        }
        match node.kind() {
            _ if is_primitive_type_node(node) => Safe,
            SyntaxKind::ThisType
            | SyntaxKind::IntrinsicKeyword
            | SyntaxKind::LiteralType
            | SyntaxKind::InferType => Safe,
            SyntaxKind::ParenthesizedType
            | SyntaxKind::OptionalType
            | SyntaxKind::RestType
            | SyntaxKind::NamedTupleMember
            | SyntaxKind::ArrayType
            | SyntaxKind::TupleType
            | SyntaxKind::UnionType
            | SyntaxKind::IntersectionType
            | SyntaxKind::TemplateLiteralType => self.type_node_parts(tp, node, env, project),
            SyntaxKind::TypeOperator => {
                let project = project || node.operator() == SyntaxKind::KeyOfKeyword;
                self.type_node(tp, node.type_(), env, project)
            }
            SyntaxKind::FunctionType | SyntaxKind::ConstructorType => self.function(tp, node, env),
            SyntaxKind::TypeLiteral => self.members(tp, node, env, project),
            SyntaxKind::MappedType => self.mapped_type_node(tp, node, env, project),
            SyntaxKind::ConditionalType => self.conditional_node(tp, node, env, project),
            SyntaxKind::IndexedAccessType => {
                let safety = self.type_node(tp, node.object_type(), env, true);
                safety.max(self.type_node(tp, node.index_type(), env, project))
            }
            SyntaxKind::TypeReference => self.type_reference(tp, node, env, project),
            SyntaxKind::ExpressionWithTypeArguments | SyntaxKind::ImportType => {
                let arguments = node.type_argument_list().nodes();
                let safety = self.type_arguments(tp, arguments, env);
                let is_import = node.kind() == SyntaxKind::ImportType;
                if !project && !is_import {
                    return safety;
                }
                let symbol = self.symbol_at_type_name_node(tp, entity_name(node));
                if symbol.is_nil() {
                    return Unknown;
                }
                if !project {
                    return safety;
                }
                safety.max(self.declaration(tp, symbol, arguments, &[], env, true))
            }
            SyntaxKind::TypeQuery => self.type_query(tp, node, env, project),
            _ => Unknown,
        }
    }

    fn type_node_parts(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut safety = Safe;
        any_type_node(node, &mut |part| {
            safety = safety.max(self.type_node(tp, part, env, project));
            false
        });
        safety
    }

    fn type_arguments(
        &mut self,
        tp: &mut TypeParser<'_>,
        arguments: NodeSlice,
        env: Env,
    ) -> ApiStabilitySafety {
        let mut safety = Safe;
        for argument in arguments {
            safety = safety.max(self.type_node(tp, argument, env, false));
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go typeReference, referenceToSymbol
    fn type_reference(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut symbol = self.symbol_at_type_name_node(tp, node.type_name());
        if symbol.flags().intersects(SymbolFlags::ALIAS) {
            let target = api_stability_immediate_aliased_symbol(tp.checker, symbol);
            if target == symbol {
                return Unknown;
            }
            symbol = target;
        }
        let flags = symbol.flags();
        let arguments = node.type_argument_list().nodes();
        if flags.intersects(SymbolFlags::TYPE_PARAMETER) {
            return self.type_parameter(tp, symbol, env, project);
        }
        if flags.intersects(SymbolFlags::TYPE_ALIAS) {
            return self.alias(tp, symbol, arguments, env, project);
        }
        if !flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE | SymbolFlags::ENUM) {
            return Unknown;
        }
        let mut safety = self.type_arguments(tp, arguments, env);
        safety = safety.max(self.omitted_arguments(tp, symbol, arguments, env));
        if project {
            safety = safety.max(self.declaration(tp, symbol, arguments, &[], env, true));
        }
        safety
    }

    /// Binds `parameters` to type syntax in `env`, or to `types`. The first one
    /// is the inner bound, so parameter `i` is at `bounds - 1 - i`.
    fn bind(
        &mut self,
        parameters: &[TypeId],
        nodes: NodeSlice,
        types: &[TypeId],
        env: Env,
    ) -> Env {
        let mut inner = env;
        for (i, &parameter) in parameters.iter().enumerate().rev() {
            self.bounds.push(Bound {
                parameter,
                t: types.get(i).copied().unwrap_or_default(),
                node: nodes.at(i),
                env: if types.is_empty() { env } else { Env::default() },
                next: inner.bounds,
            });
            inner.bounds = self.bounds.len() as u32;
        }
        inner
    }

    /// Binds parameter `i` of `env` to its default, or gives nil.
    fn bind_default(&mut self, env: Env, parameters: NodeSlice, i: usize) -> Node {
        let default_type = parameters.at(i).default_type();
        let bound = &mut self.bounds[env.bounds as usize - 1 - i];
        bound.node = default_type;
        bound.env = Env::default();
        default_type
    }

    // Go: typeparser/api_stability_safety.go bindingLookup
    fn bound(&self, parameter: TypeId, env: Env) -> Option<Bound> {
        let symbol = parameter.symbol();
        let mut place = env.bounds;
        while place != 0 {
            let bound = self.bounds[place as usize - 1];
            if bound.parameter == parameter
                || symbol.is_some() && bound.parameter.symbol() == symbol
            {
                return Some(bound);
            }
            place = bound.next;
        }
        None
    }

    // Go: typeparser/api_stability_safety.go omittedArgumentDefaults
    /// The defaults of the type arguments that a reference leaves out.
    fn omitted_arguments(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        arguments: NodeSlice,
        env: Env,
    ) -> ApiStabilitySafety {
        let declared = declared_type_parameters(symbol);
        let parameters = local_type_parameters(tp.checker, symbol);
        if declared.is_empty() {
            return Safe;
        }
        let inner = self.bind(&parameters, arguments, &[], env);
        let mut safety = Safe;
        for i in arguments.len()..parameters.len() {
            let default_type = self.bind_default(inner, declared, i);
            if default_type.is_nil() {
                return Unknown;
            }
            safety = safety.max(self.type_node(tp, default_type, inner, false));
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go typeParameterReference
    fn type_parameter(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let parameter = self.read_declared_type(tp, symbol);
        if parameter.is_nil() {
            return Unknown;
        }
        if let Some(bound) = self.bound(parameter, env) {
            if bound.t.is_some() {
                return self.type_value(tp, bound.t, bound.env, project);
            }
            if bound.node.is_nil() {
                return Unknown;
            }
            return self.type_node(tp, bound.node, bound.env, project);
        }
        match self.substitute(tp, env.subst, parameter) {
            Some((mapped, subst)) if mapped.is_some() => {
                self.type_value(tp, mapped, Env { subst, ..env }, project)
            }
            None if !self.scan.relation_operands => Safe,
            _ => Unknown,
        }
    }

    // Go: typeparser/api_stability_safety.go aliasApplication
    /// The type that an alias stands for. The same alias with the same type
    /// arguments inside of itself is without end.
    fn alias(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        arguments: NodeSlice,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let declaration = type_alias_declaration(symbol);
        if declaration.is_nil() {
            return Unknown;
        }
        let parameters = local_type_parameters(tp.checker, symbol);
        let mut safety = self.type_arguments(tp, arguments, env);
        let inner = self.bind(&parameters, arguments, &[], env);
        let declared = declared_type_parameters(symbol);
        let omitted = arguments.len()..parameters.len();
        for i in omitted.clone() {
            if self.bind_default(inner, declared, i).is_nil() {
                return Unknown;
            }
        }
        let node_of = |bounds: u32, i: usize| self.bounds[bounds as usize - 1 - i].node;
        let key = StabilityKey::new(Topic::Application, symbol, inner.bounds);
        let mut depth = 0;
        for outer in &self.active[self.scan.base..] {
            if outer.topic == Topic::Application {
                depth += 1;
                let is_same = outer.id == key.id
                    && (0..parameters.len())
                        .all(|i| node_of(outer.within, i) == node_of(inner.bounds, i));
                if is_same {
                    return Recursive;
                }
            }
        }
        if depth >= MAX_DEPTH {
            return Unknown;
        }
        self.active.push(key);
        for i in omitted {
            let default_type = declared.at(i).default_type();
            safety = safety.max(self.type_node(tp, default_type, inner, project));
        }
        safety = safety.max(self.type_node(tp, declaration.type_(), inner, project));
        self.active.pop();
        safety
    }

    // Go: typeparser/api_stability_safety.go typeValue
    fn type_value(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        if t.is_nil() {
            return Safe;
        }
        if self.exceeded() {
            return Unknown;
        }
        let t = known::non_distributed(tp.checker, t);
        let flags = t.flags();
        if flags.intersects(TypeFlags::TYPE_PARAMETER) {
            return match self.replacement(tp, t, env) {
                Some(mapped) if mapped.is_nil() => Unknown,
                Some(mapped) if mapped == t => Safe,
                Some(mapped) => self.type_value(tp, mapped, env, project),
                None if self.scan.relation_operands => Unknown,
                None => self.type_node(tp, type_parameter_annotation(t, true), env, project),
            };
        }
        if flags.intersects(TypeFlags::CONDITIONAL) {
            return self.conditional_value(tp, t, env, project);
        }
        if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            let access = t.as_indexed_access_type();
            let safety = self.type_value(tp, access.object_type(), env, true);
            return safety.max(self.type_value(tp, access.index_type(), env, project));
        }
        if flags.intersects(TypeFlags::OBJECT) {
            return self.object_value(tp, t, env, project);
        }
        self.type_parts(tp, t, env, project || flags.intersects(TypeFlags::INDEX))
    }

    fn type_parts(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut safety = Safe;
        any_type_part(t, &mut |part| {
            safety = safety.max(self.type_value(tp, part, env, project));
            false
        });
        safety
    }

    // Go: typeparser/api_stability_safety.go mappedParameterValue
    /// What replaces a type parameter; nil when that is not known.
    fn replacement(&mut self, tp: &mut TypeParser<'_>, t: TypeId, env: Env) -> Option<TypeId> {
        if let Some(bound) = self.bound(t, env) {
            return Some(self.type_of_bound(tp, bound));
        }
        self.substitute(tp, env.subst, t).map(|(mapped, _)| mapped)
    }

    /// As `replacement`; nil when `t` is looked at now.
    fn replacement_once(&mut self, tp: &mut TypeParser<'_>, t: TypeId, env: Env) -> Option<TypeId> {
        let key = StabilityKey::new(Topic::Argument, t, 0);
        if self.is_active(key) {
            return Some(TypeId::NIL);
        }
        self.active.push(key);
        let mapped = self.replacement(tp, t, env);
        self.active.pop();
        mapped
    }

    // Go: typeparser/api_stability_safety.go materializeArgument
    /// The type of a type argument, or nil. The checker is asked for the type of
    /// type syntax only when that is safe.
    fn type_of_bound(&mut self, tp: &mut TypeParser<'_>, bound: Bound) -> TypeId {
        let Bound { t, node, env, .. } = bound;
        if t.is_some() {
            if !t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                return t;
            }
            return self.replacement_once(tp, t, env).unwrap_or(t);
        }
        if node.is_nil() {
            return TypeId::NIL;
        }
        let resolved = tp.checker.linked_type(node);
        if resolved.is_some() {
            return self.replacement(tp, resolved, env).unwrap_or(resolved);
        }
        let intrinsic = intrinsic_type_of_node(tp.checker, node);
        if intrinsic.is_some() {
            return intrinsic;
        }
        if node.kind() == SyntaxKind::TypeReference {
            let symbol = self.symbol_at_type_name_node(tp, node.type_name());
            if symbol.flags().intersects(SymbolFlags::TYPE_PARAMETER) {
                let parameter = self.read_declared_type(tp, symbol);
                if parameter.is_some()
                    && let Some(mapped) = self.replacement_once(tp, parameter, env)
                {
                    return mapped;
                }
            }
        }
        let key = StabilityKey::new(Topic::ArgumentNode, node, 0);
        if self.is_active(key) {
            return TypeId::NIL;
        }
        self.active.push(key);
        let relation_operands = self.scan.relation_operands;
        let is_safe = self.scan(relation_operands, &mut |session| {
            session.type_node(tp, node, env, false)
        });
        self.active.pop();
        if !is_safe {
            return TypeId::NIL;
        }
        self.note_read(Topic::ReadAnnotation, node);
        tp.checker.get_type_from_type_node_exported(node)
    }

    // Go: typeparser/api_stability_safety.go objectValue
    fn object_value(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let flags = t.object_flags();
        if flags.intersects(ObjectFlags::REVERSE_MAPPED | ObjectFlags::EVOLVING_ARRAY) {
            return Safe;
        }
        if flags.intersects(ObjectFlags::MAPPED) {
            return self.mapped_value(tp, t, env, project);
        }
        let target = target_of(t);
        if target != t {
            let safety = self.type_parts(tp, t, env, project);
            if !project {
                return safety;
            }
            let mut types = List::NIL;
            if self.scan.relation_operands {
                types = known::type_arguments(t);
            }
            let nodes = NodeList::NIL.nodes();
            return safety.max(self.declaration(tp, target.symbol(), nodes, &types, env, true));
        }
        if t.symbol().is_nil() {
            return Safe;
        }
        self.structure(tp, t.symbol(), env, project)
    }

    // Go: typeparser/api_stability_safety.go mappedValue
    fn mapped_value(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut safety = Safe;
        for part in [MappedPart::Constraint, MappedPart::Name, MappedPart::Template] {
            safety = safety.max(self.type_value(tp, known::mapped_part(t, part), env, project));
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go conditionalValue, conditionalBranchValue
    fn conditional_value(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut safety = self.type_parts(tp, t, env, project);
        if safety != Safe
            || any_type_part(t, &mut |part| {
                self.type_mentions(tp, part, Ask::Unbound, env)
            })
        {
            return safety;
        }
        let conditional = t.as_conditional_type();
        let (check, extends) = (conditional.check_type(), conditional.extends_type());
        let Some(selected) = self.selected_branches(tp, check, extends, env) else {
            return Unknown;
        };
        for &is_true in selected {
            let resolved = known::conditional_branch(t, is_true);
            let node = known::conditional_branch_node(t, is_true);
            safety = safety.max(if resolved.is_some() {
                self.type_value(tp, resolved, env, project)
            } else if node.is_nil() {
                Unknown
            } else {
                self.type_node(tp, node, env, project)
            });
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go conditionalNode
    fn conditional_node(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut safety = self.type_node_parts(tp, node, env, project);
        if safety != Safe
            || any_type_node(node, &mut |part| {
                self.syntax_mentions(tp, part, Ask::Unbound, env)
            })
        {
            return safety;
        }
        if self.syntax_mentions(tp, node.extends_type(), Ask::Infer, env) {
            return Unknown;
        }
        let check = self.operand_type(tp, node.check_type(), env);
        let extends = self.operand_type(tp, node.extends_type(), env);
        let Some(selected) = self.selected_branches(tp, check, extends, env) else {
            return Unknown;
        };
        for &is_true in selected {
            let branch = if is_true {
                node.true_type()
            } else {
                node.false_type()
            };
            safety = safety.max(self.type_node(tp, branch, env, project));
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go selectConditionalBranch
    /// The branches that the checker can take: the true one (`true`), the false
    /// one, or both. `None` when it is not safe to relate the operands.
    fn selected_branches(
        &mut self,
        tp: &mut TypeParser<'_>,
        check: TypeId,
        extends: TypeId,
        env: Env,
    ) -> Option<&'static [bool]> {
        if check.is_nil() || extends.is_nil() || self.exceeded() {
            return None;
        }
        let any_type = tp.checker.get_any_type();
        if check == any_type {
            return Some(&[true, false]);
        }
        if check.flags().intersects(TypeFlags::NEVER)
            || check == extends
            || extends == any_type
            || extends == tp.checker.get_unknown_type()
        {
            return Some(&[true]);
        }
        let is_safe = !self.type_mentions(tp, check, Ask::Replaced, env)
            && !self.type_mentions(tp, extends, Ask::Replaced, env)
            && self.scan(true, &mut |session| {
            if session.type_value(tp, check, env, true) != Safe {
                return Unknown;
            }
            session.type_value(tp, extends, env, true)
        });
        if !is_safe {
            return None;
        }
        let (mut to_true, mut to_false) = (false, false);
        for member in check.distributed() {
            let is_assignable = tp.checker.is_type_assignable_to(member, extends);
            to_true |= is_assignable;
            to_false |= !is_assignable;
        }
        Some(match (to_true, to_false) {
            (true, true) => &[true, false],
            (true, false) => &[true],
            (false, true) => &[false],
            (false, false) => &[],
        })
    }

    // Go: typeparser/api_stability_safety.go operandType
    fn operand_type(&mut self, tp: &mut TypeParser<'_>, node: Node, env: Env) -> TypeId {
        if node.is_nil() {
            return TypeId::NIL;
        }
        let mut resolved = tp.checker.linked_type(node);
        if resolved.is_nil() {
            self.note_read(Topic::ReadAnnotation, node);
            resolved = tp.checker.get_type_from_type_node_exported(node);
        }
        self.replacement(tp, resolved, env).unwrap_or(resolved)
    }

    // Go: typeparser/api_stability.go containsSubstitutedParameter, representedContainsTypeParameter
    // Go: typeparser/api_stability_safety.go containsUnboundParameter, containsReplacedParameter
    /// Has a type a type parameter that `ask` looks for?
    pub(super) fn type_mentions(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        ask: Ask,
        env: Env,
    ) -> bool {
        let key = StabilityKey::new(Topic::Visit, t, 0);
        if t.is_nil() || self.is_active(key) {
            return false;
        }
        self.active.push(key);
        let found = self.type_mentions_in(tp, t, ask, env);
        self.active.pop();
        found
    }

    fn type_mentions_in(
        &mut self,
        tp: &mut TypeParser<'_>,
        t: TypeId,
        ask: Ask,
        env: Env,
    ) -> bool {
        let t = known::non_distributed(tp.checker, t);
        let flags = t.flags();
        if flags.intersects(TypeFlags::TYPE_PARAMETER) {
            return match ask {
                Ask::AnyParameter | Ask::Infer => true,
                Ask::Substituted => self.substitute(tp, env.subst, t).is_some(),
                Ask::Replaced => self.replacement(tp, t, env).is_some(),
                Ask::Unbound => match self.replacement(tp, t, env) {
                    Some(mapped) if mapped.is_some() => {
                        mapped != t && self.type_mentions(tp, mapped, ask, env)
                    }
                    _ => true,
                },
            };
        }
        if flags.intersects(TypeFlags::OBJECT) {
            let flags = t.object_flags();
            if !flags.intersects(ObjectFlags::REFERENCE) {
                return ask == Ask::Replaced
                    && !flags.intersects(ObjectFlags::INSTANTIATED)
                    && self.declarations_mention_replaced(tp, t.symbol(), env);
            }
        }
        if flags.intersects(TypeFlags::STRING_MAPPING)
            || flags.intersects(TypeFlags::SUBSTITUTION)
                && matches!(ask, Ask::Substituted | Ask::Unbound)
        {
            return false;
        }
        any_type_part(t, &mut |part| self.type_mentions(tp, part, ask, env))
    }

    // Go: typeparser/api_stability_safety.go rawDeclarationsMentionReplacedParameter
    fn declarations_mention_replaced(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        env: Env,
    ) -> bool {
        let declarations = symbol.declarations();
        declarations.is_empty()
            || declarations
                .into_iter()
                .any(|declaration| self.syntax_mentions(tp, declaration, Ask::Replaced, env))
    }

    // Go: typeparser/api_stability.go typeNodeMentionsTypeParameter
    // Go: typeparser/api_stability_safety.go typeNodeMentionsUnboundParameter, typeNodeMentionsInfer, typeNodeMentionsReplacedParameter, declarationMentionsReplacedParameter
    /// Has type syntax, or a declaration, a type parameter that `ask` looks for?
    /// Members are only looked at for `Unbound` and `Replaced`.
    pub(super) fn syntax_mentions(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        ask: Ask,
        env: Env,
    ) -> bool {
        let kind = node.kind();
        let with_members = matches!(ask, Ask::Unbound | Ask::Replaced);
        if has_function_like_data(node) {
            return ask != Ask::AnyParameter && self.function_mentions(tp, node, ask, env);
        }
        if kind == SyntaxKind::InferType {
            return !with_members;
        }
        if with_members && is_member_container(node) {
            let mut members = node.members().iter();
            return members.any(|member| self.syntax_mentions(tp, member, ask, env));
        }
        if with_members && kind == SyntaxKind::MappedType {
            let constraint = node.type_parameter().constraint();
            return [node.name_type(), node.type_(), constraint]
                .into_iter()
                .any(|part| self.syntax_mentions(tp, part, ask, env));
        }
        if kind == SyntaxKind::TypeReference && ask != Ask::Infer {
            let symbol = self.symbol_at_type_name_node(tp, node.type_name());
            if symbol.flags().intersects(SymbolFlags::TYPE_PARAMETER) {
                if ask == Ask::AnyParameter {
                    return true;
                }
                let parameter = self.read_declared_type(tp, symbol);
                if parameter.is_some()
                    && self.replacement(tp, parameter, env).is_some() == (ask == Ask::Replaced)
                {
                    return true;
                }
            }
        }
        if any_type_node(node, &mut |part| self.syntax_mentions(tp, part, ask, env)) {
            return true;
        }
        let annotation = annotation_of(node);
        if annotation.is_some() {
            return self.syntax_mentions(tp, annotation, ask, env);
        }
        kind == SyntaxKind::ConditionalType
            && matches!(ask, Ask::Infer | Ask::Replaced)
            && (self.syntax_mentions(tp, node.true_type(), ask, env)
                || self.syntax_mentions(tp, node.false_type(), ask, env))
    }

    // Go: typeparser/api_stability_safety.go functionLikeMentionsUnboundParameter, functionLikeMentionsReplacedParameter
    fn function_mentions(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        ask: Ask,
        mut env: Env,
    ) -> bool {
        let type_parameters = node.type_parameter_list().nodes();
        if ask == Ask::Unbound {
            // The type parameters of the function are not unbound in it.
            for type_parameter in type_parameters {
                let name = get_name_of_declaration(type_parameter);
                let symbol = self.symbol_at_type_name_node(tp, name);
                if symbol.is_some() {
                    let parameter = self.read_declared_type(tp, symbol);
                    env = self.bind(&[parameter], NodeList::NIL.nodes(), &[], env);
                }
            }
        }
        // Go looks at the constraints first for `Unbound`, last for `Replaced`.
        for constraints in [ask == Ask::Unbound, ask != Ask::Unbound] {
            if constraints && ask == Ask::Infer {
                continue;
            }
            let nodes = if constraints {
                type_parameters
            } else {
                node.parameters()
            };
            for part in nodes {
                let part = if constraints {
                    part.constraint()
                } else {
                    part.type_()
                };
                if self.syntax_mentions(tp, part, ask, env) {
                    return true;
                }
            }
        }
        self.syntax_mentions(tp, node.type_(), ask, env)
    }

    // Go: typeparser/api_stability_safety.go typeLiteral
    fn members(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut safety = Safe;
        for member in node.members() {
            safety = safety.max(self.member(tp, member, env, project));
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go mappedTypeNode
    fn mapped_type_node(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let constraint = node.type_parameter().constraint();
        let mut safety = Safe;
        for part in [node.name_type(), node.type_(), constraint] {
            safety = safety.max(self.type_node(tp, part, env, project));
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go memberAnnotation
    fn member(
        &mut self,
        tp: &mut TypeParser<'_>,
        member: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let kind = member.kind();
        let is_property = matches!(
            kind,
            SyntaxKind::PropertySignature | SyntaxKind::PropertyDeclaration
        );
        if is_property && !project {
            return Safe;
        }
        let name = get_name_of_declaration(member);
        if name.kind() == SyntaxKind::ComputedPropertyName
            && is_entity_name_expression(name.expression())
            && well_known_symbol(name.expression()).is_none()
        {
            return Unknown;
        }
        if kind == SyntaxKind::IndexSignature {
            let mut safety = Safe;
            if member.parameters().len() == 1 {
                safety = self.type_node(tp, member.parameters().at(0).type_(), env, true);
            }
            return safety.max(self.type_node(tp, member.type_(), env, true));
        }
        if is_property {
            let annotation = member.type_();
            if annotation.is_some() || !self.scan.relation_operands {
                return self.type_node(tp, annotation, env, true);
            }
            if name.is_nil() || name.kind() == SyntaxKind::ComputedPropertyName {
                return Unknown;
            }
            let symbol = self.symbol_at_type_name_node(tp, name);
            let resolved = known::type_of_symbol(tp.checker, symbol);
            if resolved.is_nil() {
                return Unknown;
            }
            return self.type_value(tp, resolved, env, true);
        }
        let is_signature = matches!(
            kind,
            SyntaxKind::CallSignature | SyntaxKind::ConstructSignature | SyntaxKind::Constructor
        );
        if project || is_signature {
            return self.function(tp, member, env);
        }
        Safe
    }

    // Go: typeparser/api_stability_safety.go functionLikeResolution
    /// A signature. The checker resolves the types of its parameters and the
    /// constraints, and more of it when it relates the function.
    fn function(&mut self, tp: &mut TypeParser<'_>, node: Node, env: Env) -> ApiStabilitySafety {
        if !has_function_like_data(node) {
            return Safe;
        }
        let project = self.scan.relation_operands;
        let mut safety = Safe;
        for parameter in node.parameters() {
            safety = safety.max(self.type_node(tp, parameter.type_(), env, project));
        }
        for type_parameter in node.type_parameter_list().nodes() {
            let mut nodes = [type_parameter.constraint(), Node::NIL];
            if project {
                nodes[1] = type_parameter.default_type();
                for node in nodes {
                    if self.syntax_mentions(tp, node, Ask::Replaced, env) {
                        return Unknown;
                    }
                }
            }
            for node in nodes {
                safety = safety.max(self.type_node(tp, node, env, project));
            }
        }
        if project {
            if node.type_().is_nil() && !node_is_missing(node.body()) {
                return Unknown;
            }
            safety = safety.max(self.type_node(tp, node.type_(), env, project));
        }
        safety
    }

    // Go: typeparser/api_stability_safety.go declarationMembers, declarationMembersOfRepresentedArguments
    /// The declarations of a symbol with type arguments: type syntax in `env`,
    /// or `types`.
    fn declaration(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        nodes: NodeSlice,
        types: &[TypeId],
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        if symbol.is_nil() {
            return Unknown;
        }
        let parameters = local_type_parameters(tp.checker, symbol);
        let inner = self.bind(&parameters, nodes, types, env);
        self.structure(tp, symbol, inner, project)
    }

    // Go: typeparser/api_stability_safety.go declarationStructure
    fn structure(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        if symbol.is_nil() {
            return Unknown;
        }
        if self.scan.relation_operands && !should_inspect_symbol(symbol) {
            return Safe;
        }
        let key = StabilityKey::new(Topic::Structure, symbol, 0);
        if self.is_active(key) || self.exceeded() {
            return Unknown;
        }
        self.active.push(key);
        let mut safety = Safe;
        for declaration in symbol.declarations() {
            safety = safety.max(if is_member_container(declaration) {
                let members = self.members(tp, declaration, env, project);
                members.max(self.heritage(tp, symbol, env, project))
            } else if declaration.kind() == SyntaxKind::MappedType {
                self.mapped_type_node(tp, declaration, env, project)
            } else if self.scan.relation_operands && has_function_like_data(declaration) {
                self.function(tp, declaration, env)
            } else {
                self.type_node(tp, annotation_of(declaration), env, project)
            });
        }
        self.active.pop();
        safety
    }

    // Go: typeparser/api_stability_safety.go heritage
    fn heritage(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let mut safety = Safe;
        for_each_base_node(symbol, &mut |node| {
            let base = self.symbol_at_type_name_node(tp, entity_name(node));
            if base.is_nil() {
                safety = Unknown;
                return;
            }
            let arguments = node.type_argument_list().nodes();
            safety = safety.max(self.type_arguments(tp, arguments, env));
            safety = safety.max(self.declaration(tp, base, arguments, &[], env, project));
        });
        safety
    }

    // Go: typeparser/api_stability_safety.go memberTable
    /// The members of an object type.
    fn member_table(&mut self, tp: &mut TypeParser<'_>, t: TypeId, env: Env) -> ApiStabilitySafety {
        if self.exceeded() {
            return Unknown;
        }
        if t.object_flags().intersects(ObjectFlags::MAPPED) {
            return self.mapped_value(tp, t, env, false);
        }
        let target = target_of(t);
        if target != t {
            let safety = self.type_parts(tp, t, env, false);
            return safety.max(self.structure(tp, target.symbol(), env, false));
        }
        if t.symbol().is_nil() {
            return Safe;
        }
        self.structure(tp, t.symbol(), env, false)
    }

    // Go: typeparser/api_stability_safety.go typeQuery
    fn type_query(
        &mut self,
        tp: &mut TypeParser<'_>,
        node: Node,
        env: Env,
        project: bool,
    ) -> ApiStabilitySafety {
        let symbol = self.symbol_at_type_name_node(tp, node.expr_name());
        if symbol.is_nil() {
            return Unknown;
        }
        let resolved = known::type_of_symbol(tp.checker, symbol);
        if resolved.is_some() {
            return self.type_value(tp, resolved, env, project);
        }
        for declaration in symbol.declarations() {
            let annotation = annotation_of(declaration);
            let safety = if has_function_like_data(declaration) {
                self.function(tp, declaration, env)
            } else if annotation.is_nil() && self.scan.relation_operands {
                Unknown
            } else {
                self.type_node(tp, annotation, env, project)
            };
            if safety != Safe {
                return safety;
            }
        }
        Safe
    }
}

// Go: typeparser/api_stability_safety.go inferredComponentResolutionIsSafe
/// A type without an annotation needs the check of an expression. Its messages
/// must come from the normal check of the file.
fn inferred_type_is_safe(c: &Checker, declaration: Node) -> bool {
    declaration.is_some() && known::is_checked(c, get_source_file_of_node(declaration))
}

// Go: typeparser/api_stability_safety.go typeParameterDefaults
/// The type parameters of the first declaration that has a list of them.
fn declared_type_parameters(symbol: SymbolId) -> NodeSlice {
    for declaration in symbol.declarations() {
        if is_heritage_declaration(declaration) || is_type_alias(declaration) {
            let list = declaration.type_parameter_list();
            if list.is_some() {
                return list.nodes();
            }
        }
    }
    NodeList::NIL.nodes()
}

// Go: typeparser/api_stability_safety.go apiStabilityIntrinsicTypeOfNode
fn intrinsic_type_of_node(c: &Checker, node: Node) -> TypeId {
    match node.kind() {
        SyntaxKind::AnyKeyword => c.get_any_type(),
        SyntaxKind::UnknownKeyword => c.get_unknown_type(),
        SyntaxKind::NeverKeyword => c.get_never_type(),
        SyntaxKind::VoidKeyword => c.get_void_type(),
        SyntaxKind::UndefinedKeyword => c.get_undefined_type(),
        SyntaxKind::NullKeyword => c.get_null_type(),
        SyntaxKind::StringKeyword => c.get_string_type(),
        SyntaxKind::NumberKeyword => c.get_number_type(),
        SyntaxKind::BigIntKeyword => c.get_big_int_type(),
        SyntaxKind::BooleanKeyword => c.get_boolean_type(),
        SyntaxKind::SymbolKeyword => c.get_es_symbol_type(),
        SyntaxKind::ObjectKeyword => c.non_primitive_type,
        _ => TypeId::NIL,
    }
}

// Go: typeparser/api_stability_safety.go apiStabilityWellKnownSymbolName, apiStabilityWellKnownSymbolDisplayName
/// The name of a member with the name `[Symbol.iterator]`, or another symbol
/// that the language has.
pub(super) fn well_known_symbol(expression: Node) -> Option<&'static str> {
    const PREFIX: &str = "[Symbol.";
    const NAMES: [&str; 13] = [
        "[Symbol.iterator]",
        "[Symbol.asyncIterator]",
        "[Symbol.hasInstance]",
        "[Symbol.isConcatSpreadable]",
        "[Symbol.match]",
        "[Symbol.matchAll]",
        "[Symbol.replace]",
        "[Symbol.search]",
        "[Symbol.species]",
        "[Symbol.split]",
        "[Symbol.toPrimitive]",
        "[Symbol.toStringTag]",
        "[Symbol.unscopables]",
    ];
    if expression.kind() != SyntaxKind::PropertyAccessExpression
        || expression.expression().kind() != SyntaxKind::Identifier
        || expression.expression().text() != "Symbol"
    {
        return None;
    }
    let name = expression.name().text();
    NAMES
        .into_iter()
        .find(|known| &known[PREFIX.len()..known.len() - 1] == name)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};

    fn parse(source: &'static str) -> Node {
        let opts = SourceFileParseOptions {
            file_name: "/test.ts".to_string(),
            ..Default::default()
        };
        parse_source_file(&opts, source, ScriptKind::TS).root
    }

    #[test]
    fn combine_safety_order() {
        assert_eq!(combine_safety(Safe, Safe), Safe);
        assert_eq!(combine_safety(Safe, Unknown), Unknown);
        assert_eq!(combine_safety(Unknown, Recursive), Recursive);
        assert_eq!(combine_safety(Recursive, Safe), Recursive);
    }

    /// The computed names of an interface: `Symbol.iterator` is well known,
    /// `Symbol.other` and `key` are not.
    #[test]
    fn well_known_symbol_names() {
        let root = parse(
            "interface I { [Symbol.iterator](): void; [Symbol.other]: 1; [key]: 2; [Other.iterator]: 3 }",
        );
        let members = root.statements().at(0).members();
        let expression = |i: usize| members.at(i).name().expression();
        assert!(api_stability_well_known_symbol_name(expression(0)));
        assert_eq!(
            api_stability_well_known_symbol_display_name(expression(0)),
            "[Symbol.iterator]"
        );
        for i in 1..4 {
            assert!(!api_stability_well_known_symbol_name(expression(i)));
            assert_eq!(
                api_stability_well_known_symbol_display_name(expression(i)),
                ""
            );
        }
    }

    #[test]
    fn declaration_annotation_nodes() {
        let root = parse(
            "class C { get a(): string { return '' } set b(v: number) {} c = 1 }\ntype T<A, B = string> = A",
        );
        let members = root.statements().at(0).members();
        assert_eq!(
            declaration_annotation_node_of(members.at(0)).kind(),
            SyntaxKind::StringKeyword
        );
        assert_eq!(
            declaration_annotation_node_of(members.at(1)).kind(),
            SyntaxKind::NumberKeyword
        );
        assert!(declaration_annotation_node_of(members.at(2)).is_nil());
        let alias = root.statements().at(1);
        assert_eq!(
            declaration_annotation_node_of(alias).kind(),
            SyntaxKind::TypeReference
        );
        let parameters = alias.type_parameter_list().nodes();
        assert!(parameters.at(0).default_type().is_nil());
        assert_eq!(
            parameters.at(1).default_type().kind(),
            SyntaxKind::StringKeyword
        );
    }
}
