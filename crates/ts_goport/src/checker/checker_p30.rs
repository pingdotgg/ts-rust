//! Port of typescript-go `internal/checker/checker.go` lines 26861-27804.

use super::checker_p32::as_strs;
use crate::checker::job_order::ConstraintOfJob;
use crate::checker::shared_rules::WORK_OF_ONE;
use crate::diagnostics::Message;
use crate::jsnum::Number;
use crate::prelude::*;
use crate::program::is_small_program;
use goport_cell::small::SmallVec;
use goport_cell::store_only::HAS_STORE;

/// The flags of the types whose base constraint Go
/// `getBaseConstraintOfType` resolves (with generic tuple types).
const BASE_CONSTRAINT_FLAGS: TypeFlags = TypeFlags::INSTANTIABLE_NON_PRIMITIVE
    .union(TypeFlags::UNION_OR_INTERSECTION)
    .union(TypeFlags::TEMPLATE_LITERAL)
    .union(TypeFlags::STRING_MAPPING)
    .union(TypeFlags::INDEX);

/// The first level at which Go `getResolvedBaseConstraint` tests if the type
/// repeats one on the stack.
const TESTED_LEVEL: usize = 10;

/// The depth of a base constraint whose chain was cut.
const CUT: usize = 100;

/// PERF: how many times a job looks in vain for a base constraint that others
/// can have (`Checker::try_constraint_of_start`).
const MOST_VAIN_TRIALS: u32 = 100;

/// Go `t.AsConstrainedType()` is not nil.
#[inline]
fn has_base_constraint(t: TypeId) -> bool {
    !matches!(
        t.kind(),
        TypeKind::Nil | TypeKind::Intrinsic | TypeKind::Literal | TypeKind::UniqueESSymbol
    )
}

/// A chain of base constraints: Go `stack []baseConstraintFrame`.
#[derive(Default)]
struct ConstraintChain {
    /// The recursion identity and the type of each level.
    // PERF: at most 50 deep and usually short, so it lives on the call stack.
    stack: SmallVec<[(RecursionId, TypeId); 16]>,
    /// The deepest level below the open step, or `CUT` and more when the
    /// chain was cut there.
    deepest: usize,
    /// How many notes the job had when the chain began
    /// (`JobOrder::constraints`).
    first_note: usize,
    /// A note from before the chain decides what the open step gets.
    needs_order: bool,
    /// The chain was cut at a type whose constraint another file has asked for.
    is_open: bool,
    /// It goes on there with that constraint.
    takes_known: bool,
}

