mod arguments;
mod file;
mod images;
mod numeric;
mod parsing;
mod strings;
mod terminal;

use std::{collections::HashMap, io::BufRead, sync::Arc};

use crate::{
    Diagnostic, Location, RuntimeHost,
    heap::{Heap, Memory, Value},
    syntax::{Expression, ExpressionKind, Literal, Type},
};

pub(crate) fn header(name: &str) -> Option<&'static str> {
    Some(match name {
        "conio" => {
            "
            void print(string s);
            void println(string s);
            void printint(int n);
            void printbool(bool b);
            void printchar(char c);
            void flush();
            bool eof();
            string readline() /*@requires !eof(); @*/ ;
            void printf();
        "
        }
        "string" => {
            "
            int string_length(string s);
            char string_charat(string s, int n);
            string string_join(string a, string b);
            string string_sub(string s, int start, int end);
            bool string_equal(string a, string b);
            int string_compare(string a, string b);
            string string_frombool(bool b);
            string string_fromint(int i);
            string string_fromchar(char c) /*@requires c != '\\0'; @*/ ;
            string string_tolower(string s);
            char[] string_to_chararray(string s);
            string string_from_chararray(char[] A);
            bool string_terminated(char[] A, int n);
            int char_ord(char c);
            char char_chr(int n);
            string format();
        "
        }
        "parse" => {
            "
            bool* parse_bool(string s);
            int* parse_int(string s, int base);
            int num_tokens(string s);
            string[] parse_tokens(string s);
            bool int_tokens(string s, int base);
            int[] parse_ints(string s, int base) /*@requires int_tokens(s, base); @*/ ;
        "
        }
        "file" => {
            "
            struct file;
            typedef struct file* file_t;
            bool file_closed(file_t f);
            file_t file_read(string path);
            void file_close(file_t f);
            bool file_eof(file_t f);
            string file_readline(file_t f) /*@requires !file_eof(f); @*/ ;
        "
        }
        "args" => {
            "
            struct args { int argc; string[] argv; };
            void args_flag(string name, bool* value);
            void args_int(string name, int* value);
            void args_string(string name, string* value);
            typedef struct args* args_t;
            args_t args_parse();
        "
        }
        "img" => {
            "
            struct image;
            typedef struct image* image_t;
            image_t image_create(int width, int height);
            image_t image_clone(image_t image);
            void image_destroy(image_t image);
            image_t image_subimage(image_t image, int x, int y, int w, int h);
            image_t image_load(string path);
            void image_save(image_t image, string path);
            int image_width(image_t image);
            int image_height(image_t image);
            int[] image_data(image_t image);
        "
        }
        "rand" => numeric::RAND,
        "util" => numeric::UTIL,
        "fpt" => numeric::FPT,
        "dub" => numeric::DUB,
        "curses" => terminal::HEADER,
        _ => return None,
    })
}

pub(crate) fn is_formatted(name: &str) -> bool {
    matches!(name, "printf" | "format")
}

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
