use crate::BladeError;
use crate::expr::{self, Expr};

#[derive(Debug, Clone)]
pub enum Node {
    Text(String),
    Echo {
        expression: Expr,
        raw: bool,
    },
    If {
        branches: Vec<(Expr, Vec<Node>)>,
        otherwise: Option<Vec<Node>>,
    },
    Foreach {
        iterable: Expr,
        key: Option<String>,
        value: String,
        body: Vec<Node>,
    },
    Include {
        view: String,
        data: Option<Expr>,
    },
    Section {
        name: String,
        body: Vec<Node>,
        show: bool,
    },
    Yield(String),
}

#[derive(Debug, Clone)]
pub struct Template {
    pub nodes: Vec<Node>,
    /// The parent view name.
    pub extends: Option<String>,
}

/// Blade directives that exist but are not supported. They fail instead of printing as text.
const UNSUPPORTED: &[&str] = &[
    "php",
    "endphp",
    "isset",
    "endisset",
    "unless",
    "endunless",
    "forelse",
    "empty",
    "endforelse",
    "for",
    "endfor",
    "while",
    "endwhile",
    "switch",
    "case",
    "break",
    "continue",
    "default",
    "endswitch",
    "once",
    "endonce",
    "push",
    "endpush",
    "prepend",
    "endprepend",
    "stack",
    "csrf",
    "method",
    "auth",
    "endauth",
    "guest",
    "endguest",
    "can",
    "cannot",
    "env",
    "production",
    "includeIf",
    "includeWhen",
    "includeUnless",
    "includeFirst",
    "each",
    "component",
    "endcomponent",
    "slot",
    "endslot",
    "parent",
    "append",
    "stop",
    "overwrite",
    "lang",
    "endlang",
    "json",
    "class",
    "style",
    "checked",
    "selected",
    "disabled",
    "readonly",
    "required",
    "error",
    "enderror",
    "props",
    "aware",
    "verbatim",
    "endverbatim",
    "livewire",
    "vite",
    "dd",
    "dump",
    "use",
    "inject",
    "hasSection",
    "sectionMissing",
    "elseunless",
];

pub fn compile(source: &str) -> Result<Template, BladeError> {
    let mut parser = Compiler {
        source,
        position: 0,
        text: String::new(),
        extends: None,
    };
    let (nodes, end) = parser.block(&[])?;
    debug_assert!(end.is_none());

    let mut nodes = nodes;
    let extends = parser.extends.take();
    if extends.is_some() {
        trim_leading_newlines(&mut nodes);
    }

    Ok(Template { nodes, extends })
}

/// PHP `ltrim($contents, "\n")` of the compiled file, which runs when the view has `@extends`.
fn trim_leading_newlines(nodes: &mut Vec<Node>) {
    if let Some(Node::Text(text)) = nodes.first_mut() {
        let trimmed = text.trim_start_matches('\n').to_owned();
        if trimmed.is_empty() {
            nodes.remove(0);
        } else {
            *text = trimmed;
        }
    }
}

struct Compiler<'a> {
    source: &'a str,
    position: usize,
    text: String,
    extends: Option<String>,
}

/// What ended a block.
#[derive(Debug, PartialEq, Eq)]
enum End {
    Endif,
    Elseif(String),
    Else,
    Endforeach,
    Endsection,
    Show,
}

