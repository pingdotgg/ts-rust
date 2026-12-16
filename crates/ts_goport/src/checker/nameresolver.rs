//! Port of `binder/nameresolver.go`.
//!
//! PORT: Go `binder.NameResolver` is a struct of functions. Here it is a trait: a method in place of
//! each function, and a default method is what `Resolve` does for a nil function. The checker is one
//! resolver. The symbols of the binder are the other one (`BinderSymbols`): the reference resolver of
//! JS emit runs on threads with no checker.

use crate::diagnostics::Message;
use crate::prelude::*;
use goport_cell::atom::Known;

/// A non-nil Go `nameNotFoundMessage` of `Resolve`.
// PERF: `CannotFindName(node)` stands for
// `c.get_cannot_find_name_diagnostic_for_name(node)`. `resolve` reads the
// message only when the name is not found, so it builds it only then. That
// function reads only the node and the options, so the message is the same.
#[derive(Clone, Copy)]
pub enum NameNotFound {
    Message(&'static Message),
    CannotFindName(Node),
}

impl NameNotFound {
    /// The Go message this value stands for.
    pub fn message(self, c: &Checker) -> &'static Message {
        match self {
            NameNotFound::Message(message) => message,
            NameNotFound::CannotFindName(node) => c.get_cannot_find_name_diagnostic_for_name(node),
        }
    }
}

/// Which symbol of a table a name lookup takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// Go `c.getSymbol`.
    Name,
    /// Go `c.getSuggestionForSymbolNameLookup`: also one with a similar name. Go has a second resolver
    /// for it, which has only the functions that find symbols.
    Suggestion,
}

// Go: binder/nameresolver.go:10 NameResolver
pub trait NameResolver {
    /// Go `CompilerOptions`.
    fn resolver_options(&self) -> &'static CompilerOptions;

    // Go: binder/nameresolver.go:442 argumentsSymbol
    fn arguments_symbol(&mut self) -> SymbolId;

    /// Go `Globals`.
    fn globals(&self) -> SymbolTable {
        SymbolTable::NIL
    }

    /// Go `RequireSymbol`.
    fn require_symbol(&self) -> SymbolId {
        SymbolId::NIL
    }

    // Go: binder/nameresolver.go:417 getSymbolOfDeclaration
    fn symbol_of_declaration(&mut self, node: Node) -> SymbolId {
        // Default implementation does not support merged symbols
        node.symbol()
    }

    // Go: binder/nameresolver.go:410 error
    fn resolver_error(&mut self, _location: Node, _message: &'static Message, _args: Vec<String>) {
        // Default implementation does not report errors
    }

    // Go: binder/nameresolver.go:426 lookup
    fn lookup(
        &mut self,
        symbols: SymbolTable,
        name: Name,
        meaning: SymbolFlags,
        _lookup: Lookup,
    ) -> SymbolId {
        // Default implementation does not support following aliases or merged symbols
        let symbol = symbols.get(name);
        if symbol.flags().intersects(meaning) {
            symbol
        } else {
            SymbolId::NIL
        }
    }

    fn on_symbol_referenced(&mut self, _symbol: SymbolId, _meaning: SymbolFlags) {}

    fn known_scope_change(&mut self, _node: Node) -> Tristate {
        Tristate::Unknown
    }

    fn keep_scope_change(&mut self, _node: Node, _value: Tristate) {}

    /// Go `OnPropertyWithInvalidInitializer`.
    fn on_invalid_initializer(
        &mut self,
        _location: Node,
        _name: Name,
        _declaration: Node,
        _result: SymbolId,
    ) -> bool {
        false
    }

    /// Go `OnFailedToResolveSymbol`.
    fn on_failed_to_resolve(
        &mut self,
        _location: Node,
        _name: Name,
        _meaning: SymbolFlags,
        _name_not_found_message: NameNotFound,
    ) {
    }

    /// Go `OnSuccessfullyResolvedSymbol`.
    fn on_resolved(
        &mut self,
        _location: Node,
        _result: SymbolId,
        _meaning: SymbolFlags,
        _last_location: Node,
        _associated_declaration_for_containing_initializer_or_binding_name: Node,
        _within_deferred_context: bool,
    ) {
    }
}

/// The name resolver of the binder: it reads only what the binder wrote and calls nobody. It has the
/// memory of its `arguments` symbol.
pub struct BinderSymbols {
    options: &'static CompilerOptions,
    heap: Bump,
    arguments_symbol: SymbolId,
}

impl BinderSymbols {
    #[must_use]
    pub fn new(options: &'static CompilerOptions) -> Self {
        Self {
            options,
            heap: Bump::default(),
            arguments_symbol: SymbolId::NIL,
        }
    }
}

