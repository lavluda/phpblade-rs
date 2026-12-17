#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod compile;
mod expr;
mod render;
mod value;

pub use expr::{Env, Functions, Scope};
pub use render::{Renderer, Views};
pub use value::{Date, Key, Val};

/// A template or expression problem. The message matches the PHP exception text where PHP has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BladeError {
    pub message: String,
}

impl BladeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for BladeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for BladeError {}

/// PHP `e()`: `htmlspecialchars($value, ENT_QUOTES, 'UTF-8')`.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            other => out.push(other),
        }
    }

    out
}