impl Compiler<'_> {
    /// Parse nodes until a directive that closes the enclosing block. `closers` names the ends the caller accepts.
    fn block(&mut self, closers: &[&str]) -> Result<(Vec<Node>, Option<End>), BladeError> {
        let mut nodes = Vec::new();

        while self.position < self.source.len() {
            let rest = &self.source[self.position..];

            if rest.starts_with("{{--") {
                let end = rest
                    .find("--}}")
                    .ok_or_else(|| BladeError::new("Unclosed Blade comment"))?;
                self.position += end + 4;
            } else if rest.starts_with("{!!") {
                let end = rest.find("!!}").ok_or_else(|| BladeError::new("Unclosed {!! !!}"))?;
                let expression = expr::parse(rest[3..end].trim())?;
                self.flush(&mut nodes);
                nodes.push(Node::Echo { expression, raw: true });
                self.position += end + 3;
            } else if rest.starts_with("@{{") {
                self.text.push_str("{{");
                self.position += 3;
            } else if rest.starts_with("{{") {
                let end = rest.find("}}").ok_or_else(|| BladeError::new("Unclosed {{ }}"))?;
                let expression = expr::parse(rest[2..end].trim())?;
                self.flush(&mut nodes);
                nodes.push(Node::Echo { expression, raw: false });
                self.position += end + 2;
            } else if rest.starts_with('@') && self.directive_allowed() {
                if let Some(end) = self.directive(&mut nodes, closers)? {
                    return Ok((nodes, Some(end)));
                }
            } else {
                let character = rest.chars().next().unwrap_or_default();
                self.text.push(character);
                self.position += character.len_utf8();
            }
        }

        self.flush(&mut nodes);

        Ok((nodes, None))
    }

    fn flush(&mut self, nodes: &mut Vec<Node>) {
        if !self.text.is_empty() {
            nodes.push(Node::Text(std::mem::take(&mut self.text)));
        }
    }

    /// The Blade pattern starts with `\B@`: the character before the `@` must not be a word character.
    fn directive_allowed(&self) -> bool {
        self.source[..self.position]
            .chars()
            .next_back()
            .is_none_or(|previous| !(previous.is_ascii_alphanumeric() || previous == '_'))
    }

    fn swallow_line_break(&mut self) {
        let rest = &self.source[self.position..];
        if rest.starts_with("\r\n") {
            self.position += 2;
        } else if rest.starts_with('\n') {
            self.position += 1;
        }
    }

    /// Parse one directive at the cursor. Returns `Some(end)` when it closes the current block.
    fn directive(&mut self, nodes: &mut Vec<Node>, closers: &[&str]) -> Result<Option<End>, BladeError> {
        let start = self.position;
        let rest = &self.source[start..];
        let after_at = &rest[1..];

        let escaped = after_at.starts_with('@');
        let name_source = if escaped { &after_at[1..] } else { after_at };
        let name_length = name_source
            .char_indices()
            .find(|(_, character)| !(character.is_ascii_alphanumeric() || *character == '_'))
            .map_or(name_source.len(), |(index, _)| index);
        if name_length == 0 {
            self.text.push('@');
            self.position += 1;

            return Ok(None);
        }
        let name = &name_source[..name_length];
        let mut cursor = start + 1 + usize::from(escaped) + name_length;

        let spaces_length = self.source[cursor..].len() - self.source[cursor..].trim_start_matches([' ', '\t']).len();
        let spaces = &self.source[cursor..cursor + spaces_length];
        let after_spaces = cursor + spaces_length;
        let arguments = if self.source[after_spaces..].starts_with('(') {
            let close = matching_paren(&self.source[after_spaces..])
                .ok_or_else(|| BladeError::new(format!("Unbalanced parentheses after @{name}")))?;
            let arguments = &self.source[after_spaces + 1..after_spaces + close];
            cursor = after_spaces + close + 1;

            Some(arguments)
        } else {
            None
        };

        if escaped {
            // `@@name(args)` prints `@name(args)`.
            self.text.push_str(&self.source[start + 1..cursor]);
            self.position = cursor;

            return Ok(None);
        }

        let known = matches!(
            name,
            "extends"
                | "section"
                | "endsection"
                | "show"
                | "yield"
                | "if"
                | "elseif"
                | "else"
                | "endif"
                | "foreach"
                | "endforeach"
                | "include"
        );
        if !known {
            if UNSUPPORTED.contains(&name) {
                return Err(BladeError::new(format!(
                    "The Blade directive @{name} is not supported by the renderer"
                )));
            }
            // Not a directive: Blade leaves the text as it is.
            self.text.push_str(&self.source[start..cursor]);
            self.position = cursor;

            return Ok(None);
        }

        fn require<'b>(name: &str, arguments: Option<&'b str>) -> Result<&'b str, BladeError> {
            arguments.ok_or_else(|| BladeError::new(format!("@{name} needs arguments")))
        }

        // The text so far belongs to this block. Spaces after a closing directive belong to what follows the block.
        self.flush(nodes);
        self.position = cursor;
        if spaces_length > 0 && arguments.is_none() {
            // The compiler adds the spaces back after `?>`, so the line break after them stays.
            self.text.push_str(spaces);
            self.position = after_spaces;
        } else if name != "extends" {
            // `<?php ... ?>` swallows one line break right after it. `@extends` compiles to nothing.
            self.swallow_line_break();
        }

        match name {
            "extends" => {
                let view = expr::parse_name(require(name, arguments)?)?;
                self.extends = Some(view);
            }
            "yield" => {
                let section = expr::parse_name(require(name, arguments)?)?;
                nodes.push(Node::Yield(section));
            }
            "include" => {
                let (view, data) = expr::parse_name_and_value(require(name, arguments)?)?;
                nodes.push(Node::Include { view: view, data });
            }
            "section" => {
                let (section, content) = expr::parse_name_and_value(require(name, arguments)?)?;
                if let Some(expression) = content {
                    nodes.push(Node::Section {
                        name: section,
                        body: vec![Node::Echo { expression, raw: false }],
                        show: false,
                    });

                    return Ok(None);
                }
                let (body, end) = self.block(&["endsection", "show"])?;
                let show = match end {
                    Some(End::Endsection) => false,
                    Some(End::Show) => true,
                    _ => return Err(BladeError::new(format!("@section('{section}') is not closed"))),
                };
                nodes.push(Node::Section {
                    name: section,
                    body,
                    show,
                });
            }
            "foreach" => {
                let (iterable, key, value) = expr::parse_foreach(require(name, arguments)?)?;
                let (body, end) = self.block(&["endforeach"])?;
                if end != Some(End::Endforeach) {
                    return Err(BladeError::new("@foreach is not closed"));
                }
                nodes.push(Node::Foreach {
                    iterable,
                    key,
                    value,
                    body,
                });
            }
            "if" => {
                let condition = expr::parse(require(name, arguments)?)?;
                nodes.push(self.conditional(condition)?);
            }
            "endif" | "endforeach" | "endsection" | "show" | "else" | "elseif" => {
                let (end, accepted) = match name {
                    "endif" => (End::Endif, "endif"),
                    "endforeach" => (End::Endforeach, "endforeach"),
                    "endsection" => (End::Endsection, "endsection"),
                    "show" => (End::Show, "show"),
                    "else" => (End::Else, "else"),
                    _ => (End::Elseif(require(name, arguments)?.to_owned()), "elseif"),
                };
                if !closers.contains(&accepted) {
                    return Err(BladeError::new(format!("Unexpected @{name}")));
                }

                return Ok(Some(end));
            }
            _ => {}
        }

        Ok(None)
    }

    /// Parse the branches of an `@if` whose condition is already read, up to `@endif`.
    fn conditional(&mut self, first_condition: Expr) -> Result<Node, BladeError> {
        let mut branches = Vec::new();
        let mut otherwise = None;
        let mut condition = Some(first_condition);

        loop {
            let (body, end) = self.block(&["endif", "else", "elseif"])?;
            match (condition.take(), end) {
                (Some(current), Some(End::Endif)) => {
                    branches.push((current, body));

                    break;
                }
                (Some(current), Some(End::Else)) => {
                    branches.push((current, body));
                    let (else_body, end) = self.block(&["endif"])?;
                    if end != Some(End::Endif) {
                        return Err(BladeError::new("@else is not closed"));
                    }
                    otherwise = Some(else_body);

                    break;
                }
                (Some(current), Some(End::Elseif(arguments))) => {
                    branches.push((current, body));
                    condition = Some(expr::parse(&arguments)?);
                }
                _ => return Err(BladeError::new("@if is not closed")),
            }
        }

        Ok(Node::If { branches, otherwise })
    }
}

/// The index of the `)` that closes the `(` at the start of `text`. Blade counts parentheses and ignores quotes.
fn matching_paren(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (index, character) in text.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }

    None
}
