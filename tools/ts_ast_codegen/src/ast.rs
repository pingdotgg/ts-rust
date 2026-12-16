//! Generation of the node layouts, the accessors and the factory functions
//! (`crates/ts_goport/src/ast/ast_generated.rs`).
//!
//! A node is a header and one 4-byte slot for each field. The layout of a
//! definition is its visited children in Go's visit order, its other factory
//! parameters, and then the fields that a factory does not set. Definitions
//! with the same layout share a *class*. For each field there is a row that
//! gives its byte offset in each class.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use super::{
    BaseDef, FieldDef, ListKind, MemberDef, NodeAlias, NodeDef, Schema, StringOrList,
    rust_type_name, snake_case,
};

/// Bytes of the node header (`ast/node.rs`).
const HEADER: usize = 24;

/// Fields that are in the header. `IsNameFirst` is a class
/// (`Layouts::type_first`).
const IN_HEADER: [&str; 3] = ["Kind", "Flags", "IsNameFirst"];

/// What a slot holds.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Storage {
    Node,
    NodeList,
    ModifierList,
    /// Go `[]*Node`, kept as a `NodeList` without a position.
    Nodes,
    /// The text of a name.
    Name,
    /// The text of a literal.
    Text,
    Kind,
    TokenFlags,
    Type,
    Symbol,
    SymbolTable,
    FlowNode,
    Facts,
    /// A bit of the header (`BITS`).
    Bool,
}

/// One field of a node definition.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Field {
    /// The Go name.
    pub name: String,
    pub storage: Storage,
    /// The code of a visited child in `WALK` (`HOOKS`), else 0.
    pub hook: u32,
}

/// The layout of one definition.
#[derive(Debug)]
pub struct Layout {
    /// The slots, in order.
    pub slots: Vec<Field>,
    /// The number of slots that a factory function sets.
    pub params: usize,
    /// The parameters of the factory function, in order. `Kind` and `Flags`
    /// are not in it.
    pub members: Vec<Field>,
    /// Bit `i` is set when a visit must not remove the child in slot `i`.
    pub required: usize,
}

/// `(name, code)`: how `VisitEachChild` visits a child. Codes from 8 on are
/// lists. `ast/visitor.rs` has the same numbers.
pub const HOOKS: [(&str, u32); 9] = [
    ("node", 1),
    ("embeddedStatement", 2),
    ("iterationBody", 3),
    ("functionBody", 4),
    ("nodes", 8),
    ("modifiers", 9),
    ("parameters", 10),
    ("topLevelStatements", 11),
    ("slice", 12),
];

/// The `bool` fields: bit `i` of byte 3 of the header.
const BITS: [&str; 8] = [
    "MultiLine",
    "IsExportEquals",
    "IsTypeOnly",
    "IsTypeOf",
    "IsSpread",
    "ContainsOnlyTriviaWhiteSpaces",
    "IsArrayType",
    "IsBracketed",
];

/// The order of the slots that are not visited. One order for all
/// definitions gives more definitions the same layout.
const TAIL: [&str; 25] = [
    "Text",
    "text",
    "RawText",
    "TokenFlags",
    "TemplateFlags",
    "Operator",
    "Token",
    "KeywordToken",
    "Keyword",
    "PhaseModifier",
    "Type",
    "Symbol",
    "LocalSymbol",
    "Locals",
    "NextContainer",
    "FlowNode",
    "EndFlowNode",
    "ReturnFlowNode",
    "FallthroughFlowNode",
    "facts",
    "TypeParameters",
    "FullSignature",
    "PostfixToken",
    "AsteriskToken",
    "modifiers",
];

/// Fields that the port writes after a node is made: those of the binder, and
/// those that the reparser of `JSDoc` and the transformers of Go write.
const SETTERS: [&str; 23] = [
    "modifiers",
    "Symbol",
    "LocalSymbol",
    "Locals",
    "NextContainer",
    "FlowNode",
    "EndFlowNode",
    "ReturnFlowNode",
    "FallthroughFlowNode",
    "Expression",
    "Type",
    "Initializer",
    "TypeParameters",
    "TypeArguments",
    "Parameters",
    "FullSignature",
    "TokenFlags",
    "QuestionToken",
    "HeritageClauses",
    "Types",
    "ObjectAssignmentInitializer",
    "Right",
    "PhaseModifier",
];

/// Fields that Go inherits from a base but never sets: no slot. The
/// `TokenFlags` of a `JsxText` are not here: with that slot, in the padding,
/// it has the layout of a numeric literal.
const UNUSED: [(&str, &str); 15] = [
    ("ArrowFunction", "AsteriskToken"),
    ("ConstructorDeclaration", "AsteriskToken"),
    ("EnumMember", "PostfixToken"),
    ("EnumMember", "modifiers"),
    ("FunctionTypeNode", "modifiers"),
    ("GetAccessorDeclaration", "AsteriskToken"),
    ("GetAccessorDeclaration", "PostfixToken"),
    ("ModuleDeclaration", "AsteriskToken"),
    ("NoSubstitutionTemplateLiteral", "RawText"),
    ("NoSubstitutionTemplateLiteral", "TokenFlags"),
    ("SetAccessorDeclaration", "AsteriskToken"),
    ("SetAccessorDeclaration", "PostfixToken"),
    ("TemplateHead", "TokenFlags"),
    ("TemplateMiddle", "TokenFlags"),
    ("TemplateTail", "TokenFlags"),
];

