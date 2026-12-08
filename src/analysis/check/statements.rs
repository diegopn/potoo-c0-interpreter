use super::*;

impl<'a> Checker<'a> {
    pub(super) fn block(
        &mut self,
        statements: &'a [Statement],
        variables: &mut Variables<'a>,
    ) -> Result<bool, Diagnostic> {
        let mut falls_through = true;
        for statement in statements {
            if !falls_through {
                variables
                    .values_mut()
                    .for_each(|variable| variable.initialized = true);
            }
            falls_through &= self.statement(statement, variables)?;
        }
        Ok(falls_through)
    }

    pub(super) fn statement(
        &mut self,
        statement: &'a Statement,
        variables: &mut Variables<'a>,
    ) -> Result<bool, Diagnostic> {
        let location = statement.location;
        match &statement.kind {
            StatementKind::Block(statements) => {
                let mut scoped = variables.clone();
                let falls_through = self.block(statements, &mut scoped)?;
                for (name, variable) in variables.iter_mut() {
                    variable.initialized = scoped[name].initialized;
                }
                return Ok(falls_through);
            }
            StatementKind::Declare(binding, initial) => {
                if let Some(initial) = initial {
                    self.expect_expression(initial, &binding.ty, variables)?;
                }
                self.declare(variables, binding, initial.is_some())?;
            }
            StatementKind::Assign(target, operator, value) => {
                let local = target.variable();
                let ty = if let Some(name) = local {
                    if self.protected.contains(name) {
                        return Err(
                            location.error(format!("parameter '{name}' occurs in a postcondition"))
                        );
                    }
                    let variable = variables
                        .get(name)
                        .ok_or_else(|| location.error(format!("unknown variable '{name}'")))?;
                    if operator.is_some() {
                        read(*variable, name, location)?
                    } else {
                        variable.ty.clone()
                    }
                } else {
                    self.expression(target, variables)?
                };
                small(&ty, target.location)?;
                let right = self.expression(value, variables)?;
                if let Some(operator) = operator {
                    require(
                        binary_type(operator, ty.clone(), right, location)?,
                        &ty,
                        location,
                    )?;
                } else {
                    require(right, &ty, value.location)?;
                }
                if let Some(name) = local {
                    variables
                        .get_mut(name)
                        .expect("declared variable")
                        .initialized = true;
                }
            }
            StatementKind::Expression(expression) => {
                let ty = self.expression(expression, variables)?;
                if ty != Type::Void {
                    small(&ty, expression.location)?;
                }
            }
            StatementKind::If(condition, yes, no) => {
                self.expect_expression(condition, &Type::Bool, variables)?;
                let mut yes_variables = variables.clone();
                let mut no_variables = variables.clone();
                let yes_continues = self.statement(yes, &mut yes_variables)?;
                for (&name, variable) in &yes_variables {
                    if !variables.contains_key(name) {
                        no_variables.insert(
                            name,
                            Variable {
                                ty: variable.ty,
                                initialized: false,
                            },
                        );
                    }
                }
                let no_continues = match no {
                    Some(no) => self.statement(no, &mut no_variables)?,
                    None => true,
                };
                for (name, variable) in variables.iter_mut() {
                    variable.initialized = (!yes_continues || yes_variables[name].initialized)
                        && (!no_continues || no_variables[name].initialized);
                }
                for name in yes_variables
                    .keys()
                    .chain(no_variables.keys())
                    .copied()
                    .filter(|name| !variables.contains_key(name))
                    .collect::<HashSet<_>>()
                {
                    let variable = yes_variables
                        .get(name)
                        .or_else(|| no_variables.get(name))
                        .expect("branch variable exists");
                    let yes_initialized = yes_variables
                        .get(name)
                        .is_some_and(|variable| variable.initialized);
                    let no_initialized = no_variables
                        .get(name)
                        .is_some_and(|variable| variable.initialized);
                    variables.insert(
                        name,
                        Variable {
                            ty: variable.ty,
                            initialized: (!yes_continues || yes_initialized)
                                && (!no_continues || no_initialized),
                        },
                    );
                }
                return Ok(yes_continues || no_continues);
            }
            StatementKind::Loop {
                initializer,
                condition,
                step,
                body,
                invariants,
            } => {
                let mut scoped = variables.clone();
                if let Some(initializer) = initializer {
                    self.statement(initializer, &mut scoped)?;
                }
                self.expect_expression(condition, &Type::Bool, &scoped)?;
                for (name, variable) in variables.iter_mut() {
                    variable.initialized = scoped[name].initialized;
                }
                self.contracts(
                    invariants,
                    &scoped,
                    &[ContractKind::Invariant, ContractKind::Assert],
                )?;
                let mut step_variables = scoped.clone();
                let continues = self.statement(body, &mut scoped)?;
                if let Some(step) = step {
                    if continues {
                        for (name, variable) in &mut step_variables {
                            variable.initialized = scoped[name].initialized;
                        }
                    } else {
                        step_variables
                            .values_mut()
                            .for_each(|variable| variable.initialized = true);
                    }
                    self.statement(step, &mut step_variables)?;
                }
                for (name, variable) in scoped {
                    if !step_variables.contains_key(name) && !variables.contains_key(name) {
                        variables.insert(
                            name,
                            Variable {
                                ty: variable.ty,
                                initialized: false,
                            },
                        );
                    }
                }
            }
            StatementKind::Contracts(contracts) => {
                self.contracts(contracts, variables, &[ContractKind::Assert])?
            }
            StatementKind::Guard(contracts, statement) => {
                self.contracts(contracts, variables, &[ContractKind::Assert])?;
                return self.statement(statement, variables);
            }
            StatementKind::Return(value) => {
                match value {
                    Some(value) if self.return_type != &Type::Void => {
                        self.expect_expression(value, self.return_type, variables)?;
                    }
                    Some(_) => return Err(location.error("a void function cannot return a value")),
                    None => require(Type::Void, self.return_type, location)?,
                }
                return Ok(false);
            }
            StatementKind::Assert(condition) => {
                self.expect_expression(condition, &Type::Bool, variables)?
            }
            StatementKind::Error(message) => {
                self.expect_expression(message, &Type::String, variables)?;
                return Ok(false);
            }
        }
        Ok(true)
    }
}
