//! The global types and symbols that the checker looks up when it needs them
//! for the first time (Go: checker/checker.go:1028 to 1140, 1187 to 1220 and
//! 1295 to 1330).
//!
//! PORT: Go `core.Memoize` makes a func field for each of them. Here each one
//! is a method, and its value is a fact in `LazyGlobals`.

use crate::diagnostics::Message;
use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::heap::{EMPTY, NIL};
use goport_cell::list::{List, Word};

/// `name: type = lookup(arguments)`: the method `name` gives the value of
/// `lookup(arguments)`, which it calls once.
macro_rules! lazy_globals {
    ($($(#[$meta:meta])* $name:ident: $value:ty = $lookup:ident($($argument:expr),*);)*) => {
        #[allow(non_camel_case_types)]
        enum Place {
            $($name,)*
            Count,
        }

        goport_cell::heap_struct! {
            /// The values that are known.
            pub struct LazyGlobals : (4 * Place::Count as usize)
                [$($name: $value = 4 * Place::$name as usize;)*]
            {}
        }

        impl Checker {
            $(
                $(#[$meta])*
                pub fn $name(&mut self) -> $value {
                    self.lazy_global(self.lazy_globals.$name(), |c| c.$lookup($($argument),*))
                }
            )*
        }
    };
}

lazy_globals! {
    get_global_es_symbol_type: TypeId = get_global_type("Symbol", 0, false);
    get_global_big_int_type: TypeId = get_global_type("BigInt", 0, false);
    get_global_import_meta_type: TypeId = get_global_type("ImportMeta", 0, true);
    get_global_import_attributes_type: TypeId = get_global_type("ImportAttributes", 0, false);
    get_global_import_attributes_type_checked: TypeId =
        get_global_type("ImportAttributes", 0, true);
    get_global_non_nullable_type_alias_or_nil: SymbolId =
        get_global_type_alias_symbol("NonNullable", 1, false);
    get_global_extract_symbol: SymbolId = get_global_type_alias_symbol("Extract", 2, true);
    get_global_disposable_type: TypeId = get_global_type("Disposable", 0, true);
    get_global_async_disposable_type: TypeId = get_global_type("AsyncDisposable", 0, true);
    get_global_awaited_symbol: SymbolId = get_global_type_alias_symbol("Awaited", 1, true);
    get_global_awaited_symbol_or_nil: SymbolId = get_global_type_alias_symbol("Awaited", 1, false);
    get_global_na_n_symbol_or_nil: SymbolId = get_global_symbol("NaN", SymbolFlags::VALUE, None);
    get_global_record_symbol: SymbolId = get_global_type_alias_symbol("Record", 2, true);
    get_global_template_strings_array_type: TypeId =
        get_global_type("TemplateStringsArray", 0, true);
    get_global_es_symbol_constructor_symbol_or_nil: SymbolId =
        get_global_symbol("Symbol", SymbolFlags::VALUE, None);
    get_global_es_symbol_constructor_type_symbol_or_nil: SymbolId =
        get_global_symbol("SymbolConstructor", SymbolFlags::TYPE, None);
    get_global_import_call_options_type: TypeId = get_global_type("ImportCallOptions", 0, false);
    get_global_import_call_options_type_checked: TypeId =
        get_global_type("ImportCallOptions", 0, true);
    get_global_promise_type: TypeId = get_global_type("Promise", 1, false);
    get_global_promise_type_checked: TypeId = get_global_type("Promise", 1, true);
    get_global_promise_like_type: TypeId = get_global_type("PromiseLike", 1, true);
    // ts#63915, Go N' checker.go:1095
    get_global_abstract_module_source_type: TypeId =
        get_global_type("AbstractModuleSource", 0, true);
    get_global_promise_constructor_symbol: SymbolId =
        get_global_symbol("Promise", SymbolFlags::VALUE, Some(diag::Cannot_find_global_value_0));
    get_global_promise_constructor_symbol_or_nil: SymbolId =
        get_global_symbol("Promise", SymbolFlags::VALUE, None);
    get_global_omit_symbol: SymbolId = get_global_type_alias_symbol("Omit", 2, true);
    get_global_no_infer_symbol_or_nil: SymbolId = get_global_type_alias_symbol("NoInfer", 1, false);
    get_global_iterator_type: TypeId = get_global_type("Iterator", 3, false);
    get_global_iterable_type: TypeId = get_global_type("Iterable", 3, false);
    get_global_iterable_type_checked: TypeId = get_global_type("Iterable", 3, true);
    get_global_iterable_iterator_type: TypeId = get_global_type("IterableIterator", 3, false);
    get_global_iterable_iterator_type_checked: TypeId =
        get_global_type("IterableIterator", 3, true);
    get_global_iterator_object_type: TypeId = get_global_type("IteratorObject", 3, false);
    get_global_generator_type: TypeId = get_global_type("Generator", 3, false);
    get_global_async_iterator_type: TypeId = get_global_type("AsyncIterator", 3, false);
    get_global_async_iterable_type: TypeId = get_global_type("AsyncIterable", 3, false);
    get_global_async_iterable_type_checked: TypeId = get_global_type("AsyncIterable", 3, true);
    get_global_async_iterable_iterator_type: TypeId =
        get_global_type("AsyncIterableIterator", 3, false);
    get_global_async_iterable_iterator_type_checked: TypeId =
        get_global_type("AsyncIterableIterator", 3, true);
    get_global_async_iterator_object_type: TypeId =
        get_global_type("AsyncIteratorObject", 3, false);
    get_global_async_generator_type: TypeId = get_global_type("AsyncGenerator", 3, false);
    get_global_iterator_yield_result_type: TypeId =
        get_global_type("IteratorYieldResult", 1, false);
    get_global_iterator_return_result_type: TypeId =
        get_global_type("IteratorReturnResult", 1, false);
    get_global_typed_property_descriptor_type: TypeId =
        get_global_type("TypedPropertyDescriptor", 1, true);
    get_global_class_decorator_context_type: TypeId =
        get_global_type("ClassDecoratorContext", 1, true);
    get_global_class_method_decorator_context_type: TypeId =
        get_global_type("ClassMethodDecoratorContext", 2, true);
    get_global_class_getter_decorator_context_type: TypeId =
        get_global_type("ClassGetterDecoratorContext", 2, true);
    get_global_class_setter_decorator_context_type: TypeId =
        get_global_type("ClassSetterDecoratorContext", 2, true);
    get_global_class_accessor_decorator_context_type: TypeId =
        get_global_type("ClassAccessorDecoratorContext", 2, true);
    get_global_class_accessor_decorator_target_type: TypeId =
        get_global_type("ClassAccessorDecoratorTarget", 2, true);
    get_global_class_accessor_decorator_result_type: TypeId =
        get_global_type("ClassAccessorDecoratorResult", 2, true);
    get_global_class_field_decorator_context_type: TypeId =
        get_global_type("ClassFieldDecoratorContext", 2, true);
    get_global_builtin_iterator_types: List<TypeId> =
        get_global_types(&["ArrayIterator", "MapIterator", "SetIterator", "StringIterator"], 1);
    get_global_builtin_async_iterator_types: List<TypeId> =
        get_global_types(&["ReadableStreamAsyncIterator"], 1);
    // Go: checker/checker.go:25637 getGlobalImportMetaExpressionType
    get_global_import_meta_expression_type: TypeId = create_import_meta_expression_type();
}

impl Checker {
    #[inline(always)]
    fn lazy_global<T: Word>(&mut self, fact: Fact<T>, lookup: fn(&mut Self) -> T) -> T {
        let mut value = self.get(fact);
        if value.to_bits() == NIL {
            let frame = self.begin_fact(fact);
            value = lookup(self);
            // A symbol that does not exist. Nil says that nobody asked.
            if value.to_bits() == NIL {
                value = T::from_bits(EMPTY);
            }
            value = self.finish(frame, fact, value);
        }
        if value.to_bits() == EMPTY {
            value = T::from_bits(NIL);
        }
        value
    }

    // Go: checker/checker.go:1226 getGlobalTypesResolver
    fn get_global_types(&mut self, names: &[&str], arity: i32) -> List<TypeId> {
        let types: Vec<TypeId> = names
            .iter()
            .map(|name| self.get_global_type(name, arity, false /*reportErrors*/))
            .collect();
        self.list(&types)
    }
}

// Go: checker/checker.go:526 IterationTypesResolver
pub struct IterationTypesResolver {
    pub iterator_symbol_name: &'static str,
    pub get_global_iterator_type: fn(&mut Checker) -> TypeId,
    pub get_global_iterable_type: fn(&mut Checker) -> TypeId,
    pub get_global_iterable_type_checked: fn(&mut Checker) -> TypeId,
    pub get_global_iterable_iterator_type: fn(&mut Checker) -> TypeId,
    pub get_global_iterable_iterator_type_checked: fn(&mut Checker) -> TypeId,
    pub get_global_iterator_object_type: fn(&mut Checker) -> TypeId,
    pub get_global_generator_type: fn(&mut Checker) -> TypeId,
    pub get_global_builtin_iterator_types: fn(&mut Checker) -> List<TypeId>,
    pub resolve_iteration_type: fn(&mut Checker, TypeId, Node) -> TypeId,
    pub must_have_a_next_method_diagnostic: &'static Message,
    pub must_be_a_method_diagnostic: &'static Message,
    pub must_have_a_value_diagnostic: &'static Message,
}

// Go: checker/checker.go:1309 initializeIterationResolvers
pub static SYNC_ITERATION_TYPES_RESOLVER: IterationTypesResolver = IterationTypesResolver {
    iterator_symbol_name: "iterator",
    get_global_iterator_type: Checker::get_global_iterator_type,
    get_global_iterable_type: Checker::get_global_iterable_type,
    get_global_iterable_type_checked: Checker::get_global_iterable_type_checked,
    get_global_iterable_iterator_type: Checker::get_global_iterable_iterator_type,
    get_global_iterable_iterator_type_checked: Checker::get_global_iterable_iterator_type_checked,
    get_global_iterator_object_type: Checker::get_global_iterator_object_type,
    get_global_generator_type: Checker::get_global_generator_type,
    get_global_builtin_iterator_types: Checker::get_global_builtin_iterator_types,
    resolve_iteration_type: |_, t, _error_node| t,
    must_have_a_next_method_diagnostic: diag::An_iterator_must_have_a_next_method,
    must_be_a_method_diagnostic: diag::The_0_property_of_an_iterator_must_be_a_method,
    must_have_a_value_diagnostic:
        diag::The_type_returned_by_the_0_method_of_an_iterator_must_have_a_value_property,
};

pub static ASYNC_ITERATION_TYPES_RESOLVER: IterationTypesResolver = IterationTypesResolver {
    iterator_symbol_name: "asyncIterator",
    get_global_iterator_type: Checker::get_global_async_iterator_type,
    get_global_iterable_type: Checker::get_global_async_iterable_type,
    get_global_iterable_type_checked: Checker::get_global_async_iterable_type_checked,
    get_global_iterable_iterator_type: Checker::get_global_async_iterable_iterator_type,
    get_global_iterable_iterator_type_checked:
        Checker::get_global_async_iterable_iterator_type_checked,
    get_global_iterator_object_type: Checker::get_global_async_iterator_object_type,
    get_global_generator_type: Checker::get_global_async_generator_type,
    get_global_builtin_iterator_types: Checker::get_global_builtin_async_iterator_types,
    resolve_iteration_type: |c, t, error_node| {
        c.get_awaited_type_ex(
            t,
            error_node,
            Some(diag::Type_of_await_operand_must_either_be_a_valid_promise_or_must_not_contain_a_callable_then_member),
            args![],
        )
    },
    must_have_a_next_method_diagnostic: diag::An_async_iterator_must_have_a_next_method,
    must_be_a_method_diagnostic: diag::The_0_property_of_an_async_iterator_must_be_a_method,
    must_have_a_value_diagnostic: diag::The_type_returned_by_the_0_method_of_an_async_iterator_must_be_a_promise_for_a_type_with_a_value_property,
};
