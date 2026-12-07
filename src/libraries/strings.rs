use super::*;

pub(super) fn call(
    name: &str,
    args: &[Value],
    heap: &mut Heap,
    location: Location,
) -> Result<Value, Diagnostic> {
    Ok(match (name, args) {
        ("string_length", [Value::String(text)]) => Value::Int(length(text.len(), location)?),
        ("string_charat", [Value::String(text), Value::Int(index)]) => {
            let character = text
                .get(*index as usize)
                .ok_or_else(|| location.error("character index out of bounds"))?;
            Value::Char(ascii_char(*character, location)?)
        }
        ("string_join", [Value::String(left), Value::String(right)]) => {
            Value::string([left.as_ref(), right.as_ref()].concat())
        }
        ("string_sub", [Value::String(text), Value::Int(start), Value::Int(end)]) => {
            let text = text
                .get(*start as usize..*end as usize)
                .ok_or_else(|| location.error("substring range out of bounds"))?;
            Value::string(text)
        }
        ("string_equal", [Value::String(left), Value::String(right)]) => Value::Bool(left == right),
        ("string_compare", [Value::String(left), Value::String(right)]) => {
            Value::Int(left.cmp(right) as i32)
        }
        ("string_frombool", [Value::Bool(value)]) => Value::string(value.to_string().into_bytes()),
        ("string_fromint", [Value::Int(value)]) => Value::string(value.to_string().into_bytes()),
        ("string_fromchar", [Value::Char(value)]) => Value::string(if *value == 0 {
            Vec::new()
        } else {
            vec![*value]
        }),
        ("string_tolower", [Value::String(text)]) => Value::string(text.to_ascii_lowercase()),
        ("string_to_chararray", [Value::String(text)]) => {
            let chars = text
                .iter()
                .copied()
                .chain([0])
                .map(|byte| ascii_char(byte, location).map(Value::Char))
                .collect::<Result<_, _>>()?;
            Value::Array(Some(heap.block(chars)))
        }
        ("string_from_chararray", [Value::Array(array)]) => {
            let Some(array) = array else {
                return Err(location.error("character array has no null terminator"));
            };
            let array = array.borrow();
            let length = array
                .iter()
                .position(|value| matches!(value, Value::Char(0)))
                .ok_or_else(|| location.error("character array has no null terminator"))?;
            let text = array[..length]
                .iter()
                .map(|value| {
                    let Value::Char(character) = value else {
                        return Err(invalid_arguments(name, location));
                    };
                    ascii_char(*character, location)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Value::string(text)
        }
        ("string_terminated", [Value::Array(array), Value::Int(limit)]) => {
            let limit = usize::try_from(*limit)
                .map_err(|_| location.error("negative character array limit"))?;
            if limit > array.as_ref().map_or(0, |array| array.borrow().len()) {
                return Err(location.error("character array limit out of bounds"));
            }
            Value::Bool(array.as_ref().is_some_and(|array| {
                array.borrow()[..limit]
                    .iter()
                    .any(|value| matches!(value, Value::Char(0)))
            }))
        }
        ("char_ord", [Value::Char(character)]) => {
            Value::Int(i32::from(ascii_char(*character, location)?))
        }
        ("char_chr", [Value::Int(number)]) => {
            if !(0..=127).contains(number) {
                return Err(location.error("character code must be between 0 and 127"));
            }
            Value::Char(*number as u8)
        }
        _ => return Err(invalid_arguments(name, location)),
    })
}
