//! Port of Effect-TS/tsgo `internal/schemagen` (effect-tsgo 0.51.1,
//! `47cb1ed7`): `schemagen.go` converts type nodes into Effect Schema API
//! calls (the typeToEffectSchema and typeToEffectSchemaClass refactors), and
//! `structural.go` converts checker types into them (structuralTypeToSchema).
//!
//! Go keeps the rewriter tracker in both generators and calls only its node
//! factory (`g.Tracker.New*`). The port keeps that factory.

use crate::effect::ls::rewriter::{access, call, property};
use crate::effect::typeparser::{EffectMajorVersion, NodeAt, TypeParser, find_module_identifier};
use crate::prelude::*;
use goport_cell::atom::Atom;

// Go: schemagen/schemagen.go:26 SchemaGen
/// Makes schemas from type nodes.
#[derive(Clone, Copy)]
pub struct SchemaGen<'f> {
    f: &'f NodeFactory,
    source_file: Node,
    /// The name of the Schema module in the file.
    schema: &'static str,
    is_v4: bool,
}

/// A schema, or why there is none.
type Made = Result<Node, &'static str>;

impl<'f> SchemaGen<'f> {
    #[must_use]
    pub fn new(f: &'f NodeFactory, sf: Node, version: EffectMajorVersion) -> Self {
        SchemaGen {
            f,
            source_file: sf,
            schema: find_module_identifier(sf, "Schema"),
            is_v4: version == EffectMajorVersion::V4,
        }
    }

    /// `Schema.name`
    fn api(&self, name: &str) -> Node {
        access(self.f, self.f.new_identifier(self.schema), name)
    }

    /// `Schema.name(arguments)`
    fn call(&self, name: &str, arguments: &[Node]) -> Node {
        call(self.f, self.api(name), arguments)
    }

    /// `Schema.name(members)`, in v4 `Schema.name([members])`
    fn call_with_list(&self, name: &str, members: &[Node]) -> Node {
        if self.is_v4 {
            self.call(name, &[self.array(members)])
        } else {
            self.call(name, members)
        }
    }

    fn array(&self, items: &[Node]) -> Node {
        let items = self.f.new_node_list(items);
        self.f.new_array_literal_expression(items, false)
    }

    fn object(&self, properties: &[Node], multi_line: bool) -> Node {
        let properties = self.f.new_node_list(properties);
        self.f.new_object_literal_expression(properties, multi_line)
    }

    /// `{ key: a, value: b }`
    fn pair(&self, names: [&str; 2], values: [Node; 2]) -> Node {
        let first = property(self.f, names[0], values[0]);
        self.object(&[first, property(self.f, names[1], values[1])], false)
    }

    /// `first.pipe(Schema.extend(second), Schema.extend(third))`
    fn extend(&self, members: &[Node]) -> Node {
        let mut others = members.iter();
        let first = others.next().copied().unwrap_or_default();
        let others: Vec<Node> = others
            .map(|&member| self.call("extend", &[member]))
            .collect();
        if others.is_empty() {
            first
        } else {
            call(self.f, access(self.f, first, "pipe"), &others)
        }
    }

    fn modifiers(&self, is_exported: bool) -> ModifierList {
        if !is_exported {
            return ModifierList::NIL;
        }
        self.f
            .new_modifier_list(&[self.f.new_modifier(SyntaxKind::ExportKeyword)])
    }

    /// `const name = value`
    fn constant(&self, name: &str, value: Node, is_exported: bool) -> Node {
        let f = self.f;
        let name = f.new_identifier(name);
        let declaration = f.new_variable_declaration(name, Node::NIL, Node::NIL, value);
        let list = f.new_node_list(&[declaration]);
        let list = f.new_variable_declaration_list(list, NodeFlags::CONST);
        f.new_variable_statement(self.modifiers(is_exported), list)
    }