impl NameResolver for BinderSymbols {
    fn resolver_options(&self) -> &'static CompilerOptions {
        self.options
    }

    fn arguments_symbol(&mut self) -> SymbolId {
        if self.arguments_symbol.is_nil() {
            // Default implementation synthesizes a transient symbol for `arguments`
            self.arguments_symbol = SymbolId::new(
                &self.heap,
                SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT,
                NAME_ARGUMENTS,
            );
        }
        self.arguments_symbol
    }
}

// Go: checker/checker.go:1533 createNameResolver
impl NameResolver for Checker {
    #[inline(always)]
    fn resolver_options(&self) -> &'static CompilerOptions {
        self.compiler_options
    }

    #[inline(always)]
    fn arguments_symbol(&mut self) -> SymbolId {
        self.arguments_symbol
    }

    #[inline(always)]
    fn globals(&self) -> SymbolTable {
        self.globals
    }

    #[inline(always)]
    fn require_symbol(&self) -> SymbolId {
        self.require_symbol
    }

    #[inline(always)]
    fn symbol_of_declaration(&mut self, node: Node) -> SymbolId {
        self.get_symbol_of_declaration(node)
    }

    fn resolver_error(&mut self, location: Node, message: &'static Message, args: Vec<String>) {
        self.error(location, message, args);
    }

    #[inline(always)]
    fn lookup(
        &mut self,
        symbols: SymbolTable,
        name: Name,
        meaning: SymbolFlags,
        lookup: Lookup,
    ) -> SymbolId {
        if lookup == Lookup::Suggestion {
            return self.get_suggestion_for_symbol_name_lookup(symbols, name, meaning);
        }
        self.get_symbol(symbols, name, meaning)
    }

    #[inline(always)]
    fn on_symbol_referenced(&mut self, symbol: SymbolId, meaning: SymbolFlags) {
        self.symbol_referenced(symbol, meaning);
    }

    #[inline(always)]
    fn known_scope_change(&mut self, node: Node) -> Tristate {
        self.get_requires_scope_change_cache(node)
    }

    #[inline(always)]
    fn keep_scope_change(&mut self, node: Node, value: Tristate) {
        self.set_requires_scope_change_cache(node, value);
    }

    #[inline(always)]
    fn on_invalid_initializer(
        &mut self,
        location: Node,
        name: Name,
        declaration: Node,
        result: SymbolId,
    ) -> bool {
        self.check_and_report_error_for_invalid_initializer(location, name, declaration, result)
    }

    #[inline(always)]
    fn on_failed_to_resolve(
        &mut self,
        location: Node,
        name: Name,
        meaning: SymbolFlags,
        name_not_found_message: NameNotFound,
    ) {
        let message = name_not_found_message.message(self);
        self.on_failed_to_resolve_symbol(location, name, meaning, message);
    }

    #[inline(always)]
    fn on_resolved(
        &mut self,
        location: Node,
        result: SymbolId,
        meaning: SymbolFlags,
        last_location: Node,
        associated_declaration_for_containing_initializer_or_binding_name: Node,
        within_deferred_context: bool,
    ) {
        self.on_successfully_resolved_symbol(
            location,
            result,
            meaning,
            last_location,
            associated_declaration_for_containing_initializer_or_binding_name,
            within_deferred_context,
        );
    }
}

/// The names that `resolve` compares with.
const NAME_CONST: Known = Known::new("const");
const NAME_ARGUMENTS: Known = Known::new("arguments");

