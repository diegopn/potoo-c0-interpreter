use super::expression::{binary, boolean, unary};
use super::scope::{Frame, Place};
use super::*;
use crate::{
    check::CallTarget,
    syntax::{Binding, Contract, ContractKind, Function},
};

enum Operand<'a> {
    Value(Value),
    Place(Place<'a>),
}

// Pending work replaces recursive evaluator calls on the host stack.
enum Task<'a> {
    Expression(&'a Expression),
    Place(&'a Expression),
    ReadPlace,
    Dereference(Location),
    Field(&'a str),
    IndexBase(&'a Expression, Location),
    IndexEnd(Option<Memory>, Location),
    Unary(&'static str),
    BinaryLeft(&'static str, &'a Expression, Location),
    BinaryRight(&'static str, Value, Location),
    Conditional(&'a Expression, &'a Expression),
    AllocateArray(&'a Type, Location),
    Length,
    Invoke(&'a str, usize, Location),
    BeginBody(&'a CallTarget<'a>, Rc<[Value]>, Location),
    FinishCall(&'a CallTarget<'a>, Rc<[Value]>, Location),
    EndCall(Value, Location),
    Annotation(&'a Function, Rc<[Value]>, Option<Value>, ContractKind),
    PopFrame,
    Contract(&'a Contract),
    CheckContract(&'a Contract),
    Block(&'a [Statement]),
    Statement(&'a Statement),
    PopScope(usize),
    RestoreDeclarationScope(usize),
    Declare(&'a Binding),
    AssignPlace(Option<&'static str>, &'a Expression, Location),
    AssignValue(Place<'a>, Option<(&'static str, Value)>, Location),
    Discard,
    If(&'a Statement, Option<&'a Statement>),
    LoopCheck(&'a Statement),
    LoopTest(&'a Statement),
    LoopStep(&'a Statement),
    Return,
    Fallthrough,
    Assert(Location),
    Error(Location),
}

struct Machine<'a, 'e, 'host, H> {
    evaluator: &'e mut Evaluator<'a, 'host, H>,
    tasks: Vec<Task<'a>>,
    operands: Vec<Operand<'a>>,
    frames: Vec<Frame<'a>>,
}

pub(super) fn run<'a, H: RuntimeHost>(
    evaluator: &mut Evaluator<'a, '_, H>,
    location: Location,
) -> Result<Value, Diagnostic> {
    let mut machine = Machine {
        evaluator,
        tasks: vec![Task::Invoke("main", 0, location)],
        operands: Vec::new(),
        frames: Vec::new(),
    };
    while let Some(task) = machine.tasks.pop() {
        if let Err(mut error) = machine.step(task) {
            if error.call_stack.is_empty() && !machine.evaluator.stack.is_empty() {
                error.call_stack = machine
                    .evaluator
                    .stack
                    .iter()
                    .rev()
                    .map(|(name, location)| CallSite {
                        function: (*name).to_owned(),
                        source: machine.evaluator.sources.get(location.source_id).cloned(),
                        location: *location,
                    })
                    .collect();
                if error.kind == DiagnosticKind::Validation {
                    error.kind = DiagnosticKind::Runtime;
                }
            }
            return Err(error);
        }
    }
    Ok(machine.value())
}

impl<'a, H: RuntimeHost> Machine<'a, '_, '_, H> {
    fn frame(&self) -> &Frame<'a> {
        self.frames.last().expect("active frame")
    }

    fn frame_mut(&mut self) -> &mut Frame<'a> {
        self.frames.last_mut().expect("active frame")
    }

    fn push(&mut self, value: Value) {
        self.operands.push(Operand::Value(value));
    }

    fn value(&mut self) -> Value {
        let Some(Operand::Value(value)) = self.operands.pop() else {
            unreachable!("expected value")
        };
        value
    }

    fn place(&mut self) -> Place<'a> {
        let Some(Operand::Place(place)) = self.operands.pop() else {
            unreachable!("expected place")
        };
        place
    }

    fn annotations(
        &mut self,
        target: &'a CallTarget<'a>,
        args: Rc<[Value]>,
        result: Option<Value>,
        kind: ContractKind,
    ) {
        if self.evaluator.options.check_contracts {
            for declaration in target.annotations.iter().rev() {
                self.tasks.push(Task::Annotation(
                    declaration,
                    Rc::clone(&args),
                    result.clone(),
                    kind,
                ));
            }
        }
    }

    fn step(&mut self, task: Task<'a>) -> Result<(), Diagnostic> {
        match task {
            Task::Expression(expression) => self.expression(expression),
            Task::Place(expression) => self.evaluate_place(expression),
            Task::ReadPlace => {
                let place = self.place();
                self.push(place.read(self.frame())?);
            }
            Task::Dereference(location) => {
                let place = match self.value() {
                    Value::Pointer(Some(memory)) => Place::Slot(memory, 0),
                    Value::Pointer(None) => {
                        Place::Invalid(location.error("null pointer dereference"))
                    }
                    _ => unreachable!("validated dereference"),
                };
                self.operands.push(Operand::Place(place));
            }
            Task::Field(field) => {
                let base = self.place();
                let place = if matches!(base, Place::Invalid(_)) {
                    base
                } else {
                    let Value::Struct(name, memory) = base.read(self.frame())? else {
                        unreachable!("validated field receiver")
                    };
                    let index = self.evaluator.program.structures[name.as_str()]
                        .iter()
                        .position(|binding| binding.name == field)
                        .expect("validated field name");
                    Place::Slot(memory, index)
                };
                self.operands.push(Operand::Place(place));
            }
            Task::IndexBase(index, location) => {
                let Value::Array(memory) = self.value() else {
                    unreachable!("validated array receiver")
                };
                self.tasks.push(Task::IndexEnd(memory, location));
                self.tasks.push(Task::Expression(index));
            }
            Task::IndexEnd(memory, location) => {
                let Value::Int(index) = self.value() else {
                    unreachable!("validated array index")
                };
                let length = memory.as_ref().map_or(0, |values| values.borrow().len());
                let place = if index >= 0 && (index as usize) < length {
                    Place::Slot(memory.expect("nonempty array"), index as usize)
                } else {
                    Place::Invalid(
                        location.error(format!("array index {index} is outside length {length}")),
                    )
                };
                self.operands.push(Operand::Place(place));
            }
            Task::Unary(operator) => {
                let value = self.value();
                self.push(unary(operator, value));
            }
            Task::BinaryLeft(operator, right, location) => {
                let left = self.value();
                if matches!(
                    (operator, &left),
                    ("&&", Value::Bool(false)) | ("||", Value::Bool(true))
                ) {
                    self.push(left);
                } else {
                    self.tasks.push(Task::BinaryRight(operator, left, location));
                    self.tasks.push(Task::Expression(right));
                }
            }
            Task::BinaryRight(operator, left, location) => {
                let right = self.value();
                self.push(binary(operator, left, right, location)?);
            }
            Task::Conditional(yes, no) => {
                let branch = if boolean(self.value()) { yes } else { no };
                self.tasks.push(Task::Expression(branch));
            }
            Task::AllocateArray(ty, location) => {
                let Value::Int(length) = self.value() else {
                    unreachable!("validated array length")
                };
                let length =
                    usize::try_from(length).map_err(|_| location.error("negative array length"))?;
                let mut elements = Vec::new();
                elements
                    .try_reserve_exact(length)
                    .map_err(|_| location.error("could not allocate array"))?;
                elements.resize_with(length, || self.evaluator.default_value(ty));
                let memory = self.evaluator.heap.block(elements);
                self.push(Value::Array(Some(memory)));
            }
            Task::Length => {
                let Value::Array(memory) = self.value() else {
                    unreachable!("validated length operand")
                };
                self.push(Value::Int(
                    memory.map_or(0, |array| array.borrow().len() as i32),
                ));
            }
            Task::Invoke(name, count, location) => {
                let args: Rc<[Value]> = self
                    .operands
                    .split_off(self.operands.len() - count)
                    .into_iter()
                    .map(|operand| match operand {
                        Operand::Value(value) => value,
                        Operand::Place(_) => unreachable!("expected argument"),
                    })
                    .collect();
                let (&name, target) = self
                    .evaluator
                    .program
                    .functions
                    .get_key_value(name)
                    .expect("validated function");
                // Calls and pending expressions live on the task stack, not the host stack.
                const MAX_CALL_DEPTH: usize = 128;
                if self.evaluator.stack.len() == MAX_CALL_DEPTH {
                    return Err(location.error("function call depth limit exceeded"));
                }
                self.evaluator.stack.push((name, location));
                let anchor = target
                    .definition
                    .map_or(location, |function| function.location);
                self.evaluator
                    .event(DebugEventKind::EnterFunction, anchor)?;
                self.tasks
                    .push(Task::FinishCall(target, Rc::clone(&args), anchor));
                self.tasks
                    .push(Task::BeginBody(target, Rc::clone(&args), location));
                self.annotations(target, args, None, ContractKind::Requires);
            }
            Task::BeginBody(target, args, location) => {
                if let Some(function) = target.definition {
                    self.frames.push(Frame::parameters(function, &args));
                    self.tasks.push(Task::Fallthrough);
                    self.tasks
                        .push(Task::Block(function.body.as_deref().expect("definition")));
                } else {
                    let name = self.evaluator.stack.last().expect("active call").0;
                    let value = self.evaluator.resources.call(
                        name,
                        &args,
                        self.evaluator.host,
                        &mut self.evaluator.heap,
                        location,
                    )?;
                    self.push(value);
                }
            }
            Task::FinishCall(target, args, anchor) => {
                let value = self.value();
                if target.definition.is_some() {
                    self.frames.pop().expect("function frame");
                }
                self.tasks.push(Task::EndCall(value.clone(), anchor));
                self.annotations(target, args, Some(value), ContractKind::Ensures);
            }
            Task::EndCall(value, anchor) => {
                self.evaluator
                    .event(DebugEventKind::LeaveFunction, anchor)?;
                if self.evaluator.stack.len() == 1 {
                    self.evaluator.heap.clear();
                }
                self.evaluator.stack.pop().expect("active call");
                self.push(value);
            }
            Task::Annotation(function, args, result, kind) => {
                let mut frame = Frame::parameters(function, &args);
                frame.result = result;
                self.frames.push(frame);
                self.tasks.push(Task::PopFrame);
                for contract in function
                    .contracts
                    .iter()
                    .rev()
                    .filter(|contract| contract.kind == kind)
                {
                    self.tasks.push(Task::Contract(contract));
                }
            }
            Task::PopFrame => {
                self.frames.pop().expect("annotation frame");
            }
            Task::Contract(contract) => {
                if self.evaluator.options.check_contracts {
                    self.tasks.push(Task::CheckContract(contract));
                    self.tasks.push(Task::Expression(&contract.expression));
                }
            }
            Task::CheckContract(contract) => {
                if !boolean(self.value()) {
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
            }
            Task::Block(statements) => {
                self.frame_mut().prepare_scope(statements);
                self.tasks
                    .extend(statements.iter().rev().map(Task::Statement));
            }
            Task::Statement(statement) => self.statement(statement)?,
            Task::PopScope(previous) => {
                let frame = self.frame_mut();
                frame.declaration_scope = previous;
                frame.scopes.pop().expect("active scope");
            }
            Task::RestoreDeclarationScope(previous) => {
                self.frame_mut().declaration_scope = previous
            }
            Task::Declare(binding) => {
                let value = self.value();
                let frame = self.frame_mut();
                let scope = &mut frame.scopes[frame.declaration_scope];
                if let Some(slot) = scope.get_mut(binding.name.as_str()) {
                    *slot = Some(value);
                } else {
                    scope.insert(binding.name.as_str(), Some(value));
                }
            }
            Task::AssignPlace(operator, expression, location) => {
                let destination = self.place();
                let previous = operator
                    .map(|operator| {
                        destination
                            .read(self.frame())
                            .map(|value| (operator, value))
                    })
                    .transpose()?;
                self.tasks
                    .push(Task::AssignValue(destination, previous, location));
                self.tasks.push(Task::Expression(expression));
            }
            Task::AssignValue(destination, previous, location) => {
                let mut value = self.value();
                if let Some((operator, previous)) = previous {
                    value = binary(operator, previous, value, location)?;
                }
                destination.write(self.frame_mut(), value)?;
            }
            Task::Discard => {
                self.value();
            }
            Task::If(yes, no) => {
                if boolean(self.value()) {
                    self.tasks.push(Task::Statement(yes));
                } else if let Some(no) = no {
                    self.tasks.push(Task::Statement(no));
                }
            }
            Task::LoopCheck(statement) => self.loop_check(statement)?,
            Task::LoopTest(statement) => {
                let StatementKind::Loop {
                    body, invariants, ..
                } = &statement.kind
                else {
                    unreachable!()
                };
                if boolean(self.value()) {
                    self.tasks.push(Task::LoopStep(statement));
                    self.tasks.push(Task::Statement(body));
                    for contract in invariants
                        .iter()
                        .rev()
                        .filter(|contract| contract.kind == ContractKind::Assert)
                    {
                        self.tasks.push(Task::Contract(contract));
                    }
                }
            }
            Task::LoopStep(statement) => {
                let StatementKind::Loop { step, .. } = &statement.kind else {
                    unreachable!()
                };
                self.tasks.push(Task::LoopCheck(statement));
                if let Some(step) = step {
                    self.tasks.push(Task::Statement(step));
                }
            }
            Task::Return => {
                // Discard the rest of this function, including pending scope exits.
                let value = self.value();
                let index = self
                    .tasks
                    .iter()
                    .rposition(|task| matches!(task, Task::FinishCall(..)))
                    .expect("active call");
                self.tasks.truncate(index + 1);
                self.push(value);
            }
            Task::Fallthrough => self.push(Value::Void),
            Task::Assert(location) => {
                if !boolean(self.value()) {
                    return Err(location.error("assertion failed"));
                }
            }
            Task::Error(location) => {
                let Value::String(message) = self.value() else {
                    unreachable!("validated error argument")
                };
                return Err(location
                    .error(String::from_utf8_lossy(&message))
                    .with_kind(DiagnosticKind::ProgramError));
            }
        }
        Ok(())
    }

    fn expression(&mut self, expression: &'a Expression) {
        let location = expression.location;
        match &expression.kind {
            ExpressionKind::Literal(literal) => self.push(literal.into()),
            ExpressionKind::Group(inner) => self.tasks.push(Task::Expression(inner)),
            ExpressionKind::Variable(_)
            | ExpressionKind::Unary("*", _)
            | ExpressionKind::Index(..)
            | ExpressionKind::Field(..) => {
                self.tasks.push(Task::ReadPlace);
                self.tasks.push(Task::Place(expression));
            }
            ExpressionKind::Call(name, arguments) => {
                self.tasks
                    .push(Task::Invoke(name, arguments.len(), location));
                self.tasks
                    .extend(arguments.iter().rev().map(Task::Expression));
            }
            ExpressionKind::Unary(operator, operand) => {
                self.tasks.push(Task::Unary(operator));
                self.tasks.push(Task::Expression(operand));
            }
            ExpressionKind::Binary(operator, left, right) => {
                self.tasks.push(Task::BinaryLeft(operator, right, location));
                self.tasks.push(Task::Expression(left));
            }
            ExpressionKind::Conditional(condition, yes, no) => {
                self.tasks.push(Task::Conditional(yes, no));
                self.tasks.push(Task::Expression(condition));
            }
            ExpressionKind::Allocate(ty, None) => {
                let value = self.evaluator.default_value(ty);
                let memory = self.evaluator.heap.block(vec![value]);
                self.push(Value::Pointer(Some(memory)));
            }
            ExpressionKind::Allocate(ty, Some(length)) => {
                self.tasks.push(Task::AllocateArray(ty, location));
                self.tasks.push(Task::Expression(length));
            }
            ExpressionKind::Length(array) => {
                self.tasks.push(Task::Length);
                self.tasks.push(Task::Expression(array));
            }
            ExpressionKind::Result => self.push(
                self.frame()
                    .result
                    .clone()
                    .expect("validated result binding"),
            ),
        }
    }

    fn evaluate_place(&mut self, expression: &'a Expression) {
        let location = expression.location;
        match &expression.kind {
            ExpressionKind::Variable(name) => {
                self.operands.push(Operand::Place(Place::Local(name)))
            }
            ExpressionKind::Group(inner) => self.tasks.push(Task::Place(inner)),
            ExpressionKind::Unary("*", value) => {
                self.tasks.push(Task::Dereference(location));
                self.tasks.push(Task::Expression(value));
            }
            ExpressionKind::Field(base, field) => {
                self.tasks.push(Task::Field(field));
                self.tasks.push(Task::Place(base));
            }
            ExpressionKind::Index(base, index) => {
                self.tasks.push(Task::IndexBase(index, location));
                self.tasks.push(Task::Expression(base));
            }
            _ => unreachable!("validated memory expression"),
        }
    }

    fn statement(&mut self, statement: &'a Statement) -> Result<(), Diagnostic> {
        let location = statement.location;
        self.evaluator.event(DebugEventKind::Statement, location)?;
        match &statement.kind {
            StatementKind::Block(statements) => {
                let frame = self.frame_mut();
                let previous = frame.declaration_scope;
                frame.scopes.push(HashMap::new());
                frame.declaration_scope = frame.scopes.len() - 1;
                self.tasks.push(Task::PopScope(previous));
                self.tasks.push(Task::Block(statements));
            }
            StatementKind::Declare(binding, Some(initial)) => {
                self.tasks.push(Task::Declare(binding));
                self.tasks.push(Task::Expression(initial));
            }
            StatementKind::Declare(binding, None) => {
                let frame = self.frame_mut();
                frame.scopes[frame.declaration_scope].insert(binding.name.as_str(), None);
            }
            StatementKind::Assign(target, operator, expression) => {
                self.tasks
                    .push(Task::AssignPlace(*operator, expression, location));
                self.tasks.push(Task::Place(target));
            }
            StatementKind::Expression(expression) => {
                self.tasks.push(Task::Discard);
                self.tasks.push(Task::Expression(expression));
            }
            StatementKind::If(condition, yes, no) => {
                self.tasks.push(Task::If(yes, no.as_deref()));
                self.tasks.push(Task::Expression(condition));
            }
            StatementKind::Loop { initializer, .. } => {
                let previous = self.frame().declaration_scope;
                let initializer_scope = initializer.as_ref().is_some_and(|initializer| {
                    matches!(initializer.kind, StatementKind::Declare(_, _))
                });
                if initializer_scope {
                    let frame = self.frame_mut();
                    frame.scopes.push(HashMap::new());
                    frame.declaration_scope = frame.scopes.len() - 1;
                    self.tasks.push(Task::PopScope(previous));
                }
                self.tasks.push(Task::LoopCheck(statement));
                if let Some(initializer) = initializer {
                    self.tasks.push(Task::RestoreDeclarationScope(previous));
                    self.tasks.push(Task::Statement(initializer));
                }
            }
            StatementKind::Guard(contracts, statement) => {
                self.tasks.push(Task::Statement(statement));
                self.tasks
                    .extend(contracts.iter().rev().map(Task::Contract));
            }
            StatementKind::Contracts(contracts) => {
                self.tasks
                    .extend(contracts.iter().rev().map(Task::Contract));
            }
            StatementKind::Return(Some(expression)) => {
                self.tasks.push(Task::Return);
                self.tasks.push(Task::Expression(expression));
            }
            StatementKind::Return(None) => {
                self.push(Value::Void);
                self.tasks.push(Task::Return);
            }
            StatementKind::Assert(condition) => {
                self.tasks.push(Task::Assert(location));
                self.tasks.push(Task::Expression(condition));
            }
            StatementKind::Error(message) => {
                self.tasks.push(Task::Error(location));
                self.tasks.push(Task::Expression(message));
            }
        }
        Ok(())
    }

    fn loop_check(&mut self, statement: &'a Statement) -> Result<(), Diagnostic> {
        let StatementKind::Loop {
            condition,
            invariants,
            ..
        } = &statement.kind
        else {
            unreachable!()
        };
        self.evaluator
            .event(DebugEventKind::LoopCondition, condition.location)?;
        self.tasks.push(Task::LoopTest(statement));
        self.tasks.push(Task::Expression(condition));
        for contract in invariants
            .iter()
            .rev()
            .filter(|contract| contract.kind == ContractKind::Invariant)
        {
            self.tasks.push(Task::Contract(contract));
        }
        Ok(())
    }
}