    /// `class name extends Schema.Class<name>("name")(fields) {}`
    fn class(&self, name: &str, fields: Node, is_exported: bool) -> Node {
        let f = self.f;
        let own = f.new_type_reference_node(f.new_identifier(name), NodeList::NIL);
        let maker = f.new_call_expression(
            self.api("Class"),
            Node::NIL,
            f.new_node_list(&[own]),
            f.new_node_list(&[f.new_string_literal(name, TokenFlags::NONE)]),
            NodeFlags::NONE,
        );
        let parent = call(f, maker, &[fields]);
        let parent = f.new_expression_with_type_arguments(parent, f.new_node_list(&[]));
        let parents = f.new_node_list(&[parent]);
        let extends = f.new_heritage_clause(SyntaxKind::ExtendsKeyword, parents);
        f.new_class_declaration(
            self.modifiers(is_exported),
            f.new_identifier(name),
            NodeList::NIL,
            f.new_node_list(&[extends]),
            f.new_node_list(&[]),
        )
    }

    fn unsupported(&self, why: &str) -> Node {
        self.f.new_identifier(format!("undefined /* {why} */"))
    }

    // Go: schemagen/schemagen.go:684 Process
    /// `export const X = Schema.Struct(..)`, or the class form, for an interface
    /// or a type alias.
    #[must_use]
    pub fn process(&self, node: Node, prefer_class: bool) -> Node {
        let made = self.declaration_of(node, prefer_class);
        let made = made.unwrap_or_else(|error| self.unsupported(error));
        set_parent_in_children(made);
        made
    }

    fn declaration_of(&self, node: Node, prefer_class: bool) -> Made {
        let name = get_text_of_node(node.name());
        let Some(members) = object_members(node) else {
            return Ok(self.constant(&name, self.process_node(node.type_())?, true));
        };
        if prefer_class {
            let fields = self.process_members(members)?[0];
            return Ok(self.class(&name, fields, true));
        }
        let schema = self.call("Struct", &self.process_members(members)?);
        Ok(self.constant(&name, schema, true))
    }

    // Go: schemagen/schemagen.go:78 processNode
    /// The schema of a type node.
    fn process_node(&self, node: Node) -> Made {
        const NAMES: [(SyntaxKind, &str); 11] = [
            // No type.
            (SyntaxKind::Unknown, "Unknown"),
            (SyntaxKind::AnyKeyword, "Any"),
            (SyntaxKind::NeverKeyword, "Never"),
            (SyntaxKind::UnknownKeyword, "Unknown"),
            (SyntaxKind::VoidKeyword, "Void"),
            (SyntaxKind::NullKeyword, "Null"),
            (SyntaxKind::UndefinedKeyword, "Undefined"),
            (SyntaxKind::StringKeyword, "String"),
            (SyntaxKind::NumberKeyword, "Number"),
            (SyntaxKind::BooleanKeyword, "Boolean"),
            (SyntaxKind::BigIntKeyword, "BigInt"),
        ];
        let is_literal = node.kind() == SyntaxKind::LiteralType;
        let named = if is_literal {
            node.literal().kind()
        } else {
            node.kind()
        };
        if let Some((_, name)) = NAMES.iter().find(|(kind, _)| *kind == named) {
            return Ok(self.api(name));
        }
        let mut literals = Vec::new();
        if (is_literal || node.kind() == SyntaxKind::UnionType && !self.is_v4)
            && self.add_literals(node, &mut literals)
        {
            return Ok(self.call("Literal", &literals));
        }
        Ok(match node.kind() {
            SyntaxKind::UnionType => {
                self.call_with_list("Union", &self.process_nodes(node.types().nodes())?)
            }
            SyntaxKind::IntersectionType => self.extend(&self.process_nodes(node.types().nodes())?),
            SyntaxKind::TypeOperator if node.operator() == SyntaxKind::KeyOfKeyword => {
                self.call("keyof", &[self.process_node(node.type_())?])
            }
            SyntaxKind::TypeOperator if node.operator() == SyntaxKind::ReadonlyKeyword => {
                self.process_node(node.type_())?
            }
            SyntaxKind::ParenthesizedType => self.process_node(node.type_())?,
            SyntaxKind::ArrayType => self.call("Array", &[self.process_node(node.element_type())?]),
            SyntaxKind::TupleType => {
                self.call_with_list("Tuple", &self.process_nodes(node.elements())?)
            }
            SyntaxKind::TypeLiteral => self.call("Struct", &self.process_members(node.members())?),
            SyntaxKind::TypeReference => self.process_type_reference(node)?,
            _ => self.unsupported_node(node),
        })
    }

