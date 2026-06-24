//! `Expression` signal.
//!
//! Parameters:
//! - `expression`: expression string using variables `s0`, `s1`, ...
//! - `signals`: signal ids referenced by variable index.
//!
//! Behavior:
//! - Depends on every signal in `signals`.
//! - Recomputes whenever any dependency value or validity changes.
//! - Supports numeric literals, variables, parentheses, `+`, `-`, `*`, `/`,
//!   unary `-`, unary `!`, comparisons (`>`, `>=`, `<`, `<=`, `==`, `!=`), and
//!   functions `min(...)`, `max(...)`, `exp(...)`, `abs(...)`, `clamp(...)`,
//!   `ln(...)`, `sqrt(...)`, `pow(...)`, `sign(...)`, and
//!   `if(condition, true_value, false_value)`.
//! - Comparisons emit `1.0` for true and `0.0` for false.
//! - Unary `!` emits `1.0` when its input is `0.0`, otherwise `0.0`.
//! - Is valid only when every referenced input signal needed for evaluation is
//!   valid.
//! - Recomputes during end-of-packet cleanup when any dependency changes during
//!   that phase.

use algo_mm_config::SignalConfig;
use algo_mm_core::SignalId;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue, required_id,
    required_signal_id_array_param, required_string_param,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompareOp {
    Gt,
    Gte,
    Lt,
    Lte,
    Eq,
    Neq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Function {
    Min,
    Max,
    Exp,
    Abs,
    Clamp,
    Ln,
    Sqrt,
    Pow,
    Sign,
    If,
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Number(f64),
    Var(usize),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Compare {
        op: CompareOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Function {
        function: Function,
        args: Vec<Expr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Var(usize),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Bang,
    Gt,
    Gte,
    Lt,
    Lte,
    EqEq,
    BangEq,
    LParen,
    RParen,
    Comma,
}

#[derive(Clone, Debug)]
struct ExpressionSignal {
    id: SignalId,
    expression: Expr,
    dependencies: Vec<SignalId>,
    value: SignalValue,
    is_valid: bool,
}

impl Signal for ExpressionSignal {
    fn id(&self) -> &SignalId {
        &self.id
    }

    fn dependencies(&self) -> &[SignalId] {
        &self.dependencies
    }

    fn on_signal_update(&mut self, ctx: &SignalContext) -> SignalUpdate {
        self.recompute(ctx)
    }

    fn on_signal_valid_update(&mut self, ctx: &SignalContext) -> SignalUpdate {
        self.recompute(ctx)
    }

    fn on_end_of_packet_signal_changed(&mut self, ctx: &SignalContext) -> SignalUpdate {
        self.recompute(ctx)
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl ExpressionSignal {
    fn recompute(&mut self, ctx: &SignalContext) -> SignalUpdate {
        match self.expression.eval(ctx, &self.dependencies) {
            Some(value) => self.set_number_and_validity(Some(value)),
            None => self.set_number_and_validity(None),
        }
    }
}

impl MutableSignalState for ExpressionSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

impl Expr {
    fn eval(&self, ctx: &SignalContext, dependencies: &[SignalId]) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Var(index) => {
                let dependency = dependencies.get(*index)?;
                if !ctx.is_valid(dependency) {
                    return None;
                }
                ctx.number(dependency)
            }
            Self::Neg(expr) => Some(-expr.eval(ctx, dependencies)?),
            Self::Not(expr) => Some(if expr.eval(ctx, dependencies)? == 0.0 {
                1.0
            } else {
                0.0
            }),
            Self::Binary { op, left, right } => {
                let left = left.eval(ctx, dependencies)?;
                let right = right.eval(ctx, dependencies)?;
                Some(match op {
                    BinaryOp::Add => left + right,
                    BinaryOp::Sub => left - right,
                    BinaryOp::Mul => left * right,
                    BinaryOp::Div => left / right,
                })
            }
            Self::Compare { op, left, right } => {
                let left = left.eval(ctx, dependencies)?;
                let right = right.eval(ctx, dependencies)?;
                let result = match op {
                    CompareOp::Gt => left > right,
                    CompareOp::Gte => left >= right,
                    CompareOp::Lt => left < right,
                    CompareOp::Lte => left <= right,
                    CompareOp::Eq => left == right,
                    CompareOp::Neq => left != right,
                };
                Some(if result { 1.0 } else { 0.0 })
            }
            Self::Function { function, args } => match function {
                Function::Min => args
                    .iter()
                    .map(|arg| arg.eval(ctx, dependencies))
                    .try_fold(f64::INFINITY, |best, value| Some(best.min(value?))),
                Function::Max => args
                    .iter()
                    .map(|arg| arg.eval(ctx, dependencies))
                    .try_fold(f64::NEG_INFINITY, |best, value| Some(best.max(value?))),
                Function::Exp => Some(args.first()?.eval(ctx, dependencies)?.exp()),
                Function::Abs => Some(args.first()?.eval(ctx, dependencies)?.abs()),
                Function::Clamp => Some(clamp_value(
                    args.first()?.eval(ctx, dependencies)?,
                    args.get(1)?.eval(ctx, dependencies)?,
                    args.get(2)?.eval(ctx, dependencies)?,
                )),
                Function::Ln => Some(args.first()?.eval(ctx, dependencies)?.ln()),
                Function::Sqrt => Some(args.first()?.eval(ctx, dependencies)?.sqrt()),
                Function::Pow => Some(
                    args.first()?
                        .eval(ctx, dependencies)?
                        .powf(args.get(1)?.eval(ctx, dependencies)?),
                ),
                Function::Sign => Some(sign_value(args.first()?.eval(ctx, dependencies)?)),
                Function::If => {
                    let condition = args.first()?.eval(ctx, dependencies)?;
                    if condition != 0.0 {
                        args.get(1)?.eval(ctx, dependencies)
                    } else {
                        args.get(2)?.eval(ctx, dependencies)
                    }
                }
            },
        }
    }

    fn max_var_index(&self) -> Option<usize> {
        match self {
            Self::Number(_) => None,
            Self::Var(index) => Some(*index),
            Self::Neg(expr) | Self::Not(expr) => expr.max_var_index(),
            Self::Binary { left, right, .. } | Self::Compare { left, right, .. } => {
                left.max_var_index().max(right.max_var_index())
            }
            Self::Function { args, .. } => args.iter().filter_map(Self::max_var_index).max(),
        }
    }
}

fn clamp_value(value: f64, min: f64, max: f64) -> f64 {
    if value.is_nan() || min.is_nan() || max.is_nan() || min > max {
        f64::NAN
    } else {
        value.max(min).min(max)
    }
}

fn sign_value(value: f64) -> f64 {
    if value.is_nan() {
        f64::NAN
    } else if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

pub(crate) fn build_expression_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let expression = required_string_param(config, "expression")?;
    let dependencies = required_signal_id_array_param(config, "signals")?;
    let parsed = parse_expression(&expression).map_err(|message| BuildError::InvalidField {
        signal: config.id.clone(),
        field: "expression".to_owned(),
        message,
    })?;
    if let Some(index) = parsed.max_var_index()
        && index >= dependencies.len()
    {
        return Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "expression".to_owned(),
            message: format!(
                "references s{index}, but only {} input signals were provided",
                dependencies.len()
            ),
        });
    }

    Ok(Box::new(ExpressionSignal {
        id: required_id(config)?,
        expression: parsed,
        dependencies,
        value: SignalValue::default(),
        is_valid: false,
    }))
}

fn parse_expression(input: &str) -> Result<Expr, String> {
    let tokens = tokenize(input)?;
    let mut parser = Parser::new(tokens);
    let expr = parser.parse_comparison()?;
    if parser.peek().is_some() {
        return Err(format!("unexpected token {}", parser.describe_peek()));
    }
    Ok(expr)
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < input.len() {
        let Some(ch) = input[index..].chars().next() else {
            break;
        };
        if ch.is_whitespace() {
            index += ch.len_utf8();
            continue;
        }

        match ch {
            '+' => {
                tokens.push(Token::Plus);
                index += 1;
            }
            '-' => {
                tokens.push(Token::Minus);
                index += 1;
            }
            '*' => {
                tokens.push(Token::Star);
                index += 1;
            }
            '/' => {
                tokens.push(Token::Slash);
                index += 1;
            }
            '!' => {
                if input[index + 1..].starts_with('=') {
                    tokens.push(Token::BangEq);
                    index += 2;
                } else {
                    tokens.push(Token::Bang);
                    index += 1;
                }
            }
            '(' => {
                tokens.push(Token::LParen);
                index += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                index += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                index += 1;
            }
            '>' => {
                if input[index + 1..].starts_with('=') {
                    tokens.push(Token::Gte);
                    index += 2;
                } else {
                    tokens.push(Token::Gt);
                    index += 1;
                }
            }
            '<' => {
                if input[index + 1..].starts_with('=') {
                    tokens.push(Token::Lte);
                    index += 2;
                } else {
                    tokens.push(Token::Lt);
                    index += 1;
                }
            }
            '=' => {
                if input[index + 1..].starts_with('=') {
                    tokens.push(Token::EqEq);
                    index += 2;
                } else {
                    return Err("expected '=' after '='".to_owned());
                }
            }
            '0'..='9' | '.' => {
                let (token, next_index) = tokenize_number(input, index)?;
                tokens.push(token);
                index = next_index;
            }
            _ if ch.is_ascii_alphabetic() || ch == '_' => {
                let (token, next_index) = tokenize_ident(input, index)?;
                tokens.push(token);
                index = next_index;
            }
            _ => return Err(format!("unexpected character '{ch}'")),
        }
    }
    Ok(tokens)
}

fn tokenize_number(input: &str, start: usize) -> Result<(Token, usize), String> {
    let bytes = input.as_bytes();
    let mut index = start;
    let mut saw_digit = false;

    while index < input.len() && bytes[index].is_ascii_digit() {
        index += 1;
        saw_digit = true;
    }
    if index < input.len() && bytes[index] == b'.' {
        index += 1;
        while index < input.len() && bytes[index].is_ascii_digit() {
            index += 1;
            saw_digit = true;
        }
    }
    if !saw_digit {
        return Err("expected digit in numeric literal".to_owned());
    }
    if index < input.len() && matches!(bytes[index], b'e' | b'E') {
        let exponent_start = index;
        index += 1;
        if index < input.len() && matches!(bytes[index], b'+' | b'-') {
            index += 1;
        }
        let mut saw_exponent_digit = false;
        while index < input.len() && bytes[index].is_ascii_digit() {
            index += 1;
            saw_exponent_digit = true;
        }
        if !saw_exponent_digit {
            return Err("expected exponent digits in numeric literal".to_owned());
        }
        debug_assert!(index > exponent_start);
    }

    let raw = &input[start..index];
    let value = raw
        .parse::<f64>()
        .map_err(|_| format!("invalid numeric literal {raw}"))?;
    Ok((Token::Number(value), index))
}

fn tokenize_ident(input: &str, start: usize) -> Result<(Token, usize), String> {
    let mut end = start;
    while end < input.len() {
        let Some(ch) = input[end..].chars().next() else {
            break;
        };
        if ch.is_ascii_alphanumeric() || ch == '_' {
            end += ch.len_utf8();
        } else {
            break;
        }
    }

    let ident = &input[start..end];
    if let Some(var_index) = ident.strip_prefix('s')
        && !var_index.is_empty()
        && var_index.chars().all(|ch| ch.is_ascii_digit())
    {
        let var_index = var_index
            .parse::<usize>()
            .map_err(|_| format!("variable {ident} is too large"))?;
        return Ok((Token::Var(var_index), end));
    }
    Ok((Token::Ident(ident.to_owned()), end))
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, index: 0 }
    }

    fn parse_comparison(&mut self) -> Result<Expr, String> {
        let left = self.parse_add_sub()?;
        let Some(op) = self.parse_compare_op() else {
            return Ok(left);
        };
        let right = self.parse_add_sub()?;
        Ok(Expr::Compare {
            op,
            left: Box::new(left),
            right: Box::new(right),
        })
    }

    fn parse_add_sub(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_mul_div()?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinaryOp::Add,
                Some(Token::Minus) => BinaryOp::Sub,
                _ => break,
            };
            self.index += 1;
            let right = self.parse_mul_div()?;
            expr = Expr::Binary {
                op,
                left: Box::new(expr),
                right: Box::new(right),
            };
        }
        Ok(expr)
    }

    fn parse_mul_div(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinaryOp::Mul,
                Some(Token::Slash) => BinaryOp::Div,
                _ => break,
            };
            self.index += 1;
            let right = self.parse_unary()?;
            expr = Expr::Binary {
                op,
                left: Box::new(expr),
                right: Box::new(right),
            };
        }
        Ok(expr)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Some(Token::Minus) => {
                self.index += 1;
                Ok(Expr::Neg(Box::new(self.parse_unary()?)))
            }
            Some(Token::Bang) => {
                self.index += 1;
                Ok(Expr::Not(Box::new(self.parse_unary()?)))
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.peek().cloned() {
            Some(Token::Number(value)) => {
                self.index += 1;
                Ok(Expr::Number(value))
            }
            Some(Token::Var(index)) => {
                self.index += 1;
                Ok(Expr::Var(index))
            }
            Some(Token::Ident(ident)) => {
                self.index += 1;
                self.parse_function_call(ident)
            }
            Some(Token::LParen) => {
                self.index += 1;
                let expr = self.parse_comparison()?;
                self.expect_rparen()?;
                Ok(expr)
            }
            Some(_) => Err(format!("unexpected token {}", self.describe_peek())),
            None => Err("unexpected end of expression".to_owned()),
        }
    }

    fn parse_function_call(&mut self, ident: String) -> Result<Expr, String> {
        let function = match ident.as_str() {
            "min" => Function::Min,
            "max" => Function::Max,
            "exp" => Function::Exp,
            "abs" => Function::Abs,
            "clamp" => Function::Clamp,
            "ln" => Function::Ln,
            "sqrt" => Function::Sqrt,
            "pow" => Function::Pow,
            "sign" => Function::Sign,
            "if" => Function::If,
            _ => return Err(format!("unknown function {ident}")),
        };
        self.expect_lparen()?;
        let mut args = Vec::new();
        if matches!(self.peek(), Some(Token::RParen)) {
            self.index += 1;
        } else {
            loop {
                args.push(self.parse_comparison()?);
                match self.peek() {
                    Some(Token::Comma) => self.index += 1,
                    Some(Token::RParen) => {
                        self.index += 1;
                        break;
                    }
                    _ => return Err(format!("expected ',' or ')', got {}", self.describe_peek())),
                }
            }
        }

        match function {
            Function::Min | Function::Max if args.is_empty() => {
                Err(format!("{ident} requires at least one argument"))
            }
            Function::Exp if args.len() != 1 => Err("exp requires exactly one argument".to_owned()),
            Function::Abs if args.len() != 1 => Err("abs requires exactly one argument".to_owned()),
            Function::Clamp if args.len() != 3 => {
                Err("clamp requires exactly three arguments".to_owned())
            }
            Function::Ln if args.len() != 1 => Err("ln requires exactly one argument".to_owned()),
            Function::Sqrt if args.len() != 1 => {
                Err("sqrt requires exactly one argument".to_owned())
            }
            Function::Pow if args.len() != 2 => {
                Err("pow requires exactly two arguments".to_owned())
            }
            Function::Sign if args.len() != 1 => {
                Err("sign requires exactly one argument".to_owned())
            }
            Function::If if args.len() != 3 => {
                Err("if requires exactly three arguments".to_owned())
            }
            _ => Ok(Expr::Function { function, args }),
        }
    }

    fn parse_compare_op(&mut self) -> Option<CompareOp> {
        let op = match self.peek()? {
            Token::Gt => CompareOp::Gt,
            Token::Gte => CompareOp::Gte,
            Token::Lt => CompareOp::Lt,
            Token::Lte => CompareOp::Lte,
            Token::EqEq => CompareOp::Eq,
            Token::BangEq => CompareOp::Neq,
            _ => return None,
        };
        self.index += 1;
        Some(op)
    }

    fn expect_lparen(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(Token::LParen) => {
                self.index += 1;
                Ok(())
            }
            _ => Err(format!("expected '(', got {}", self.describe_peek())),
        }
    }

    fn expect_rparen(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(Token::RParen) => {
                self.index += 1;
                Ok(())
            }
            _ => Err(format!("expected ')', got {}", self.describe_peek())),
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.index)
    }

    fn describe_peek(&self) -> String {
        self.peek()
            .map(describe_token)
            .unwrap_or_else(|| "end of expression".to_owned())
    }
}

