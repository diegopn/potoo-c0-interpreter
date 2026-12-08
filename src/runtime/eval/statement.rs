use super::expression::{binary, boolean};
use super::scope::Frame;
use super::*;

impl<'a, H: RuntimeHost> Evaluator<'a, '_, H> {
    pub(super) fn block(
        &mut self,
        statements: &[Statement],
        frame: &mut Frame,
    ) -> Result<Option<Value>, Diagnostic> {
        frame.prepare_scope(statements);
        for statement in statements {
            if let Some(value) = self.statement(statement, frame)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    pub(super) fn statement(
        &mut self,
        statement: &Statement,
        frame: &mut Frame,
    ) -> Result<Option<Value>, Diagnostic> {
        let location = statement.location;
        self.event(DebugEventKind::Statement, location)?;
        match &statement.kind {
            StatementKind::Block(statements) => {
                let declaration_scope = frame.declaration_scope;
                frame.scopes.push(HashMap::new());
                frame.declaration_scope = frame.scopes.len() - 1;
                let result = self.block(statements, frame);
                frame.declaration_scope = declaration_scope;
                frame.scopes.pop();
                return result;
            }
            StatementKind::Declare(binding, initial) => {
                let value = initial
                    .as_ref()
                    .map(|expression| self.expression(expression, frame))
                    .transpose()?;
                frame.scopes[frame.declaration_scope].insert(binding.name.clone(), value);
            }
            StatementKind::Assign(target, operator, expression) => {
                let destination = self.place(target, frame)?;
                let previous = operator.map(|_| destination.read(frame)).transpose()?;
                let mut value = self.expression(expression, frame)?;
                if let Some((operator, previous)) = operator.zip(previous) {
                    value = binary(operator, previous, value, location)?;
                }
                destination.write(frame, value)?;
            }
            StatementKind::Expression(expression) => {
                self.expression(expression, frame)?;
            }
            StatementKind::If(condition, yes, no) => {
                if boolean(self.expression(condition, frame)?) {
                    return self.statement(yes, frame);
                }
                if let Some(no) = no {
                    return self.statement(no, frame);
                }
            }
            StatementKind::Loop {
                initializer,
                condition,
                step,
                body,
                invariants,
            } => {
                let declaration_scope = frame.declaration_scope;
                let initializer_scope = initializer.as_ref().is_some_and(|initializer| {
                    matches!(initializer.kind, StatementKind::Declare(_, _))
                });
                if initializer_scope {
                    frame.scopes.push(HashMap::new());
                    frame.declaration_scope = frame.scopes.len() - 1;
                }
                let initialized = initializer
                    .as_deref()
                    .map(|initializer| self.statement(initializer, frame))
                    .transpose();
                frame.declaration_scope = declaration_scope;
                let result = match initialized {
                    Ok(Some(Some(value))) => Ok(Some(value)),
                    Ok(Some(None)) | Ok(None) => {
                        self.loop_body(condition, step.as_deref(), body, invariants, frame)
                    }
                    Err(error) => Err(error),
                };
                if initializer_scope {
                    frame.scopes.pop();
                }
                return result;
            }
            StatementKind::Guard(contracts, statement) => {
                for contract in contracts {
                    self.contract(contract, frame)?;
                }
                return self.statement(statement, frame);
            }
            StatementKind::Contracts(contracts) => {
                for contract in contracts {
                    self.contract(contract, frame)?;
                }
            }
            StatementKind::Return(expression) => {
                let value = expression
                    .as_ref()
                    .map(|value| self.expression(value, frame))
                    .transpose()?
                    .unwrap_or(Value::Void);
                return Ok(Some(value));
            }
            StatementKind::Assert(condition) => {
                if !boolean(self.expression(condition, frame)?) {
                    return Err(location.error("assertion failed"));
                }
            }
            StatementKind::Error(message) => {
                let Value::String(message) = self.expression(message, frame)? else {
                    unreachable!("validated error argument")
                };
                return Err(location
                    .error(String::from_utf8_lossy(&message))
                    .with_kind(DiagnosticKind::ProgramError));
            }
        }
        Ok(None)
    }

    pub(super) fn loop_body(
        &mut self,
        condition: &Expression,
        step: Option<&Statement>,
        body: &Statement,
        invariants: &[Contract],
        frame: &mut Frame,
    ) -> Result<Option<Value>, Diagnostic> {
        loop {
            self.event(DebugEventKind::LoopCondition, condition.location)?;
            for invariant in invariants
                .iter()
                .filter(|contract| contract.kind == ContractKind::Invariant)
            {
                self.contract(invariant, frame)?;
            }
            if !boolean(self.expression(condition, frame)?) {
                return Ok(None);
            }
            for assertion in invariants
                .iter()
                .filter(|contract| contract.kind == ContractKind::Assert)
            {
                self.contract(assertion, frame)?;
            }
            if let Some(value) = self.statement(body, frame)? {
                return Ok(Some(value));
            }
            if let Some(step) = step {
                self.statement(step, frame)?;
            }
        }
    }
}