    // Go: schemagen/schemagen.go:72 unsupportedComment
    fn unsupported_node(&self, node: Node) -> Node {
        self.unsupported(&format!(
            "Not supported conversion: {}",
            get_text_of_node(node)
        ))
    }

    // Go: schemagen/schemagen.go:268 processTypeReference
    fn process_type_reference(&self, node: Node) -> Made {
        let arguments = node.type_arguments();
        let name = self.data_type_name(node.type_name());
        if name.is_empty() && arguments.is_empty() {
            return Ok(self.entity_name(node.type_name()));
        }
        if matches!(name, "Duration" | "Date") {
            return Ok(self.api(name));
        }
        if matches!(name, "Pick" | "Omit") {
            let mut literals = Vec::new();
            if arguments.len() == 2 {
                let base = self.process_node(arguments.at(0))?;
                if self.add_literals(arguments.at(1), &mut literals) {
                    let method = if name == "Omit" { "omit" } else { "pick" };
                    let step = self.call(method, &literals);
                    return Ok(call(self.f, access(self.f, base, "pipe"), &[step]));
                }
            }
            return Ok(self.unsupported_node(node));
        }
        if name.is_empty() {
            return Ok(self.unsupported_node(node));
        }
        let elements = self.process_nodes(arguments)?;
        let names = match name {
            "Record" => ["key", "value"],
            "Either" => ["right", "left"],
            _ => return Ok(self.call(name, &elements)),
        };
        let [first, second, ..] = *elements else {
            return Ok(self.unsupported_node(node));
        };
        if name == "Record" && self.is_v4 {
            return Ok(self.call(name, &[first, second]));
        }
        Ok(self.call(name, &[self.pair(names, [first, second])]))
    }