struct RawField {
    ty: StringOrList,
    list: Option<ListKind>,
    go_only: bool,
    no_factory: bool,
    optional: bool,
    visit: Option<String>,
}

/// Definitions that have the layout of another one, with a slot that stays
/// empty in the padding of the node. They keep the number of classes at 128.
const SAME_LAYOUT: [(&str, &str); 2] = [
    ("PrivateIdentifier", "Identifier"),
    ("JSDocText", "NumericLiteral"),
];

/// The layouts of all definitions of an `ast.json`.
pub struct Layouts<'a> {
    schema: &'a Schema,
    pub nodes: BTreeMap<&'a str, Layout>,
    /// The different layouts. Class 0 has no slot: it is the class of nil.
    pub classes: Vec<Vec<Field>>,
    params: Vec<usize>,
    /// The class of a `JSDocParameterOrPropertyTag` with its type first.
    type_first: usize,
}

/// Generates `ast/ast_generated.rs`.
///
/// # Errors
///
/// When the schema is not valid or has something that this generator does
/// not know.
pub fn generate_ast(json: &str) -> Result<String, String> {
    let schema: Schema = serde_json::from_str(json).map_err(|error| error.to_string())?;
    Layouts::new(&schema)?.generate()
}

/// `generate_ast` for a file.
///
/// # Errors
///
/// As `generate_ast`, and when the file cannot be read.
pub fn generate_ast_file(path: &Path) -> Result<String, String> {
    let json = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    generate_ast(&json)
}

impl<'a> Layouts<'a> {
    /// # Errors
    ///
    /// See `generate_ast`.
    pub(crate) fn new(schema: &'a Schema) -> Result<Self, String> {
        let mut result = Self {
            schema,
            nodes: BTreeMap::new(),
            classes: vec![Vec::new()],
            params: vec![0],
            type_first: 0,
        };
        for (name, node) in &schema.nodes.definitions {
            let layout = result.layout(name, node)?;
            result.nodes.insert(name, layout);
        }
        for (name, other) in SAME_LAYOUT {
            if let Some(slots) = result.nodes.get(other).map(|layout| layout.slots.clone())
                && let Some(layout) = result.nodes.get_mut(name)
            {
                layout.slots = slots;
            }
        }
        for layout in result.nodes.values() {
            add_class(&mut result.classes, &mut result.params, layout);
        }
        // `JSDocParameterOrPropertyTag` has two visit orders. The class says
        // which one a node has (Go: the field `IsNameFirst`).
        // The second one is a class of its own: `type_` reads the type
        // expression of these tags, and not of the tags with its layout.
        if let Some(slots) = result.type_first() {
            result.type_first = result.classes.len();
            result.params.push(slots.len());
            result.classes.push(slots);
        }
        Ok(result)
    }

    fn class(&self, slots: &[Field]) -> usize {
        self.classes
            .iter()
            .position(|class| class == slots)
            .expect("each layout has a class")
    }

    /// The slots of a `JSDocParameterOrPropertyTag` whose type comes before
    /// its name.
    fn type_first(&self) -> Option<Vec<Field>> {
        let mut slots = self.nodes.get("JSDocParameterOrPropertyTag")?.slots.clone();
        slots.swap(1, 2);
        Some(slots)
    }

    fn base_fields(
        &self,
        name: &str,
        fields: &mut BTreeMap<String, RawField>,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if !seen.insert(name.to_owned()) {
            return Ok(());
        }
        let base: &BaseDef = self
            .schema
            .bases
            .get(name)
            .ok_or_else(|| format!("unknown base {name}"))?;
        for parent in &base.extends {
            self.base_fields(parent, fields, seen)?;
        }
        for (field_name, field) in &base.fields {
            let FieldDef {
                r#type,
                list,
                go_only,
                no_go,
                no_factory,
                optional,
                visit,
            } = field;
            // `noGo` is a TypeScript-only override of an inherited field.
            if !no_go {
                fields.insert(
                    field_name.clone(),
                    RawField {
                        ty: r#type.clone(),
                        list: *list,
                        go_only: *go_only,
                        no_factory: *no_factory,
                        optional: *optional,
                        visit: visit.clone(),
                    },
                );
            }
        }
        Ok(())
    }

    fn layout(&self, name: &str, node: &NodeDef) -> Result<Layout, String> {
        let mut fields = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for base in &node.extends {
            self.base_fields(base, &mut fields, &mut seen)?;
        }
        let mut order = Vec::new();
        fields.retain(|name, _| !IN_HEADER.contains(&name.as_str()));
        for member in &node.members {
            if member.no_go || IN_HEADER.contains(&member.name.as_str()) {
                continue;
            }
            Self::apply_member(name, &mut fields, member)?;
            order.push(member.name.as_str());
        }
        let mut visited = Vec::new();
        let mut required = 0;
        let mut params = Vec::new();
        let mut members = Vec::new();
        for &member in &order {
            let raw = &fields[member];
            if raw.go_only || raw.no_factory {
                continue;
            }
            let field = self.field(name, member, raw)?;
            members.push(field.clone());
            if field.hook != 0 {
                // The elements of a slice are required, not the slice.
                let is_required = !raw.optional && field.storage != Storage::Nodes;
                required |= usize::from(is_required) << visited.len();
                visited.push(field);
            } else if field.storage != Storage::Bool {
                params.push(field);
            }
        }
        let mut rest = Vec::new();
        for (field_name, raw) in &fields {
            if members.iter().any(|member| member.name == *field_name)
                || UNUSED.contains(&(name, field_name))
            {
                continue;
            }
            // Go does not visit it: it is not a member of the definition.
            rest.push(Field {
                hook: 0,
                ..self.field(name, field_name, raw)?
            });
        }
        let tail = |field: &Field| {
            TAIL.iter()
                .position(|&known| known == field.name)
                .ok_or_else(|| format!("{name}.{} is not in TAIL", field.name))
        };
        for list in [&mut params, &mut rest] {
            for field in list.iter() {
                tail(field)?;
            }
            list.sort_by_key(|field| tail(field).unwrap_or(0));
        }
        let mut slots = visited;
        slots.append(&mut params);
        let params = slots.len();
        slots.append(&mut rest);
        Ok(Layout {
            slots,
            params,
            members,
            required,
        })
    }

