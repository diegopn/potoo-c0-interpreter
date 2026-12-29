use super::*;
use crate::syntax::Function;

pub(super) type Scope = HashMap<String, Option<Value>>;

pub(super) struct Frame {
    pub(super) scopes: Vec<Scope>,
    pub(super) declaration_scope: usize,
    pub(super) result: Option<Value>,
}

impl Frame {
    pub(super) fn parameters(function: &Function, args: &[Value]) -> Self {
        let parameters = function
            .parameters
            .iter()
            .zip(args)
            .map(|(parameter, value)| (parameter.name.clone(), Some(value.clone())))
            .collect();
        Self {
            scopes: vec![parameters],
            declaration_scope: 0,
            result: None,
        }
    }

    pub(super) fn get(&self, name: &str) -> &Option<Value> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .expect("validated variable")
    }

    pub(super) fn set(&mut self, name: &str, value: Value) {
        let variable = self
            .scopes
            .iter_mut()
            .rev()
            .find_map(|scope| scope.get_mut(name))
            .expect("validated variable");
        *variable = Some(value);
    }

    pub(super) fn prepare_scope(&mut self, statements: &[Statement]) {
        fn declarations(statement: &Statement, names: &mut Vec<String>) {
            match &statement.kind {
                StatementKind::Block(_) => {}
                StatementKind::Declare(binding, _) => names.push(binding.name.clone()),
                StatementKind::If(_, yes, no) => {
                    declarations(yes, names);
                    if let Some(no) = no {
                        declarations(no, names);
                    }
                }
                StatementKind::Loop { body, .. } | StatementKind::Guard(_, body) => {
                    declarations(body, names);
                }
                StatementKind::Assign(_, _, _)
                | StatementKind::Expression(_)
                | StatementKind::Contracts(_)
                | StatementKind::Return(_)
                | StatementKind::Assert(_)
                | StatementKind::Error(_) => {}
            }
        }

        let mut names = Vec::new();
        for statement in statements {
            declarations(statement, &mut names);
        }
        let scope = &mut self.scopes[self.declaration_scope];
        for name in names {
            scope.entry(name).or_insert(None);
        }
    }
}

pub(super) enum Place<'a> {
    Local(&'a str),
    Slot(Memory, usize),
    Invalid(Diagnostic),
}

impl Place<'_> {
    pub(super) fn read(&self, frame: &Frame) -> Result<Value, Diagnostic> {
        match self {
            Self::Local(name) => Ok(frame
                .get(name)
                .as_ref()
                .expect("initialized variable")
                .clone()),
            Self::Slot(memory, index) => Ok(memory.borrow()[*index].clone()),
            Self::Invalid(error) => Err(error.location.error(error.message.clone())),
        }
    }

    pub(super) fn write(self, frame: &mut Frame, value: Value) -> Result<(), Diagnostic> {
        match self {
            Self::Local(name) => frame.set(name, value),
            Self::Slot(memory, index) => memory.borrow_mut()[index] = value,
            Self::Invalid(error) => return Err(error),
        }
        Ok(())
    }
}