impl Checker {
    // Go: checker/checker.go:28052 getPropertyTypeForIndexType
    pub fn get_property_type_for_index_type(
        &mut self,
        original_object_type: TypeId,
        object_type: TypeId,
        index_type: TypeId,
        full_index_type: TypeId,
        access_node: Node,
        access_flags: AccessFlags,
    ) -> TypeId {
        let mut access_expression = Node::NIL;
        if access_node.is_some() && is_element_access_expression(access_node) {
            access_expression = access_node;
        }
        // PERF: `prop_name` is an interned `Name`, so the property lookup
        // below compares ids; messages print its text.
        let mut prop_name = Name::default();
        let mut has_prop_name = false;
        if !(access_node.is_some() && is_private_identifier(access_node)) {
            prop_name = self.get_property_name_from_index_as_name(index_type, access_node);
            has_prop_name = prop_name != INTERNAL_SYMBOL_NAME_MISSING;
        }
        if has_prop_name {
            if access_flags.intersects(AccessFlags::CONTEXTUAL) {
                let mut t = self.get_type_of_property_of_contextual_type(object_type, &prop_name);
                if t.is_nil() {
                    t = self.any_type;
                }
                return t;
            }
            let mut prop = self.get_property_of_type(object_type, &prop_name);
            if prop.is_some() {
                if access_flags.intersects(AccessFlags::REPORT_DEPRECATED)
                    && access_node.is_some()
                    && !prop.declarations().is_empty()
                    && self.is_deprecated_symbol(prop)
                    && self.is_uncalled_function_reference(access_node, prop)
                {
                    let deprecated_node = if access_expression.is_some() {
                        access_expression.argument_expression()
                    } else if is_indexed_access_type_node(access_node) {
                        access_node.index_type()
                    } else {
                        access_node
                    };
                    let declarations = prop.declarations();
                    let name = self.go_name(prop_name);
                    self.add_deprecated_suggestion(deprecated_node, &declarations, &name);
                }
                let mut is_open = false;
                if access_expression.is_some() {
                    let object_symbol = object_type.symbol();
                    let is_self_type_access =
                        self.is_self_type_access(access_expression.expression(), object_symbol);
                    self.mark_property_as_referenced(
                        prop,
                        access_expression,
                        is_self_type_access,
                        access_expression,
                    );
                    if self.is_assignment_to_readonly_entity(
                        access_expression,
                        prop,
                        get_assignment_target_kind(access_expression),
                    ) {
                        let prop_string = self.symbol_to_string(prop);
                        self.error(
                            access_expression.argument_expression(),
                            diag::Cannot_assign_to_0_because_it_is_a_read_only_property,
                            args![prop_string],
                        );
                        return TypeId::NIL;
                    }
                    let caches = access_flags.intersects(AccessFlags::CACHE_SYMBOL);
                    if self.is_this_property_access_in_constructor(access_expression, prop) {
                        if caches {
                            self.link_property(access_node, prop);
                        }
                        return self.auto_type;
                    }
                    is_open = caches && self.link_before_type(access_node, prop);
                }
                let prop_type = if access_flags.intersects(AccessFlags::WRITING) {
                    self.get_write_type_of_symbol(prop)
                } else {
                    self.get_type_of_symbol(prop)
                };
                if is_open {
                    self.link_after_type();
                }
                if access_expression.is_some()
                    && get_assignment_target_kind(access_expression) != AssignmentKind::DEFINITE
                {
                    return self.get_flow_type_of_reference(access_expression, prop_type);
                } else if access_node.is_some()
                    && is_indexed_access_type_node(access_node)
                    && self.contains_missing_type(prop_type)
                {
                    let undefined_type = self.undefined_type;
                    return self.get_union_type(&[prop_type, undefined_type]);
                } else {
                    return prop_type;
                }
            }
            if self.every_type(object_type, &mut |c: &mut Checker, t: TypeId| {
                c.is_tuple_type(t)
            }) && is_numeric_literal_name(&prop_name)
            {
                let index = Number::from_string(&prop_name);
                if access_node.is_some()
                    && self.every_type(object_type, &mut |c: &mut Checker, t: TypeId| {
                        !t.target_tuple_type()
                            .combined_flags()
                            .intersects(ElementFlags::VARIABLE)
                    })
                    && !access_flags.intersects(AccessFlags::ALLOW_MISSING)
                {
                    let index_node = get_index_node_for_access_expression(access_node);
                    if self.is_tuple_type(object_type) {
                        if index < Number(0.0) {
                            self.error(
                                index_node,
                                diag::A_tuple_type_cannot_be_indexed_with_a_negative_value,
                                args![],
                            );
                            return self.undefined_type;
                        }
                        let type_string = self.type_to_string_exported(object_type);
                        let arity = self.get_type_reference_arity(object_type);
                        self.error(
                            index_node,
                            diag::Tuple_type_0_of_length_1_has_no_element_at_index_2,
                            args![type_string, arity, prop_name],
                        );
                    } else {
                        let type_string = self.type_to_string_exported(object_type);
                        self.error(
                            index_node,
                            diag::Property_0_does_not_exist_on_type_1,
                            args![prop_name, type_string],
                        );
                    }
                }
                if index >= Number(0.0) {
                    let number_type = self.number_type;
                    let index_info = self.get_index_info_of_type(object_type, number_type);
                    self.error_if_writing_to_readonly_index(
                        index_info,
                        object_type,
                        access_expression,
                    );
                    let undefined_like_type =
                        if access_flags.intersects(AccessFlags::INCLUDE_UNDEFINED) {
                            self.missing_type
                        } else {
                            TypeId::NIL
                        };
                    return self.get_tuple_element_type_out_of_start_count(
                        object_type,
                        index,
                        undefined_like_type,
                    );
                }
            }
        }
        if !index_type.flags().intersects(TypeFlags::NULLABLE)
            && self.is_type_assignable_to_kind(
                index_type,
                TypeFlags::STRING_LIKE | TypeFlags::NUMBER_LIKE | TypeFlags::ES_SYMBOL_LIKE,
            )
        {
            if object_type
                .flags()
                .intersects(TypeFlags::ANY | TypeFlags::NEVER)
            {
                return object_type;
            }
            // If no index signature is applicable, we default to the string index signature. In effect, this means the string
            // index signature applies even when accessing with a symbol-like type.
            let mut index_info = self.get_applicable_index_info(object_type, index_type);
            if index_info.is_nil() {
                let string_type = self.string_type;
                index_info = self.get_index_info_of_type(object_type, string_type);
            }
            if index_info.is_some() {
                let info_key_type = index_info.key_type();
                let info_value_type = index_info.value_type();
                if access_flags.intersects(AccessFlags::NO_INDEX_SIGNATURES)
                    && info_key_type != self.number_type
                {
                    if access_expression.is_some() {
                        if access_flags.intersects(AccessFlags::WRITING) {
                            let type_string = self.type_to_string_exported(original_object_type);
                            self.error(
                                access_expression,
                                diag::Type_0_is_generic_and_can_only_be_indexed_for_reading,
                                args![type_string],
                            );
                        } else {
                            let index_string = self.type_to_string_exported(index_type);
                            let object_string = self.type_to_string_exported(original_object_type);
                            self.error(
                                access_expression,
                                diag::Type_0_cannot_be_used_to_index_type_1,
                                args![index_string, object_string],
                            );
                        }
                    }
                    return TypeId::NIL;
                }
                if access_node.is_some()
                    && info_key_type == self.string_type
                    && !self.is_type_assignable_to_kind(
                        index_type,
                        TypeFlags::STRING | TypeFlags::NUMBER,
                    )
                {
                    let index_node = get_index_node_for_access_expression(access_node);
                    let index_string = self.type_to_string_exported(index_type);
                    self.error(
                        index_node,
                        diag::Type_0_cannot_be_used_as_an_index_type,
                        args![index_string],
                    );
                    if access_flags.intersects(AccessFlags::INCLUDE_UNDEFINED) {
                        let missing_type = self.missing_type;
                        return self.get_union_type(&[info_value_type, missing_type]);
                    } else {
                        return info_value_type;
                    }
                }
                self.error_if_writing_to_readonly_index(index_info, object_type, access_expression);
                // When accessing an enum object with its own type,
                // e.g. E[E.A] for enum E { A }, undefined shouldn't
                // be included in the result type
                if access_flags.intersects(AccessFlags::INCLUDE_UNDEFINED) {
                    let object_symbol = object_type.symbol();
                    let index_symbol = index_type.symbol();
                    let is_own_enum_access = object_symbol.is_some()
                        && object_symbol
                            .flags()
                            .intersects(SymbolFlags::REGULAR_ENUM | SymbolFlags::CONST_ENUM)
                        && (index_symbol.is_some()
                            && index_type.flags().intersects(TypeFlags::ENUM_LITERAL)
                            && self.get_parent_of_symbol(index_symbol) == object_symbol);
                    if !is_own_enum_access {
                        let missing_type = self.missing_type;
                        return self.get_union_type(&[info_value_type, missing_type]);
                    }
                }
                return info_value_type;
            }
            if index_type.flags().intersects(TypeFlags::NEVER) {
                return self.never_type;
            }
            if self.is_js_literal_type(object_type) {
                return self.any_type;
            }
            if access_expression.is_some() && !self.is_const_enum_object_type(object_type) {
                if self.is_object_literal_type(object_type) {
                    let index_flags = index_type.flags();
                    if self.no_implicit_any
                        && index_flags
                            .intersects(TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL)
                    {
                        let value_string = index_type.as_literal_type().value_arg();
                        let type_string = self.type_to_string_exported(object_type);
                        self.add_diagnostic(create_diagnostic_for_node(
                            access_expression,
                            diag::Property_0_does_not_exist_on_type_1,
                            args![value_string, type_string],
                        ));
                        return self.undefined_type;
                    } else if index_flags.intersects(TypeFlags::NUMBER | TypeFlags::STRING) {
                        let properties = self.get_properties_of_object_type(object_type);
                        let mut types: Vec<TypeId> = Vec::with_capacity(properties.len() + 1);
                        for prop in properties {
                            types.push(self.get_type_of_symbol(prop));
                        }
                        types.push(self.undefined_type);
                        return self.get_union_type(&types);
                    }
                }
                let global_this_symbol = self.global_this_symbol;
                let is_block_scoped_global_this_property =
                    object_type.symbol() == global_this_symbol && has_prop_name && {
                        let exports = global_this_symbol.exports();
                        let export = exports.get(&prop_name);
                        export.is_some() && export.flags().intersects(SymbolFlags::BLOCK_SCOPED)
                    };
                if is_block_scoped_global_this_property {
                    let type_string = self.type_to_string_exported(object_type);
                    self.error(
                        access_expression,
                        diag::Property_0_does_not_exist_on_type_1,
                        args![prop_name, type_string],
                    );
                } else if self.no_implicit_any
                    && !access_flags.intersects(AccessFlags::SUPPRESS_NO_IMPLICIT_ANY_ERROR)
                {
                    if has_prop_name && self.type_has_static_property(&prop_name, object_type) {
                        let type_name = self.type_to_string_exported(object_type);
                        let suggestion = format!(
                            "{}[{}]",
                            type_name,
                            get_text_of_node(access_expression.argument_expression())
                        );
                        self.error(
                            access_expression,
                            diag::Property_0_does_not_exist_on_type_1_Did_you_mean_to_access_the_static_member_2_instead,
                            args![self.go_name(prop_name), type_name, suggestion],
                        );
                    } else if {
                        let number_type = self.number_type;
                        self.get_index_type_of_type(object_type, number_type)
                            .is_some()
                    } {
                        self.error(
                            access_expression.argument_expression(),
                            diag::Element_implicitly_has_an_any_type_because_index_expression_is_not_of_type_number,
                            args![],
                        );
                    } else {
                        let mut suggestion = String::new();
                        if has_prop_name {
                            let name = self.go_name(prop_name);
                            suggestion =
                                self.get_suggestion_for_nonexistent_property(&name, object_type);
                        }
                        if !suggestion.is_empty() {
                            let type_string = self.type_to_string_exported(object_type);
                            self.error(
                                access_expression.argument_expression(),
                                diag::Property_0_does_not_exist_on_type_1_Did_you_mean_2,
                                args![self.go_name(prop_name), type_string, suggestion],
                            );
                        } else {
                            suggestion = self.get_suggestion_for_nonexistent_index_signature(
                                object_type,
                                access_expression,
                                index_type,
                            );
                            if !suggestion.is_empty() {
                                let type_string = self.type_to_string_exported(object_type);
                                self.error(
                                    access_expression,
                                    diag::Element_implicitly_has_an_any_type_because_type_0_has_no_index_signature_Did_you_mean_to_call_1,
                                    args![type_string, suggestion],
                                );
                            } else {
                                let index_flags = index_type.flags();
                                let mut diagnostic: Option<Diagnostic> = None;
                                if index_flags.intersects(TypeFlags::ENUM_LITERAL) {
                                    let index_string = self.type_to_string_exported(index_type);
                                    let type_string = self.type_to_string_exported(object_type);
                                    diagnostic = Some(new_diagnostic_for_node(
                                        access_expression,
                                        diag::Property_0_does_not_exist_on_type_1,
                                        args![format!("[{}]", index_string), type_string],
                                    ));
                                } else if index_flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
                                    let index_symbol = index_type.symbol();
                                    let symbol_name = self
                                        .get_fully_qualified_name(index_symbol, access_expression);
                                    let type_string = self.type_to_string_exported(object_type);
                                    diagnostic = Some(new_diagnostic_for_node(
                                        access_expression,
                                        diag::Property_0_does_not_exist_on_type_1,
                                        args![format!("[{}]", symbol_name), type_string],
                                    ));
                                } else if index_flags.intersects(TypeFlags::STRING_LITERAL) {
                                    let value_string = index_type.as_literal_type().value_arg();
                                    let type_string = self.type_to_string_exported(object_type);
                                    diagnostic = Some(new_diagnostic_for_node(
                                        access_expression,
                                        diag::Property_0_does_not_exist_on_type_1,
                                        args![value_string, type_string],
                                    ));
                                } else if index_flags.intersects(TypeFlags::NUMBER_LITERAL) {
                                    let value_string = index_type.as_literal_type().value_arg();
                                    let type_string = self.type_to_string_exported(object_type);
                                    diagnostic = Some(new_diagnostic_for_node(
                                        access_expression,
                                        diag::Property_0_does_not_exist_on_type_1,
                                        args![value_string, type_string],
                                    ));
                                } else if index_flags
                                    .intersects(TypeFlags::NUMBER | TypeFlags::STRING)
                                {
                                    let index_string = self.type_to_string_exported(index_type);
                                    let type_string = self.type_to_string_exported(object_type);
                                    diagnostic = Some(new_diagnostic_for_node(
                                        access_expression,
                                        diag::No_index_signature_with_a_parameter_of_type_0_was_found_on_type_1,
                                        args![index_string, type_string],
                                    ));
                                }
                                let full_index_string =
                                    self.type_to_string_exported(full_index_type);
                                let type_string = self.type_to_string_exported(object_type);
                                self.add_diagnostic(new_diagnostic_chain_for_node(
                                    diagnostic,
                                    access_expression,
                                    diag::Element_implicitly_has_an_any_type_because_expression_of_type_0_can_t_be_used_to_index_type_1,
                                    args![full_index_string, type_string],
                                ));
                            }
                        }
                    }
                }
                return TypeId::NIL;
            }
        }
        if access_flags.intersects(AccessFlags::ALLOW_MISSING)
            && self.is_object_literal_type(object_type)
        {
            return self.undefined_type;
        }
        if self.is_js_literal_type(object_type) {
            return self.any_type;
        }
        if access_node.is_some() {
            let index_node = get_index_node_for_access_expression(access_node);
            let index_flags = index_type.flags();
            if index_node.kind() != SyntaxKind::BigIntLiteral
                && index_flags.intersects(TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL)
            {
                let value_string = index_type.as_literal_type().value_arg();
                let type_string = self.type_to_string_exported(object_type);
                self.error(
                    index_node,
                    diag::Property_0_does_not_exist_on_type_1,
                    args![value_string, type_string],
                );
            } else if index_flags.intersects(TypeFlags::STRING | TypeFlags::NUMBER) {
                let type_string = self.type_to_string_exported(object_type);
                let index_string = self.type_to_string_exported(index_type);
                self.error(
                    index_node,
                    diag::Type_0_has_no_matching_index_signature_for_type_1,
                    args![type_string, index_string],
                );
            } else {
                let type_string = if index_node.kind() == SyntaxKind::BigIntLiteral {
                    "bigint".to_string()
                } else {
                    self.type_to_string_exported(index_type)
                };
                self.error(
                    index_node,
                    diag::Type_0_cannot_be_used_as_an_index_type,
                    args![type_string],
                );
            }
        }
        if self.is_type_any(index_type) {
            return index_type;
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:28266 typeHasStaticProperty
    pub fn type_has_static_property(&mut self, prop_name: &str, containing_type: TypeId) -> bool {
        let containing_symbol = containing_type.symbol();
        if containing_symbol.is_some() {
            let symbol_type = self.get_type_of_symbol(containing_symbol);
            let prop = self.get_property_of_type(symbol_type, prop_name);
            return prop.is_some()
                && prop.value_declaration().is_some()
                && is_static(prop.value_declaration());
        }
        false
    }

    // Go: checker/checker.go:28274 getSuggestionForNonexistentProperty
    pub fn get_suggestion_for_nonexistent_property(
        &mut self,
        name: &str,
        containing_type: TypeId,
    ) -> String {
        let properties = self.get_properties_of_type(containing_type);
        let symbol = self.get_spelling_suggestion_for_name(name, &properties, SymbolFlags::VALUE);
        if symbol.is_some() {
            return self.go_name(symbol.name()).into_owned();
        }
        String::new()
    }

    // Go: checker/checker.go:28282 getSuggestionForNonexistentIndexSignature
    pub fn get_suggestion_for_nonexistent_index_signature(
        &mut self,
        object_type: TypeId,
        expr: Node,
        keyed_type: TypeId,
    ) -> String {
        // check if object type has setter or getter
        let has_prop = |c: &mut Checker, name: &str| -> bool {
            let prop = c.get_property_of_object_type(object_type, name);
            if prop.is_some() {
                let prop_type = c.get_type_of_symbol(prop);
                let s = c.get_single_call_signature(prop_type);
                return s.is_some() && c.get_min_argument_count(s) >= 1 && {
                    let param_type = c.get_type_at_position(s, 0);
                    c.is_type_assignable_to(keyed_type, param_type)
                };
            }
            false
        };
        let suggested_method = if is_assignment_target(expr) {
            "set"
        } else {
            "get"
        };
        if !has_prop(self, suggested_method) {
            return String::new();
        }
        let suggestion = try_get_property_access_or_identifier_to_string(expr.expression());
        if suggestion.is_empty() {
            return suggested_method.to_string();
        }
        suggestion + "." + suggested_method
    }

    // Go: checker/checker.go:28303 getSuggestedTypeForNonexistentStringLiteralType
    pub fn get_suggested_type_for_nonexistent_string_literal_type(
        &mut self,
        source: TypeId,
        target: TypeId,
    ) -> TypeId {
        let candidates = target
            .types()
            .into_iter()
            .filter(|t| t.flags().intersects(TypeFlags::STRING_LITERAL));
        get_spelling_suggestion_with_max_candidate_count(
            self.get_string_literal_value(source),
            candidates,
            |&t: &TypeId| self.get_string_literal_value(t),
            |&a: &TypeId, &b: &TypeId| self.compare_types(a, b),
            1000,
        )
    }
}

// Go: checker/checker.go:28308 getIndexNodeForAccessExpression
pub fn get_index_node_for_access_expression(access_node: Node) -> Node {
    match access_node.kind() {
        SyntaxKind::ElementAccessExpression => return access_node.argument_expression(),
        SyntaxKind::IndexedAccessType => return access_node.index_type(),
        SyntaxKind::ComputedPropertyName => return access_node.expression(),
        _ => {}
    }
    access_node
}

impl Checker {
    // Go: checker/checker.go:28320 errorIfWritingToReadonlyIndex
    pub fn error_if_writing_to_readonly_index(
        &mut self,
        index_info: IndexInfoId,
        object_type: TypeId,
        access_expression: Node,
    ) {
        if index_info.is_some()
            && index_info.is_readonly()
            && access_expression.is_some()
            && (is_assignment_target(access_expression) || is_delete_target(access_expression))
        {
            let type_string = self.type_to_string_exported(object_type);
            self.error(
                access_expression,
                diag::Index_signature_in_type_0_only_permits_reading,
                args![type_string],
            );
        }
    }

