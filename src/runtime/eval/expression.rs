use super::scope::{Frame, Place};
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
impl<'a, H: RuntimeHost> Evaluator<'a, '_, H> {
    pub(super) fn default_value(&mut self, ty: &Type) -> Value {
        match ty {
            Type::Int => Value::Int(0),
            Type::Bool => Value::Bool(false),
            Type::Char => Value::Char(0),
            Type::String => Value::string([]),
            Type::Pointer(_) => Value::Pointer(None),
            Type::Array(_) => Value::Array(None),
            Type::Struct(name) => {
                let fields = self.program.structures[name.as_str()]
                    .iter()
                    .map(|binding| self.default_value(&binding.ty))
                    .collect();
                Value::Struct(name.clone(), self.heap.block(fields))
            }
            Type::Null | Type::Void => unreachable!("validated allocation type"),
        }
    }

    pub(super) fn place<'e>(
        &mut self,
        expression: &'e Expression,
        frame: &Frame,
    ) -> Result<Place<'e>, Diagnostic> {
        let location = expression.location;
        Ok(match &expression.kind {
            ExpressionKind::Variable(name) => Place::Local(name),
            ExpressionKind::Group(inner) => return self.place(inner, frame),
            ExpressionKind::Unary("*", value) => match self.expression(value, frame)? {
                Value::Pointer(Some(memory)) => Place::Slot(memory, 0),
                Value::Pointer(None) => Place::Invalid(location.error("null pointer dereference")),
                _ => unreachable!("validated dereference"),
            },
            ExpressionKind::Field(base, field) => {
                let base = self.place(base, frame)?;
                if matches!(base, Place::Invalid(_)) {
                    return Ok(base);
                }
                let Value::Struct(name, memory) = base.read(frame)? else {
                    unreachable!("validated field receiver")
                };
                let index = self.program.structures[name.as_str()]
                    .iter()
                    .position(|binding| binding.name == *field)
                    .expect("validated field name");
                Place::Slot(memory, index)
            }
            ExpressionKind::Index(base, index) => {
                let Value::Array(memory) = self.expression(base, frame)? else {
                    unreachable!("validated array receiver")
                };
                let Value::Int(index) = self.expression(index, frame)? else {
                    unreachable!("validated array index")
                };
                let length = memory.as_ref().map_or(0, |values| values.borrow().len());
                if index >= 0 && (index as usize) < length {
                    Place::Slot(memory.expect("nonempty array"), index as usize)
                } else {
                    Place::Invalid(
                        location.error(format!("array index {index} is outside length {length}")),
                    )
                }
            }
            _ => unreachable!("validated memory expression"),
        })
    }

    pub(super) fn expression(
        &mut self,
        expression: &Expression,
        frame: &Frame,
    ) -> Result<Value, Diagnostic> {
        let location = expression.location;
        match &expression.kind {
            ExpressionKind::Literal(literal) => Ok(literal.into()),
            ExpressionKind::Group(inner) => self.expression(inner, frame),
            ExpressionKind::Variable(_)
            | ExpressionKind::Unary("*", _)
            | ExpressionKind::Index(..)
            | ExpressionKind::Field(..) => self.place(expression, frame)?.read(frame),
            ExpressionKind::Call(name, expressions) => {
                let args = expressions
                    .iter()
                    .map(|value| self.expression(value, frame))
                    .collect::<Result<_, _>>()?;
                self.call(name, args, location)
            }
            ExpressionKind::Unary(operator, operand) => {
                Ok(unary(operator, self.expression(operand, frame)?))
            }
            ExpressionKind::Binary(operator, left, right) => {
                let left = self.expression(left, frame)?;
                if matches!(
                    (*operator, &left),
                    ("&&", Value::Bool(false)) | ("||", Value::Bool(true))
                ) {
                    return Ok(left);
                }
                let right = self.expression(right, frame)?;
                binary(operator, left, right, location)
            }
            ExpressionKind::Conditional(condition, yes, no) => {
                let branch = if boolean(self.expression(condition, frame)?) {
                    yes
                } else {
                    no
                };
                self.expression(branch, frame)
            }
            ExpressionKind::Allocate(ty, None) => {
                let value = self.default_value(ty);
                Ok(Value::Pointer(Some(self.heap.block(vec![value]))))
            }
            ExpressionKind::Allocate(ty, Some(length)) => {
                let Value::Int(length) = self.expression(length, frame)? else {
                    unreachable!("validated array length")
                };
                let length =
                    usize::try_from(length).map_err(|_| location.error("negative array length"))?;
                let mut elements = Vec::new();
                elements
                    .try_reserve_exact(length)
                    .map_err(|_| location.error("could not allocate array"))?;
                elements.resize_with(length, || self.default_value(ty));
                Ok(Value::Array(Some(self.heap.block(elements))))
            }
            ExpressionKind::Length(array) => {
                let Value::Array(memory) = self.expression(array, frame)? else {
                    unreachable!("validated length operand")
                };
                Ok(Value::Int(
                    memory.map_or(0, |array| array.borrow().len() as i32),
                ))
            }
            ExpressionKind::Result => Ok(frame.result.clone().expect("validated result binding")),
        }
    }
}
