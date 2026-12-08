use super::*;

impl Resources {
    pub(super) fn call_arguments(
        &mut self,
        name: &str,
        args: &[Value],
        host: &mut impl RuntimeHost,
        heap: &mut Heap,
        location: Location,
    ) -> Result<Value, Diagnostic> {
        match (name, args) {
            (
                form @ ("args_flag" | "args_int" | "args_string"),
                [Value::String(name), Value::Pointer(destination)],
            ) => {
                let destination = destination
                    .as_ref()
                    .ok_or_else(|| location.error("argument destination is NULL"))?;
                let kind = match form {
                    "args_flag" => ArgumentKind::Flag,
                    "args_int" => ArgumentKind::Int,
                    _ => ArgumentKind::String,
                };
                self.register_argument(name, destination, kind, location)
            }
            ("args_parse", []) => self.parse_arguments(
                host.arguments()
                    .map_err(|e| location.error(format!("{name}: {e}")))?,
                heap,
                location,
            ),
            _ => Err(invalid_arguments(name, location)),
        }
    }

    fn register_argument(
        &mut self,
        name: &Arc<[u8]>,
        destination: &Memory,
        kind: ArgumentKind,
        location: Location,
    ) -> Result<Value, Diagnostic> {
        let option: Arc<[u8]> = [b"-", name.as_ref()].concat().into();
        if self.arguments.contains_key(&option) {
            return Err(location.error("argument name is already registered"));
        }
        self.arguments.insert(
            option,
            Argument {
                kind,
                destination: destination.clone(),
            },
        );
        Ok(Value::Void)
    }

    fn parse_arguments(
        &mut self,
        command_line: Vec<Vec<u8>>,
        heap: &mut Heap,
        location: Location,
    ) -> Result<Value, Diagnostic> {
        let command_line = command_line
            .into_iter()
            .map(|bytes| host_text(bytes, location))
            .collect::<Result<Vec<_>, _>>()?;
        let mut command_line = command_line.into_iter();
        let mut positional = Vec::new();
        while let Some(name) = command_line.next() {
            if let Some(Argument { kind, destination }) = self.arguments.get(name.as_slice()) {
                let value = match kind {
                    ArgumentKind::Flag => Some(Value::Bool(true)),
                    ArgumentKind::Int => command_line
                        .next()
                        .and_then(|value| super::parsing::integer(&value, 10))
                        .map(Value::Int),
                    ArgumentKind::String => command_line.next().map(Value::string),
                };
                if let Some(value) = value {
                    destination.borrow_mut()[0] = value;
                }
            } else {
                positional.push(Value::string(name));
            }
        }
        let argc = length(positional.len(), location)?;
        let argv = Value::Array(Some(heap.block(positional)));
        let result = Value::Struct("args".to_owned(), heap.block(vec![Value::Int(argc), argv]));
        Ok(pointer(heap, Some(result)))
    }
}