    // Go: checker/checker.go:28326 isSelfTypeAccess
    pub fn is_self_type_access(&mut self, name: Node, parent: SymbolId) -> bool {
        name.kind() == SyntaxKind::ThisKeyword
            || parent.is_some()
                && is_entity_name_expression(name)
                && parent == self.get_resolved_symbol(get_first_identifier(name))
    }

    // Go: checker/checker.go:28330 isAssignmentToReadonlyEntity
    pub fn is_assignment_to_readonly_entity(
        &mut self,
        expr: Node,
        symbol: SymbolId,
        assignment_kind: AssignmentKind,
    ) -> bool {
        if assignment_kind == AssignmentKind::NONE {
            // no assignment means it doesn't matter whether the entity is readonly
            return false;
        }
        if is_access_expression(expr) {
            let node = skip_parentheses(expr.expression());
            if is_identifier(node) {
                let expression_symbol = self.get_resolved_symbol(node);
                // CommonJS module.exports is never readonly
                if expression_symbol
                    .flags()
                    .intersects(SymbolFlags::MODULE_EXPORTS)
                {
                    return false;
                }
            }
        }
        if self.is_readonly_symbol(symbol) {
            // Allow assignments to readonly properties within constructors of the same class declaration.
            if symbol.flags().intersects(SymbolFlags::PROPERTY)
                && is_access_expression(expr)
                && expr.expression().kind() == SyntaxKind::ThisKeyword
            {
                // Look for if this is the constructor for the class that `symbol` is a property of.
                let ctor = self.get_control_flow_container(expr);
                if ctor.is_nil() || !is_constructor_declaration(ctor) {
                    return true;
                }
                let value_declaration = symbol.value_declaration();
                if value_declaration.is_some() {
                    let is_assignment_declaration = is_binary_expression(value_declaration);
                    let is_local_property_declaration = ctor.parent() == value_declaration.parent();
                    let is_local_parameter_property = ctor == value_declaration.parent();
                    let is_local_this_property_assignment = is_assignment_declaration && {
                        let parent = symbol.parent();
                        parent.value_declaration() == ctor.parent()
                    };
                    let is_local_this_property_assignment_constructor_function =
                        is_assignment_declaration && {
                            let parent = symbol.parent();
                            parent.value_declaration() == ctor
                        };
                    let is_writeable_symbol = is_local_property_declaration
                        || is_local_parameter_property
                        || is_local_this_property_assignment
                        || is_local_this_property_assignment_constructor_function;
                    return !is_writeable_symbol;
                }
            }
            return true;
        }
        if is_access_expression(expr) {
            // references through namespace import should be readonly
            let node = skip_parentheses(expr.expression());
            if is_identifier(node) {
                let expression_symbol = self.get_resolved_symbol(node);
                if expression_symbol.flags().intersects(SymbolFlags::ALIAS) {
                    let declaration = self.get_declaration_of_alias_symbol(expression_symbol);
                    return declaration.is_some() && is_namespace_import(declaration);
                }
            }
        }
        false
    }

    // Go: checker/checker.go:28379 isThisPropertyAccessInConstructor
    // PERF: Go compares `GetThisContainer(node)`, which is never nil,
    // with the constructor. With no constructor the answer is false, so the
    // walk (it only reads the tree) is not made.
    pub fn is_this_property_access_in_constructor(&mut self, node: Node, prop: SymbolId) -> bool {
        let mut constructor = Node::NIL;
        let (kind, location) = self.is_constructor_declared_this_property(prop);
        if kind == ThisAssignmentDeclarationKind::THIS_ASSIGNMENT_DECLARATION_CONSTRUCTOR {
            constructor = location;
        } else if is_this_property(node) && self.is_auto_typed_property(prop) {
            constructor = self.get_declaring_constructor(prop);
        }
        constructor.is_some()
            && get_this_container(
                node, true,  /*includeArrowFunctions*/
                false, /*includeClassComputedPropertyName*/
            ) == constructor
    }

    // Go: checker/checker.go:28389 isAutoTypedProperty
    pub fn is_auto_typed_property(&mut self, symbol: SymbolId) -> bool {
        // A property is auto-typed when its declaration has no type annotation or initializer and we're in
        // noImplicitAny mode or a .js file.
        let declaration = symbol.value_declaration();
        declaration.is_some()
            && is_property_declaration(declaration)
            && declaration.type_().is_nil()
            && declaration.initializer().is_nil()
            && self.no_implicit_any
    }

    // Go: checker/checker.go:28396 getDeclaringConstructor
    pub fn get_declaring_constructor(&mut self, symbol: SymbolId) -> Node {
        let declarations = symbol.declarations();
        for declaration in declarations {
            let container = get_this_container(
                declaration,
                false, /*includeArrowFunctions*/
                false, /*includeClassComputedPropertyName*/
            );
            if container.is_some() && is_constructor_declaration(container) {
                return container;
            }
        }
        Node::NIL
    }

    // Go: checker/checker.go:28406 getPropertyNameFromIndex
    pub fn get_property_name_from_index(
        &mut self,
        index_type: TypeId,
        access_node: Node,
    ) -> String {
        if self.is_type_usable_as_property_name(index_type) {
            return self.get_property_name_from_type(index_type);
        }
        if access_node.is_some() && is_property_name(access_node) {
            return get_property_name_for_property_name_node(access_node).to_string();
        }
        INTERNAL_SYMBOL_NAME_MISSING.to_string()
    }

    /// `get_property_name_from_index` as an interned `Name`. String literal
    /// and unique symbol names are interned from the type with no `String`.
    pub fn get_property_name_from_index_as_name(
        &mut self,
        index_type: TypeId,
        access_node: Node,
    ) -> Name {
        if self.is_type_usable_as_property_name(index_type) {
            return self.get_property_name_from_type_as_name(index_type);
        }
        if access_node.is_some() && is_property_name(access_node) {
            return Name::from(get_property_name_for_property_name_node(access_node));
        }
        Name::from(INTERNAL_SYMBOL_NAME_MISSING)
    }

    // Go: checker/checker.go:28416 isStringIndexSignatureOnlyTypeWorker
    pub fn is_string_index_signature_only_type_worker(&mut self, t: TypeId) -> bool {
        let flags = t.flags();
        (flags.intersects(TypeFlags::OBJECT)
            && !t
                .object_flags()
                .intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::REFERENCE)
            && !self.is_generic_mapped_type(t)
            && self.lazy_properties_of_type(t).is_empty()
            && self.get_index_infos_of_type(t).len() == 1
            && {
                let string_type = self.string_type;
                self.get_index_info_of_type(t, string_type).is_some()
            })
            || (flags.intersects(TypeFlags::UNION_OR_INTERSECTION)
                && t.types()
                    .into_iter()
                    .all(|t| self.is_string_index_signature_only_type(t)))
    }

