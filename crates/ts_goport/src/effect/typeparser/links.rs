//! What the type parser keeps on the checker (Go `EffectLinks`, `Cached`).
//!
//! PORT: Go has a map for each kind of answer. Here one table maps a
//! [`LinkKey`] (what is asked, about what) to one number: a handle, a flag or a
//! small number. The answers for nearly every node of a file are in node
//! tables. A kept nil is 0, and is not the same as no entry.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::list::Word;

/// What an entry of a [`LinkTable`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topic {
    // A parsed call or function.
    EffectGen,
    EffectFn,
    PipeCall,
    Opportunity,
    // The flows of a file, with and without the ones of `Effect.fn`.
    Flows,
    FlowsOfCalls,
    // The generator function of this body.
    Generator,
    // The Effect types in a type.
    Parsed,
    // The packages that declare the symbol, and: it is this export of a module.
    Packages,
    Export,
    // The signature has a form for `pipe`, for its first, its second or its
    // last parameter.
    PipesFirst,
    PipesSecond,
    PipesLast,
    // The name of the package of a file, and of the file as a module of it.
    PackageName,
    ModuleName,
    // The Effect version of the program.
    Version,
    // The declared stability tag of a symbol, a raw signature or a declaration.
    TagOfSymbol,
    TagOfSignature,
    TagOfDeclaration,
    // A stability surface. A type that is only mentioned has a smaller surface
    // than a type that the export shows itself (Go `apiStabilityInspection`).
    Symbol,
    Type,
    ExpandedType,
    Members,
    ExpandedMembers,
    Signature,
    // What is looked at now, against cycles.
    Alias,
    Conditional,
    Declaration,
    Visit,
    Argument,
    ArgumentNode,
    Application,
    Structure,
    // One step of a substitution frame.
    ByOwner,
    ByMapper,
    ByArgument,
    BySignature,
    // The checker can answer this without unbounded work.
    SafeSymbolType,
    SafeSignatures,
    SafeAnnotation,
    SafeDeclaredType,
    SafeReturnType,
    SafeBaseTypes,
    SafeMembers,
    // The checker was asked for this, which can resolve more types.
    ReadDeclaredType,
    ReadSignatures,
    ReadMembers,
    ReadAnnotation,
    // Facts of a stability session.
    SymbolOfName,
    OptionalTagged,
    Arguments,
    HasBoundTypes,
    BoundType,
}

/// A symbol, type, signature or node, and what it is asked for or in: another
/// one, or a small number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkKey {
    pub topic: Topic,
    pub id: u32,
    pub within: u32,
}

impl LinkKey {
    pub fn new(topic: Topic, id: impl Word, within: impl Word) -> Self {
        LinkKey {
            topic,
            id: id.to_bits(),
            within: within.to_bits(),
        }
    }
}

pub type LinkTable = FxHashMap<LinkKey, u32>;

/// Go `EffectLinks`. It is on the checker, so every type parser of one checker
/// shares it.
#[derive(Default)]
pub struct EffectLinks {
    /// The answers about the program, its files and its declarations.
    pub program: LinkTable,
    pub table: LinkTable,
    pub type_at_location: LinkStore<TypeId>,
    pub reference_symbol: LinkStore<SymbolId>,
    pub(super) effect_context: LinkStore<EffectContext>,
    /// The declared stability tags, with the numbers from 1; 0 is no tag.
    pub tags: Vec<ApiStabilityDependency>,
    pub packages: Option<Rc<[DiscoveredPackage]>>,
}

impl EffectLinks {
    /// The answers of the kind of `topic`.
    pub fn table_of(&mut self, topic: Topic) -> &mut LinkTable {
        match topic {
            Topic::PackageName | Topic::ModuleName | Topic::Version | Topic::TagOfDeclaration => {
                &mut self.program
            }
            _ => &mut self.table,
        }
    }

    /// Keeps only what is the same for each file that is checked.
    pub fn forget_file(&mut self) {
        self.table.clear();
        self.type_at_location = LinkStore::default();
        self.reference_symbol = LinkStore::default();
        self.effect_context = LinkStore::default();
    }
}

impl TypeParser<'_> {
    /// Go `tp.links`.
    pub fn links(&mut self) -> &mut EffectLinks {
        self.checker.effect_links.get_or_insert_default()
    }

    /// Go `Cached(&tp.links.X, key, compute)`: the answer that is kept, or the
    /// one of `compute`, which is kept then. `compute` may use the type parser.
    pub fn kept(&mut self, key: LinkKey, compute: &mut dyn FnMut(&mut Self) -> u32) -> u32 {
        if let Some(&kept) = self.links().table_of(key.topic).get(&key) {
            return kept;
        }
        let answer = compute(self);
        self.links().table_of(key.topic).insert(key, answer);
        answer
    }

    /// `kept` for something that can be absent.
    pub fn kept_some<T: Word>(
        &mut self,
        key: LinkKey,
        compute: &mut dyn FnMut(&mut Self) -> Option<T>,
    ) -> Option<T> {
        let kept = self.kept(key, &mut |tp| compute(tp).map_or(0, Word::to_bits));
        (kept != 0).then(|| T::from_bits(kept))
    }
}

// PORT: no Go counterpart. The tables keep Go's `Cached` meaning: a nil result
// is cached, and an absent key is not.