    // Go: schemagen/schemagen.go:352 entityNameToDataTypeName
    /// The known type that a type name stands for, else an empty text.
    fn data_type_name(&self, name: Node) -> &'static str {
        if name.kind() == SyntaxKind::Identifier {
            return match name.text() {
                "ReadonlyArray" => "Array",
                known @ ("Array" | "Date" | "Pick" | "Omit" | "Record") => known,
                _ => "",
            };
        }
        if name.left().kind() == SyntaxKind::Identifier {
            let (left, right) = (
                get_text_of_node(name.left()),
                get_text_of_node(name.right()),
            );
            for module in ["Option", "Either", "Chunk", "Duration"] {
                if right == module && left == find_module_identifier(self.source_file, module) {
                    return module;
                }
            }
        }
        ""
    }

    // Go: schemagen/schemagen.go:389 typeEntityNameToNode
    /// `a.b` as an expression.
    fn entity_name(&self, name: Node) -> Node {
        match name.kind() {
            SyntaxKind::Unknown => self.f.new_identifier("unknown"),
            SyntaxKind::QualifiedName => {
                let left = self.entity_name(name.left());
                access(self.f, left, &get_text_of_node(name.right()))
            }
            _ => self.f.new_identifier(name.text()),
        }
    }

    // Go: schemagen/schemagen.go:410 parseAllLiterals
    /// Adds the literals of a type that has nothing else. False when it has.
    fn add_literals(&self, node: Node, literals: &mut Vec<Node>) -> bool {
        let literal = node.literal();
        let f = self.f;
        match node.kind() {
            SyntaxKind::UnionType => {
                let mut members = node.types().nodes().into_iter();
                members.all(|member| self.add_literals(member, literals))
            }
            SyntaxKind::ParenthesizedType => self.add_literals(node.type_(), literals),
            SyntaxKind::LiteralType => {
                literals.push(match literal.kind() {
                    SyntaxKind::StringLiteral => {
                        f.new_string_literal(literal.text(), TokenFlags::NONE)
                    }
                    SyntaxKind::NumericLiteral => {
                        f.new_numeric_literal(literal.text(), TokenFlags::NONE)
                    }
                    kind @ (SyntaxKind::TrueKeyword | SyntaxKind::FalseKeyword) => {
                        f.new_keyword_expression(kind)
                    }
                    _ => return false,
                });
                true
            }
            _ => false,
        }
    }

    // Go: schemagen/schemagen.go:455 processNodeList
    fn process_nodes(&self, nodes: NodeSlice) -> Result<Vec<Node>, &'static str> {
        nodes
            .into_iter()
            .map(|node| self.process_node(node))
            .collect()
    }

    // Go: schemagen/schemagen.go:474 processMembers
    /// The arguments of `Schema.Struct` for the members of an object type:
    /// `{ name: schema }` and a `{ key, value }` for each index signature.
    fn process_members(&self, members: NodeSlice) -> Result<Vec<Node>, &'static str> {
        const NO_TYPE: &str = "only explicit types are supported";
        let f = self.f;
        let mut properties = Vec::new();
        let mut made = vec![Node::NIL];
        for member in members {
            let name = member.name();
            if member.kind() == SyntaxKind::PropertySignature {
                let name = match name.kind() {
                    SyntaxKind::Identifier => f.new_identifier(name.text()),
                    SyntaxKind::StringLiteral => {
                        f.new_string_literal(name.text(), TokenFlags::NONE)
                    }
                    _ => return Err("only literal properties are supported"),
                };
                if member.type_().is_nil() {
                    return Err(NO_TYPE);
                }
                let mut schema = self.process_node(member.type_())?;
                if member.question_token().is_some() {
                    schema = self.call("optional", &[schema]);
                }
                properties.push(self.assignment(name, schema));
            } else if member.kind() == SyntaxKind::IndexSignature {
                let [parameter] = *member.parameters() else {
                    return Err("only index signatures with one parameter are supported");
                };
                if parameter.type_().is_nil() {
                    return Err(NO_TYPE);
                }
                let key = self.process_node(parameter.type_())?;
                let value = self.process_node(member.type_())?;
                made.push(self.pair(["key", "value"], [key, value]));
            }
        }
        made[0] = self.object(&properties, true);
        Ok(made)
    }

    fn assignment(&self, name: Node, value: Node) -> Node {
        self.f
            .new_property_assignment(ModifierList::NIL, name, Node::NIL, Node::NIL, value)
    }
}

/// The members of an interface, or of a type alias for an object type.
fn object_members(node: Node) -> Option<NodeSlice> {
    let object = match node.kind() {
        SyntaxKind::TypeAliasDeclaration => node.type_(),
        _ => node,
    };
    let kinds = [SyntaxKind::InterfaceDeclaration, SyntaxKind::TypeLiteral];
    kinds.contains(&object.kind()).then(|| object.members())
}

// Go: schemagen/schemagen.go:707 HasIndexSignatures
#[must_use]
pub fn has_index_signatures(node: Node) -> bool {
    let members = object_members(node).unwrap_or(NodeSlice::NIL);
    members
        .into_iter()
        .any(|member| member.kind() == SyntaxKind::IndexSignature)
}

// Go: schemagen/structural.go:21 StructuralSchemaGen
/// Makes schemas from checker types. A type that has a name gets a statement of
/// its own, and the schemas that use it refer to it.
pub struct StructuralSchemaGen<'f, 'a, 'c> {
    pub schemas: SchemaGen<'f>,
    pub tp: &'a mut TypeParser<'c>,
    /// The type to convert and its name.
    pub name: &'static str,
    pub type_: TypeId,
    pub is_exported: bool,
    /// The types that have a schema, and its name.
    known: Vec<(TypeId, &'static str)>,
    /// The new statements.
    statements: Vec<(TypeId, Node)>,
    /// How many times a name is used.
    used_names: FxHashMap<&'static str, i32>,
}