    // Go: checker/checker.go:28421 shouldDeferIndexedAccessType
    pub fn should_defer_indexed_access_type(
        &mut self,
        object_type: TypeId,
        index_type: TypeId,
        access_node: Node,
    ) -> bool {
        if self.is_generic_index_type(index_type) {
            return true;
        }
        if access_node.is_some() && !is_indexed_access_type_node(access_node) {
            return self.is_generic_tuple_type(object_type) && {
                let limit = get_total_fixed_element_count(object_type.target_tuple_type());
                !self.index_type_less_than(index_type, limit)
            };
        }
        (self.is_generic_object_type(object_type)
            && !(self.is_tuple_type(object_type) && {
                let limit = get_total_fixed_element_count(object_type.target_tuple_type());
                self.index_type_less_than(index_type, limit)
            }))
            || self.is_generic_reducible_type(object_type)
    }

    // Go: checker/checker.go:28432 indexTypeLessThan
    pub fn index_type_less_than(&mut self, index_type: TypeId, limit: i32) -> bool {
        self.every_type(index_type, &mut |c: &mut Checker, t: TypeId| {
            if t.flags().intersects(TypeFlags::STRING_OR_NUMBER_LITERAL) {
                let prop_name = c.get_property_name_from_type(t);
                if is_numeric_literal_name(&prop_name) {
                    let index = Number::from_string(&prop_name);
                    return index >= Number(0.0) && index < Number(limit as f64);
                }
            }
            false
        })
    }

    // Go: checker/checker.go:28445 getNoInferType
    pub fn get_no_infer_type(&mut self, t: TypeId) -> TypeId {
        if self.is_no_infer_target_type(t) {
            let unknown_type = self.unknown_type;
            return self.get_or_create_substitution_type(t, unknown_type);
        }
        t
    }

    // Go: checker/checker.go:28452 isNoInferTargetType
    pub fn is_no_infer_target_type(&mut self, t: TypeId) -> bool {
        // This is effectively a more conservative and predictable form of couldContainTypeVariables. We want to
        // preserve NoInfer<T> only for types that could contain type variables, but we don't want to exhaustively
        // examine all object type members.
        let flags = t.flags();
        (flags.intersects(TypeFlags::UNION_OR_INTERSECTION) && {
            let types = t.as_union_or_intersection_type().types();
            types.into_iter().any(|t| self.is_no_infer_target_type(t))
        }) || (flags.intersects(TypeFlags::SUBSTITUTION) && !self.is_no_infer_type(t) && {
            let base_type = t.as_substitution_type().base_type();
            self.is_no_infer_target_type(base_type)
        }) || (flags.intersects(TypeFlags::OBJECT) && !self.is_empty_anonymous_object_type(t))
            || (flags.intersects(TypeFlags::INSTANTIABLE.without(TypeFlags::SUBSTITUTION))
                && !self.is_pattern_literal_type(t))
    }

    // Go: checker/checker.go:28462 getSubstitutionType
    pub fn get_substitution_type(&mut self, base_type: TypeId, constraint: TypeId) -> TypeId {
        if constraint.flags().intersects(TypeFlags::ANY_OR_UNKNOWN)
            || constraint == base_type
            || base_type.flags().intersects(TypeFlags::ANY)
        {
            return base_type;
        }
        self.get_or_create_substitution_type(base_type, constraint)
    }

    // Go: checker/checker.go:28469 getOrCreateSubstitutionType
    pub fn get_or_create_substitution_type(
        &mut self,
        base_type: TypeId,
        constraint: TypeId,
    ) -> TypeId {
        let key = SubstitutionTypeKey {
            base_id: base_type,
            constraint_id: constraint,
        };
        if let Some(cached) = self.tables.substitution_types.get(key) {
            return cached;
        }
        let result = self.new_substitution_type(base_type, constraint);
        self.tables
            .substitution_types
            .insert(&self.heap, key, result)
    }

    // Go: checker/checker.go:28479 getBaseConstraintOrType
    pub fn get_base_constraint_or_type(&mut self, t: TypeId) -> TypeId {
        let constraint = self.get_base_constraint_of_type(t);
        if constraint.is_some() {
            return constraint;
        }
        t
    }

    // Go: checker/checker.go:28487 getBaseConstraintOfType
    // PERF: Inline: a resolved constraint is read here, as Go
    // `getResolvedBaseConstraint` returns it first, with no call. The rest is
    // `get_base_constraint_of_type_slow`.
    #[inline]
    pub fn get_base_constraint_of_type(&mut self, t: TypeId) -> TypeId {
        if t.flags().intersects(BASE_CONSTRAINT_FLAGS) {
            let (resolved, is_late) = self.known_base_constraint(t);
            if resolved.is_some() && !is_late && !self.is_constraint_noted(t) {
                if resolved != self.no_constraint_type && resolved != self.circular_constraint_type
                {
                    return resolved;
                }
                return TypeId::NIL;
            }
        }
        self.get_base_constraint_of_type_slow(t)
    }

    /// `get_base_constraint_of_type` when no constraint is resolved yet.
    #[inline(never)]
    fn get_base_constraint_of_type_slow(&mut self, t: TypeId) -> TypeId {
        if t.flags().intersects(BASE_CONSTRAINT_FLAGS) || self.is_generic_tuple_type(t) {
            let constraint = self.get_resolved_base_constraint(t);
            if constraint != self.no_constraint_type && constraint != self.circular_constraint_type
            {
                return constraint;
            }
            return TypeId::NIL;
        }
        TypeId::NIL
    }

    // repeatsInBaseConstraintWalk reports whether the candidate type shares a
    // recursion identity with a frame on stack and has an equal or higher type ID.
    // Type IDs are assigned in creation order: expanding instantiations
    // (Foo<T> -> Foo<Foo<T>>) create types with higher IDs, while walking into
    // component types with the same identity, such as the object type of an
    // indexed access (T["a"]["a"] -> T["a"]), moves to lower IDs and terminates.
    // Go: checker/checker.go:28511 repeatsInBaseConstraintWalk
    #[cold]
    #[inline(never)]
    fn repeats_in_base_constraint_walk(
        &self,
        identity: RecursionId,
        t: TypeId,
        chain: &ConstraintChain,
    ) -> bool {
        let same: SmallVec<[TypeId; 16]> = (chain.stack.iter())
            .filter(|level| level.0 == identity)
            .map(|level| level.1)
            .collect();
        self.is_newer_than_one_of(t, &same)
    }

    // Go: checker/checker.go:28520 getResolvedBaseConstraint
    // The call with a nil stack: `t` is the start of a chain.
    pub fn get_resolved_base_constraint(&mut self, t: TypeId) -> TypeId {
        let (constraint, needs_order) = self.base_constraint_of_start(t);
        if needs_order {
            self.read_constraint_of_job(t, constraint);
        }
        constraint
    }

    // Go: checker/checker.go:17569 hasNonCircularBaseConstraint
    pub fn has_non_circular_base_constraint(&mut self, t: TypeId) -> bool {
        let (constraint, needs_order) = self.base_constraint_of_start(t);
        let is_circular = constraint == self.circular_constraint_type;
        // Where a chain begins says how far it goes, but not that it comes back.
        if needs_order && is_circular {
            self.read_constraint_of_job(t, constraint);
        }
        !is_circular
    }

    /// The base constraint of `t`, the start of a chain, and if the order of this
    /// job decided it.
    fn base_constraint_of_start(&mut self, t: TypeId) -> (TypeId, bool) {
        // PERF: most calls end here, before a chain is made.
        if !has_base_constraint(t) {
            return (t, false);
        }
        let (known, is_late) = self.known_base_constraint(t);
        if known.is_some() && !is_late && !self.is_constraint_noted(t) {
            return (known, false);
        }
        let mut chain = ConstraintChain {
            first_note: self.job_order.constraints.len(),
            ..ConstraintChain::default()
        };
        let constraint = self.base_constraint_in_chain(t, &mut chain);
        self.job_order.has_cut_chain |= chain.deepest >= CUT;
        // In Go a file before this one can have asked for a part of the chain,
        // which ends there then and is not cut.
        // PERF: not in a large program. The types of TanStack Router have two
        // answers in 12 files of one, which says the same with both.
        if (chain.deepest >= CUT || chain.needs_order) && self.has_frames() && is_small_program() {
            self.note_first(t.resolved_base_constraint(), constraint);
        }
        if HAS_STORE && chain.is_open {
            self.test_open_chain(t);
        }
        (constraint, chain.needs_order)
    }

    /// Go has another base constraint of `t` when its checker has asked for the
    /// constraint where the chain was cut. This job may have taken a value that
    /// has asked for it. A sign when that changes the result.
    #[cold]
    #[inline(never)]
    fn test_open_chain(&mut self, t: TypeId) {
        // PERF: a trial in a trial would make each level cost twice.
        if self.job_order.tries_constraint {
            self.never_final();
            self.job_order.trial_fails = true;
            return;
        }
        let Some((_, own)) = self.job_order.constraints.find(t) else {
            return;
        };
        let chain = ConstraintChain {
            takes_known: true,
            ..ConstraintChain::default()
        };
        if self.try_chain(t, chain).0 != own.constraint {
            self.first_decides();
        }
    }