    fn apply_member(
        node: &str,
        fields: &mut BTreeMap<String, RawField>,
        member: &MemberDef,
    ) -> Result<(), String> {
        if member.inherited {
            let field = fields
                .get_mut(&member.name)
                .ok_or_else(|| format!("{node}.{} is not in a base", member.name))?;
            if let Some(ty) = &member.r#type {
                field.ty.clone_from(ty);
            }
            field.list = member.list.or(field.list);
            field.go_only |= member.go_only;
            field.no_factory |= member.no_factory;
            field.optional = member.optional.unwrap_or(field.optional);
            if member.visit.is_some() {
                field.visit.clone_from(&member.visit);
            }
            return Ok(());
        }
        let ty = member
            .r#type
            .clone()
            .ok_or_else(|| format!("{node}.{} has no type", member.name))?;
        fields.insert(
            member.name.clone(),
            RawField {
                ty,
                list: member.list,
                go_only: member.go_only,
                no_factory: member.no_factory,
                optional: member.optional.unwrap_or(false),
                visit: member.visit.clone(),
            },
        );
        Ok(())
    }

    fn field(&self, node: &str, name: &str, raw: &RawField) -> Result<Field, String> {
        let ty = match &raw.ty {
            StringOrList::One(ty) => ty.as_str(),
            StringOrList::Many(types) => types
                .first()
                .ok_or_else(|| format!("{node}.{name} has no type"))?,
        };
        let storage = match (raw.list, ty) {
            // The parts of a JSDoc comment text. Go joins them on each read.
            (Some(ListKind::Raw), "string") => Storage::Text,
            (Some(ListKind::Raw), _) => Storage::Nodes,
            (Some(ListKind::NodeList), _) => Storage::NodeList,
            (Some(ListKind::ModifierList), _) => Storage::ModifierList,
            (None, "bool") => Storage::Bool,
            (None, "string") if matches!(node, "Identifier" | "PrivateIdentifier") => Storage::Name,
            (None, "string") => Storage::Text,
            (None, "TokenFlags") => Storage::TokenFlags,
            (None, "*Symbol") => Storage::Symbol,
            (None, "SymbolTable") => Storage::SymbolTable,
            (None, "*FlowNode") => Storage::FlowNode,
            (None, "*Node") => Storage::Node,
            (None, "atomic.Uint32") => Storage::Facts,
            (None, "any") => Storage::Type,
            (None, "ImportPhaseModifierSyntaxKind") => Storage::Kind,
            (None, ty) if ty.starts_with("SyntaxKind.") => Storage::Kind,
            (None, ty) if self.is_node_type(ty) => Storage::Node,
            (None, ty) => return Err(format!("{node}.{name} has the unknown type {ty}")),
        };
        if storage == Storage::Bool && !BITS.contains(&name) {
            return Err(format!("{node}.{name} is not in BITS"));
        }
        let hook = match (storage, raw.visit.as_deref()) {
            _ if raw.go_only => 0,
            (_, Some(visit)) => {
                HOOKS
                    .iter()
                    .find(|(name, _)| *name == visit)
                    .ok_or_else(|| format!("{node}.{name} has the unknown hook {visit}"))?
                    .1
            }
            (Storage::Node, None) => 1,
            (Storage::NodeList, None) => 8,
            (Storage::ModifierList, None) => 9,
            (Storage::Nodes, None) => 12,
            _ => 0,
        };
        Ok(Field {
            name: name.to_owned(),
            storage,
            hook,
        })
    }

    fn is_node_type(&self, name: &str) -> bool {
        name == "Node"
            || self.schema.nodes.definitions.contains_key(name)
            || self.schema.nodes.aliases.contains_key(name)
            || self
                .schema
                .nodes
                .definitions
                .values()
                .any(|node| node.instantiation_aliases.contains_key(name))
            || self.schema.nodes.aliases.values().any(|alias| match alias {
                NodeAlias::Members(members) => members.iter().any(|member| member == name),
                NodeAlias::Base {} => false,
            })
    }

    /// The kinds that have the layout of definition `name`.
    fn kinds(&self, name: &str, node: &NodeDef) -> Result<Vec<String>, String> {
        let alias = |alias: &str| super::Generator::new(self.schema)?.alias_kinds(alias);
        match name {
            "Token" => return alias("TokenSyntaxKind"),
            "KeywordExpression" => return alias("KeywordExpressionSyntaxKind"),
            "KeywordTypeNode" => return alias("KeywordTypeSyntaxKind"),
            "JsxText" => return Ok(vec!["JsxText".into(), "JsxTextAllWhiteSpaces".into()]),
            _ => {}
        }
        if let Some(member) = node.members.iter().find(|member| member.name == "Kind") {
            let types = match member.r#type.as_ref() {
                Some(StringOrList::Many(types)) => types.clone(),
                Some(StringOrList::One(ty)) => vec![ty.clone()],
                None => Vec::new(),
            };
            return Ok(types
                .iter()
                .map(|ty| ty.trim_start_matches("SyntaxKind.").to_owned())
                .collect());
        }
        Ok(match &node.kind {
            None => vec![name.to_owned()],
            Some(StringOrList::One(kind)) => vec![kind.clone()],
            Some(StringOrList::Many(kinds)) => kinds.clone(),
        })
    }

    /// A value of the layout of each kind, by the number of the kind. The table
    /// has a power of two of rows.
    fn by_kind(&self, value: impl Fn(&Layout) -> usize) -> Result<Vec<usize>, String> {
        let generator = super::Generator::new(self.schema)?;
        let mut values = vec![0; generator.kinds.len().next_power_of_two()];
        // The tokens first: a literal or a keyword expression is a token too.
        let mut names: Vec<_> = self.schema.nodes.definitions.iter().collect();
        names.sort_by_key(|(name, _)| name.as_str() != "Token");
        for (name, node) in names {
            for kind in self.kinds(name, node)? {
                let i = generator
                    .kinds
                    .iter()
                    .position(|known| known.schema_name == kind)
                    .ok_or_else(|| format!("{name} has the unknown kind {kind}"))?;
                values[i] = value(&self.nodes[name.as_str()]);
            }
        }
        Ok(values)
    }

    fn generate(&self) -> Result<String, String> {
        let mut out = String::from(
            "// Code generated by tools/ts_ast_codegen from spec/ast.json. DO NOT EDIT.\n
//! The layout of the nodes, one accessor for each field, and the `new_*` and
//! `update_*` functions of `NodeFactory`. `node.rs` says how a node is stored.

use super::factory::*;
use super::node::*;
use crate::prelude::*;
use goport_cell::list::Str;
use SyntaxKind as K;

",
        );
        self.write_tables(&mut out)?;
        self.write_accessors(&mut out);
        self.write_factory(&mut out)?;
        Ok(out)
    }

    fn write_tables(&self, out: &mut String) -> Result<(), String> {
        let rows = self.classes.len().next_power_of_two();
        if rows > 256 {
            return Err("more than 256 node classes".to_owned());
        }
        let bytes = |values: &[usize]| {
            values
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let pad = |mut values: Vec<usize>| {
            values.resize(rows, 0);
            bytes(&values)
        };
        writeln!(
            out,
            "/// The number of layout classes, up to a power of two, so that a masked\n\
             /// class needs no bounds check.\n\
             pub(super) const CLASSES: usize = {rows};\n"
        )
        .unwrap();
        let classes = self.by_kind(|layout| self.class(&layout.slots))?;
        writeln!(
            out,
            "/// The class of each kind.\n\
             pub(super) static CLASS: [u8; {}] = [{}];\n",
            classes.len(),
            bytes(&classes)
        )
        .unwrap();
        writeln!(
            out,
            "/// The number of slots of each class.\n\
             pub(super) static SLOTS: [u8; CLASSES] = [{}];\n",
            pad(self.classes.iter().map(Vec::len).collect())
        )
        .unwrap();
        writeln!(
            out,
            "/// The number of slots that a factory function sets. They are the first.\n\
             pub(super) static PARAMS: [u8; CLASSES] = [{}];\n",
            pad(self.params.clone())
        )
        .unwrap();
        let mut walks: Vec<String> = self
            .classes
            .iter()
            .map(|class| {
                let walk = class.iter().enumerate().fold(0u64, |walk, (i, field)| {
                    walk | u64::from(field.hook) << (4 * i)
                });
                format!("{walk:#x}")
            })
            .collect();
        walks.resize(rows, "0".to_owned());
        writeln!(
            out,
            "/// The visited children of each class: 4 bits for each slot, from the low end\n\
             /// (`visitor::hook`). 0 is the end.\n\
             pub(super) static WALK: [u64; CLASSES] = [{}];\n",
            walks.join(", ")
        )
        .unwrap();
        let required = self.by_kind(|layout| layout.required)?;
        writeln!(
            out,
            "/// The children of each kind that a visit must not remove: bit `i` for slot\n\
             /// `i` (Go `requiredChild`). For a JSDoc parameter tag these are the slots of\n\
             /// `NAME_FIRST`.\n\
             pub(super) static REQUIRED: [u16; {}] = [{}];\n",
            required.len(),
            bytes(&required)
        )
        .unwrap();
        if let Some(layout) = self.nodes.get("JSDocParameterOrPropertyTag") {
            writeln!(
                out,
                "/// The classes of a JSDoc parameter or property tag: `IsNameFirst`, or not.\n\
                 pub(super) const NAME_FIRST: u8 = {};\n\
                 pub(super) const TYPE_FIRST: u8 = {};\n",
                self.class(&layout.slots),
                self.type_first
            )
            .unwrap();
        }
        writeln!(out, "impl NodeBits {{").unwrap();
        for (i, name) in BITS.iter().enumerate() {
            writeln!(
                out,
                "    pub(super) const {}: Self = Self({});",
                super::upper_snake_case(name),
                1 << i
            )
            .unwrap();
        }
        writeln!(out, "}}\n").unwrap();
        Ok(())
    }

    fn write_accessors(&self, out: &mut String) {
        // Accessor -> Go name, type, and the offset in each class.
        let mut fields: BTreeMap<String, (&str, Storage, BTreeMap<usize, usize>)> = BTreeMap::new();
        for (class, slots) in self.classes.iter().enumerate() {
            let is_tag = slots
                .get(1..3)
                .is_some_and(|pair| pair.iter().any(|field| field.name == "TypeExpression"))
                && (class == self.type_first
                    || self
                        .nodes
                        .get("JSDocParameterOrPropertyTag")
                        .is_some_and(|tag| tag.slots == *slots));
            for (i, field) in slots.iter().enumerate() {
                let mut names = vec![field.name.as_str()];
                // Go: `Node.Type` of a parameter tag is its type expression.
                if is_tag && field.name == "TypeExpression" {
                    names.push("Type");
                }
                for name in names {
                    fields
                        .entry(accessor_name(name, field.storage))
                        .or_insert((name, field.storage, BTreeMap::new()))
                        .2
                        .insert(class, HEADER + 4 * i);
                }
            }
        }
        let mut rows = String::new();
        let mut methods = String::new();
        let mut setters = String::new();
        for (getter, (name, storage, offsets)) in &fields {
            let ty = accessor_type(*storage);
            // A Go slice is in the memory as a list without a position.
            let (load, nodes) = match storage {
                Storage::Nodes => ("::<NodeList>", ".nodes()"),
                _ => ("", ""),
            };
            let (from, place) = if offsets.len() == 1 {
                let (class, offset) = offsets.iter().next().expect("one class");
                ("one", format!("{class}, {offset}"))
            } else {
                let row = getter.trim_end_matches('_').to_uppercase();
                let rows_len = self.classes.len().next_power_of_two();
                let mut values = vec![0; rows_len];
                for (&class, &offset) in offsets {
                    values[class] = offset;
                }
                let values: Vec<_> = values.iter().map(usize::to_string).collect();
                writeln!(
                    rows,
                    "pub(super) static {row}: [u8; CLASSES] = [{}];",
                    values.join(", ")
                )
                .unwrap();
                ("row", format!("&{row}"))
            };
            // Threads write this field at any time: `ast/facts.rs` has the
            // access.
            if *name == "facts" {
                continue;
            }
            writeln!(
                methods,
                "    #[inline]\n    pub fn {getter}(self) -> {ty} {{\n        self.{from}{load}({place}){nodes}\n    }}"
            )
            .unwrap();
            if SETTERS.contains(name) && *storage != Storage::Type {
                let getter = getter.trim_end_matches('_').trim_start_matches("own_");
                // Go `SetModifiers` has no case for the other kinds. The
                // other setters of Go panic.
                let guard = match getter {
                    "modifiers" => {
                        "        if MODIFIERS[self.class()] == 0 && !self.is_nil() {\n            return;\n        }\n"
                    }
                    _ => "",
                };
                writeln!(
                    setters,
                    "    pub fn set_{getter}(self, value: {ty}) {{\n{guard}        self.set_{from}({place}, value);\n    }}"
                )
                .unwrap();
            }
        }
        for name in BITS {
            writeln!(
                methods,
                "    #[inline]\n    pub fn {}(self) -> bool {{\n        self.has_bit(NodeBits::{})\n    }}",
                bit_getter(name),
                super::upper_snake_case(name)
            )
            .unwrap();
        }
        writeln!(
            out,
            "// The byte offset of a field in each class. 0: the class does not have it.\n{rows}"
        )
        .unwrap();
        writeln!(
            out,
            "/// The fields of Go. A node without the field gives nil, or zero. A setter\n\
             /// of a field that the node does not have panics, but `set_modifiers` does\n\
             /// nothing, as in Go.\n\
             impl Node {{\n{methods}\n{setters}}}\n"
        )
        .unwrap();
    }

    fn write_factory(&self, out: &mut String) -> Result<(), String> {
        writeln!(
            out,
            "/// Go `New*` and `Update*`. Each function takes the fields in Go's order.\n\
             #[allow(clippy::too_many_arguments)]\nimpl NodeFactory {{"
        )
        .unwrap();
        for (name, node) in &self.schema.nodes.definitions {
            if node.hand_written || node.hand_written_visitor {
                continue;
            }
            self.write_new(out, name, node)?;
            self.write_update(out, name, node);
        }
        writeln!(out, "}}").unwrap();
        Ok(())
    }

    /// Whether `new_*` and `update_*` have the parameter `flags`.
    fn has_flags(node: &NodeDef) -> bool {
        node.members.iter().any(|member| member.name == "Flags")
    }

    fn write_new(&self, out: &mut String, name: &str, node: &NodeDef) -> Result<(), String> {
        let layout = &self.nodes[name];
        let function = snake_case(&rust_type_name(name));
        let has_kind = node.members.iter().any(|member| member.name == "Kind");
        let mut params = Vec::new();
        if has_kind {
            params.push("kind: SyntaxKind".to_owned());
        }
        for field in &layout.members {
            params.push(format!(
                "{}: {}",
                param_name(&field.name),
                param_type(field)
            ));
        }
        if Self::has_flags(node) {
            params.push("flags: NodeFlags".to_owned());
        }
        let kind = if has_kind {
            "kind".to_owned()
        } else {
            format!("K::{}", rust_type_name(&self.kinds(name, node)?[0]))
        };
        let slots: Vec<_> = layout.slots[..layout.params]
            .iter()
            .map(|field| slot_value(name, field))
            .collect();
        let is_text = layout
            .slots
            .iter()
            .any(|field| matches!(field.storage, Storage::Name | Storage::Text));
        let slots = slots.join(", ");
        let make = match (Self::has_flags(node), bits_value(layout)) {
            // Go: `node.Flags = flags`, after the `OnCreate` hook.
            (true, _) if name == "VariableDeclarationList" => format!(
                "let node = self.make({kind}, &[{slots}]);\n        node.set_flags(flags);\n        node"
            ),
            // Go: `node.Flags |= flags & NodeFlagsOptionalChain`.
            (true, _) => format!(
                "self.make_with({kind}, NodeBits::NONE, flags & NodeFlags::OPTIONAL_CHAIN, &[{slots}])"
            ),
            (false, Some(bits)) => {
                format!("self.make_with({kind}, {bits}, NodeFlags::NONE, &[{slots}])")
            }
            (false, None) => format!("self.make({kind}, &[{slots}])"),
        };
        writeln!(
            out,
            "    pub fn new_{function}(&self{}{}) -> Node {{\n        {}{}{make}\n    }}",
            if params.is_empty() { "" } else { ", " },
            params.join(", "),
            if is_text {
                "self.count_text();\n        "
            } else {
                ""
            },
            default_token(name),
        )
        .unwrap();
        Ok(())
    }

    fn write_update(&self, out: &mut String, name: &str, node: &NodeDef) {
        let layout = &self.nodes[name];
        // Go has no `Update*` for a node without children.
        if !layout.slots.iter().any(|field| field.hook != 0) {
            return;
        }
        let function = snake_case(&rust_type_name(name));
        let mut params = vec!["node: Node".to_owned()];
        for field in &layout.members {
            params.push(format!(
                "{}: {}",
                param_name(&field.name),
                update_type(field)
            ));
        }
        if Self::has_flags(node) {
            params.push("flags: NodeFlags".to_owned());
        }
        let text = layout
            .slots
            .iter()
            .find(|field| field.storage == Storage::Text);
        let slots: Vec<_> = layout.slots[..layout.params]
            .iter()
            .map(|field| match field.storage {
                // Go compares the text and the slice, so the old object stays
                // when it is equal.
                Storage::Text => "self.same_text(node, text)".to_owned(),
                Storage::Nodes => {
                    format!("self.same_raw_list(node, {})", param_name(&field.name))
                }
                _ => slot_value(name, field),
            })
            .collect();
        let slots = slots.join(", ");
        let update = match (Self::has_flags(node), bits_value(layout)) {
            _ if text.is_some() => format!("self.update_text(node, &[{slots}])"),
            (true, _) => format!("self.update_with(node, NodeBits::NONE, flags, &[{slots}])"),
            (false, Some(bits)) => {
                format!("self.update_with(node, {bits}, node.flags(), &[{slots}])")
            }
            (false, None) => format!("self.update(node, &[{slots}])"),
        };
        writeln!(
            out,
            "    pub fn update_{function}(&self, {}) -> Node {{\n        {}{update}\n    }}",
            params.join(", "),
            default_token(name),
        )
        .unwrap();
    }
}

