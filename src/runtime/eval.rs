mod expression;
mod scope;
mod statement;

use expression::boolean;
use scope::Frame;
use std::{collections::HashMap, rc::Rc, sync::Arc};

use crate::{
    CallSite, DebugEvent, DebugEventKind, Diagnostic, DiagnosticKind, Location, RunOptions,
    RuntimeHost,
    check::{CallTarget, Checked},
    heap::{Heap, Memory, Value},
    libraries::Resources,
    syntax::{
        Contract, ContractKind, Expression, ExpressionKind, Function, Statement, StatementKind,
        Type,
    },
};

pub(crate) fn run(
    program: &Checked<'_>,
    sources: &[Arc<str>],
    host: &mut impl RuntimeHost,
    options: RunOptions,
) -> Result<i32, Diagnostic> {
    let mut evaluator = Evaluator {
        program,
        sources,
        host,
        options,
        resources: Resources::default(),
        heap: Heap::default(),
        stack: Vec::new(),
    };
    let entry = program.functions["main"]
        .definition
        .expect("main definition");
    match evaluator.call("main", Vec::new(), entry.location)? {
        Value::Int(result) => Ok(result),
        _ => unreachable!("validation requires int main()"),
    }
}

struct Evaluator<'a, 'host, H> {
    program: &'a Checked<'a>,
    sources: &'a [Arc<str>],
    host: &'host mut H,
    options: RunOptions,
    resources: Resources,
    heap: Heap,
    stack: Vec<(&'a str, Location)>,
}

impl<'a, H: RuntimeHost> Evaluator<'a, '_, H> {
    fn event(&mut self, kind: DebugEventKind, location: Location) -> Result<(), Diagnostic> {
        let function = self.stack.last().expect("active call").0;
        let event = DebugEvent {
            kind,
            function,
            location,
            source: self.sources.get(location.source_id).map(AsRef::as_ref),
            depth: self.stack.len(),
        };
        if self.host.event(event).is_break() {
            return Err(location
                .error("execution cancelled")
                .with_kind(DiagnosticKind::Cancelled));
        }
        Ok(())
    }

    fn call(
        &mut self,
        name: &str,
        args: Vec<Value>,
        location: Location,
    ) -> Result<Value, Diagnostic> {
        let (&name, target) = self
            .program
            .functions
            .get_key_value(name)
            .expect("validated function");
        // Evaluator frames follow the host stack.
        const MAX_CALL_DEPTH: usize = 128;
        if self.stack.len() == MAX_CALL_DEPTH {
            return Err(location.error("function call depth limit exceeded"));
        }
        self.stack.push((name, location));
        let result = self
            .call_body(name, target, args, location)
            .map_err(|mut error| {
                if error.call_stack.is_empty() {
                    error.call_stack = self
                        .stack
                        .iter()
                        .rev()
                        .map(|(name, location)| CallSite {
                            function: (*name).to_owned(),
                            source: self.sources.get(location.source_id).cloned(),
                            location: *location,
                        })
                        .collect();
                    if error.kind == DiagnosticKind::Validation {
                        error.kind = DiagnosticKind::Runtime;
                    }
                }
                error
            });
        self.stack.pop();
        result
    }

    fn call_body(
        &mut self,
        name: &str,
        target: &CallTarget<'_>,
        args: Vec<Value>,
        location: Location,
    ) -> Result<Value, Diagnostic> {
        let definition = target.definition;
        let anchor = definition.map_or(location, |function| function.location);
        self.event(DebugEventKind::EnterFunction, anchor)?;
        if self.options.check_contracts {
            self.function_contracts(target, &args, None, ContractKind::Requires)?;
        }
        let mut frame = definition.map(|function| Frame::parameters(function, &args));
        let execution = match (definition, frame.as_mut()) {
            (Some(function), Some(frame)) => self
                .block(function.body.as_deref().expect("definition"), frame)
                .map(|value| value.unwrap_or(Value::Void)),
            (None, None) => self
                .resources
                .call(name, &args, self.host, &mut self.heap, location),
            _ => unreachable!("function frame matches its definition"),
        };
        let result = execution.and_then(|value| {
            if self.options.check_contracts {
                self.function_contracts(target, &args, Some(&value), ContractKind::Ensures)?;
            }
            self.event(DebugEventKind::LeaveFunction, anchor)?;
            Ok(value)
        });
        if self.stack.len() == 1 {
            self.heap.clear();
        }
        drop(frame);
        result
    }

    fn function_contracts(
        &mut self,
        target: &CallTarget<'_>,
        args: &[Value],
        result: Option<&Value>,
        kind: ContractKind,
    ) -> Result<(), Diagnostic> {
        for declaration in &target.annotations {
            let mut frame = Frame::parameters(declaration, args);
            frame.result = result.cloned();
            for contract in declaration
                .contracts
                .iter()
                .filter(|contract| contract.kind == kind)
            {
                self.contract(contract, &frame)?;
            }
        }
        Ok(())
    }

    fn contract(&mut self, contract: &Contract, frame: &Frame) -> Result<(), Diagnostic> {
        if self.options.check_contracts && !boolean(self.expression(&contract.expression, frame)?) {
            let description = match contract.kind {
                ContractKind::Requires => "precondition",
                ContractKind::Ensures => "postcondition",
                ContractKind::Invariant => "loop invariant",
                ContractKind::Assert => "assertion annotation",
            };
            return Err(contract
                .expression
                .location
                .error(format!("{description} failed")));
        }
        Ok(())
    }
}