    /// `get` of the base constraint of `t`, and if Go does not have this one here:
    /// it comes from a constraint of a conditional type that this job does not get
    /// (`Checker::has_late`). Then the job computes its own one.
    #[inline(always)]
    pub(super) fn known_base_constraint(&self, t: TypeId) -> (TypeId, bool) {
        let slot = t.resolved_base_constraint();
        let mut is_late = false;
        let known = slot.look(self, |id| {
            is_late = !self.job_order.looks_for_others && self.has_late(id.get().asks);
            if !is_late {
                self.read_cost(slot.code(), id);
            }
        });
        match known {
            Some(known) if known.is_some() => (known, is_late),
            _ => (self.get(slot), false),
        }
    }

    /// Does this job note that it reads the base constraint of `t`, which is
    /// known?
    #[inline]
    fn is_constraint_noted(&self, t: TypeId) -> bool {
        self.shared_rules.depth
            && (t.base_constraint_depth() > 0 || self.job_order.has_own_constraints)
    }

    /// Go `getResolvedBaseConstraint` with a stack.
    ///
    /// In Go the value depends on where the chain began: from level 10 on
    /// (28071) it ends at an identity that repeats, but a value that is known
    /// ends it at once (28053).
    ///
    /// So with the rule `depth` others get only what Go gives when `t` is the
    /// start and nothing in its chain is known: that depends only on `t`. All
    /// that this job asks for has a note (`JobOrder::constraints`), and only a
    /// value with a note ends a chain that can come to level 10. A value for
    /// which such a note, or a start above `t`, decides is only for the job.
    fn base_constraint_in_chain(&mut self, t: TypeId, chain: &mut ConstraintChain) -> TypeId {
        if !has_base_constraint(t) {
            return t;
        }
        if HAS_STORE && self.job_order.trial_fails {
            self.never_final();
            return self.no_constraint_type;
        }
        if self.shared_rules.depth {
            self.count_ask();
        }
        let level = chain.stack.len();
        if HAS_STORE && let Some((index, own)) = self.job_order.constraints.find(t) {
            // The note does not say what its value has read.
            let _ = self.known_base_constraint(t);
            let deepest = level + usize::from(own.depth);
            chain.deepest = chain.deepest.max(deepest);
            chain.needs_order |=
                index < chain.first_note && (own.needs_order || deepest >= TESTED_LEVEL);
            return own.constraint;
        }
        let (known, is_late) = self.known_base_constraint(t);
        if known.is_some() && !is_late {
            let depth = t.base_constraint_depth();
            let deepest = level + usize::from(depth);
            if deepest < TESTED_LEVEL && !self.job_order.has_own_constraints
                || known == self.circular_constraint_type
                || !self.shared_rules.depth
                || self.shared_rules.alone
            {
                if self.shared_rules.depth {
                    self.note_constraint(t, known, usize::from(depth), false);
                }
                chain.deepest = chain.deepest.max(deepest);
                return known;
            }
        }
        let frame = known
            .is_nil()
            .then(|| self.begin_fact(t.resolved_base_constraint()));
        // A value that is made again only for its stack is in no cycle.
        let is_new = known.is_nil() || is_late;
        if is_new
            && !self.push_type_resolution(
                TypeSystemEntity::Type(t),
                TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT,
            )
        {
            frame.map(|frame| self.end(frame));
            return self.circular_constraint_type;
        }
        let deepest = std::mem::replace(&mut chain.deepest, level);
        let needs_order = std::mem::take(&mut chain.needs_order);
        let mut constraint = self.base_constraint_from_next(t, chain);
        // The chain was cut below `t`. In Go it ends at `t` when `t` has a value.
        if HAS_STORE && !is_new && constraint != known && self.is_on_way_of_known(t) {
            constraint = known;
            chain.deepest = level + usize::from(t.base_constraint_depth());
            chain.needs_order = true;
        }
        let depth = chain.deepest - level;
        chain.deepest = chain.deepest.max(deepest);
        if is_new && !self.pop_type_resolution() {
            if t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                let error_node = self.get_constraint_declaration(t);
                if error_node.is_some() {
                    let type_string = self.type_to_string_exported(t);
                    let current_node = self.current_node;
                    let add_related = current_node.is_some()
                        && !is_node_descendant_of(error_node, current_node)
                        && !is_node_descendant_of(current_node, error_node);
                    // Inlined `c.error`, so the related info goes on the stored
                    // diagnostic (#4825: it can be an equal one added before).
                    // When it is discarded, Go changes a diagnostic that is not
                    // stored, so nothing is done.
                    let diagnostic = new_diagnostic_for_node(
                        error_node,
                        diag::Type_parameter_0_has_a_circular_constraint,
                        args![type_string],
                    );
                    if let Some(diagnostic) = self.add_diagnostic(diagnostic)
                        && add_related
                    {
                        diagnostic.add_related_info(Some(new_diagnostic_for_node(
                            current_node,
                            diag::Circularity_originates_in_type_at_this_location,
                            args![],
                        )));
                    }
                }
            }
            constraint = self.circular_constraint_type;
        }
        chain.needs_order |= is_late && constraint != known;
        let is_for_job = constraint != known && (chain.needs_order || level > 0 && depth >= CUT);
        chain.needs_order |= needs_order;
        if self.shared_rules.depth {
            // A call can hide this run from the stack of resolutions, and then
            // `t` is asked for inside of itself. Go keeps the value of the inner
            // run, which can have found a circle.
            if self.job_order.constraints.find(t).is_none() {
                self.note_constraint(t, constraint, depth, is_for_job);
            }
            if depth >= CUT {
                self.import_decides(t);
            }
        }
        let Some(frame) = frame else {
            return constraint;
        };
        if self.shared_rules.depth {
            if is_for_job && !self.shared_rules.alone {
                self.end(frame);
                return constraint;
            }
            // Before the value: other threads read both.
            t.raise_base_constraint_depth(depth.min(CUT) as u8);
        } else if depth >= CUT {
            // The value is for the start of this chain only.
            self.never_final();
        }
        let slot = t.resolved_base_constraint();
        let (faster, is_late) = self.known_base_constraint(t);
        let result = if faster.is_nil() {
            self.finish(frame, slot, constraint)
        } else if is_late {
            self.end(frame);
            faster
        } else {
            self.end_known(frame, slot)
        };
        if result.is_nil() {
            return constraint;
        }
        if self.shared_rules.depth && result != constraint {
            // Another thread was faster. It has asked in another order, or its
            // chain was cut, and this one was not.
            if is_late || usize::from(t.base_constraint_depth()) >= CUT {
                self.note_constraint(t, constraint, depth, true);
                chain.needs_order = true;
                return constraint;
            }
            // Or it has closed a circle. This one took a value of that circle.
            self.note_constraint(t, result, depth, false);
        }
        result
    }

    /// Go makes each constraint in this checker, also one that this job only read.
    /// So `t` has a value there when it is on the way of one that the job asked
    /// for before, and that no chain cuts.
    #[cold]
    #[inline(never)]
    fn is_on_way_of_known(&mut self, t: TypeId) -> bool {
        // The chain of such a type is longer than the one of `t`.
        let depths = t.base_constraint_depth() + 1..TESTED_LEVEL as u8;
        let mut next = (self.job_order.constraints).types_with_depth(depths.clone());
        if next.is_empty() {
            return false;
        }
        let mut seen = FxHashSet::default();
        let mut unknown = Vec::new();
        while let Some(from) = next.pop() {
            if !seen.insert(from) {
                continue;
            }
            let Some(way) = self.job_order.ways.get(&from) else {
                unknown.push(from);
                continue;
            };
            if way.notes.find(t).is_some() {
                return true;
            }
            next.extend(way.notes.types_with_depth(depths.clone()));
        }
        if unknown.is_empty() {
            return false;
        }
        let is_on_way = self.ask_more(|c| {
            while let Some(from) = unknown.pop() {
                let own = std::mem::take(&mut c.job_order.constraints);
                c.base_constraint_from_next(from, &mut ConstraintChain::default());
                let on_way = std::mem::replace(&mut c.job_order.constraints, own);
                let is_on_way = on_way.find(t).is_some();
                let more = on_way.types_with_depth(depths.clone());
                c.keep_way(from, on_way);
                if is_on_way {
                    return true;
                }
                unknown.extend(more.into_iter().filter(|&from| seen.insert(from)));
            }
            false
        });
        is_on_way == Some(true)
    }

    /// This job has asked for the base constraint of `t`.
    fn note_constraint(&mut self, t: TypeId, constraint: TypeId, depth: usize, needs_order: bool) {
        let note = ConstraintOfJob {
            constraint,
            depth: depth.min(CUT) as u8,
            needs_order,
        };
        let now = self.now();
        self.job_order.constraints.insert(t, note, now);
        self.job_order.has_own_constraints |= needs_order;
    }

    /// This job reads the base constraint of `t`, and its order decided it. When
    /// the others have the same one, that says nothing.
    #[cold]
    #[inline(never)]
    fn read_constraint_of_job(&mut self, t: TypeId, constraint: TypeId) {
        if self.shared_rules.alone {
            return;
        }
        let (mut known, _) = self.known_base_constraint(t);
        // PERF: a trial in a trial would make each level cost twice.
        if known.is_nil()
            && self.has_frames()
            && !self.job_order.tries_constraint
            && self.job_order.vain_trials < MOST_VAIN_TRIALS
        {
            known = self.try_constraint_of_start(t);
        }
        if known != constraint {
            self.never_final();
            self.job_order.trial_fails = self.job_order.tries_constraint;
        }
    }

    /// Go ends a chain at level 50, and this job has done it at a type for which
    /// another job has a constraint, because it has asked for less of the chain.
    /// This file can have taken what that job has made with it. (From level 10 on a
    /// chain also ends at an identity that repeats. There nobody looks: in a web app
    /// with typed routes many files have another constraint than others, and none
    /// of them needs it.)
    pub fn has_passed_last_level(&self) -> bool {
        self.job_order.last_levels.iter().any(|t| {
            let known = t.resolved_base_constraint().published();
            known.is_some() && known != self.no_constraint_type
        })
    }

    /// The base constraint of `t` when `t` is the start of the chain and this
    /// job has asked for nothing else. Others can have it. Nil when that is not
    /// known.
    fn try_constraint_of_start(&mut self, t: TypeId) -> TypeId {
        let (constraint, is_final) = self.try_chain(t, ConstraintChain::default());
        if !is_final {
            self.job_order.vain_trials += 1;
            return TypeId::NIL;
        }
        // Before the value: other threads read both.
        t.raise_base_constraint_depth(CUT as u8);
        self.set_final(t.resolved_base_constraint(), constraint)
    }

    /// The base constraint of `t` for a job that has asked for nothing else, or
    /// nil when that is not known, and if others can have it.
    fn try_chain(&mut self, t: TypeId, mut chain: ConstraintChain) -> (TypeId, bool) {
        let constraints = std::mem::take(&mut self.job_order.constraints);
        let has_own = std::mem::take(&mut self.job_order.has_own_constraints);
        self.job_order.tries_constraint = true;
        // What it finds on its way is right only for such a job.
        let (result, _) = self.try_out(|c| {
            let constraint = c.base_constraint_in_chain(t, &mut chain);
            (constraint, !c.has_read_unfinished())
        });
        self.job_order.tries_constraint = false;
        self.job_order.constraints = constraints;
        self.job_order.has_own_constraints = has_own;
        if std::mem::take(&mut self.job_order.trial_fails) {
            return (TypeId::NIL, false);
        }
        result
    }

    /// The base constraint of `t` or nil, which Go does not ask for here: a
    /// cycle through the open type resolutions is none.
    #[cold]
    #[inline(never)]
    pub fn try_base_constraint(&mut self, t: TypeId) -> TypeId {
        let results: Vec<bool> = self.type_resolutions.iter().map(|r| r.result).collect();
        let constraint = self.get_resolved_base_constraint(t);
        for (resolution, result) in self.type_resolutions.iter_mut().zip(results) {
            resolution.result = result;
        }
        self.base_constraint_or_nil(constraint)
    }

    /// `try_base_constraint` for a job that has asked for no constraint yet. So the
    /// answer can be compared with one that others have.
    pub fn base_constraint_for_others(&mut self, t: TypeId) -> TypeId {
        let constraints = std::mem::take(&mut self.job_order.constraints);
        let has_own = std::mem::take(&mut self.job_order.has_own_constraints);
        let constraint = self.try_base_constraint(t);
        self.job_order.constraints = constraints;
        self.job_order.has_own_constraints = has_own;
        constraint
    }

    /// Nil when `constraint` says that a type has no base constraint.
    pub fn base_constraint_or_nil(&self, constraint: TypeId) -> TypeId {
        if constraint == self.no_constraint_type || constraint == self.circular_constraint_type {
            return TypeId::NIL;
        }
        constraint
    }

    /// The base constraint of `t` from those of the next level, or that there is
    /// none.
    fn base_constraint_from_next(&mut self, t: TypeId, chain: &mut ConstraintChain) -> TypeId {
        // We always explore at least 10 levels of nested constraints. Thereafter, we continue to explore
        // up to 50 levels of nested constraints provided there are no "deeply nested" types on the stack
        // (i.e. no types for which five instantiations have been recorded on the stack). If we reach 50
        // levels of nesting, we are presumably exploring a repeating pattern with a long cycle that hasn't
        // yet triggered the deeply nested limiter. We have no test cases that actually get to 50 levels of
        // nesting, so it is effectively just a safety stop.
        let identity = self.get_recursion_identity(t);
        let level = chain.stack.len();
        let repeats =
            level >= TESTED_LEVEL && self.repeats_in_base_constraint_walk(identity, t, chain);
        if repeats || level >= 50 {
            if !repeats && self.shared_rules.depth && !self.job_order.tries_constraint {
                self.job_order.last_levels.push(t);
            }
            // More than `CUT` at each level above.
            chain.deepest = level + CUT;
            if self.shared_rules.depth && !self.shared_rules.alone {
                let known = self.look(t.resolved_base_constraint(), |_| ());
                chain.is_open |= known.is_some();
                if chain.takes_known && known.is_some() {
                    return known;
                }
            }
            return self.no_constraint_type;
        }
        let simplified = self.get_simplified_type(t, false /*writing*/);
        chain.stack.push((identity, t));
        let constraint = self.compute_base_constraint(simplified, chain);
        chain.stack.pop();
        if constraint.is_nil() {
            return self.no_constraint_type;
        }
        constraint
    }

    // Go: checker/checker.go:28563 computeBaseConstraint
    fn compute_base_constraint(&mut self, t: TypeId, chain: &mut ConstraintChain) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::TYPE_PARAMETER) {
            let constraint = self.get_constraint_from_type_parameter(t);
            if t.as_type_parameter().is_this_type() {
                return constraint;
            }
            return self.get_next_base_constraint(constraint, chain);
        } else if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let types = t.types();
            let mut constraints: Vec<TypeId> = Vec::with_capacity(types.len());
            let mut different = false;
            for s in types {
                let constraint = self.get_next_base_constraint(s, chain);
                if constraint.is_some() {
                    if constraint != s {
                        different = true;
                    }
                    constraints.push(constraint);
                } else {
                    different = true;
                }
            }
            if !different {
                return t;
            }
            if flags.intersects(TypeFlags::UNION) && constraints.len() == types.len() {
                return self.get_union_type(&constraints);
            } else if flags.intersects(TypeFlags::INTERSECTION) && !constraints.is_empty() {
                return self.get_intersection_type(&constraints);
            }
            return TypeId::NIL;
        } else if flags.intersects(TypeFlags::INDEX) {
            let mapped_type = t.as_index_type().target();
            if self.is_generic_mapped_type(mapped_type) {
                if self.get_name_type_from_mapped_type(mapped_type).is_some()
                    && !self.is_mapped_type_with_keyof_constraint_declaration(mapped_type)
                {
                    let index_type =
                        self.get_index_type_for_mapped_type(mapped_type, IndexFlags::NONE);
                    return self.get_next_base_constraint(index_type, chain);
                }
            }
            return self.string_number_symbol_type;
        } else if flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
            let types = t.types();
            let mut constraints: Vec<TypeId> = Vec::with_capacity(types.len());
            for s in types {
                let constraint = self.get_next_base_constraint(s, chain);
                if constraint.is_some() {
                    constraints.push(constraint);
                }
            }
            if constraints.len() == types.len() {
                let texts = t.as_template_literal_type().texts();
                return self.get_template_literal_type(&as_strs(&texts), &constraints);
            }
            return self.string_type;
        } else if flags.intersects(TypeFlags::STRING_MAPPING) {
            let target = t.target();
            let constraint = self.get_next_base_constraint(target, chain);
            if constraint.is_some() && constraint != target {
                return self.get_string_mapping_type(t.symbol(), constraint);
            }
            return self.string_type;
        } else if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            let object_type = t.as_indexed_access_type().object_type();
            let index_type = t.as_indexed_access_type().index_type();
            if self.is_mapped_type_generic_indexed_access(t) {
                // For indexed access types of the form { [P in K]: E }[X], where K is non-generic and X is generic,
                // we substitute an instantiation of E where P is replaced with X.
                let substituted = self.substitute_indexed_mapped_type(object_type, index_type);
                return self.get_next_base_constraint(substituted, chain);
            }
            let base_object_type = self.get_next_base_constraint(object_type, chain);
            let base_index_type = self.get_next_base_constraint(index_type, chain);
            if base_object_type.is_nil() || base_index_type.is_nil() {
                return TypeId::NIL;
            }
            let indexed = self.get_indexed_access_type_or_undefined(
                base_object_type,
                base_index_type,
                t.access_flags(),
                Node::NIL,
                TypeAliasId::NIL,
            );
            return self.get_next_base_constraint(indexed, chain);
        } else if flags.intersects(TypeFlags::CONDITIONAL) {
            if self.conditional_constraint_depth >= 100 {
                self.reach_silent_limit();
                return TypeId::NIL;
            }
            self.conditional_constraint_depth += 1;
            let constraint = self.get_constraint_from_conditional_type(t);
            self.conditional_constraint_depth -= 1;
            let base = self.get_next_base_constraint(constraint, chain);
            // A checker of other files can have this one.
            let is_same = !self.has_other_constraint(t)
                || self.find_for_others(WORK_OF_ONE, |c| {
                    let other = c.constraint_in_other_order(t);
                    other.is_nil() || c.base_constraint_for_others(other) == base
                }) == Some(true);
            if !is_same {
                self.never_final();
            }
            return base;
        } else if flags.intersects(TypeFlags::SUBSTITUTION) {
            let intersection = self.get_substitution_intersection(t);
            return self.get_next_base_constraint(intersection, chain);
        } else if self.is_generic_tuple_type(t) {
            // We substitute constraints for variadic elements only when the constraints are array types or
            // non-variadic tuple types as we want to avoid further (possibly unbounded) recursion.
            let element_types = self.get_element_types(t);
            let element_infos = t.target_tuple_type().element_infos();
            let mut new_elements: Vec<TypeId> = Vec::with_capacity(element_types.len());
            for (i, v) in element_types.into_iter().enumerate() {
                let mut new_element = v;
                if v.flags().intersects(TypeFlags::TYPE_PARAMETER)
                    && element_infos[i].flags().intersects(ElementFlags::VARIADIC)
                {
                    let constraint = self.get_next_base_constraint(v, chain);
                    if constraint.is_some()
                        && constraint != v
                        && self.every_type(constraint, &mut |c: &mut Checker, n: TypeId| {
                            c.is_array_or_tuple_type(n) && !c.is_generic_tuple_type(n)
                        })
                    {
                        new_element = constraint;
                    }
                }
                new_elements.push(new_element);
            }
            return self.create_tuple_type_ex(
                &new_elements,
                &element_infos,
                t.target_tuple_type().readonly(),
            );
        }
        t
    }

    // Go: checker/checker.go:28666 getNextBaseConstraint
    fn get_next_base_constraint(&mut self, t: TypeId, chain: &mut ConstraintChain) -> TypeId {
        if t.is_nil() {
            return TypeId::NIL;
        }
        let constraint = self.base_constraint_in_chain(t, chain);
        self.base_constraint_or_nil(constraint)
    }

    // Return true if type might be of the given kind. A union or intersection type might be of a given
    // kind if at least one constituent type is of the given kind.
    // Go: checker/checker.go:28679 maybeTypeOfKind
    // PERF: Go's walk over the members of a union or
    // intersection (and into nested ones) is a test of the member mask that
    // the constructor stored (`member_mask`): the walk is true exactly
    // when some member's flags, or a nested member's, intersect `kind`. The
    // walk is pure, so the order of its reads has no effect.
    pub fn maybe_type_of_kind(&self, t: TypeId, kind: TypeFlags) -> bool {
        t.flags().intersects(kind)
            || t.kind().is_union_or_intersection() && t.member_mask().intersects(kind)
    }

    // Go: checker/checker.go:28693 maybeTypeOfKindConsideringBaseConstraint
    pub fn maybe_type_of_kind_considering_base_constraint(
        &mut self,
        t: TypeId,
        kind: TypeFlags,
    ) -> bool {
        if self.maybe_type_of_kind(t, kind) {
            return true;
        }
        let base_constraint = self.get_base_constraint_or_type(t);
        base_constraint.is_some() && self.maybe_type_of_kind(base_constraint, kind)
    }

    // Go: checker/checker.go:28701 allTypesAssignableToKind
    pub fn all_types_assignable_to_kind(&mut self, source: TypeId, kind: TypeFlags) -> bool {
        self.all_types_assignable_to_kind_ex(source, kind, false)
    }

    // Go: checker/checker.go:28705 allTypesAssignableToKindEx
    pub fn all_types_assignable_to_kind_ex(
        &mut self,
        source: TypeId,
        kind: TypeFlags,
        strict: bool,
    ) -> bool {
        if source.flags().intersects(TypeFlags::UNION) {
            return source
                .types()
                .into_iter()
                .all(|sub_type| self.all_types_assignable_to_kind_ex(sub_type, kind, strict));
        }
        self.is_type_assignable_to_kind_ex(source, kind, strict)
    }

    // Go: checker/checker.go:28714 isTypeAssignableToKind
    pub fn is_type_assignable_to_kind(&mut self, source: TypeId, kind: TypeFlags) -> bool {
        self.is_type_assignable_to_kind_ex(source, kind, false)
    }

    // Go: checker/checker.go:28718 isTypeAssignableToKindEx
    pub fn is_type_assignable_to_kind_ex(
        &mut self,
        source: TypeId,
        kind: TypeFlags,
        strict: bool,
    ) -> bool {
        let source_flags = source.flags();
        if source_flags.intersects(kind) {
            return true;
        }
        if strict
            && source_flags.intersects(
                TypeFlags::ANY_OR_UNKNOWN
                    | TypeFlags::VOID
                    | TypeFlags::UNDEFINED
                    | TypeFlags::NULL,
            )
        {
            return false;
        }
        (kind.intersects(TypeFlags::NUMBER_LIKE) && {
            let target = self.number_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::BIG_INT_LIKE) && {
            let target = self.bigint_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::STRING_LIKE) && {
            let target = self.string_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::BOOLEAN_LIKE) && {
            let target = self.boolean_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::VOID) && {
            let target = self.void_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::NEVER) && {
            let target = self.never_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::NULL) && {
            let target = self.null_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::UNDEFINED) && {
            let target = self.undefined_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::ES_SYMBOL) && {
            let target = self.es_symbol_type;
            self.is_type_assignable_to(source, target)
        }) || (kind.intersects(TypeFlags::NON_PRIMITIVE) && {
            let target = self.non_primitive_type;
            self.is_type_assignable_to(source, target)
        })
    }

    // Go: checker/checker.go:28737 isConstEnumObjectType
    pub fn is_const_enum_object_type(&self, t: TypeId) -> bool {
        t.object_flags().intersects(ObjectFlags::ANONYMOUS)
            && t.symbol().is_some()
            && self.is_const_enum_symbol(t.symbol())
    }

    // Go: checker/checker.go:28741 isConstEnumSymbol
    pub fn is_const_enum_symbol(&self, symbol: SymbolId) -> bool {
        symbol.flags().intersects(SymbolFlags::CONST_ENUM)
    }

    // Go: checker/checker.go:28745 compareProperties
    pub fn compare_properties(
        &mut self,
        source_prop: SymbolId,
        target_prop: SymbolId,
        compare_types: &mut dyn FnMut(&mut Checker, TypeId, TypeId) -> Ternary,
    ) -> Ternary {
        // Two members are considered identical when
        // - they are public properties with identical names, optionality, and types,
        // - they are private or protected properties originating in the same declaration and having identical types
        if source_prop == target_prop {
            return Ternary::TRUE;
        }
        let source_prop_accessibility = self.get_accessibility_from_symbol(source_prop)
            & ModifierFlags::NON_PUBLIC_ACCESSIBILITY_MODIFIER;
        let target_prop_accessibility = self.get_accessibility_from_symbol(target_prop)
            & ModifierFlags::NON_PUBLIC_ACCESSIBILITY_MODIFIER;
        if source_prop_accessibility != target_prop_accessibility {
            return Ternary::FALSE;
        }
        if source_prop_accessibility != ModifierFlags::NONE {
            if self.get_target_symbol(source_prop) != self.get_target_symbol(target_prop) {
                return Ternary::FALSE;
            }
        } else if (source_prop.flags() & SymbolFlags::OPTIONAL)
            != (target_prop.flags() & SymbolFlags::OPTIONAL)
        {
            return Ternary::FALSE;
        }
        if self.is_readonly_symbol(source_prop) != self.is_readonly_symbol(target_prop) {
            return Ternary::FALSE;
        }
        let source_type = self.get_non_missing_type_of_symbol(source_prop);
        let target_type = self.get_non_missing_type_of_symbol(target_prop);
        compare_types(self, source_type, target_type)
    }
}

