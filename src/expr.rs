//! The supported PHP expressions. The parser rejects anything else with a message, so a template that needs more PHP
//! fails loudly.

use std::collections::HashMap;

use regex::Regex;

use crate::BladeError;
use crate::value::{Date, Key, Val};

#[derive(Debug, Clone)]
pub enum Expr {
    Lit(Val),
    Var(String),
    Index(Box<Expr>, Box<Expr>),
    Array(Vec<(Option<Expr>, Expr)>),
    Concat(Box<Expr>, Box<Expr>),
    Coalesce(Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Option<Box<Expr>>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Equal(Box<Expr>, Box<Expr>, bool, bool),
    Cast(Cast, Box<Expr>),
    Isset(Vec<Expr>),
    Empty(Box<Expr>),
    Call(String, Vec<Expr>),
    StaticCall(String, String, Vec<Expr>),
    Method(Box<Expr>, String, Vec<Expr>),
}

#[derive(Debug, Clone, Copy)]
pub enum Cast {
    Int,
    String,
    Bool,
}

pub type Scope = HashMap<String, Val>;

/// The functions of your application, such as `__()` or `route()`: the name and the arguments. `None` means that the
/// function does not exist.
pub type Functions<'a> = &'a dyn Fn(&str, &[Val]) -> Option<Result<Val, BladeError>>;

/// What a template needs from the world around it.
pub struct Env<'a> {
    pub functions: Functions<'a>,
    /// The result of `Carbon::now()` and `date()`.
    pub now: Date,
}

// ---- lexer ----

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Var(String),
    Ident(String),
    Str(String),
    Int(i64),
    Float(f64),
    Op(&'static str),
}

const OPERATORS: &[&str] = &[
    "===", "!==", "??", "&&", "||", "==", "!=", "=>", "->", "::", "(", ")", "[", "]", ",", "?", ":", "!", ".", "-",
];

fn lex(source: &str) -> Result<Vec<Token>, BladeError> {
    let characters: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;

    while index < characters.len() {
        let character = characters[index];

        if character.is_whitespace() {
            index += 1;
        } else if character == '$' {
            let (name, next) = take_while(&characters, index + 1, |c| c.is_alphanumeric() || c == '_');
            if name.is_empty() {
                return Err(BladeError::new(format!(
                    "Unsupported PHP in `{source}`: a `$` without a name"
                )));
            }
            tokens.push(Token::Var(name));
            index = next;
        } else if character == '\'' || character == '"' {
            let (text, next) = lex_string(&characters, index, source)?;
            tokens.push(Token::Str(text));
            index = next;
        } else if character.is_ascii_digit() {
            let (number, next) = take_while(&characters, index, |c| c.is_ascii_digit() || c == '.');
            let is_float = number.contains('.');
            if is_float {
                tokens.push(Token::Float(
                    number
                        .parse()
                        .map_err(|_| BladeError::new(format!("Bad number in `{source}`")))?,
                ));
            } else {
                tokens.push(Token::Int(
                    number
                        .parse()
                        .map_err(|_| BladeError::new(format!("Bad number in `{source}`")))?,
                ));
            }
            index = next;
        } else if character.is_alphabetic() || character == '_' || character == '\\' {
            let (name, next) = take_while(&characters, index, |c| c.is_alphanumeric() || c == '_' || c == '\\');
            tokens.push(Token::Ident(name));
            index = next;
        } else {
            let rest: String = characters[index..].iter().take(3).collect();
            let operator = OPERATORS
                .iter()
                .find(|operator| rest.starts_with(**operator))
                .ok_or_else(|| BladeError::new(format!("Unsupported PHP in `{source}`: unexpected `{character}`")))?;
            tokens.push(Token::Op(operator));
            index += operator.len();
        }
    }

    Ok(tokens)
}

fn take_while(characters: &[char], start: usize, accept: impl Fn(char) -> bool) -> (String, usize) {
    let mut end = start;
    while end < characters.len() && accept(characters[end]) {
        end += 1;
    }

    (characters[start..end].iter().collect(), end)
}

