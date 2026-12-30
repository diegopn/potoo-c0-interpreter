use super::*;

pub(super) fn call(
    name: &str,
    args: &[Value],
    heap: &mut Heap,
    location: Location,
) -> Result<Value, Diagnostic> {
    Ok(match (name, args) {
        ("parse_bool", [Value::String(text)]) => {
            let value = match text.as_ref() {
                b"true" => Some(Value::Bool(true)),
                b"false" => Some(Value::Bool(false)),
                _ => None,
            };
            pointer(heap, value)
        }
        ("parse_int", [Value::String(text), Value::Int(base)]) => {
            pointer(heap, parse_int(text, *base, location)?.map(Value::Int))
        }
        ("num_tokens", [Value::String(text)]) => {
            Value::Int(length(tokens(text).count(), location)?)
        }
        ("parse_tokens", [Value::String(text)]) => {
            Value::Array(Some(heap.block(tokens(text).map(Value::string).collect())))
        }
        ("int_tokens" | "parse_ints", [Value::String(text), Value::Int(base)]) => {
            let base = parse_base(*base, location)?;
            if name == "int_tokens" {
                Value::Bool(tokens(text).all(|token| integer(token, base).is_some()))
            } else {
                let numbers = tokens(text)
                    .map(|token| integer(token, base).map(Value::Int))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| location.error("string contains an invalid integer token"))?;
                Value::Array(Some(heap.block(numbers)))
            }
        }
        _ => return Err(invalid_arguments(name, location)),
    })
}

fn tokens(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|byte| byte.is_ascii_whitespace() || *byte == b'\x0b')
        .filter(|part| !part.is_empty())
}

fn parse_base(base: i32, location: Location) -> Result<u32, Diagnostic> {
    if !(2..=36).contains(&base) {
        return Err(location.error("integer base must be between 2 and 36"));
    }
    Ok(base as u32)
}

fn parse_int(text: &[u8], base: i32, location: Location) -> Result<Option<i32>, Diagnostic> {
    Ok(integer(text, parse_base(base, location)?))
}

pub(super) fn integer(text: &[u8], base: u32) -> Option<i32> {
    let text = std::str::from_utf8(text)
        .ok()?
        .trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == '\x0b');
    let (negative, digits) = if let Some(digits) = text.strip_prefix('-') {
        (true, digits)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let digits = if base == 16 {
        digits
            .strip_prefix("0x")
            .or_else(|| digits.strip_prefix("0X"))
            .unwrap_or(digits)
    } else {
        digits
    };
    if digits.is_empty() || !digits.chars().all(|digit| digit.is_digit(base)) {
        return None;
    }
    let magnitude = u32::from_str_radix(digits, base).ok()?;
    match (negative, base) {
        (true, _) if magnitude <= 1 << 31 => Some(magnitude.cast_signed().wrapping_neg()),
        (false, 16) => Some(magnitude.cast_signed()),
        (false, _) => i32::try_from(magnitude).ok(),
        _ => None,
    }
}