fn describe_token(token: &Token) -> String {
    match token {
        Token::Number(value) => format!("number {value}"),
        Token::Var(index) => format!("s{index}"),
        Token::Ident(value) => value.clone(),
        Token::Plus => "+".to_owned(),
        Token::Minus => "-".to_owned(),
        Token::Star => "*".to_owned(),
        Token::Slash => "/".to_owned(),
        Token::Bang => "!".to_owned(),
        Token::Gt => ">".to_owned(),
        Token::Gte => ">=".to_owned(),
        Token::Lt => "<".to_owned(),
        Token::Lte => "<=".to_owned(),
        Token::EqEq => "==".to_owned(),
        Token::BangEq => "!=".to_owned(),
        Token::LParen => "(".to_owned(),
        Token::RParen => ")".to_owned(),
        Token::Comma => ",".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SignalRegistry, ValuationRuntime,
        test_support::{assert_notification, signal_config},
    };
    use algo_mm_core::Side;
    use algo_mm_feed::{Feed, FeedTradeUpdate, TradeUpdate};
    use serde_json::Value;

    #[test]
    fn expression_evaluates_arithmetic_functions_and_comparisons() {
        let runtime = ValuationRuntime::from_configs(
            &[
                signal_config("Constant:a", "Constant", vec![("value", Value::from(2.0))]),
                signal_config("Constant:b", "Constant", vec![("value", Value::from(3.0))]),
                signal_config("Constant:c", "Constant", vec![("value", Value::from(-4.0))]),
                signal_config(
                    "Expression:math",
                    "Expression",
                    vec![
                        (
                            "expression",
                            Value::String(
                                "min(s0 + s1 * 2, max(s2, -1), exp(0), abs(s2 + 1))".to_owned(),
                            ),
                        ),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Constant:a".to_owned()),
                                Value::String("Constant:b".to_owned()),
                                Value::String("Constant:c".to_owned()),
                            ]),
                        ),
                    ],
                ),
                signal_config(
                    "Expression:compare",
                    "Expression",
                    vec![
                        (
                            "expression",
                            Value::String(
                                "!(s0 == 0) + (s1 >= 3) + (s0 != s1) + (s0 != 2) + -s2".to_owned(),
                            ),
                        ),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Constant:a".to_owned()),
                                Value::String("Constant:b".to_owned()),
                                Value::String("Constant:c".to_owned()),
                            ]),
                        ),
                    ],
                ),
                signal_config(
                    "Expression:functions",
                    "Expression",
                    vec![
                        (
                            "expression",
                            Value::String(
                                "clamp(s2, -2, 2) + ln(exp(0)) + sqrt(s0 + s1 + 11) + pow(s0, s1 - 1) + sign(s2) + sign(0) + sign(s1) + if(s0 > s1, 100, 7)"
                                    .to_owned(),
                            ),
                        ),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Constant:a".to_owned()),
                                Value::String("Constant:b".to_owned()),
                                Value::String("Constant:c".to_owned()),
                            ]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(runtime.is_valid(&SignalId::from("Expression:math")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:math")),
            Some(SignalValue::Number(-1.0))
        );
        assert!(runtime.is_valid(&SignalId::from("Expression:compare")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:compare")),
            Some(SignalValue::Number(7.0))
        );
        assert!(runtime.is_valid(&SignalId::from("Expression:functions")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:functions")),
            Some(SignalValue::Number(13.0))
        );
    }

    #[test]
    fn if_evaluates_only_selected_branch() {
        let runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "Constant:true",
                    "Constant",
                    vec![("value", Value::from(1.0))],
                ),
                signal_config(
                    "Constant:false",
                    "Constant",
                    vec![("value", Value::from(0.0))],
                ),
                signal_config(
                    "Constant:selected",
                    "Constant",
                    vec![("value", Value::from(42.0))],
                ),
                signal_config(
                    "Midpoint:missing",
                    "Midpoint",
                    vec![("instrument", Value::String("EX.MISSING".to_owned()))],
                ),
                signal_config(
                    "Expression:true_branch",
                    "Expression",
                    vec![
                        ("expression", Value::String("if(s0, s1, s2)".to_owned())),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Constant:true".to_owned()),
                                Value::String("Constant:selected".to_owned()),
                                Value::String("Midpoint:missing".to_owned()),
                            ]),
                        ),
                    ],
                ),
                signal_config(
                    "Expression:false_branch",
                    "Expression",
                    vec![
                        ("expression", Value::String("if(s0, s2, s1)".to_owned())),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Constant:false".to_owned()),
                                Value::String("Constant:selected".to_owned()),
                                Value::String("Midpoint:missing".to_owned()),
                            ]),
                        ),
                    ],
                ),
                signal_config(
                    "Expression:invalid_condition",
                    "Expression",
                    vec![
                        ("expression", Value::String("if(s0, s1, s1)".to_owned())),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Midpoint:missing".to_owned()),
                                Value::String("Constant:selected".to_owned()),
                            ]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(!runtime.is_valid(&SignalId::from("Midpoint:missing")));
        for id in ["Expression:true_branch", "Expression:false_branch"] {
            assert!(runtime.is_valid(&SignalId::from(id)));
            assert_eq!(
                runtime.signal_value(&SignalId::from(id)),
                Some(SignalValue::Number(42.0))
            );
        }
        assert!(!runtime.is_valid(&SignalId::from("Expression:invalid_condition")));
    }

    #[test]
    fn expression_updates_with_trade_attr_impulse_and_resets_at_end_of_packet() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "TradeAttrImpulse:signed_quantity",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("signed_quantity".to_owned())),
                    ],
                ),
                signal_config(
                    "Expression:is_trade",
                    "Expression",
                    vec![
                        ("expression", Value::String("!(s0 == 0)".to_owned())),
                        (
                            "signals",
                            Value::Array(vec![Value::String(
                                "TradeAttrImpulse:signed_quantity".to_owned(),
                            )]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(runtime.is_valid(&SignalId::from("Expression:is_trade")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:is_trade")),
            Some(SignalValue::Number(0.0))
        );

        let mut feed = Feed::new("EX.A");
        runtime.apply_feed_subscriptions(&mut feed);
        let updates = runtime.on_trade_update(&FeedTradeUpdate::new(
            feed,
            TradeUpdate::new(1, Side::Buy, 10.25, 7.5),
        ));

        assert_notification(&updates, "Expression:is_trade", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:is_trade")),
            Some(SignalValue::Number(1.0))
        );

        let updates = runtime.on_end_of_packet();

        assert_notification(&updates, "Expression:is_trade", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:is_trade")),
            Some(SignalValue::Number(0.0))
        );
    }

    #[test]
    fn rejects_expression_signal_with_unknown_variable_reference() {
        let error = ValuationRuntime::from_configs(
            &[
                signal_config("Constant:a", "Constant", vec![("value", Value::from(2.0))]),
                signal_config(
                    "Expression:bad",
                    "Expression",
                    vec![
                        ("expression", Value::String("s1 + 1".to_owned())),
                        (
                            "signals",
                            Value::Array(vec![Value::String("Constant:a".to_owned())]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("Expression:bad")),
                field: "expression".to_owned(),
                message: "references s1, but only 1 input signals were provided".to_owned(),
            }
        );
    }

    #[test]
    fn rejects_expression_signal_with_invalid_syntax() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "Expression:bad",
                "Expression",
                vec![
                    ("expression", Value::String("min()".to_owned())),
                    ("signals", Value::Array(Vec::new())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("Expression:bad")),
                field: "expression".to_owned(),
                message: "min requires at least one argument".to_owned(),
            }
        );
    }

    #[test]
    fn rejects_functions_with_wrong_argument_count() {
        let cases = [
            ("abs(1, 2)", "abs requires exactly one argument"),
            ("clamp(1, 2)", "clamp requires exactly three arguments"),
            ("ln()", "ln requires exactly one argument"),
            ("sqrt(1, 2)", "sqrt requires exactly one argument"),
            ("pow(2)", "pow requires exactly two arguments"),
            ("sign()", "sign requires exactly one argument"),
            ("if(1, 2)", "if requires exactly three arguments"),
        ];

        for (expression, message) in cases {
            assert_eq!(parse_expression(expression).unwrap_err(), message);
        }
    }
}