/// What `resolve` does at a node: `ALL` tests, only the lookup in the locals
/// (`SCOPE`), or nothing (`PASS`).
// PERF: most steps pass, and most of the others are blocks.
static STEPS: [u8; 512] = {
    let scopes = [
        SyntaxKind::Block,
        SyntaxKind::CaseBlock,
        SyntaxKind::CatchClause,
        SyntaxKind::ForStatement,
        SyntaxKind::ForInStatement,
        SyntaxKind::ForOfStatement,
        SyntaxKind::MappedType,
    ];
    let passed = [
        SyntaxKind::Identifier,
        SyntaxKind::QualifiedName,
        SyntaxKind::PropertySignature,
        SyntaxKind::TypeReference,
        SyntaxKind::TypeLiteral,
        SyntaxKind::ArrayType,
        SyntaxKind::TupleType,
        SyntaxKind::UnionType,
        SyntaxKind::IntersectionType,
        SyntaxKind::ParenthesizedType,
        SyntaxKind::IndexedAccessType,
        SyntaxKind::TypeOperator,
        SyntaxKind::ArrayLiteralExpression,
        SyntaxKind::ObjectLiteralExpression,
        SyntaxKind::PropertyAccessExpression,
        SyntaxKind::ElementAccessExpression,
        SyntaxKind::CallExpression,
        SyntaxKind::NewExpression,
        SyntaxKind::ParenthesizedExpression,
        SyntaxKind::TypeOfExpression,
        SyntaxKind::AwaitExpression,
        SyntaxKind::PrefixUnaryExpression,
        SyntaxKind::PostfixUnaryExpression,
        SyntaxKind::BinaryExpression,
        SyntaxKind::ConditionalExpression,
        SyntaxKind::TemplateExpression,
        SyntaxKind::TemplateSpan,
        SyntaxKind::YieldExpression,
        SyntaxKind::SpreadElement,
        SyntaxKind::NonNullExpression,
        SyntaxKind::VariableStatement,
        SyntaxKind::VariableDeclarationList,
        SyntaxKind::VariableDeclaration,
        SyntaxKind::ExpressionStatement,
        SyntaxKind::IfStatement,
        SyntaxKind::WhileStatement,
        SyntaxKind::ReturnStatement,
        SyntaxKind::SwitchStatement,
        SyntaxKind::ThrowStatement,
        SyntaxKind::TryStatement,
        SyntaxKind::CaseClause,
        SyntaxKind::PropertyAssignment,
        SyntaxKind::ShorthandPropertyAssignment,
        SyntaxKind::SpreadAssignment,
        SyntaxKind::JsxElement,
        SyntaxKind::JsxSelfClosingElement,
        SyntaxKind::JsxOpeningElement,
        SyntaxKind::JsxFragment,
        SyntaxKind::JsxAttributes,
        SyntaxKind::JsxAttribute,
        SyntaxKind::JsxExpression,
    ];
    let mut steps = [ALL; 512];
    let mut i = 0;
    while i < passed.len() {
        steps[passed[i].0 as usize] = PASS;
        i += 1;
    }
    i = 0;
    while i < scopes.len() {
        steps[scopes[i].0 as usize] = SCOPE;
        i += 1;
    }
    steps
};
const ALL: u8 = 0;
const SCOPE: u8 = 1;
const PASS: u8 = 2;

impl Checker {
    /// Go `c.resolveName`: `Resolve` of the resolver of createNameResolver.
    pub fn resolve_name(
        &mut self,
        location: Node,
        name: impl Into<Name>,
        meaning: SymbolFlags,
        name_not_found_message: Option<&'static Message>,
        is_use: bool,
        exclude_globals: bool,
    ) -> SymbolId {
        self.resolve_name_or(
            location,
            name.into(),
            meaning,
            name_not_found_message.map(NameNotFound::Message),
            is_use,
            exclude_globals,
        )
    }

    /// `resolve_name` with a message that is made when it is needed.
    pub fn resolve_name_or(
        &mut self,
        location: Node,
        name: Name,
        meaning: SymbolFlags,
        name_not_found_message: Option<NameNotFound>,
        is_use: bool,
        exclude_globals: bool,
    ) -> SymbolId {
        self.note_flow_effect();
        resolve(
            self,
            location,
            name,
            meaning,
            name_not_found_message,
            is_use,
            exclude_globals,
            Lookup::Name,
        )
    }
}