/// The statement that makes the arrow of a function without one. Go's
/// generator has this default too.
fn default_token(name: &str) -> &'static str {
    if name != "ArrowFunction" {
        return "";
    }
    "let equals_greater_than_token = if equals_greater_than_token.is_nil() {
            self.new_token(K::EqualsGreaterThanToken)
        } else {
            equals_greater_than_token
        };
        "
}

fn add_class(classes: &mut Vec<Vec<Field>>, params: &mut Vec<usize>, layout: &Layout) {
    if let Some(i) = classes.iter().position(|class| *class == layout.slots) {
        params[i] = params[i].max(layout.params);
    } else {
        classes.push(layout.slots.clone());
        params.push(layout.params);
    }
}

fn accessor_type(storage: Storage) -> &'static str {
    match storage {
        Storage::Node => "Node",
        Storage::NodeList => "NodeList",
        Storage::Nodes => "NodeSlice",
        Storage::ModifierList => "ModifierList",
        Storage::Name => "Name",
        Storage::Text => "Str",
        Storage::Kind => "SyntaxKind",
        Storage::TokenFlags => "TokenFlags",
        Storage::Type => "TypeId",
        Storage::Symbol => "SymbolId",
        Storage::SymbolTable => "SymbolTable",
        Storage::FlowNode => "FlowNodeId",
        Storage::Facts => "SubtreeFacts",
        Storage::Bool => "bool",
    }
}