// Go: schemagen/structural.go:434 validIdentifierRegex
// `^[a-zA-Z_$][a-zA-Z0-9_$]*$`
fn is_valid_identifier(s: &str) -> bool {
    let is_part = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    !s.is_empty() && !s.as_bytes()[0].is_ascii_digit() && s.bytes().all(is_part)
}

impl<'f, 'a, 'c> StructuralSchemaGen<'f, 'a, 'c> {
    // Go: schemagen/structural.go:55 NewStructuralSchemaGen
    pub fn new(
        schemas: SchemaGen<'f>,
        tp: &'a mut TypeParser<'c>,
        name: &'static str,
        type_: TypeId,
        is_exported: bool,
    ) -> Self {
        StructuralSchemaGen {
            schemas,
            tp,
            name,
            type_,
            is_exported,
            known: Vec::new(),
            statements: Vec::new(),
            used_names: FxHashMap::default(),
        }
    }

    // Go: schemagen/structural.go:596 Process
    /// The statements that make the schema, after the schemas that `scope`
    /// has already.
    pub fn process(mut self, scope: Node) -> Vec<Node> {
        self.scan_existing_schemas(scope);
        let made = self.process_type(self.type_, 0);
        if !self.statements.iter().any(|(t, _)| *t == self.type_) {
            let schema = made.unwrap_or_else(|error| self.schemas.unsupported(error));
            let statement = self.schemas.constant(self.name, schema, true);
            self.statements.push((self.type_, statement));
        }
        let statements = self.statements.into_iter().map(|(_, statement)| statement);
        let statements: Vec<Node> = statements.collect();
        for &statement in &statements {
            set_parent_in_children(statement);
        }
        statements
    }

    // Go: schemagen/structural.go:570 ScanExistingSchemas
    fn scan_existing_schemas(&mut self, scope: Node) {
        let symbols = self
            .tp
            .checker
            .get_symbols_in_scope_exported(scope, SymbolFlags::VALUE);
        for symbol in symbols {
            let name = Atom::new(&self.tp.checker.symbol_to_string(symbol)).as_str();
            self.used_names.insert(name, 1);
            let file = self.schemas.source_file;
            let t = self.tp.checker.get_type_of_symbol_at_location(symbol, file);
            if let Some(schema) = self.tp.effect_schema_types(t) {
                match self.known.iter_mut().find(|(known, _)| *known == schema.a) {
                    Some(known) => known.1 = name,
                    None => self.known.push((schema.a, name)),
                }
            }
        }
    }

    // Go: schemagen/structural.go:122 processType
    fn process_type(&mut self, t: TypeId, depth: i32) -> Made {
        if depth >= 200 {
            return Err("maximum depth exceeded");
        }
        let name = self.resolve_hoist_name(t);
        for i in 0..self.known.len() {
            let (known, schema) = self.known[i];
            if known == t || self.types_equal(t, known) {
                return Ok(self.schemas.f.new_identifier(schema));
            }
        }
        let (schema, is_final) = self.process_type_impl(t, name, depth + 1)?;
        if is_final || name.is_empty() {
            return Ok(schema);
        }
        let statement = self
            .schemas
            .constant(name, schema, self.is_exported && t == self.type_);
        Ok(self.hoist(t, name, statement))
    }

    /// Adds a statement that makes the schema `name` of `t`.
    fn hoist(&mut self, t: TypeId, name: &'static str, statement: Node) -> Node {
        *self.used_names.entry(name).or_insert(0) += 1;
        self.statements.push((t, statement));
        self.known.push((t, name));
        self.schemas.f.new_identifier(name)
    }

