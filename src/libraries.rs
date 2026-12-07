mod arguments;
mod catalog;
mod file;
mod images;
mod numeric;
mod parsing;
mod strings;
mod terminal;

pub(crate) use catalog::{header, is_formatted};

use std::{collections::HashMap, io::BufRead, sync::Arc};

use crate::{
    Diagnostic, Location, RuntimeHost,
    heap::{Heap, Memory, Value},
    syntax::{Expression, ExpressionKind, Literal, Type},
};

#[derive(Clone, Copy)]
enum FormatPart<'a> {
    Text(&'a [u8]),
    Int,
    Char,
    String,
}

fn format_parts(format: &[u8], location: Location) -> Result<Vec<FormatPart<'_>>, Diagnostic> {
    let mut remainder = format;
    let mut parts = Vec::new();
    while let Some(marker) = remainder.iter().position(|&byte| byte == b'%') {
        parts.push(FormatPart::Text(&remainder[..marker]));
        let Some((&code, tail)) = remainder[marker + 1..].split_first() else {
            return Err(location.error("incomplete format specifier"));
        };
        parts.push(match code {
            b'%' => FormatPart::Text(b"%"),
            b'd' => FormatPart::Int,
            b'c' => FormatPart::Char,
            b's' => FormatPart::String,
            _ => {
                return Err(location.error(format!(
                    "unsupported format specifier '%{}'",
                    char::from(code)
                )));
            }
        });
        remainder = tail;
    }
    parts.push(FormatPart::Text(remainder));
    Ok(parts)
}

pub(crate) fn format_types(
    args: &[Expression],
    location: Location,
) -> Result<Vec<Type>, Diagnostic> {
    let mut format = args
        .first()
        .ok_or_else(|| location.error("expected a format string literal"))?;
    while let ExpressionKind::Group(inner) = &format.kind {
        format = inner;
    }
    let ExpressionKind::Literal(Literal::String(text)) = &format.kind else {
        return Err(format.location.error("expected a format string literal"));
    };
    let mut types = vec![Type::String];
    types.extend(
        format_parts(text, format.location)?
            .into_iter()
            .filter_map(|part| match part {
                FormatPart::Text(_) => None,
                FormatPart::Int => Some(Type::Int),
                FormatPart::Char => Some(Type::Char),
                FormatPart::String => Some(Type::String),
            }),
    );
    Ok(types)
}

fn formatted(name: &str, args: &[Value], location: Location) -> Result<Vec<u8>, Diagnostic> {
    let invalid = || invalid_arguments(name, location);
    let Some((Value::String(format), args)) = args.split_first() else {
        return Err(invalid());
    };
    let mut args = args.iter();
    let mut output = Vec::new();
    for part in format_parts(format, location)? {
        if let FormatPart::Text(text) = part {
            output.extend_from_slice(text);
            continue;
        }
        match (part, args.next()) {
            (FormatPart::Int, Some(Value::Int(value))) => {
                output.extend_from_slice(value.to_string().as_bytes());
            }
            (FormatPart::Char, Some(Value::Char(value))) => {
                output.push(ascii_char(*value, location)?);
            }
            (FormatPart::String, Some(Value::String(value))) => output.extend_from_slice(value),
            _ => return Err(invalid()),
        }
    }
    if args.next().is_some() {
        return Err(invalid());
    }
    Ok(output)
}

pub(super) fn invalid_arguments(name: &str, location: Location) -> Diagnostic {
    location.error(format!("invalid arguments for native function '{name}'"))
}

#[derive(Default)]
pub(crate) struct Resources {
    next_id: usize,
    files: HashMap<usize, Box<dyn BufRead>>,
    arguments: HashMap<Arc<[u8]>, Argument>,
    images: HashMap<usize, images::ImageData>,
    windows: HashMap<u64, Memory>,
}

struct Argument {
    kind: ArgumentKind,
    destination: Memory,
}

#[derive(Clone, Copy)]
enum ArgumentKind {
    Flag,
    Int,
    String,
}

