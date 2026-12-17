//! `tests/fixtures.json` holds templates and data with the output, or the error, of Laravel's own Blade engine.

use std::collections::HashMap;

use blade::{BladeError, Date, Env, Renderer, Scope, Val, Views};
use serde_json::Value;

struct MapViews(HashMap<String, String>);

impl Views for MapViews {
    fn source(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}

fn functions(name: &str, arguments: &[Val]) -> Option<Result<Val, BladeError>> {
    match (name, arguments) {
        ("shout", [text]) => Some(
            text.to_php_string()
                .map(|text| Val::Str(format!("{}!", text.to_uppercase()))),
        ),
        _ => None,
    }
}

#[test]
fn output_matches_laravel() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures.json")).unwrap();
    let mut wrong = Vec::new();
    for case in &cases {
        let views = MapViews(serde_json::from_value(case["views"].clone()).unwrap());
        let env = Env {
            functions: &functions,
            now: Date::parse("2024-01-01").unwrap(),
        };
        let data: Scope = case["data"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), Val::from_json(value)))
            .collect();
        let got = Renderer::new(&views, env).render("v", &data);
        let same = match &got {
            Ok(html) => case["output"].as_str() == Some(html),
            Err(_) => case.get("error").is_some(),
        };
        if !same {
            wrong.push(format!(
                "{}: php={} {} rust={got:?}",
                case["name"], case["output"], case["error"]
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} differ\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}