// Go: checker/checker.go:28772 compareTypesEqual
// PORT: a free function because it only compares handles. Pass it as
// `&mut |_: &mut Checker, s, t| compare_types_equal(s, t)`.
pub fn compare_types_equal(s: TypeId, t: TypeId) -> Ternary {
    if s == t {
        return Ternary::TRUE;
    }
    Ternary::FALSE
}

impl Checker {
    // Go: checker/checker.go:28779 markPropertyAsReferenced
    pub fn mark_property_as_referenced(
        &mut self,
        prop: SymbolId,
        node_for_check_write_only: Node,
        is_self_type_access: bool,
        // PORT: not in Go, the node of the use.
        user: Node,
    ) {
        // PERF: the binder looked for a private modifier or name.
        if prop.check_flags().intersects(CheckFlags::NO_MODIFIERS) {
            return;
        }
        let value_declaration = prop.value_declaration();
        if !prop.flags().intersects(SymbolFlags::CLASS_MEMBER) || value_declaration.is_nil() {
            return;
        }
        let has_private_modifier = has_modifier(value_declaration, ModifierFlags::PRIVATE);
        let has_private_identifier =
            value_declaration.name().is_some() && is_private_identifier(value_declaration.name());
        if !has_private_modifier && !has_private_identifier {
            return;
        }
        if node_for_check_write_only.is_some()
            && is_write_only_access(node_for_check_write_only)
            && !prop.flags().intersects(SymbolFlags::SET_ACCESSOR)
        {
            return;
        }
        if is_self_type_access {
            // Find any FunctionLikeDeclaration because those create a new 'this' binding. But this should only matter for methods (or getters/setters).
            let containing_method =
                find_ancestor(node_for_check_write_only, is_function_like_declaration);
            if containing_method.is_some() && containing_method.symbol() == prop {
                return;
            }
        }
        let mut target = prop;
        if prop.check_flags().intersects(CheckFlags::INSTANTIATED) {
            target = self.value_symbol_links(prop).target();
        }
        if self.leave_use(target, user) {
            return;
        }
        self.add_reference_kinds(target, SymbolFlags::ALL);
    }
}

