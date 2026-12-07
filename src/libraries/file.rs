use super::*;

fn trim_line_ending(line: &mut Vec<u8>) {
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
}

impl Resources {
    pub(super) fn call_file(
        &mut self,
        name: &str,
        args: &[Value],
        host: &mut impl RuntimeHost,
        heap: &mut Heap,
        location: Location,
    ) -> Result<Value, Diagnostic> {
        let io_error = |error| location.error(format!("{name}: {error}"));
        match (name, args) {
            ("file_read", [Value::String(path)]) => {
                let reader = host.open_file(path).map_err(io_error)?;
                let (id, value) = self.resource(heap);
                self.files.insert(id, reader);
                Ok(value)
            }
            ("file_closed", [file]) => Ok(Value::Bool(
                !self.files.contains_key(&resource_id(file, location)?),
            )),
            ("file_close", [file]) => {
                let id = resource_id(file, location)?;
                if self.files.remove(&id).is_none() {
                    return Err(location.error("file is closed"));
                }
                Ok(Value::Void)
            }
            ("file_eof", [file]) => Ok(Value::Bool(
                self.file(file, location)?
                    .fill_buf()
                    .map_err(io_error)?
                    .is_empty(),
            )),
            ("file_readline", [file]) => {
                let mut line = Vec::new();
                self.file(file, location)?
                    .read_until(b'\n', &mut line)
                    .map_err(io_error)?;
                trim_line_ending(&mut line);
                Ok(Value::string(host_text(line, location)?))
            }
            _ => Err(invalid_arguments(name, location)),
        }
    }

    fn file(&mut self, file: &Value, location: Location) -> Result<&mut dyn BufRead, Diagnostic> {
        match self.files.get_mut(&resource_id(file, location)?) {
            Some(reader) => Ok(reader.as_mut()),
            None => Err(location.error("file is closed")),
        }
    }
}