// Go: binder/nameresolver.go:25 Resolve
// PORT: Go `nameNotFoundMessage *diagnostics.Message` may be nil, so it is
// `Option<NameNotFound>`.
pub fn resolve<R: NameResolver>(
    c: &mut R,
    mut location: Node,
    name: Name,
    meaning: SymbolFlags,
    name_not_found_message: Option<NameNotFound>,
    is_use: bool,
    exclude_globals: bool,
    lookup: Lookup,
) -> SymbolId {
    let mut result = SymbolId::NIL;
    let mut last_location = Node::NIL;
    let mut last_self_reference_location = Node::NIL;
    let mut property_with_invalid_initializer = Node::NIL;
    let mut associated_declaration_for_containing_initializer_or_binding_name = Node::NIL;
    let mut within_deferred_context = false;
    let mut grandparent: Node;
    let original_location = location; // needed for did-you-mean error reporting, which gathers candidates starting from the original location
    let name_is_const = name == NAME_CONST;
    'loop_: while location.is_some() {
        let step = STEPS[location.kind().0 as usize];
        if step != ALL {
            if step == SCOPE && location.locals().is_some() {
                result = c.lookup(location.locals(), name, meaning, lookup);
                if result.is_some() {
                    break;
                }
            }
            last_location = location;
            location = location.parent();
            continue;
        }
        if name_is_const && is_const_assertion(location) {
            // `const` in an `as const` has no symbol, but issues no error because there is no *actual* lookup of the type
            // (it refers to the constant type of the expression instead)
            return SymbolId::NIL;
        }
        if is_module_or_enum_declaration(location)
            && last_location.is_some()
            && location.name() == last_location
        {
            // If lastLocation is the name of a namespace or enum, skip the parent since it will have is own locals that could
            // conflict.
            last_location = location;
            location = location.parent();
        }
        let is_module_attributes = is_module_declaration(location)
            && location.attributes().is_some()
            && last_location == location.attributes();
        let locals = location.locals();
        // Locals of a source file are not in scope (because they get merged into the global symbol table)
        if locals.is_some() && !is_script(location) {
            result = c.lookup(locals, name, meaning, lookup);
            if result.is_some() {
                let mut use_result = true;
                if is_module_attributes {
                    use_result = false;
                } else if is_function_like(location)
                    && last_location.is_some()
                    && last_location != location.body()
                {
                    // symbol lookup restrictions for function-like declarations
                    // - Type parameters of a function are in scope in the entire function declaration, including the parameter
                    //   list and return type. However, local types are only in scope in the function body.
                    // - parameters are only in the scope of function body
                    // This restriction does not apply to JSDoc comment types because they are parented
                    // at a higher level than type parameters would normally be
                    let result_flags = result.flags();
                    if (meaning & result_flags).intersects(SymbolFlags::TYPE)
                        && last_location.kind() != SyntaxKind::JsDoc
                    {
                        // type parameters are visible in parameter list, return type and type parameter list.
                        // Synthetic fake scopes are added for signatures so type parameters are accessible from them.
                        use_result = result_flags.intersects(SymbolFlags::TYPE_PARAMETER)
                            && (last_location.flags().intersects(NodeFlags::SYNTHESIZED)
                                || last_location == location.type_()
                                || last_location.kind() == SyntaxKind::Parameter
                                || last_location.kind() == SyntaxKind::JsDocParameterTag
                                || last_location.kind() == SyntaxKind::JsDocReturnTag
                                || last_location.kind() == SyntaxKind::TypeParameter);
                    }
                    if (meaning & result_flags)
                        .intersects(SymbolFlags::VARIABLE | SymbolFlags::FUNCTION)
                    {
                        // Expressions inside parameters use the outer scope for declarations in the function body.
                        if use_outer_variable_scope_in_parameter(c, result, location, last_location)
                        {
                            use_result = false;
                        } else if result_flags.intersects(SymbolFlags::FUNCTION_SCOPED_VARIABLE) {
                            // parameters are visible only inside function body, parameter list and return type
                            // technically for parameter list case here we might mix parameters and variables declared in function,
                            // however it is detected separately when checking initializers of parameters
                            // to make sure that they reference no variables declared after them.
                            let value_declaration = result.value_declaration();
                            use_result = last_location.kind() == SyntaxKind::Parameter
                                || last_location.flags().intersects(NodeFlags::SYNTHESIZED)
                                || last_location == location.type_()
                                    && find_ancestor(value_declaration, is_parameter_declaration)
                                        .is_some();
                        }
                    }
                } else if is_conditional_type_node(location) {
                    // A type parameter declared using 'infer T' in a conditional type is visible only in
                    // the true branch of the conditional type.
                    use_result = last_location == location.true_type();
                }
                if use_result {
                    break 'loop_;
                }
                result = SymbolId::NIL;
            }
        }
        within_deferred_context =
            within_deferred_context || get_is_deferred_context(location, last_location);
        // PORT: Go `break` inside the switch leaves the switch; `break 'switch_` does the same here.
        'switch_: {
            match location.kind() {
                SyntaxKind::SourceFile | SyntaxKind::ModuleDeclaration => {
                    // PORT: Go `case KindSourceFile: if !external { break }; fallthrough`.
                    if is_script(location) {
                        break 'switch_;
                    }
                    if is_module_attributes {
                        break 'switch_;
                    }
                    let module_symbol = c.symbol_of_declaration(location);
                    if module_symbol.is_nil() {
                        break 'switch_;
                    }
                    let module_exports = module_symbol.exports();
                    if is_source_file(location)
                        || (is_module_declaration(location)
                            && location.flags().intersects(NodeFlags::AMBIENT)
                            && !is_global_scope_augmentation(location))
                    {
                        // It's an external module. First see if the module has an export default and if the local
                        // name of that export default matches.
                        result = module_exports.get(INTERNAL_SYMBOL_NAME_DEFAULT);
                        if result.is_some() {
                            let local_symbol = get_local_symbol_for_export_default(result);
                            if local_symbol.is_some()
                                && result.flags().intersects(meaning)
                                && local_symbol.name() == name
                            {
                                break 'loop_;
                            }
                            result = SymbolId::NIL;
                        }
                        // Because of module/namespace merging, a module's exports are in scope,
                        // yet we never want to treat an export specifier as putting a member in scope.
                        // Therefore, if the name we find is purely an export specifier, it is not actually considered in scope.
                        // Two things to note about this:
                        //     1. We have to check this without calling getSymbol. The problem with calling getSymbol
                        //        on an export specifier is that it might find the export specifier itself, and try to
                        //        resolve it as an alias. This will cause the checker to consider the export specifier
                        //        a circular alias reference when it might not be.
                        //     2. We check === SymbolFlags.Alias in order to check that the symbol is *purely*
                        //        an alias. If we used &, we'd be throwing out symbols that have non alias aspects,
                        //        which is not the desired behavior.
                        let module_export = module_exports.get(name);
                        if module_export.is_some()
                            && module_export.flags() == SymbolFlags::ALIAS
                            && (get_declaration_of_kind(module_export, SyntaxKind::ExportSpecifier)
                                .is_some()
                                || get_declaration_of_kind(
                                    module_export,
                                    SyntaxKind::NamespaceExport,
                                )
                                .is_some())
                        {
                            break 'switch_;
                        }
                    }
                    if !name.is_default_symbol_name() {
                        result = c.lookup(
                            module_exports,
                            name,
                            meaning & SymbolFlags::MODULE_MEMBER,
                            lookup,
                        );
                        if result.is_some() {
                            if is_source_file(location)
                                && source_file(location).common_js_module_indicator().is_some()
                                && !result.flags().intersects(SymbolFlags::TYPE)
                            {
                                result = SymbolId::NIL;
                            } else {
                                break 'loop_;
                            }
                        }
                    }
                }
                SyntaxKind::EnumDeclaration => {
                    let enum_symbol = c.symbol_of_declaration(location);
                    if enum_symbol.is_nil() {
                        break 'switch_;
                    }
                    let enum_exports = enum_symbol.exports();
                    result = c.lookup(
                        enum_exports,
                        name,
                        meaning & SymbolFlags::ENUM_MEMBER,
                        lookup,
                    );
                    if result.is_some() {
                        if name_not_found_message.is_some()
                            && c.resolver_options().get_isolated_modules()
                            && !location.flags().intersects(NodeFlags::AMBIENT)
                            && get_source_file_of_node(location)
                                != get_source_file_of_node(result.value_declaration())
                        {
                            let isolated_modules_like_flag_name =
                                if c.resolver_options().verbatim_module_syntax == Tristate::True {
                                    "verbatimModuleSyntax"
                                } else {
                                    "isolatedModules"
                                };
                            let qualified = enum_symbol.name().to_string() + "." + name.as_str();
                            c.resolver_error(original_location,
                                    diag::Cannot_access_0_from_another_file_without_qualification_when_1_is_enabled_Use_2_instead,
                                    args![
                                        name.as_str(),
                                        isolated_modules_like_flag_name,
                                        qualified
                                    ],
                                );
                        }
                        break 'loop_;
                    }
                }
                SyntaxKind::PropertyDeclaration => {
                    if !is_static(location) {
                        let ctor = find_constructor_declaration(location.parent());
                        if ctor.is_some() && ctor.locals().is_some() {
                            if c.lookup(ctor.locals(), name, meaning & SymbolFlags::VALUE, lookup)
                                .is_some()
                            {
                                // Remember the property node, it will be used later to report appropriate error
                                property_with_invalid_initializer = location;
                            }
                        }
                    }
                }
                SyntaxKind::ClassDeclaration
                | SyntaxKind::ClassExpression
                | SyntaxKind::InterfaceDeclaration => {
                    let decl_symbol = c.symbol_of_declaration(location);
                    let members = decl_symbol.members();
                    result = c.lookup(members, name, meaning & SymbolFlags::TYPE, lookup);
                    if result.is_some() {
                        if !is_type_parameter_symbol_declared_in_container(result, location) {
                            // ignore type parameters not declared in this container
                            result = SymbolId::NIL;
                            break 'switch_;
                        }
                        if last_location.is_some() && is_static(last_location) {
                            // TypeScript 1.0 spec (April 2014): 3.4.1
                            // The scope of a type parameter extends over the entire declaration with which the type
                            // parameter list is associated, with the exception of static member declarations in classes.
                            if name_not_found_message.is_some() {
                                c.resolver_error(
                                    original_location,
                                    diag::Static_members_cannot_reference_class_type_parameters,
                                    args![],
                                );
                            }
                            return SymbolId::NIL;
                        }
                        break 'loop_;
                    }
                    if is_class_expression(location) && meaning.intersects(SymbolFlags::CLASS) {
                        let class_name = location.name();
                        if class_name.is_some() && class_name.text_is(&name) {
                            result = location.symbol();
                            break 'loop_;
                        }
                    }
                }
                SyntaxKind::ExpressionWithTypeArguments => {
                    if last_location == location.expression()
                        && is_heritage_clause(location.parent())
                        && location.parent().token() == SyntaxKind::ExtendsKeyword
                    {
                        let container = location.parent().parent();
                        if is_class_like(container) {
                            let container_symbol = c.symbol_of_declaration(container);
                            let members = container_symbol.members();
                            result = c.lookup(members, name, meaning & SymbolFlags::TYPE, lookup);
                            if result.is_some() {
                                if name_not_found_message.is_some() {
                                    c.resolver_error(original_location, diag::Base_class_expressions_cannot_reference_class_type_parameters, args![]);
                                }
                                return SymbolId::NIL;
                            }
                        }
                    }
                }
                // It is not legal to reference a class's own type parameters from a computed property name that
                // belongs to the class. For example:
                //
                //   function foo<T>() { return '' }
                //   class C<T> { // <-- Class's own type parameter T
                //       [foo<T>()]() { } // <-- Reference to T from class's own computed property
                //   }
                SyntaxKind::ComputedPropertyName => {
                    grandparent = location.parent().parent();
                    if is_class_like(grandparent) || is_interface_declaration(grandparent) {
                        // A reference to this grandparent's type parameters would be an error
                        let grandparent_symbol = c.symbol_of_declaration(grandparent);
                        let members = grandparent_symbol.members();
                        result = c.lookup(members, name, meaning & SymbolFlags::TYPE, lookup);
                        if result.is_some() {
                            if name_not_found_message.is_some() {
                                c.resolver_error(original_location,
                                        diag::A_computed_property_name_cannot_reference_a_type_parameter_from_its_containing_type,
                                        args![],
                                    );
                            }
                            return SymbolId::NIL;
                        }
                    }
                }
                SyntaxKind::MethodDeclaration
                | SyntaxKind::Constructor
                | SyntaxKind::GetAccessor
                | SyntaxKind::SetAccessor
                | SyntaxKind::FunctionDeclaration => {
                    if meaning.intersects(SymbolFlags::VARIABLE) && name == NAME_ARGUMENTS {
                        result = c.arguments_symbol();
                        break 'loop_;
                    }
                }
                SyntaxKind::FunctionExpression => {
                    if meaning.intersects(SymbolFlags::VARIABLE) && name == NAME_ARGUMENTS {
                        result = c.arguments_symbol();
                        break 'loop_;
                    }
                    if meaning.intersects(SymbolFlags::FUNCTION) {
                        let function_name = location.name();
                        if function_name.is_some() && function_name.text_is(&name) {
                            result = location.symbol();
                            break 'loop_;
                        }
                    }
                }
                SyntaxKind::Decorator => {
                    // Decorators are resolved at the class declaration. Resolving at the parameter
                    // or member would result in looking up locals in the method.
                    //
                    //   function y() {}
                    //   class C {
                    //       method(@y x, y) {} // <-- decorator y should be resolved at the class declaration, not the parameter.
                    //   }
                    //
                    if location.parent().is_some()
                        && location.parent().kind() == SyntaxKind::Parameter
                    {
                        location = location.parent();
                    }
                    //   function y() {}
                    //   class C {
                    //       @y method(x, y) {} // <-- decorator y should be resolved at the class declaration, not the method.
                    //   }
                    //
                    // class Decorators are resolved outside of the class to avoid referencing type parameters of that class.
                    //
                    //   type T = number;
                    //   declare function y(x: T): any;
                    //   @param(1 as T) // <-- T should resolve to the type alias outside of class C
                    //   class C<T> {}
                    if location.parent().is_some()
                        && (is_class_element(location.parent())
                            || location.parent().kind() == SyntaxKind::ClassDeclaration)
                    {
                        location = location.parent();
                    }
                }
                SyntaxKind::Parameter => {
                    if last_location.is_some()
                        && (last_location == location.initializer()
                            || last_location == location.name()
                                && is_binding_pattern(last_location))
                    {
                        if associated_declaration_for_containing_initializer_or_binding_name
                            .is_nil()
                        {
                            associated_declaration_for_containing_initializer_or_binding_name =
                                location;
                        }
                    }
                }
                SyntaxKind::BindingElement => {
                    if last_location.is_some()
                        && (last_location == location.initializer()
                            || last_location == location.name()
                                && is_binding_pattern(last_location))
                    {
                        if is_part_of_parameter_declaration(location)
                            && associated_declaration_for_containing_initializer_or_binding_name
                                .is_nil()
                        {
                            associated_declaration_for_containing_initializer_or_binding_name =
                                location;
                        }
                    }
                }
                SyntaxKind::InferType => {
                    if meaning.intersects(SymbolFlags::TYPE_PARAMETER) {
                        let parameter_name = location.type_parameter().name();
                        if parameter_name.is_some() && parameter_name.text_is(&name) {
                            result = location.type_parameter().symbol();
                            break 'loop_;
                        }
                    }
                }
                SyntaxKind::ExportSpecifier => {
                    if last_location.is_some()
                        && last_location == location.property_name()
                        && location.parent().parent().module_specifier().is_some()
                    {
                        location = location.parent().parent().parent();
                    }
                }
                _ => {}
            }
        }
        if is_self_reference_location(location, last_location) {
            last_self_reference_location = location;
        }
        last_location = location;
        // !!! In Strada, JSDocTemplateTag/JSDocParameterTag/JSDocReturnTag locations skip to
        // getEffectiveContainerForJSDocTemplateTag/getHostSignatureFromJSDoc instead of location.parent.
        // This is a no-op currently because JSDoc nodes have no locals and getEffectiveJSDocHost is not
        // fully ported for JS assignment patterns.
        location = location.parent();
    }
    // We just climbed up parents looking for the name, meaning that we started in a descendant node of `lastLocation`.
    // If `result === lastSelfReferenceLocation.symbol`, that means that we are somewhere inside `lastSelfReferenceLocation` looking up a name, and resolving to `lastLocation` itself.
    // That means that this is a self-reference of `lastLocation`, and shouldn't count this when considering whether `lastLocation` is used.
    if is_use
        && result.is_some()
        && (last_self_reference_location.is_nil()
            || result != last_self_reference_location.symbol())
    {
        c.on_symbol_referenced(result, meaning);
    }
    if result.is_nil() && !exclude_globals {
        result = c.lookup(
            c.globals(),
            name,
            meaning | SymbolFlags::GLOBAL_LOOKUP,
            lookup,
        );
    }
    if result.is_nil() {
        if original_location.is_some()
            && is_in_js_file(original_location)
            && original_location.parent().is_some()
        {
            if is_require_call(
                original_location.parent(),
                false, /*requireStringLiteralLikeArgument*/
            ) {
                return c.require_symbol();
            }
        }
    }
    if let Some(name_not_found_message) = name_not_found_message {
        if property_with_invalid_initializer.is_some()
            && c.on_invalid_initializer(
                original_location,
                name,
                property_with_invalid_initializer,
                result,
            )
        {
            return SymbolId::NIL;
        }
        if result.is_nil() {
            c.on_failed_to_resolve(original_location, name, meaning, name_not_found_message);
        } else {
            c.on_resolved(
                original_location,
                result,
                meaning,
                last_location,
                associated_declaration_for_containing_initializer_or_binding_name,
                within_deferred_context,
            );
        }
    }
    result
}

