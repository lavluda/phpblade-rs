# phpblade-rs

Renders a small subset of [Laravel Blade](https://laravel.com/docs/blade) templates in
Rust and evaluates the PHP expressions in them. It is for Rust programs that must render
the templates of an existing PHP application without changing them.

```toml
[dependencies]
phpblade-rs = { git = "https://github.com/lavluda/phpblade-rs", tag = "v0.1.0" }
```

```rust
use blade::{Date, Env, Renderer, Scope, Val, Views};

struct Hello;

impl Views for Hello {
    fn source(&self, name: &str) -> Option<String> {
        (name == "hello").then(|| "Hello {{ $name }}".to_owned())
    }
}

let env = Env { functions: &|_, _| None, now: Date::parse("2026-01-31 09:00")? };
let data = Scope::from([("name".to_owned(), Val::Str("Ada & Bob".to_owned()))]);
assert_eq!(Renderer::new(&Hello, env).render("hello", &data)?, "Hello Ada &amp; Bob");
# Ok::<(), blade::BladeError>(())
```

## Supported

- `{{ }}` (escaped like PHP `e()`), `{!! !!}`, `{{-- --}}`, `@{{ }}`, `@@name`
- `@extends`, `@section` (block or `@section('name', $value)`), `@endsection`, `@show`,
  `@yield('name')`, `@include`
- `@if`, `@elseif`, `@else`, `@endif`, `@foreach`, `@endforeach`
- Variables, array access, arrays, `.`, `??`, `?:`, `&&`, `||`, `!`, `==`, `===`, `!=`,
  `!==`, casts to int, string and bool, `isset()`, `empty()`
- `date()`, `preg_replace()` (with the syntax of the `regex` crate), and of Carbon
  `now()`, `parse()`, `format()` and `diffInDays($date, true)`

The tests render templates with Laravel's own engine and compare the output byte for
byte, line breaks included.

Other functions, such as `__()` or `route()`, come from your program through
`Env::functions`. It is asked first, so it can also replace a built-in function.

## Not supported

Other Blade directives and other PHP. They give an error instead of wrong output. An
unknown `@name` is printed as text, as Blade does.

Two differences from PHP: `Carbon::parse()` refuses an impossible date, such as month
257, and it reads only ISO 8601 dates and times (`2026-01-31`, `2026-01-31 09:00:00`,
with an optional zone).

The [Go version](https://github.com/lavluda/phpblade) supports much more of Blade.