// Go: checker/checker.go:28860 hasRestParameter
pub fn has_rest_parameter(signature: Node) -> bool {
    let last = signature.parameters().last().unwrap_or(Node::NIL);
    last.is_some() && is_rest_parameter(last)
}

// Go: checker/checker.go:28865 isRestParameter
pub fn is_rest_parameter(param: Node) -> bool {
    param.dot_dot_dot_token().is_some()
}

// Go: checker/checker.go:28869 getNameFromIndexInfo
pub fn get_name_from_index_info(info: IndexInfoId) -> String {
    let declaration = info.declaration();
    if declaration.is_some() {
        return declaration_name_to_string(declaration.parameters()[0].name());
    }
    "x".to_string()
}

impl Checker {
    // Go: checker/checker.go:28876 isUnknownLikeUnionType
    #[inline]
    pub fn is_unknown_like_union_type(&mut self, t: TypeId) -> bool {
        if !t.flags().intersects(TypeFlags::UNION) || !self.strict_null_checks {
            return false;
        }
        let mut flags = self.get(UnknownLikeUnion(t));
        if flags == ObjectFlags::NONE {
            flags = self.compute_is_unknown_like_union_type(t);
        }
        flags.intersects(ObjectFlags::IS_UNKNOWN_LIKE_UNION)
    }

    #[inline(never)]
    fn compute_is_unknown_like_union_type(&mut self, t: TypeId) -> ObjectFlags {
        let slot = UnknownLikeUnion(t);
        let mut flags = ObjectFlags::IS_UNKNOWN_LIKE_UNION_COMPUTED;
        let types = t.types();
        if !(types.len() >= 3
            && types[0].flags().intersects(TypeFlags::UNDEFINED)
            && types[1].flags().intersects(TypeFlags::NULL))
        {
            return self.set_final(slot, flags);
        }
        let frame = self.begin();
        self.show_cycle(slot, flags);
        if types
            .into_iter()
            .any(|t| self.is_empty_anonymous_object_type(t))
        {
            flags |= ObjectFlags::IS_UNKNOWN_LIKE_UNION;
        }
        self.settle_part(frame, slot, flags)
    }