// Go: binder/nameresolver.go:354 useOuterVariableScopeInParameter
fn use_outer_variable_scope_in_parameter<R: NameResolver>(
    c: &mut R,
    result: SymbolId,
    location: Node,
    last_location: Node,
) -> bool {
    if is_parameter_declaration(last_location) {
        let body = location.body();
        let value_declaration = result.value_declaration();
        if body.is_some()
            && value_declaration.is_some()
            && value_declaration.pos() >= body.pos()
            && value_declaration.end() <= body.end()
        {
            // check for several cases where we introduce temporaries that require moving the name/initializer of the parameter to the body
            // - static field in a class expression
            // - optional chaining pre-es2020
            // - nullish coalesce pre-es2020
            // - spread assignment in binding pattern pre-es2017
            let mut declaration_requires_scope_change = c.known_scope_change(location);
            if declaration_requires_scope_change == Tristate::Unknown {
                let options = c.resolver_options();
                declaration_requires_scope_change = if location
                    .parameters()
                    .iter()
                    .any(|p| requires_scope_change(options, p))
                {
                    Tristate::True
                } else {
                    Tristate::False
                };
                c.keep_scope_change(location, declaration_requires_scope_change);
            }
            return declaration_requires_scope_change != Tristate::True;
        }
    }
    false
}