    // Go: schemagen/structural.go:162 resolveHoistName
    /// The name for the schema of an interface or a type alias, else an empty
    /// text.
    fn resolve_hoist_name(&mut self, t: TypeId) -> &'static str {
        if t == self.type_ {
            return self.name;
        }
        let symbol = t.symbol();
        if symbol.is_nil() {
            return "";
        }
        let [declaration] = *symbol.declarations() else {
            return "";
        };
        let name = if declaration.kind() == SyntaxKind::InterfaceDeclaration {
            declaration.name().text()
        } else if declaration.parent().kind() == SyntaxKind::TypeAliasDeclaration {
            declaration.parent().name().text()
        } else {
            ""
        };
        if name.is_empty() || name == self.name && self.types_equal(t, self.type_) {
            return name;
        }
        let used = self.used_names.entry(name).or_insert(0);
        *used += 1;
        if *used > 1 {
            Atom::new(&format!("{name}_{}", *used - 1)).as_str()
        } else {
            name
        }
    }

    // Go: schemagen/structural.go:198 typesEqual
    fn types_equal(&mut self, a: TypeId, b: TypeId) -> bool {
        self.tp.checker.is_type_assignable_to(a, b) && self.tp.checker.is_type_assignable_to(b, a)
    }

    // Go: schemagen/structural.go:204 processTypeImpl
    /// The schema of a type, and whether it is for use as it is, also when the
    /// type has a name.
    fn process_type_impl(
        &mut self,
        t: TypeId,
        name: &'static str,
        depth: i32,
    ) -> Result<(Node, bool), &'static str> {
        const PRIMITIVES: [(TypeFlags, &str); 10] = [
            (TypeFlags::STRING, "String"),
            (TypeFlags::NUMBER, "Number"),
            (TypeFlags::BOOLEAN, "Boolean"),
            (TypeFlags::BIG_INT, "BigInt"),
            (TypeFlags::VOID, "Void"),
            (TypeFlags::UNDEFINED, "Undefined"),
            (TypeFlags::NULL, "Null"),
            (TypeFlags::NEVER, "Never"),
            (TypeFlags::ANY, "Any"),
            (TypeFlags::UNKNOWN, "Unknown"),
        ];
        let schemas = self.schemas;
        let flags = t.flags();
        for (flag, name) in PRIMITIVES {
            if flags.intersects(flag) {
                return Ok((schemas.api(name), true));
            }
        }
        let literals = TypeFlags::STRING_LITERAL | TypeFlags::BOOLEAN_LITERAL;
        let is_literal = flags.intersects(literals);
        let literal_value = is_literal
            .then(|| t.as_literal_type().literal_value())
            .flatten();
        let literal = match literal_value {
            Some(LiteralValue::String(text)) => schemas
                .f
                .new_string_literal(text.as_str(), TokenFlags::NONE),
            Some(LiteralValue::Bool(true)) => {
                schemas.f.new_keyword_expression(SyntaxKind::TrueKeyword)
            }
            _ if flags.intersects(TypeFlags::BOOLEAN_LITERAL) => {
                schemas.f.new_keyword_expression(SyntaxKind::FalseKeyword)
            }
            _ if flags.intersects(TypeFlags::NUMBER_LITERAL) => {
                let text = t.as_literal_type().literal_string();
                schemas.f.new_numeric_literal(text, TokenFlags::NONE)
            }
            _ => Node::NIL,
        };
        if literal.is_some() {
            return Ok((schemas.call("Literal", &[literal]), true));
        }
        let schema = if flags.intersects(TypeFlags::UNION) {
            self.process_union_type(t.types(), depth)?
        } else if flags.intersects(TypeFlags::INTERSECTION) {
            schemas.extend(&self.process_types(t.types(), depth)?)
        } else if self.tp.checker.is_array_type(t) {
            self.process_array_type(t, depth)?
        } else if self.tp.checker.is_tuple_type(t) {
            let elements = self.tp.checker.get_type_arguments(t);
            schemas.call_with_list("Tuple", &self.process_types(elements, depth)?)
        } else if flags.intersects(TypeFlags::OBJECT) {
            let symbol = t.symbol();
            let own = if symbol.is_some() {
                self.tp.checker.symbol_to_string(symbol)
            } else {
                String::new()
            };
            match &*own {
                "Date" => schemas.api("Date"),
                "ReadonlyArray" | "Array" => self.process_array_type(t, depth)?,
                _ => return self.process_object_type(t, name, depth),
            }
        } else {
            let error = format!("type with flags {} is not supported", flags.bits());
            return Err(Atom::new(&error).as_str());
        };
        Ok((schema, false))
    }

    fn process_types(
        &mut self,
        types: List<TypeId>,
        depth: i32,
    ) -> Result<Vec<Node>, &'static str> {
        types
            .into_iter()
            .map(|t| self.process_type(t, depth))
            .collect()
    }

    // Go: schemagen/structural.go:306 processUnionType
    fn process_union_type(&mut self, types: List<TypeId>, depth: i32) -> Made {
        let literal =
            TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::BOOLEAN_LITERAL;
        let mut members = self.process_types(types, depth)?;
        if self.schemas.is_v4 || !types.iter().all(|t| t.flags().intersects(literal)) {
            return Ok(self.schemas.call_with_list("Union", &members));
        }
        // `Schema.Literal(a, b)` from `Schema.Literal(a)` and `Schema.Literal(b)`
        for member in &mut members {
            let literal = member.arguments().at(0);
            if member.kind() == SyntaxKind::CallExpression && literal.is_some() {
                *member = literal;
            }
        }
        Ok(self.schemas.call("Literal", &members))
    }

    // Go: schemagen/structural.go:395 processArrayType
    fn process_array_type(&mut self, t: TypeId, depth: i32) -> Made {
        let arguments = self.tp.checker.get_type_arguments(t);
        let Some(&element) = arguments.first() else {
            return Err("array type has no type arguments");
        };
        let element = self.process_type(element, depth)?;
        let array = self.schemas.call("Array", &[element]);
        if self.tp.checker.is_readonly_array_type(t) {
            return Ok(array);
        }
        Ok(self.schemas.call("mutable", &[array]))
    }

    // Go: schemagen/structural.go:437 processObjectType
    fn process_object_type(
        &mut self,
        t: TypeId,
        name: &'static str,
        depth: i32,
    ) -> Result<(Node, bool), &'static str> {
        let schemas = self.schemas;
        let mut properties = Vec::new();
        for property in self.tp.checker.get_properties_of_type_exported(t) {
            let own = self.tp.checker.symbol_to_string(property);
            let own = if is_valid_identifier(&own) {
                schemas.f.new_identifier(own)
            } else {
                schemas.f.new_string_literal(own, TokenFlags::NONE)
            };
            let of = self.tp.checker.get_type_of_symbol_exported(property);
            let mut schema = self.process_type(of, depth)?;
            if property.flags().intersects(SymbolFlags::OPTIONAL) {
                schema = schemas.call("optional", &[schema]);
            }
            properties.push(schemas.assignment(own, schema));
        }
        let mut records = Vec::new();
        for info in self.tp.checker.get_index_infos_of_type(t) {
            let key = self.process_type(info.key_type(), depth)?;
            let value = self.process_type(info.value_type(), depth)?;
            records.push(if schemas.is_v4 {
                schemas.call("Record", &[key, value])
            } else {
                schemas.pair(["key", "value"], [key, value])
            });
        }
        let is_empty = properties.is_empty();
        let fields = schemas.object(&properties, !is_empty);
        if records.is_empty() && !name.is_empty() {
            let class = schemas.class(name, fields, self.is_exported && t == self.type_);
            return Ok((self.hoist(t, name, class), true));
        }
        let schema = if schemas.is_v4 && !records.is_empty() {
            let own = schemas.call("Struct", &[fields]);
            schemas.call("StructWithRest", &[own, schemas.array(&records)])
        } else {
            records.insert(0, fields);
            schemas.call("Struct", &records)
        };
        Ok((schema, is_empty))
    }
}

#[cfg(test)]
mod tests {
    use super::is_valid_identifier;

    // Go: schemagen/structural.go:434 validIdentifierRegex
    #[test]
    fn valid_identifier_matches_the_go_regex() {
        for name in ["a", "_a", "$", "a1", "A_b$2"] {
            assert!(is_valid_identifier(name), "{name}");
        }
        for name in ["", "1a", "a-b", "\"a b\"", "é", "a\n"] {
            assert!(!is_valid_identifier(name), "{name:?}");
        }
    }
}
