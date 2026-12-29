use super::*;

pub(super) fn unary(operator: &str, value: Value) -> Value {
    match (operator, value) {
        ("!", Value::Bool(value)) => Value::Bool(!value),
        ("~", Value::Int(value)) => Value::Int(!value),
        ("-", Value::Int(value)) => Value::Int(value.wrapping_neg()),
        _ => unreachable!("validated unary operator"),
    }
}

pub(super) fn comparison<T: Ord>(operator: &str, left: T, right: T) -> Option<Value> {
    let result = match operator {
        "==" => left == right,
        "!=" => left != right,
        "<" => left < right,
        "<=" => left <= right,
        ">" => left > right,
        ">=" => left >= right,
        _ => return None,
    };
    Some(Value::Bool(result))
}

pub(super) fn binary(
    operator: &str,
    left: Value,
    right: Value,
    location: Location,
) -> Result<Value, Diagnostic> {
    match (left, right) {
        (Value::Int(left), Value::Int(right)) => {
            if let Some(result) = comparison(operator, left, right) {
                return Ok(result);
            }
            let result = match operator {
                "+" => left.wrapping_add(right),
                "-" => left.wrapping_sub(right),
                "*" => left.wrapping_mul(right),
                "/" | "%" if right == 0 => {
                    return Err(location.error("division or remainder by zero"));
                }
                "/" => left
                    .checked_div(right)
                    .ok_or_else(|| location.error("integer division overflow"))?,
                "%" => left
                    .checked_rem(right)
                    .ok_or_else(|| location.error("integer remainder overflow"))?,
                "&" => left & right,
                "|" => left | right,
                "^" => left ^ right,
                "<<" | ">>" if !(0..32).contains(&right) => {
                    return Err(location.error("shift count must be between 0 and 31"));
                }
                "<<" => left.wrapping_shl(right as u32),
                ">>" => left >> right,
                _ => unreachable!("validated integer operator"),
            };
            Ok(Value::Int(result))
        }
        (Value::Char(left), Value::Char(right)) => {
            Ok(comparison(operator, left, right).expect("validated character operator"))
        }
        (Value::Bool(left), Value::Bool(right)) => Ok(match operator {
            "&&" | "||" => Value::Bool(right),
            _ => comparison(operator, left, right).expect("validated boolean operator"),
        }),
        (Value::Pointer(left), Value::Pointer(right))
        | (Value::Array(left), Value::Array(right)) => {
            let equal = match (left, right) {
                (Some(left), Some(right)) => Rc::ptr_eq(&left, &right),
                (None, None) => true,
                _ => false,
            };
            Ok(Value::Bool(if operator == "==" { equal } else { !equal }))
        }
        _ => unreachable!("validated binary operands"),
    }
}

pub(super) fn boolean(value: Value) -> bool {
    let Value::Bool(value) = value else {
        unreachable!("validated boolean expression")
    };
    value
}
fn scalar_default(ty: &Type) -> Value {
    match ty {
        Type::Int => Value::Int(0),
        Type::Bool => Value::Bool(false),
        Type::Char => Value::Char(0),
        Type::String => Value::string([]),
        Type::Pointer(_) => Value::Pointer(None),
        Type::Array(_) => Value::Array(None),
        Type::Struct(_) | Type::Null | Type::Void => unreachable!("validated scalar type"),
    }
}

impl<'a, H: RuntimeHost> Evaluator<'a, '_, H> {
    pub(super) fn default_value(&mut self, ty: &Type) -> Value {
        if !matches!(ty, Type::Struct(_)) {
            return scalar_default(ty);
        }

        enum Pending<'a> {
            Value(&'a Type),
            Struct(&'a str, usize),
        }

        let mut pending = vec![Pending::Value(ty)];
        let mut values = Vec::new();
        while let Some(item) = pending.pop() {
            match item {
                Pending::Value(Type::Struct(name)) => {
                    let fields = self.program.structures[name.as_str()];
                    pending.push(Pending::Struct(name, fields.len()));
                    pending.extend(fields.iter().rev().map(|field| Pending::Value(&field.ty)));
                }
                Pending::Value(ty) => values.push(scalar_default(ty)),
                Pending::Struct(name, count) => {
                    let fields = values.split_off(values.len() - count);
                    values.push(Value::Struct(name.to_owned(), self.heap.block(fields)));
                }
            }
        }
        values.pop().expect("struct default")
    }
}