// Go: binder/nameresolver.go:380 requiresScopeChange
fn requires_scope_change(options: &CompilerOptions, node: Node) -> bool {
    requires_scope_change_worker(options, node.name())
        || node.initializer().is_some() && requires_scope_change_worker(options, node.initializer())
}

// Go: binder/nameresolver.go:385 requiresScopeChangeWorker
fn requires_scope_change_worker(options: &CompilerOptions, node: Node) -> bool {
    match node.kind() {
        SyntaxKind::ArrowFunction
        | SyntaxKind::FunctionExpression
        | SyntaxKind::FunctionDeclaration
        | SyntaxKind::Constructor => false,
        SyntaxKind::MethodDeclaration
        | SyntaxKind::GetAccessor
        | SyntaxKind::SetAccessor
        | SyntaxKind::PropertyAssignment => requires_scope_change_worker(options, node.name()),
        SyntaxKind::PropertyDeclaration => {
            if has_static_modifier(node) {
                return !options.get_emit_standard_class_fields();
            }
            requires_scope_change_worker(options, node.name())
        }
        _ => {
            if is_nullish_coalesce(node) || is_optional_chain(node) {
                return options.get_emit_script_target() < ScriptTarget::ES2020;
            }
            if is_binding_element(node)
                && node.dot_dot_dot_token().is_some()
                && is_object_binding_pattern(node.parent())
            {
                return options.get_emit_script_target() < ScriptTarget::ES2017;
            }
            if is_type_node(node) {
                return false;
            }
            node.for_each_child(&mut |child| requires_scope_change_worker(options, child))
        }
    }
}

