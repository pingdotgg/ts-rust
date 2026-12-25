//! Port of Effect-TS/tsgo `internal/typeparser/identity_forwarder.go` at
//! `@effect/tsgo@0.76.2` (`5902600c`).

use crate::effect::typeparser::*;
use crate::prelude::*;

impl TypeParser<'_> {
    // Go: typeparser/identity_forwarder.go TypeParser.UnwrapIdentityForwarder
    /// The function that `node` only forwards its argument to, with the type
    /// arguments of that call and the parameter of `node`: `f` for `f`,
    /// `(x) => f(x)`, `(x) => pipe(x, f)` and `(x) => x.pipe(f)`. Another
    /// expression comes back as it is, without type arguments and a parameter.
    pub fn unwrap_identity_forwarder(&mut self, node: Node) -> (Node, NodeList, Node) {
        let node = skip_parentheses(node);
        match self.forwarded_step(node) {
            Some((step, parameter)) => {
                let target = skip_parentheses(step.callee());
                (target, step.type_arguments(), parameter)
            }
            None => (node, NodeList::NIL, Node::NIL),
        }
    }

    /// The only step in the body of the function `node`, when that is a flow
    /// from its only parameter.
    fn forwarded_step(&mut self, node: Node) -> Option<(Step, Node)> {
        let lazy = parse_lazy_expression(node, LazyExpressionFlags::NONE)?;
        let &[parameter] = &lazy.params[..] else {
            return None;
        };
        if !is_plain_parameter(parameter) {
            return None;
        }
        let symbol = self.get_symbol_at_location(parameter.name());
        if symbol.is_nil() {
            return None;
        }
        let flow = self.longest_piping_flow_at(lazy.expression, false)?;
        let &[step] = &flow.transformations()[..] else {
            return None;
        };
        let is_forwarded = step.args().is_empty() && self.refers_to(flow.subject_node(), symbol);
        is_forwarded.then_some((step, parameter))
    }
}
