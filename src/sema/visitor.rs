use crate::sema::ast::{Node, NodeKind};

pub trait AstVisitor {
    type Error;
    type Output: Default;

    fn visit(&mut self, node: &Node) -> Result<Self::Output, Self::Error> {
        default_visit(self, node)
    }
}

pub fn default_visit<V>(visitor: &mut V, node: &Node) -> Result<V::Output, V::Error>
where
    V: AstVisitor + ?Sized,
{
    match &node.kind {
        NodeKind::Nop
        | NodeKind::Param(_)
        | NodeKind::Break
        | NodeKind::Continue
        | NodeKind::Identifier(_)
        | NodeKind::IntLiteral(_)
        | NodeKind::BoolLiteral(_) => Ok(V::Output::default()),
        NodeKind::Seq { item, next } => {
            visitor.visit(item)?;
            visitor.visit(next)?;
            Ok(V::Output::default())
        }
        NodeKind::FuncDef(func) => {
            for param in &func.params {
                visitor.visit(param)?;
            }
            visitor.visit(func.body.as_ref())?;
            Ok(V::Output::default())
        }
        NodeKind::Decl(decl) => {
            visitor.visit(decl.init.as_ref())?;
            Ok(V::Output::default())
        }
        NodeKind::Block { item } => {
            visitor.visit(item)?;
            Ok(V::Output::default())
        }
        NodeKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            visitor.visit(condition)?;
            visitor.visit(then_branch)?;
            visitor.visit(else_branch)?;
            Ok(V::Output::default())
        }
        NodeKind::While { condition, body } => {
            visitor.visit(condition)?;
            visitor.visit(body)?;
            Ok(V::Output::default())
        }
        NodeKind::Return(expr) => {
            visitor.visit(expr)?;
            Ok(V::Output::default())
        }
        NodeKind::Unary { operand, .. } => {
            visitor.visit(operand)?;
            Ok(V::Output::default())
        }
        NodeKind::Binary { lhs, rhs, .. } => {
            visitor.visit(lhs)?;
            visitor.visit(rhs)?;
            Ok(V::Output::default())
        }
        NodeKind::Call { callee, args } => {
            visitor.visit(callee)?;
            for arg in args {
                visitor.visit(arg)?;
            }
            Ok(V::Output::default())
        }
        NodeKind::Index { base, index } => {
            visitor.visit(base)?;
            visitor.visit(index)?;
            Ok(V::Output::default())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::frontend::lexer::Lexer;
    use crate::frontend::parser::parse_comp_unit;
    use crate::sema::ast::{Node, NodeKind, lower_comp_unit};
    use crate::sema::visitor::{AstVisitor, default_visit};

    #[derive(Default)]
    struct CountVisitor;

    impl AstVisitor for CountVisitor {
        type Error = ();
        type Output = usize;

        fn visit(&mut self, node: &Node) -> Result<Self::Output, Self::Error> {
            match &node.kind {
                NodeKind::Identifier(_) => Ok(1),
                NodeKind::Seq { item, next } => Ok(self.visit(item)? + self.visit(next)?),
                NodeKind::FuncDef(func) => self.visit(func.body.as_ref()),
                NodeKind::Block { item } => self.visit(item),
                NodeKind::Return(expr) => self.visit(expr),
                NodeKind::Unary { operand, .. } => self.visit(operand),
                NodeKind::Binary { lhs, rhs, .. } => Ok(self.visit(lhs)? + self.visit(rhs)?),
                NodeKind::Call { args, .. } => args
                    .iter()
                    .map(|arg| self.visit(arg))
                    .collect::<Result<Vec<_>, _>>()
                    .map(|counts| counts.into_iter().sum()),
                _ => default_visit(self, node),
            }
        }
    }

    #[test]
    fn visitor_can_compute_synthesized_attributes() {
        let tokens = Lexer::tokenize("int main() { return foo + bar; }").unwrap();
        let unit = parse_comp_unit(tokens).unwrap();
        let ast = lower_comp_unit(&unit);

        let mut visitor = CountVisitor;
        let count = visitor.visit(&ast).unwrap();
        assert_eq!(count, 2);
    }
}