// Go: binder/nameresolver.go:452 GetLocalSymbolForExportDefault
pub fn get_local_symbol_for_export_default(symbol: SymbolId) -> SymbolId {
    if !is_export_default_symbol(symbol) || symbol.declarations().is_empty() {
        return SymbolId::NIL;
    }
    for &decl in &symbol.declarations() {
        let local_symbol = decl.local_symbol();
        if local_symbol.is_some() {
            return local_symbol;
        }
    }
    SymbolId::NIL
}

// Go: binder/nameresolver.go:465 isExportDefaultSymbol
pub fn is_export_default_symbol(symbol: SymbolId) -> bool {
    symbol.is_some()
        && !symbol.declarations().is_empty()
        && has_syntactic_modifier(symbol.declarations()[0], ModifierFlags::DEFAULT)
}

// Go: binder/nameresolver.go:469 getIsDeferredContext
pub fn get_is_deferred_context(location: Node, last_location: Node) -> bool {
    if !is_arrow_function(location) && !is_function_expression(location) {
        // initializers in instance property declaration of class like entities are executed in constructor and thus deferred
        // A name is evaluated within the enclosing scope - so it shouldn't count as deferred
        return is_type_query_node(location)
            || (is_function_like_declaration(location)
                || is_property_declaration(location) && !is_static(location))
                && (last_location.is_nil() || last_location != location.name());
    }
    if last_location.is_some() && last_location == location.name() {
        return false;
    }
    // generator functions and async functions are not inlined in control flow when immediately invoked
    if location.asterisk_token().is_some() || has_syntactic_modifier(location, ModifierFlags::ASYNC)
    {
        return true;
    }
    get_immediately_invoked_function_expression(location).is_nil()
}

