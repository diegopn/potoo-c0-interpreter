mod expression;
mod machine;
mod scope;

use std::{collections::HashMap, rc::Rc, sync::Arc};

use crate::{
    CallSite, DebugEvent, DebugEventKind, Diagnostic, DiagnosticKind, Location, RunOptions,
    RuntimeHost,
    check::Checked,
    heap::{Heap, Memory, Value},
    libraries::Resources,
    syntax::{Expression, ExpressionKind, Statement, StatementKind, Type},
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
    match machine::run(&mut evaluator, entry.location)? {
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
}