fn lex_string(characters: &[char], start: usize, source: &str) -> Result<(String, usize), BladeError> {
    let quote = characters[start];
    let mut text = String::new();
    let mut index = start + 1;

    while index < characters.len() {
        let character = characters[index];
        if character == quote {
            return Ok((text, index + 1));
        }
        if character == '\\' && index + 1 < characters.len() {
            let next = characters[index + 1];
            if quote == '\'' {
                if next == '\'' || next == '\\' {
                    text.push(next);
                    index += 2;
                    continue;
                }
            } else {
                let mapped = match next {
                    'n' => Some('\n'),
                    't' => Some('\t'),
                    'r' => Some('\r'),
                    '"' | '\\' | '$' => Some(next),
                    _ => None,
                };
                if let Some(mapped) = mapped {
                    text.push(mapped);
                    index += 2;
                    continue;
                }
            }
        }
        if quote == '"'
            && character == '$'
            && index + 1 < characters.len()
            && (characters[index + 1].is_alphabetic() || characters[index + 1] == '_' || characters[index + 1] == '{')
        {
            return Err(BladeError::new(format!(
                "Unsupported PHP in `{source}`: variable interpolation in a double-quoted string"
            )));
        }
        text.push(character);
        index += 1;
    }

    Err(BladeError::new(format!("Unterminated string in `{source}`")))
}

// ---- parser ----

pub fn parse(source: &str) -> Result<Expr, BladeError> {
    let mut parser = Parser {
        tokens: lex(source)?,
        position: 0,
        source,
    };
    let expression = parser.expression(0)?;
    if parser.position < parser.tokens.len() {
        return Err(parser.error("unexpected trailing tokens"));
    }

    Ok(expression)
}

/// Split `$items as $item` or `$items as $key => $item` (`@foreach`).
pub fn parse_foreach(source: &str) -> Result<(Expr, Option<String>, String), BladeError> {
    let tokens = lex(source)?;
    let split = tokens
        .iter()
        .position(|token| matches!(token, Token::Ident(name) if name == "as"))
        .ok_or_else(|| BladeError::new(format!("Unsupported @foreach `{source}`")))?;
    let mut parser = Parser {
        tokens: tokens[..split].to_vec(),
        position: 0,
        source,
    };
    let iterable = parser.expression(0)?;
    if parser.position < parser.tokens.len() {
        return Err(parser.error("unexpected tokens before `as`"));
    }

    let names: Vec<&Token> = tokens[split + 1..].iter().collect();
    match names.as_slice() {
        [Token::Var(value)] => Ok((iterable, None, value.clone())),
        [Token::Var(key), Token::Op("=>"), Token::Var(value)] => Ok((iterable, Some(key.clone()), value.clone())),
        _ => Err(BladeError::new(format!("Unsupported @foreach `{source}`"))),
    }
}

/// Split the arguments of `@include('view', [..])` at the top-level comma.
pub fn parse_name_and_value(source: &str) -> Result<(String, Option<Expr>), BladeError> {
    let mut parser = Parser {
        tokens: lex(source)?,
        position: 0,
        source,
    };
    let Token::Str(view) = parser.next()? else {
        return Err(BladeError::new(format!("Unsupported directive argument `{source}`")));
    };
    let data = if parser.eat(&Token::Op(",")) {
        Some(parser.expression(0)?)
    } else {
        None
    };
    if parser.position < parser.tokens.len() {
        return Err(parser.error("unexpected trailing tokens"));
    }

    Ok((view, data))
}

/// The one string argument of `@extends`, `@section` and `@yield`.
pub fn parse_name(source: &str) -> Result<String, BladeError> {
    match lex(source)?.as_slice() {
        [Token::Str(name)] => Ok(name.clone()),
        _ => Err(BladeError::new(format!("Unsupported directive argument `{source}`"))),
    }
}

