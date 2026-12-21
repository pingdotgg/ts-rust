//! Port of Go `ls/api.go`.

use crate::ls::prelude::*;

impl LanguageService {
    // Go: ls/api.go:33 GetSymbolAtLocation
    pub fn get_symbol_at_location(&self, ctx: &Context, node: Node) -> SymbolId {
        let program = self.get_program();
        let (checker, _done) =
            ls_program::get_type_checker_for_file(program, ctx, get_source_file_of_node(node));
        let c = &mut *checker.borrow_mut();
        c.get_symbol_at_location_exported(node)
    }

    // Go: ls/api.go:40 GetTypeOfSymbol
    pub fn get_type_of_symbol(&self, ctx: &Context, symbol: SymbolId) -> TypeId {
        let program = self.get_program();
        let (checker, _done) = ls_program::get_type_checker(program, ctx);
        let c = &mut *checker.borrow_mut();
        c.get_type_of_symbol_at_location(symbol, Node::NIL)
    }
}
