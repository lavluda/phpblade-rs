use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::compile::{self, Node, Template};
use crate::expr::{Env, Scope};
use crate::value::{Key, Val};
use crate::{BladeError, escape};

/// Where template sources come from. The name is as the caller or the template wrote it, such as
/// `mail.welcome` or `emails::mail.welcome`.
pub trait Views {
    fn source(&self, name: &str) -> Option<String>;
}

/// One render session: PHP keeps the sections in the view factory for the length of the outermost `render()`.
pub struct Renderer<'a> {
    views: &'a dyn Views,
    env: Env<'a>,
    templates: RefCell<HashMap<String, Rc<Template>>>,
}

#[derive(Default)]
struct State {
    sections: HashMap<String, String>,
}

impl<'a> Renderer<'a> {
    pub fn new(views: &'a dyn Views, env: Env<'a>) -> Self {
        Self {
            views,
            env,
            templates: RefCell::default(),
        }
    }

    /// PHP `View::exists`.
    pub fn exists(&self, view: &str) -> bool {
        self.views.source(view).is_some()
    }

    /// PHP `view($name, $data)->render()`.
    pub fn render(&self, view: &str, data: &Scope) -> Result<String, BladeError> {
        let mut state = State::default();

        self.render_view(view, &mut data.clone(), &mut state)
    }

    fn template(&self, name: &str) -> Result<Rc<Template>, BladeError> {
        if let Some(template) = self.templates.borrow().get(name) {
            return Ok(Rc::clone(template));
        }
        let source = self
            .views
            .source(name)
            .ok_or_else(|| BladeError::new(format!("View [{name}] not found.")))?;
        let template = Rc::new(
            compile::compile(&source).map_err(|error| BladeError::new(format!("{} (view {name})", error.message)))?,
        );
        self.templates
            .borrow_mut()
            .insert(name.to_owned(), Rc::clone(&template));

        Ok(template)
    }

    fn render_view(&self, name: &str, scope: &mut Scope, state: &mut State) -> Result<String, BladeError> {
        let template = self.template(name)?;
        let mut out = String::new();

        self.nodes(&template.nodes, scope, state, &mut out)
            .map_err(|error| BladeError::new(format!("{} (View: {name})", error.message)))?;

        if let Some(parent) = &template.extends {
            out.push('\n');
            out.push_str(&self.render_view(parent, scope, state)?);
        }

        // `PhpEngine::get` returns `ltrim(ob_get_clean())` for every view, an included one too.
        Ok(out.trim_start_matches([' ', '\t', '\n', '\r', '\0', '\x0B']).to_owned())
    }

    fn nodes(&self, nodes: &[Node], scope: &mut Scope, state: &mut State, out: &mut String) -> Result<(), BladeError> {
        for node in nodes {
            match node {
                Node::Text(text) => out.push_str(text),
                Node::Echo { expression, raw } => {
                    let value = expression.eval(scope, &self.env)?;
                    let text = match &value {
                        Val::Array(_) if !raw => {
                            return Err(BladeError::new(
                                "htmlspecialchars(): Argument #1 ($string) must be of type string, array given",
                            ));
                        }
                        other => other.to_php_string()?,
                    };
                    if *raw {
                        out.push_str(&text)
                    } else {
                        out.push_str(&escape(&text))
                    }
                }
                Node::If { branches, otherwise } => {
                    let mut matched = false;
                    for (condition, body) in branches {
                        if condition.eval(scope, &self.env)?.is_truthy() {
                            self.nodes(body, scope, state, out)?;
                            matched = true;

                            break;
                        }
                    }
                    if let (false, Some(body)) = (matched, otherwise) {
                        self.nodes(body, scope, state, out)?;
                    }
                }
                Node::Foreach {
                    iterable,
                    key,
                    value,
                    body,
                } => {
                    let Val::Array(items) = iterable.eval(scope, &self.env)? else {
                        return Err(BladeError::new("foreach() argument must be of type array|object"));
                    };
                    for (item_key, item) in items {
                        if let Some(name) = key {
                            scope.insert(name.clone(), key_value(&item_key));
                        }
                        scope.insert(value.clone(), item);
                        self.nodes(body, scope, state, out)?;
                    }
                }
                Node::Include { view, data } => {
                    let mut included = scope.clone();
                    if let Some(data) = data {
                        let Val::Array(items) = data.eval(scope, &self.env)? else {
                            return Err(BladeError::new("@include data must be an array"));
                        };
                        for (item_key, item) in items {
                            included.insert(item_key.to_string(), item);
                        }
                    }
                    out.push_str(&self.render_view(view, &mut included, state)?);
                }
                Node::Section { name, body, show } => {
                    let mut captured = String::new();
                    self.nodes(body, scope, state, &mut captured)?;
                    state.sections.entry(name.clone()).or_insert(captured);
                    if *show {
                        out.push_str(state.sections.get(name).map_or("", String::as_str));
                    }
                }
                Node::Yield(name) => out.push_str(state.sections.get(name).map_or("", String::as_str)),
            }
        }

        Ok(())
    }
}

fn key_value(key: &Key) -> Val {
    match key {
        Key::Int(int) => Val::Int(*int),
        Key::Str(text) => Val::Str(text.clone()),
    }
}