impl Resources {
    pub(crate) fn call(
        &mut self,
        name: &str,
        args: &[Value],
        host: &mut impl RuntimeHost,
        heap: &mut Heap,
        location: Location,
    ) -> Result<Value, Diagnostic> {
        let io_error = |error| location.error(format!("{name}: {error}"));
        match (name, args) {
            ("print", [Value::String(text)]) => {
                host.write(text).map_err(io_error)?;
                Ok(Value::Void)
            }
            ("println", [Value::String(text)]) => {
                host.write(text)
                    .and_then(|()| host.write(b"\n"))
                    .map_err(io_error)?;
                Ok(Value::Void)
            }
            ("printbool", [Value::Bool(value)]) => {
                host.write(if *value { b"true" } else { b"false" })
                    .map_err(io_error)?;
                Ok(Value::Void)
            }
            ("printint", [Value::Int(value)]) => {
                let mut buffer = [0; 11];
                host.write(decimal_bytes(*value, &mut buffer))
                    .map_err(io_error)?;
                Ok(Value::Void)
            }
            ("printchar", [Value::Char(value)]) => {
                host.write(&[ascii_char(*value, location)?])
                    .map_err(io_error)?;
                Ok(Value::Void)
            }
            ("printf", args) => {
                host.write(&formatted(name, args, location)?)
                    .map_err(io_error)?;
                Ok(Value::Void)
            }
            ("format", args) => Ok(Value::string(without_nul(formatted(name, args, location)?))),
            ("flush", []) => {
                host.flush().map_err(io_error)?;
                Ok(Value::Void)
            }
            ("readline", []) => {
                host.flush().map_err(io_error)?;
                let input = host.read_line().map_err(io_error)?.unwrap_or_default();
                Ok(Value::string(host_text(input, location)?))
            }
            ("eof", []) => Ok(Value::Bool(host.input_eof().map_err(io_error)?)),
            _ if name.starts_with("file_") => self.call_file(name, args, host, heap, location),
            _ if name.starts_with("args_") => self.call_arguments(name, args, host, heap, location),
            _ if matches!(
                name,
                "parse_bool"
                    | "parse_int"
                    | "num_tokens"
                    | "parse_tokens"
                    | "int_tokens"
                    | "parse_ints"
            ) =>
            {
                parsing::call(name, args, heap, location)
            }
            _ if name.starts_with("image_") => self.image(name, args, host, heap, location),
            _ if name.starts_with("c_") || name.starts_with("cc_") => {
                self.terminal(name, args, host, heap, location)
            }
            _ if name.starts_with("string_") || name.starts_with("char_") => {
                strings::call(name, args, heap, location)
            }
            _ => numeric::call(name, args, host, heap, location),
        }
    }
    fn resource(&mut self, heap: &mut Heap) -> (usize, Value) {
        let id = self.next_id;
        self.next_id += 1;
        (id, pointer(heap, Some(Value::Resource(id))))
    }
}

pub(super) fn length(length: usize, location: Location) -> Result<i32, Diagnostic> {
    i32::try_from(length).map_err(|_| location.error("value exceeds the C0 size limit"))
}

fn without_nul(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Some(index) = bytes.iter().position(|&byte| byte == 0) {
        bytes.truncate(index);
    }
    bytes
}

pub(super) fn host_text(bytes: Vec<u8>, location: Location) -> Result<Vec<u8>, Diagnostic> {
    let text = without_nul(bytes);
    if text.is_ascii() {
        Ok(text)
    } else {
        Err(location.error("C0 text input must be ASCII"))
    }
}

pub(super) fn ascii_char(byte: u8, location: Location) -> Result<u8, Diagnostic> {
    if byte.is_ascii() {
        Ok(byte)
    } else {
        Err(location.error("character code must be between 0 and 127"))
    }
}

fn decimal_bytes(value: i32, buffer: &mut [u8; 11]) -> &[u8] {
    let mut magnitude = value.unsigned_abs();
    let mut start = buffer.len();
    loop {
        start -= 1;
        buffer[start] = b'0' + (magnitude % 10) as u8;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    if value < 0 {
        start -= 1;
        buffer[start] = b'-';
    }
    &buffer[start..]
}

pub(super) fn pointer(heap: &mut Heap, value: Option<Value>) -> Value {
    Value::Pointer(value.map(|value| heap.block(vec![value])))
}

pub(super) fn resource_id(value: &Value, location: Location) -> Result<usize, Diagnostic> {
    match value {
        Value::Pointer(None) => Err(location.error("resource handle is NULL")),
        Value::Pointer(Some(memory)) => match memory.borrow().first() {
            Some(Value::Resource(id)) => Ok(*id),
            _ => Err(location.error("invalid native resource handle")),
        },
        _ => Err(location.error("invalid native resource handle")),
    }
}

#[cfg(test)]
mod tests {
    use super::{header, is_formatted};

    #[test]
    fn library_catalog_preserves_headers_and_format_rules() {
        assert!(header("conio").unwrap().contains("void println(string s);"));
        assert!(
            header("string")
                .unwrap()
                .contains("int string_length(string s);")
        );
        assert_eq!(header("inexistente"), None);
        assert!(is_formatted("printf"));
        assert!(is_formatted("format"));
    }
}