// Go: binder/nameresolver.go:487 isTypeParameterSymbolDeclaredInContainer
pub fn is_type_parameter_symbol_declared_in_container(symbol: SymbolId, container: Node) -> bool {
    for &decl in &symbol.declarations() {
        if decl.kind() == SyntaxKind::TypeParameter {
            let parent = decl.parent();
            if parent == container {
                return true;
            }
        }
    }
    false
}

// Go: binder/nameresolver.go:499 isSelfReferenceLocation
pub fn is_self_reference_location(node: Node, last_location: Node) -> bool {
    match node.kind() {
        SyntaxKind::Parameter => last_location.is_some() && last_location == node.name(),
        SyntaxKind::FunctionDeclaration
        | SyntaxKind::ClassDeclaration
        | SyntaxKind::InterfaceDeclaration
        | SyntaxKind::EnumDeclaration
        | SyntaxKind::TypeAliasDeclaration
        | SyntaxKind::JsTypeAliasDeclaration
        | SyntaxKind::ModuleDeclaration => true, // For `namespace N { N; }`
        _ => false,
    }
}

/// Go `isGlobalSourceFile`, for a file that is bound.
// PERF: Go tests the module indicators of the file. The binder gives a symbol
// to modules and JSON files only, and the resolver reads it next.
fn is_script(location: Node) -> bool {
    is_source_file(location)
        && (location.symbol().is_nil()
            || is_in_json_file(location) && is_global_source_file(location))
}