/// The name of the accessor of a field. Some of them only serve a function of
/// `ast/node.rs` that has the name of the field.
fn accessor_name(name: &str, storage: Storage) -> String {
    match (name, storage) {
        ("Parameters", _) => "parameter_list".to_owned(),
        ("Arguments", _) => "argument_list".to_owned(),
        ("TypeArguments", _) => "type_argument_list".to_owned(),
        ("TypeParameters", _) => "type_parameter_list".to_owned(),
        ("Members", _) => "member_list".to_owned(),
        ("Statements", _) => "statement_list".to_owned(),
        ("Properties", _) => "property_list".to_owned(),
        ("Elements", _) => "element_list".to_owned(),
        ("Attributes", Storage::NodeList) => "attribute_list".to_owned(),
        ("Children", Storage::Nodes) => "syntax_children".to_owned(),
        ("Type", Storage::Type) => "synthetic_type".to_owned(),
        ("Text" | "text", Storage::Name) => "name_text".to_owned(),
        ("Text" | "text", Storage::Text) => "literal_text".to_owned(),
        ("RawText", _) => "raw_text_str".to_owned(),
        ("facts", _) => "known_facts".to_owned(),
        // Kinds without a field of this name have a rule too.
        ("QuestionToken", _) => "own_question_token".to_owned(),
        ("Type", _) => "type_".to_owned(),
        _ => snake_case(&rust_type_name(name)),
    }
}

