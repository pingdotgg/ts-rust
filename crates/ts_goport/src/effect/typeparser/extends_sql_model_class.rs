// Go: internal/typeparser/extends_sql_model_class.go

use crate::effect::typeparser::*;
use crate::prelude::*;

/// SqlModelClassResult holds the parsed result of a class extending Model.Class.
#[derive(Clone, Debug)]
pub struct SqlModelClassResult {
    /// The class name identifier
    pub class_name: Node,
    /// The Self type argument node (first type arg of the inner call)
    pub self_type_node: Node,
}

impl TypeParser<'_> {
    // Go: typeparser/extends_sql_model_class.go ExtendsEffectSqlModelClass
    /// ExtendsEffectSqlModelClass checks if a class declaration extends Model.Class<Self>(...)({...}).
    /// It detects the double-call pattern:
    ///
    /// ```text
    /// class X extends Model.Class<X>("name")({}) {}
    /// ```
    ///
    /// where the ExpressionWithTypeArguments.expression is a CallExpression (outer call)
    /// whose own .expression is also a CallExpression (inner call) with type arguments,
    /// and the inner call resolves to @effect/sql Model.Class.
    pub fn extends_effect_sql_model_class(
        &mut self,
        class_node: Node,
    ) -> Option<Rc<SqlModelClassResult>> {
        if class_node.is_nil() {
            return None;
        }

        cached!(
            self,
            extends_effect_sql_model_class,
            class_node,
            'compute: {
                if class_node.name().is_nil() {
                    break 'compute None;
                }

                let heritage_elements = get_extends_heritage_clause_elements(class_node);
                if heritage_elements.is_empty() {
                    break 'compute None;
                }

                for element in heritage_elements {
                    if element.is_nil() {
                        continue;
                    }

                    if element.is_nil() || element.expression().is_nil() {
                        continue;
                    }

                    let outer_call_node = element.expression();
                    if !is_call_expression(outer_call_node) {
                        continue;
                    }
                    if outer_call_node.is_nil() {
                        continue;
                    }

                    let inner_call_node = outer_call_node.expression();
                    if inner_call_node.is_nil() || !is_call_expression(inner_call_node) {
                        continue;
                    }
                    if inner_call_node.is_nil() {
                        continue;
                    }

                    let inner_type_arguments = inner_call_node.type_argument_list();
                    if inner_type_arguments.is_nil() || inner_type_arguments.nodes().is_empty() {
                        continue;
                    }

                    if inner_call_node.expression().is_nil() {
                        continue;
                    }
                    if !self.is_node_reference_to_effect_sql_model_module_api(
                        inner_call_node.expression(),
                        member!("Class"),
                    ) {
                        continue;
                    }

                    break 'compute Some(Rc::new(SqlModelClassResult {
                        class_name: class_node.name(),
                        self_type_node: inner_type_arguments.nodes().get(0),
                    }));
                }

                None
            }
        )
    }
}
