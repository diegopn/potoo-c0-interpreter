use super::*;

impl<'a> Checker<'a> {
    pub(super) fn call_expression(
        &mut self,
        name: &'a str,
        args: &'a [Expression],
        variables: &Variables<'a>,
        location: Location,
    ) -> Result<Type, Diagnostic> {
        let signature = self.signatures.get(name).ok_or_else(|| {
            location.error(format!("function '{name}' must be declared before use"))
        })?;
        let formatted = signature.target.native && libraries::is_formatted(name);
        // A local can hide an ordinary function. The format forms are special.
        if variables.contains_key(name) {
            return Err(location.error(format!("'{name}' refers to a local variable")));
        }
        let parameters = if formatted {
            libraries::format_types(args, location)?
        } else {
            signature.parameters.clone()
        };
        if parameters.len() != args.len() {
            return Err(location.error(format!(
                "function '{name}' expects {} argument(s), found {}",
                parameters.len(),
                args.len()
            )));
        }
        let result = signature.result.clone();
        for (argument, ty) in args.iter().zip(&parameters) {
            self.expect_expression(argument, ty, variables)?;
        }
        self.referenced.push((name, location));
        if self.annotation.is_some() {
            self.annotation_calls.push((name, location));
        }
        Ok(result)
    }

    pub(super) fn expression(
        &mut self,
        expression: &'a Expression,
        variables: &Variables<'a>,
    ) -> Result<Type, Diagnostic> {
        let location = expression.location;
        match &expression.kind {
            ExpressionKind::Literal(value) => Ok(value.value_type()),
            ExpressionKind::Group(inner) => self.expression(inner, variables),
            ExpressionKind::Variable(name) => {
                let variable = variables
                    .get(name.as_str())
                    .ok_or_else(|| location.error(format!("unknown variable '{name}'")))?;
                read(*variable, name, location)
            }
            ExpressionKind::Call(name, args) => {
                self.call_expression(name, args, variables, location)
            }
            ExpressionKind::Unary("*", operand) => match self.expression(operand, variables)? {
                Type::Pointer(pointee) => Ok(*pointee),
                ty => Err(location.error(format!("cannot dereference {ty}"))),
            },
            ExpressionKind::Unary(op, operand) => {
                let ty = if *op == "!" { Type::Bool } else { Type::Int };
                self.expect_expression(operand, &ty, variables)?;
                Ok(ty)
            }
            ExpressionKind::Binary(op, left, right) => {
                let left = self.expression(left, variables)?;
                let right = self.expression(right, variables)?;
                binary_type(op, left, right, location)
            }
            ExpressionKind::Conditional(condition, yes, no) => {
                self.expect_expression(condition, &Type::Bool, variables)?;
                let yes_type = self.expression(yes, variables)?;
                let no_type = self.expression(no, variables)?;
                small(&yes_type, yes.location)?;
                if no_type.accepts(&yes_type) {
                    Ok(no_type)
                } else {
                    require(no_type, &yes_type, no.location)?;
                    Ok(yes_type)
                }
            }
            ExpressionKind::Field(base, field) => {
                let Type::Struct(name) = self.expression(base, variables)? else {
                    return Err(location.error("field access requires a struct"));
                };
                let fields = self.layout(&name, location)?;
                fields
                    .iter()
                    .find(|binding| &binding.name == field)
                    .map(|binding| binding.ty.clone())
                    .ok_or_else(|| {
                        location.error(format!("struct '{name}' has no field '{field}'"))
                    })
            }
            ExpressionKind::Index(base, index) => {
                let Type::Array(element) = self.expression(base, variables)? else {
                    return Err(location.error("indexing requires an array"));
                };
                self.expect_expression(index, &Type::Int, variables)?;
                self.require_layout(&element, location)?;
                Ok(*element)
            }
            ExpressionKind::Allocate(ty, size) => {
                well_formed_type(ty, false, location)?;
                self.require_layout(ty, location)?;
                Ok(if let Some(size) = size {
                    self.expect_expression(size, &Type::Int, variables)?;
                    Type::Array(Box::new(ty.clone()))
                } else {
                    Type::Pointer(Box::new(ty.clone()))
                })
            }
            ExpressionKind::Length(operand) => {
                if self.annotation.is_none() {
                    return Err(location.error("array length is available only in contracts"));
                }
                if !matches!(self.expression(operand, variables)?, Type::Array(_)) {
                    return Err(location.error("length requires an array"));
                }
                Ok(Type::Int)
            }
            ExpressionKind::Result => {
                if self.annotation != Some(ContractKind::Ensures) || self.return_type == &Type::Void
                {
                    return Err(location.error("result is available only in a postcondition of a function that returns a value"));
                }
                Ok(self.return_type.clone())
            }
        }
    }

    pub(super) fn expect_expression(
        &mut self,
        expression: &'a Expression,
        expected: &Type,
        variables: &Variables<'a>,
    ) -> Result<(), Diagnostic> {
        require(
            self.expression(expression, variables)?,
            expected,
            expression.location,
        )
    }
}