fn bit_getter(name: &str) -> String {
    match name {
        // An import clause has it as a phase modifier.
        "IsTypeOnly" => "has_type_only_bit".to_owned(),
        _ => snake_case(name),
    }
}

fn param_name(name: &str) -> String {
    match name {
        "Type" => "type_node".to_owned(),
        "JSDocPropertyTags" => "jsdoc_property_tags".to_owned(),
        _ => snake_case(&rust_type_name(name)),
    }
}

fn param_type(field: &Field) -> &'static str {
    match field.storage {
        Storage::Node => "Node",
        Storage::NodeList => "NodeList",
        Storage::ModifierList => "ModifierList",
        Storage::Nodes => "&[Node]",
        Storage::Name | Storage::Text => "impl AsRef<str>",
        Storage::Kind => "SyntaxKind",
        Storage::TokenFlags => "TokenFlags",
        Storage::Type => "TypeId",
        Storage::Bool => "bool",
        Storage::Symbol | Storage::SymbolTable | Storage::FlowNode | Storage::Facts => {
            unreachable!("not a parameter")
        }
    }
}

fn update_type(field: &Field) -> &'static str {
    match field.storage {
        Storage::Text => "&str",
        _ => param_type(field),
    }
}

/// The word that a factory function stores for a parameter.
fn slot_value(node: &str, field: &Field) -> String {
    let name = param_name(&field.name);
    match field.storage {
        Storage::Nodes => format!("self.raw_list({name})"),
        Storage::Name => format!("Name::from({name}.as_ref()).id()"),
        Storage::Text => format!("self.text({name}.as_ref())"),
        Storage::Kind => format!("u32::from({name}.0)"),
        Storage::TokenFlags => {
            let mask = match node {
                "StringLiteral" => "STRING_LITERAL_FLAGS",
                "NumericLiteral" | "BigIntLiteral" => "NUMERIC_LITERAL_FLAGS",
                "RegularExpressionLiteral" => "REGULAR_EXPRESSION_LITERAL_FLAGS",
                _ => "TEMPLATE_LITERAL_LIKE_FLAGS",
            };
            format!("token_flags_word({name} & TokenFlags::{mask})")
        }
        _ => format!("{name}.bits()"),
    }
}