    // Return true the given type is a primitive union type where no two literal type constituents are
    // comparable. Specifically, that means (a) the union doesn't contain literals from different enum
    // types, and (b) the union doesn't contain both enum literals and string or number literals.
    // Go: checker/checker.go:28893 isUniformUnionType
    pub fn is_uniform_union_type(&mut self, t: TypeId) -> bool {
        if t.object_flags().intersects(ObjectFlags::PRIMITIVE_UNION) {
            if !t
                .object_flags()
                .intersects(ObjectFlags::IS_UNIFORM_ENUM_COMPUTED)
            {
                let uniform = if self.compute_is_uniform_union_type(&t.types()) {
                    ObjectFlags::IS_UNIFORM_ENUM
                } else {
                    ObjectFlags::NONE
                };
                let known = ObjectFlags::IS_UNIFORM_ENUM_COMPUTED | uniform;
                t.add_object_flags(known, self.has_frames());
            }
            return t.object_flags().intersects(ObjectFlags::IS_UNIFORM_ENUM);
        }
        false
    }

    // Go: checker/checker.go:28903 computeIsUniformUnionType
    pub fn compute_is_uniform_union_type(&mut self, types: &[TypeId]) -> bool {
        let mut enum_symbol = SymbolId::NIL;
        let mut has_string_or_number_literal = false;
        for &t in types {
            let flags = t.flags();
            if flags.intersects(TypeFlags::ENUM_LIKE) {
                if has_string_or_number_literal {
                    return false;
                }
                let parent = self.get_parent_of_symbol(t.symbol());
                if enum_symbol.is_nil() {
                    enum_symbol = parent;
                } else if enum_symbol != parent {
                    return false;
                }
            } else if flags.intersects(TypeFlags::STRING_OR_NUMBER_LITERAL) {
                if enum_symbol.is_some() {
                    return false;
                }
                has_string_or_number_literal = true;
            }
        }
        true
    }

    // Go: checker/checker.go:28927 containsUndefinedType
    pub fn contains_undefined_type(&self, mut t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::UNION) {
            t = t.types()[0];
        }
        t.flags().intersects(TypeFlags::UNDEFINED)
    }

    // Go: checker/checker.go:28934 typeHasCallOrConstructSignatures
    pub fn type_has_call_or_construct_signatures(&mut self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::STRUCTURED_TYPE)
            && !self
                .resolve_structured_type_members(t)
                .signatures()
                .is_empty()
    }

    // Go: checker/checker.go:28938 getNormalizedType
    // PERF: split in two. This part has no call for a type with one form.
    #[inline]
    pub fn get_normalized_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let flags = t.flags();
        let object_flags = t.object_flags();
        let one_form = if flags.intersects(TypeFlags::UNION) {
            !object_flags.intersects(ObjectFlags::CONTAINS_INTERSECTIONS)
        } else {
            !flags.intersects(
                TypeFlags::FRESHABLE
                    | TypeFlags::INTERSECTION
                    | TypeFlags::SUBSTITUTION
                    | TypeFlags::SIMPLIFIABLE,
            ) && !object_flags.intersects(ObjectFlags::REFERENCE)
        };
        if one_form {
            return t;
        }
        self.normalize_type(t, writing)
    }

    /// The loop of `get_normalized_type`.
    #[inline(never)]
    fn normalize_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let mut t = t;
        loop {
            let n: TypeId;
            let flags = t.flags();
            if self.is_fresh_literal_type(t) {
                n = t.as_literal_type().regular_type();
            } else if self.is_generic_tuple_type(t) {
                n = self.get_normalized_tuple_type(t, writing);
            } else if t.object_flags().intersects(ObjectFlags::REFERENCE) {
                if t.node().is_some() {
                    let target = t.target();
                    let type_arguments = self.get_type_arguments(t);
                    n = self.create_type_reference(target, &type_arguments);
                } else {
                    let single = self.get_single_base_for_non_augmenting_subtype(t);
                    n = if single.is_nil() { t } else { single };
                }
            } else if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
                n = self.get_normalized_union_or_intersection_type(t, writing);
            } else if flags.intersects(TypeFlags::SUBSTITUTION) {
                if writing {
                    n = t.as_substitution_type().base_type();
                } else {
                    n = self.get_substitution_intersection(t);
                }
            } else if flags.intersects(TypeFlags::SIMPLIFIABLE) {
                n = self.get_simplified_type(t, writing);
            } else {
                return t;
            }
            if n == t {
                return n;
            }
            t = n;
        }
    }

    // Go: checker/checker.go:28975 getSimplifiedType
    pub fn get_simplified_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            return self.get_simplified_indexed_access_type(t, writing);
        } else if flags.intersects(TypeFlags::CONDITIONAL) {
            return self.get_simplified_conditional_type(t, writing);
        } else if flags.intersects(TypeFlags::INDEX) {
            return self.get_simplified_index_type(t);
        }
        t
    }

    // Go: checker/checker.go:28987 getSimplifiedIndexType
    pub fn get_simplified_index_type(&mut self, t: TypeId) -> TypeId {
        let target = t.as_index_type().target();
        if self.is_generic_mapped_type(target)
            && self.get_name_type_from_mapped_type(target).is_some()
            && !self.is_mapped_type_with_keyof_constraint_declaration(target)
        {
            return self.get_index_type_for_mapped_type(target, IndexFlags::NONE);
        }
        t
    }

    // Transform an indexed access to a simpler form, if possible. Return the simpler form, or return
    // the type itself if no transformation is possible. The writing flag indicates that the type is
    // the target of an assignment.
    // Go: checker/checker.go:28998 getSimplifiedIndexedAccessType
    pub fn get_simplified_indexed_access_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let slot = CachedType(CachedTypeKey {
            kind: if writing {
                CachedTypeKind::INDEXED_ACCESS_FOR_WRITING
            } else {
                CachedTypeKind::INDEXED_ACCESS_FOR_READING
            },
            type_id: t,
        });
        let cached = self.get(slot);
        if cached.is_some() {
            return if cached == self.circular_constraint_type {
                t
            } else {
                cached
            };
        }
        let frame = self.begin();
        self.show_cycle(slot, t);
        let mut result = self.get_simplified_indexed_access_type_worker(t, writing);
        if result != t {
            // If the simplification is a union type that includes t, remove t from the type.
            result = self.remove_type(result, t);
        }
        self.settle_part(frame, slot, result)
    }

    // Go: checker/checker.go:29013 getSimplifiedIndexedAccessTypeWorker
    pub fn get_simplified_indexed_access_type_worker(
        &mut self,
        t: TypeId,
        writing: bool,
    ) -> TypeId {
        // We recursively simplify the object type as it may in turn be an indexed access type. For example, with
        // '{ [P in T]: { [Q in U]: number } }[T][U]' we want to first simplify the inner indexed access type.
        let t_object_type = t.as_indexed_access_type().object_type();
        let t_index_type = t.index_type();
        let object_type = self.get_simplified_type(t_object_type, writing);
        let index_type = self.get_simplified_type(t_index_type, writing);
        // T[A | B] -> T[A] | T[B] (reading)
        // T[A | B] -> T[A] & T[B] (writing)
        let distributed_over_index =
            self.distribute_object_over_index_type(object_type, index_type, writing);
        if distributed_over_index.is_some() {
            return distributed_over_index;
        }
        // Only do the inner distributions if the index can no longer be instantiated to cause index distribution again
        if !index_type.flags().intersects(TypeFlags::INSTANTIABLE) {
            // (T | U)[K] -> T[K] | U[K] (reading)
            // (T | U)[K] -> T[K] & U[K] (writing)
            // (T & U)[K] -> T[K] & U[K]
            let distributed_over_object =
                self.distribute_index_over_object_type(object_type, index_type, writing);
            if distributed_over_object.is_some() {
                return distributed_over_object;
            }
        }
        // So ultimately (reading):
        // ((A & B) | C)[K1 | K2] -> ((A & B) | C)[K1] | ((A & B) | C)[K2] -> (A & B)[K1] | C[K1] | (A & B)[K2] | C[K2] -> (A[K1] & B[K1]) | C[K1] | (A[K2] & B[K2]) | C[K2]
        // A generic tuple type indexed by a number exists only when the index type doesn't select a
        // fixed element. We simplify to either the combined type of all elements (when the index type
        // the actual number type) or to the combined type of all non-fixed elements.
        if self.is_generic_tuple_type(object_type)
            && index_type.flags().intersects(TypeFlags::NUMBER_LIKE)
        {
            let index = if index_type.flags().intersects(TypeFlags::NUMBER) {
                0
            } else {
                object_type.target_tuple_type().fixed_length()
            };
            let element_type = self.get_element_type_of_slice_of_tuple_type(
                object_type,
                index,
                0, /*endSkipCount*/
                writing,
                false,
            );
            if element_type.is_some() {
                return element_type;
            }
        }
        // If the object type is a mapped type { [P in K]: E }, where K is generic, or { [P in K as N]: E }, where
        // K is generic and N is assignable to P, instantiate E using a mapper that substitutes the index type for P.
        // For example, for an index access { [P in K]: Box<T[P]> }[X], we construct the type Box<T[X]>.
        if self.is_generic_mapped_type(object_type) {
            if self.get_mapped_type_name_type_kind(object_type) != MappedTypeNameTypeKind::REMAPPING
            {
                let substituted = self.substitute_indexed_mapped_type(object_type, t_index_type);
                return self.map_type(substituted, &mut |c: &mut Checker, t: TypeId| {
                    c.get_simplified_type(t, writing)
                });
            }
        }
        t
    }
}