struct Parser<'a> {
    tokens: Vec<Token>,
    position: usize,
    source: &'a str,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> BladeError {
        BladeError::new(format!("Unsupported PHP in `{}`: {message}", self.source))
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn next(&mut self) -> Result<Token, BladeError> {
        let token = self
            .tokens
            .get(self.position)
            .cloned()
            .ok_or_else(|| self.error("the expression ends too early"))?;
        self.position += 1;

        Ok(token)
    }

    fn eat(&mut self, token: &Token) -> bool {
        if self.peek() == Some(token) {
            self.position += 1;
            return true;
        }

        false
    }

    fn expect(&mut self, operator: &'static str) -> Result<(), BladeError> {
        if self.eat(&Token::Op(operator)) {
            Ok(())
        } else {
            Err(self.error(&format!("expected `{operator}`")))
        }
    }

    /// Binding power, low to high: ternary, `??` (right), `||`, `&&`, comparison, `.`.
    fn expression(&mut self, min_power: u8) -> Result<Expr, BladeError> {
        let mut left = self.unary()?;

        while let Some(Token::Op(operator)) = self.peek().cloned() {
            let (power, right_assoc) = match operator {
                "?" => (1, false),
                "??" => (2, true),
                "||" => (3, false),
                "&&" => (4, false),
                "==" | "!=" | "===" | "!==" => (5, false),
                "." => (6, false),
                _ => break,
            };
            if power < min_power {
                break;
            }
            self.position += 1;

            if operator == "?" {
                let when_true = if self.eat(&Token::Op(":")) {
                    None
                } else {
                    let branch = self.expression(2)?;
                    self.expect(":")?;
                    Some(Box::new(branch))
                };
                let when_false = self.expression(2)?;
                left = Expr::Ternary(Box::new(left), when_true, Box::new(when_false));
                continue;
            }

            let right = self.expression(if right_assoc { power } else { power + 1 })?;
            left = match operator {
                "??" => Expr::Coalesce(Box::new(left), Box::new(right)),
                "||" => Expr::Or(Box::new(left), Box::new(right)),
                "&&" => Expr::And(Box::new(left), Box::new(right)),
                "." => Expr::Concat(Box::new(left), Box::new(right)),
                "==" => Expr::Equal(Box::new(left), Box::new(right), false, false),
                "!=" => Expr::Equal(Box::new(left), Box::new(right), false, true),
                "===" => Expr::Equal(Box::new(left), Box::new(right), true, false),
                _ => Expr::Equal(Box::new(left), Box::new(right), true, true),
            };
        }

        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, BladeError> {
        if self.eat(&Token::Op("!")) {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.eat(&Token::Op("-")) {
            return match self.unary()? {
                Expr::Lit(Val::Int(int)) => Ok(Expr::Lit(Val::Int(-int))),
                Expr::Lit(Val::Float(float)) => Ok(Expr::Lit(Val::Float(-float))),
                _ => Err(self.error("a minus sign before something other than a number")),
            };
        }
        if let (Some(Token::Op("(")), Some(Token::Ident(name)), Some(Token::Op(")"))) = (
            self.tokens.get(self.position),
            self.tokens.get(self.position + 1),
            self.tokens.get(self.position + 2),
        ) {
            let cast = match name.as_str() {
                "int" | "integer" => Some(Cast::Int),
                "string" => Some(Cast::String),
                "bool" | "boolean" => Some(Cast::Bool),
                _ => None,
            };
            if let Some(cast) = cast {
                self.position += 3;

                return Ok(Expr::Cast(cast, Box::new(self.unary()?)));
            }
        }

        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, BladeError> {
        let mut expression = self.primary()?;

        loop {
            if self.eat(&Token::Op("[")) {
                let index = self.expression(0)?;
                self.expect("]")?;
                expression = Expr::Index(Box::new(expression), Box::new(index));
            } else if self.eat(&Token::Op("->")) {
                let Token::Ident(name) = self.next()? else {
                    return Err(self.error("a method name is missing"));
                };
                self.expect("(")?;
                let arguments = self.arguments()?;
                expression = Expr::Method(Box::new(expression), name, arguments);
            } else {
                return Ok(expression);
            }
        }
    }

    fn arguments(&mut self) -> Result<Vec<Expr>, BladeError> {
        let mut arguments = Vec::new();
        if self.eat(&Token::Op(")")) {
            return Ok(arguments);
        }
        loop {
            arguments.push(self.expression(0)?);
            if self.eat(&Token::Op(")")) {
                return Ok(arguments);
            }
            self.expect(",")?;
        }
    }

    fn primary(&mut self) -> Result<Expr, BladeError> {
        match self.next()? {
            Token::Var(name) => Ok(Expr::Var(name)),
            Token::Str(text) => Ok(Expr::Lit(Val::Str(text))),
            Token::Int(int) => Ok(Expr::Lit(Val::Int(int))),
            Token::Float(float) => Ok(Expr::Lit(Val::Float(float))),
            Token::Op("(") => {
                let inner = self.expression(0)?;
                self.expect(")")?;

                Ok(inner)
            }
            Token::Op("[") => self.array(),
            Token::Ident(name) => self.name(name),
            Token::Op(operator) => Err(self.error(&format!("unexpected `{operator}`"))),
        }
    }

    fn array(&mut self) -> Result<Expr, BladeError> {
        let mut items = Vec::new();
        if self.eat(&Token::Op("]")) {
            return Ok(Expr::Array(items));
        }
        loop {
            let first = self.expression(0)?;
            if self.eat(&Token::Op("=>")) {
                items.push((Some(first), self.expression(0)?));
            } else {
                items.push((None, first));
            }
            if self.eat(&Token::Op("]")) {
                return Ok(Expr::Array(items));
            }
            self.expect(",")?;
            if self.eat(&Token::Op("]")) {
                return Ok(Expr::Array(items));
            }
        }
    }

    fn name(&mut self, name: String) -> Result<Expr, BladeError> {
        match name.to_lowercase().as_str() {
            "true" => return Ok(Expr::Lit(Val::Bool(true))),
            "false" => return Ok(Expr::Lit(Val::Bool(false))),
            "null" => return Ok(Expr::Lit(Val::Null)),
            _ => {}
        }

        if self.eat(&Token::Op("::")) {
            let Token::Ident(method) = self.next()? else {
                return Err(self.error("a static method name is missing"));
            };
            self.expect("(")?;
            let arguments = self.arguments()?;

            return Ok(Expr::StaticCall(
                name.trim_start_matches('\\').to_owned(),
                method,
                arguments,
            ));
        }

        self.expect("(")?;
        let arguments = self.arguments()?;

        match name.to_lowercase().as_str() {
            "isset" => Ok(Expr::Isset(arguments)),
            "empty" if arguments.len() == 1 => Ok(Expr::Empty(Box::new(
                arguments.into_iter().next().unwrap_or(Expr::Lit(Val::Null)),
            ))),
            _ => Ok(Expr::Call(name.trim_start_matches('\\').to_owned(), arguments)),
        }
    }
}

// ---- evaluation ----

impl Expr {
    pub fn eval(&self, scope: &Scope, env: &Env<'_>) -> Result<Val, BladeError> {
        match self {
            Self::Lit(value) => Ok(value.clone()),
            Self::Var(name) => scope
                .get(name)
                .cloned()
                .ok_or_else(|| BladeError::new(format!("Undefined variable ${name}"))),
            Self::Index(base, index) => {
                let base_value = base.eval(scope, env)?;
                let key = Key::from_val(&index.eval(scope, env)?)?;

                match &base_value {
                    Val::Array(_) => base_value
                        .get(&key)
                        .cloned()
                        .ok_or_else(|| BladeError::new(format!("Undefined array key {}", quote_key(&key)))),
                    Val::Null => Ok(Val::Null),
                    _ => Ok(Val::Null),
                }
            }
            Self::Array(items) => {
                let mut array = Vec::new();
                let mut next_index = 0;
                for (key, value) in items {
                    let value = value.eval(scope, env)?;
                    let key = match key {
                        Some(key) => Key::from_val(&key.eval(scope, env)?)?,
                        None => Key::Int(next_index),
                    };
                    if let Key::Int(int) = key {
                        next_index = next_index.max(int + 1);
                    }
                    array.push((key, value));
                }

                Ok(Val::Array(array))
            }
            Self::Concat(left, right) => Ok(Val::Str(format!(
                "{}{}",
                left.eval(scope, env)?.to_php_string()?,
                right.eval(scope, env)?.to_php_string()?
            ))),
            Self::Coalesce(left, right) => match left.eval_quiet(scope, env)? {
                Some(value) if !value.is_null() => Ok(value),
                _ => right.eval(scope, env),
            },
            Self::Ternary(condition, when_true, when_false) => {
                let condition_value = condition.eval(scope, env)?;
                if condition_value.is_truthy() {
                    match when_true {
                        Some(branch) => branch.eval(scope, env),
                        None => Ok(condition_value),
                    }
                } else {
                    when_false.eval(scope, env)
                }
            }
            Self::And(left, right) => Ok(Val::Bool(
                left.eval(scope, env)?.is_truthy() && right.eval(scope, env)?.is_truthy(),
            )),
            Self::Or(left, right) => Ok(Val::Bool(
                left.eval(scope, env)?.is_truthy() || right.eval(scope, env)?.is_truthy(),
            )),
            Self::Not(inner) => Ok(Val::Bool(!inner.eval(scope, env)?.is_truthy())),
            Self::Equal(left, right, strict, negate) => {
                let (left, right) = (left.eval(scope, env)?, right.eval(scope, env)?);
                let equal = if *strict { left == right } else { left.loose_eq(&right) };

                Ok(Val::Bool(equal != *negate))
            }
            Self::Cast(cast, inner) => cast_value(*cast, inner.eval(scope, env)?),
            Self::Isset(arguments) => {
                for argument in arguments {
                    if argument.eval_quiet(scope, env)?.is_none_or(|value| value.is_null()) {
                        return Ok(Val::Bool(false));
                    }
                }

                Ok(Val::Bool(true))
            }
            Self::Empty(inner) => Ok(Val::Bool(
                !inner.eval_quiet(scope, env)?.is_some_and(|value| value.is_truthy()),
            )),
            Self::Call(name, arguments) => call_function(name, arguments, scope, env),
            Self::StaticCall(class, method, arguments) => call_static(class, method, arguments, scope, env),
            Self::Method(target, method, arguments) => call_method(target, method, arguments, scope, env),
        }
    }

    /// Evaluate like PHP inside `isset()`, `empty()` and `??`: an undefined variable or key gives `None`.
    fn eval_quiet(&self, scope: &Scope, env: &Env<'_>) -> Result<Option<Val>, BladeError> {
        match self {
            Self::Var(name) => Ok(scope.get(name).cloned()),
            Self::Index(base, index) => {
                let Some(base_value) = base.eval_quiet(scope, env)? else {
                    return Ok(None);
                };
                let key = Key::from_val(&index.eval(scope, env)?)?;

                Ok(match &base_value {
                    Val::Array(_) => base_value.get(&key).cloned(),
                    Val::Str(text) => match key {
                        Key::Int(position) if position >= 0 => {
                            text.chars().nth(position as usize).map(|c| Val::Str(c.to_string()))
                        }
                        _ => None,
                    },
                    _ => None,
                })
            }
            other => other.eval(scope, env).map(Some),
        }
    }
}

fn quote_key(key: &Key) -> String {
    match key {
        Key::Int(int) => int.to_string(),
        Key::Str(text) => format!("\"{text}\""),
    }
}

fn cast_value(cast: Cast, value: Val) -> Result<Val, BladeError> {
    match cast {
        Cast::Bool => Ok(Val::Bool(value.is_truthy())),
        Cast::String => Ok(Val::Str(value.to_php_string()?)),
        Cast::Int => Ok(Val::Int(match value {
            Val::Null => 0,
            Val::Bool(flag) => i64::from(flag),
            Val::Int(int) => int,
            Val::Float(float) => float as i64,
            Val::Str(text) => leading_int(&text),
            Val::Array(items) => i64::from(!items.is_empty()),
            Val::Date(date) => date.timestamp.as_second(),
        })),
    }
}

/// PHP `(int) "12abc"` is 12.
fn leading_int(text: &str) -> i64 {
    let trimmed = text.trim_start();
    let end = trimmed
        .char_indices()
        .find(|(index, character)| {
            !(character.is_ascii_digit() || (*index == 0 && (*character == '-' || *character == '+')))
        })
        .map_or(trimmed.len(), |(index, _)| index);

    trimmed[..end].parse().unwrap_or(0)
}

fn call_function(name: &str, arguments: &[Expr], scope: &Scope, env: &Env<'_>) -> Result<Val, BladeError> {
    let values = arguments
        .iter()
        .map(|argument| argument.eval(scope, env))
        .collect::<Result<Vec<_>, _>>()?;

    if let Some(result) = (env.functions)(name, &values) {
        return result;
    }

    match (name, values.as_slice()) {
        ("date", [format]) => Ok(Val::Str(env.now.format(&format.to_php_string()?)?)),
        ("preg_replace", [pattern, replacement, subject]) => {
            let regex = php_regex(&pattern.to_php_string()?)?;
            let replacement = php_replacement(&replacement.to_php_string()?);

            Ok(Val::Str(
                regex
                    .replace_all(&subject.to_php_string()?, replacement.as_str())
                    .into_owned(),
            ))
        }
        _ => Err(BladeError::new(format!(
            "Call to undefined function {name}() with {} argument(s)",
            values.len()
        ))),
    }
}

/// `/pattern/flags` to a `Regex`. Only the flags `i`, `m`, `s` and `x`, and `u` (ignored), are accepted.
fn php_regex(pattern: &str) -> Result<Regex, BladeError> {
    let delimiter = pattern
        .chars()
        .next()
        .ok_or_else(|| BladeError::new("preg_replace(): empty regular expression"))?;
    let end = pattern
        .rfind(delimiter)
        .filter(|end| *end > 0)
        .ok_or_else(|| BladeError::new("preg_replace(): no ending delimiter"))?;
    let body = pattern[1..end].replace(&format!("\\{delimiter}"), &delimiter.to_string());
    let flags: String = pattern[end + 1..]
        .chars()
        .filter(|flag| matches!(flag, 'i' | 'm' | 's' | 'x'))
        .collect();
    let source = if flags.is_empty() {
        body
    } else {
        format!("(?{flags}){body}")
    };

    Regex::new(&source).map_err(|error| BladeError::new(format!("preg_replace(): {error}")))
}

/// PHP `$1` and `\1` to the `regex` crate `${1}`.
fn php_replacement(replacement: &str) -> String {
    let mut out = String::new();
    let characters: Vec<char> = replacement.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if (character == '$' || character == '\\') && characters.get(index + 1).is_some_and(char::is_ascii_digit) {
            out.push_str(&format!("${{{}}}", characters[index + 1]));
            index += 2;
        } else if character == '$' {
            out.push_str("$$");
            index += 1;
        } else {
            out.push(character);
            index += 1;
        }
    }

    out
}

fn call_static(class: &str, method: &str, arguments: &[Expr], scope: &Scope, env: &Env<'_>) -> Result<Val, BladeError> {
    if class != "Carbon\\Carbon" && class != "Carbon" {
        return Err(BladeError::new(format!("Class \"{class}\" not found")));
    }
    let values = arguments
        .iter()
        .map(|argument| argument.eval(scope, env))
        .collect::<Result<Vec<_>, _>>()?;

    match (method, values.as_slice()) {
        ("now", []) => Ok(Val::Date(env.now)),
        ("parse", [text]) => Date::parse(&text.to_php_string()?).map(Val::Date),
        _ => Err(BladeError::new(format!("Call to undefined method {class}::{method}()"))),
    }
}

fn call_method(
    target: &Expr,
    method: &str,
    arguments: &[Expr],
    scope: &Scope,
    env: &Env<'_>,
) -> Result<Val, BladeError> {
    let Val::Date(date) = target.eval(scope, env)? else {
        return Err(BladeError::new(format!(
            "Call to a member function {method}() on a non-object"
        )));
    };
    let values = arguments
        .iter()
        .map(|argument| argument.eval(scope, env))
        .collect::<Result<Vec<_>, _>>()?;

    match (method, values.as_slice()) {
        ("format", [format]) => date.format(&format.to_php_string()?).map(Val::Str),
        ("diffInDays", [Val::Date(other), absolute]) if absolute.is_truthy() => {
            Ok(Val::Int(date.whole_days_between(other)))
        }
        _ => Err(BladeError::new(format!(
            "Call to undefined method Carbon\\Carbon::{method}()"
        ))),
    }
}