/// The bits of the header that a factory function sets.
fn bits_value(layout: &Layout) -> Option<String> {
    let field = layout
        .members
        .iter()
        .find(|field| field.storage == Storage::Bool)?;
    Some(format!(
        "NodeBits::{}.when({})",
        super::upper_snake_case(&field.name),
        param_name(&field.name)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = include_str!("../spec/ast.json");

    fn schema() -> Schema {
        serde_json::from_str(SPEC).expect("the spec of the repo")
    }

    /// The bodies of the Go functions, by `Receiver.Name`.
    fn go_functions(source: &str) -> BTreeMap<String, String> {
        let mut functions = BTreeMap::new();
        for part in source.split("\nfunc ").skip(1) {
            let body = part.split("\n}\n").next().unwrap_or(part);
            let Some((receiver, rest)) = body.strip_prefix('(').and_then(|b| b.split_once(") "))
            else {
                continue;
            };
            let ty = receiver.rsplit(['*', ' ']).next().unwrap_or(receiver);
            let name = rest.split('(').next().unwrap_or(rest);
            functions.insert(format!("{ty}.{name}"), rest.to_owned());
        }
        functions
    }

    /// Each `before node.Field` of `text`: the word before and the field.
    fn reads(text: &str) -> Vec<(String, String)> {
        let text = text.replace("node.Modifiers()", "node.modifiers");
        let parts: Vec<_> = text.split("node.").collect();
        parts
            .windows(2)
            .map(|pair| {
                let word = pair[0]
                    .trim_end_matches(['(', ' '])
                    .trim_end_matches("(v,")
                    .rsplit(|c: char| !c.is_alphanumeric() && c != '.')
                    .next()
                    .unwrap_or("");
                let field: String = pair[1]
                    .chars()
                    .take_while(|c| c.is_alphanumeric())
                    .collect();
                (word.to_owned(), field)
            })
            .filter(|(_, field)| field != "AsNode" && field != "Kind" && field != "Flags")
            .collect()
    }

    /// The structs that the Go struct `name` embeds.
    fn go_bases<'a>(source: &'a str, name: &str) -> Vec<&'a str> {
        source
            .split_once(&format!("\ntype {name} struct {{\n"))
            .map_or("", |(_, body)| body)
            .lines()
            .take_while(|line| *line != "}")
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.contains(' '))
            .collect()
    }

    /// `direct` and the bases of each base in it.
    fn all_bases<'a>(
        direct: Vec<&'a str>,
        bases_of: &dyn Fn(&str) -> Vec<&'a str>,
    ) -> BTreeSet<&'a str> {
        let mut all = BTreeSet::new();
        let mut open = direct;
        while let Some(base) = open.pop() {
            if all.insert(base) {
                open.extend(bases_of(base));
            }
        }
        all
    }

    /// The body of a Go `VisitEachChild` without `requiredChild`, and the
    /// fields that this function gets.
    fn visits(body: &str) -> (Vec<(String, String)>, Vec<String>) {
        let mut plain = String::new();
        let mut required = Vec::new();
        for part in body.split("requiredChild(") {
            if plain.is_empty() {
                plain.push_str(part);
                continue;
            }
            // `node.X, v.visitNode(node.X))`: the visit is after the comma.
            let (field, visit) = part.split_once(", ").expect("two arguments");
            if let Some(field) = field.strip_prefix("node.") {
                required.push(field.trim_end_matches("()").to_owned());
            }
            plain.push_str(visit);
        }
        (reads(&plain), required)
    }

    /// Compares the descriptions and the layouts with the generated Go code:
    /// the bases of each node, the order of `ForEachChild`, the hooks and the
    /// required children of `VisitEachChild`, and the fields that `New*`,
    /// `Update*` and `Clone` use. It needs the Go checkout `TS_GO_REPO`, as in
    /// CI.
    #[test]
    fn layouts_follow_go() {
        let Some(repo) = std::env::var_os("TS_GO_REPO") else {
            return;
        };
        let path = std::path::Path::new(&repo).join("internal/ast/ast_generated.go");
        let source = std::fs::read_to_string(path).expect("the Go file");
        let functions = go_functions(&source);
        let schema = schema();
        let layouts = Layouts::new(&schema).expect("layouts");
        let mut compared = 0;
        for (name, node) in &schema.nodes.definitions {
            if node.hand_written || node.hand_written_visitor {
                continue;
            }
            let direct = node.extends.iter().map(String::as_str).collect();
            let bases = all_bases(direct, &|base| {
                let base = schema.bases.get(base).expect("a base");
                base.extends.iter().map(String::as_str).collect()
            });
            let go = all_bases(go_bases(&source, name), &|base| go_bases(&source, base));
            assert_eq!(bases, go, "the bases of {name}");
            let layout = &layouts.nodes[name.as_str()];
            let names = |fields: &[Field]| -> Vec<String> {
                fields.iter().map(|field| field.name.clone()).collect()
            };
            let words = |list: Vec<(String, String)>| -> Vec<String> {
                list.into_iter().map(|(_, field)| field).collect()
            };
            let members = names(&layout.members);

            let new = &functions[&format!("NodeFactory.New{name}")];
            let set: Vec<String> = new
                .lines()
                .filter_map(|line| line.trim().strip_prefix("data."))
                .map(|line| line.split(' ').next().unwrap_or(line).to_owned())
                .collect();
            assert_eq!(set, members, "New{name}");
            let clone = &functions[&format!("{name}.Clone")];
            let clone = clone.split("node.AsNode()").next().unwrap_or(clone);
            assert_eq!(words(reads(clone)), members, "Clone of {name}");

            let visited: Vec<&Field> = layout.slots.iter().filter(|f| f.hook != 0).collect();
            let Some(for_each) = functions.get(&format!("{name}.ForEachChild")) else {
                assert!(visited.is_empty(), "{name} has children");
                continue;
            };
            let expected: Vec<_> = visited
                .iter()
                .map(|field| {
                    let function = match field.storage {
                        Storage::NodeList => "visitNodeList",
                        Storage::ModifierList => "visitModifiers",
                        Storage::Nodes => "visitNodes",
                        _ => "visit",
                    };
                    (function.to_owned(), field.name.clone())
                })
                .collect();
            assert_eq!(reads(for_each), expected, "ForEachChild of {name}");

            let visit_each = &functions[&format!("{name}.VisitEachChild")];
            let expected: Vec<_> = layout
                .members
                .iter()
                .map(|field| {
                    let hook = match HOOKS.iter().find(|(_, code)| *code == field.hook) {
                        Some(("slice", _)) => "core.SameMap".to_owned(),
                        Some((hook, _)) => {
                            format!("v.visit{}{}", hook[..1].to_uppercase(), &hook[1..])
                        }
                        None => String::new(),
                    };
                    (hook, field.name.clone())
                })
                .collect();
            let (visits, go_required) = visits(visit_each);
            assert_eq!(visits, expected, "VisitEachChild of {name}");
            let required: BTreeSet<_> = visited
                .iter()
                .enumerate()
                .filter(|(i, _)| layout.required >> i & 1 != 0)
                .map(|(_, field)| field.name.clone())
                .collect();
            let go_required = go_required.into_iter().collect();
            assert_eq!(required, go_required, "the required children of {name}");

            let update = &functions[&format!("NodeFactory.Update{name}")];
            let compare = update.lines().nth(1).unwrap_or("");
            assert_eq!(words(reads(compare)), members, "Update{name}");
            compared += 1;
        }
        assert!(compared > 150, "compared {compared} definitions");
    }

    /// Masked class numbers, and a walk code that fits, need these limits.
    #[test]
    fn tables_have_small_sizes() {
        let schema = schema();
        let layouts = Layouts::new(&schema).expect("layouts");
        assert!(layouts.classes.len() <= 128, "{}", layouts.classes.len());
        assert!(layouts.classes[0].is_empty());
        for (name, layout) in &layouts.nodes {
            let hooks: Vec<_> = layout.slots.iter().map(|field| field.hook).collect();
            let visited = hooks.iter().take_while(|&&hook| hook != 0).count();
            assert!(visited <= 16, "{name} has {visited} children");
            assert!(hooks[visited..].iter().all(|&hook| hook == 0), "{name}");
            assert!(visited <= layout.params, "{name}");
        }
    }
}
