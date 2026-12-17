use jiff::{Timestamp, civil, tz::Offset};
use serde_json::Value as Json;

use crate::BladeError;

/// A PHP value as the templates see it. JSON decoding in PHP (`json_decode(.., true)`) gives the same kinds.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    /// A PHP array: ordered, with integer or string keys.
    Array(Vec<(Key, Val)>),
    /// A `Carbon` instance.
    Date(Date),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Int(i64),
    Str(String),
}

/// A moment with the UTC offset it was written in. `format` shows the local calendar fields.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Date {
    pub timestamp: Timestamp,
    pub offset: Offset,
}

impl Val {
    pub fn from_json(value: &Json) -> Self {
        match value {
            Json::Null => Self::Null,
            Json::Bool(flag) => Self::Bool(*flag),
            Json::Number(number) => match number.as_i64() {
                Some(int) => Self::Int(int),
                None => Self::Float(number.as_f64().unwrap_or_default()),
            },
            Json::String(text) => Self::Str(text.clone()),
            Json::Array(items) => Self::Array(
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| (Key::Int(index as i64), Self::from_json(item)))
                    .collect(),
            ),
            Json::Object(map) => Self::Array(
                map.iter()
                    .map(|(key, item)| (Key::from_name(key), Self::from_json(item)))
                    .collect(),
            ),
        }
    }

    pub fn to_json(&self) -> Json {
        match self {
            Self::Null | Self::Date(_) => Json::Null,
            Self::Bool(flag) => Json::Bool(*flag),
            Self::Int(int) => Json::from(*int),
            Self::Float(float) => serde_json::Number::from_f64(*float).map_or(Json::Null, Json::Number),
            Self::Str(text) => Json::String(text.clone()),
            Self::Array(items) => {
                let is_list = items
                    .iter()
                    .enumerate()
                    .all(|(index, (key, _))| *key == Key::Int(index as i64));
                if is_list {
                    Json::Array(items.iter().map(|(_, item)| item.to_json()).collect())
                } else {
                    Json::Object(
                        items
                            .iter()
                            .map(|(key, item)| (key.to_string(), item.to_json()))
                            .collect(),
                    )
                }
            }
        }
    }

    /// PHP truthiness.
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(flag) => *flag,
            Self::Int(int) => *int != 0,
            Self::Float(float) => *float != 0.0,
            Self::Str(text) => !(text.is_empty() || text == "0"),
            Self::Array(items) => !items.is_empty(),
            Self::Date(_) => true,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// PHP `(string) $value`. An array is an error here: PHP warns "Array to string conversion", and the Laravel
    /// error handler turns the warning into an exception.
    pub fn to_php_string(&self) -> Result<String, BladeError> {
        match self {
            Self::Null => Ok(String::new()),
            Self::Bool(true) => Ok("1".to_owned()),
            Self::Bool(false) => Ok(String::new()),
            Self::Int(int) => Ok(int.to_string()),
            Self::Float(float) => Ok(php_float(*float)),
            Self::Str(text) => Ok(text.clone()),
            Self::Array(_) => Err(BladeError::new("Array to string conversion")),
            Self::Date(date) => Ok(date.format("Y-m-d H:i:s").unwrap_or_default()),
        }
    }

    pub fn get(&self, key: &Key) -> Option<&Val> {
        match self {
            Self::Array(items) => items.iter().find(|(name, _)| name == key).map(|(_, item)| item),
            _ => None,
        }
    }

    /// PHP loose `==` for the kinds the templates compare: same kind, or a number against a numeric string.
    pub fn loose_eq(&self, other: &Val) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Null, Self::Str(text)) | (Self::Str(text), Self::Null) => text.is_empty(),
            (Self::Null | Self::Bool(_), _) | (_, Self::Null | Self::Bool(_)) => self.is_truthy() == other.is_truthy(),
            (Self::Int(left), Self::Int(right)) => left == right,
            (Self::Int(_) | Self::Float(_), Self::Int(_) | Self::Float(_)) => self.as_f64() == other.as_f64(),
            (Self::Int(_) | Self::Float(_), Self::Str(text)) | (Self::Str(text), Self::Int(_) | Self::Float(_)) => {
                let number = if matches!(self, Self::Str(_)) { other } else { self };
                text.trim()
                    .parse::<f64>()
                    .ok()
                    .is_some_and(|parsed| Some(parsed) == number.as_f64())
            }
            (Self::Str(left), Self::Str(right)) => left == right,
            (left, right) => left == right,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(int) => Some(*int as f64),
            Self::Float(float) => Some(*float),
            _ => None,
        }
    }
}

impl Key {
    /// PHP turns a string key such as `"12"` into the integer 12.
    pub fn from_name(name: &str) -> Self {
        match name.parse::<i64>() {
            Ok(int) if int.to_string() == name => Self::Int(int),
            _ => Self::Str(name.to_owned()),
        }
    }

    pub fn from_val(value: &Val) -> Result<Self, BladeError> {
        match value {
            Val::Int(int) => Ok(Self::Int(*int)),
            Val::Str(text) => Ok(Self::from_name(text)),
            Val::Bool(flag) => Ok(Self::Int(i64::from(*flag))),
            Val::Null => Ok(Self::Str(String::new())),
            Val::Float(float) => Ok(Self::Int(*float as i64)),
            Val::Array(_) | Val::Date(_) => Err(BladeError::new("Illegal offset type")),
        }
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Int(int) => write!(formatter, "{int}"),
            Self::Str(text) => write!(formatter, "{text}"),
        }
    }
}

/// PHP `(string) 1.5` with `precision=14`: no trailing zeros, no exponent for ordinary values.
fn php_float(value: f64) -> String {
    if value.is_nan() {
        return "NAN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "INF" } else { "-INF" }.to_owned();
    }
    if value == value.trunc() && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }

    let text = format!("{value:.14e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if mantissa.starts_with('-') { "-" } else { "" };

    if (-5..15).contains(&exponent) {
        if exponent >= 0 {
            let split = exponent as usize + 1;
            let (whole, fraction) = if digits.len() > split {
                digits.split_at(split)
            } else {
                (digits, "")
            };
            let whole = format!("{whole:0<split$}");
            if fraction.is_empty() {
                format!("{sign}{whole}")
            } else {
                format!("{sign}{whole}.{fraction}")
            }
        } else {
            format!("{sign}0.{}{digits}", "0".repeat((-exponent - 1) as usize))
        }
    } else {
        let (first, rest) = digits.split_at(1);
        let mantissa = if rest.is_empty() {
            first.to_owned()
        } else {
            format!("{first}.{rest}")
        };
        format!(
            "{sign}{mantissa}E{}{}",
            if exponent < 0 { "-" } else { "+" },
            exponent.abs()
        )
    }
}

impl Date {
    /// Carbon `parse()` for these formats: `Y-m-d`, `Y-m-d H:i[:s]`, ISO 8601 with `T`, an optional
    /// fraction and an optional `Z` or `±HH:MM`. The default zone is UTC (`config('app.timezone')`).
    pub fn parse(text: &str) -> Result<Self, BladeError> {
        let failed = || {
            BladeError::new(format!(
                "Could not parse '{text}': Failed to parse time string ({text}) at position 0"
            ))
        };
        let trimmed = text.trim();
        let (date_part, rest) = match trimmed.find(['T', ' ']) {
            Some(index) => (&trimmed[..index], trimmed[index + 1..].trim()),
            None => (trimmed, ""),
        };
        let mut parts = date_part.split('-');
        let (year, month, day) = (parts.next(), parts.next(), parts.next());
        let (Some(year), Some(month), Some(day), None) = (year, month, day, parts.next()) else {
            return Err(failed());
        };
        let year = year.parse().map_err(|_| failed())?;
        let month = month.parse().map_err(|_| failed())?;
        let day = day.parse().map_err(|_| failed())?;
        let date = civil::Date::new(year, month, day).map_err(|_| failed())?;

        let (clock, zone) = split_zone(rest);
        let time = if clock.is_empty() {
            civil::Time::midnight()
        } else {
            parse_clock(clock).ok_or_else(failed)?
        };
        let offset = match zone {
            "" | "Z" | "z" | "UTC" => Offset::UTC,
            other => parse_offset(other).ok_or_else(failed)?,
        };
        let timestamp = offset.to_timestamp(date.to_datetime(time)).map_err(|_| failed())?;

        Ok(Self { timestamp, offset })
    }

    pub fn from_timestamp(timestamp: Timestamp) -> Self {
        Self {
            timestamp,
            offset: Offset::UTC,
        }
    }

    /// PHP `date()` format characters. Characters that PHP shows verbatim after a backslash stay supported.
    pub fn format(&self, format: &str) -> Result<String, BladeError> {
        let local = self.offset.to_datetime(self.timestamp);
        let mut out = String::new();
        let mut characters = format.chars();

        while let Some(character) = characters.next() {
            match character {
                'Y' => out.push_str(&format!("{:04}", local.year())),
                'y' => out.push_str(&format!("{:02}", local.year().rem_euclid(100))),
                'm' => out.push_str(&format!("{:02}", local.month())),
                'n' => out.push_str(&local.month().to_string()),
                'd' => out.push_str(&format!("{:02}", local.day())),
                'j' => out.push_str(&local.day().to_string()),
                'H' => out.push_str(&format!("{:02}", local.hour())),
                'G' => out.push_str(&local.hour().to_string()),
                'i' => out.push_str(&format!("{:02}", local.minute())),
                's' => out.push_str(&format!("{:02}", local.second())),
                'U' => out.push_str(&self.timestamp.as_second().to_string()),
                '\\' => out.extend(characters.next()),
                '-' | '/' | ':' | ' ' | '.' | ',' | '_' => out.push(character),
                other => {
                    return Err(BladeError::new(format!(
                        "date(): the format character '{other}' is not supported"
                    )));
                }
            }
        }

        Ok(out)
    }

    /// Carbon 3 `diffInDays($other, true)`, cast with `(int)`: the whole days between the two moments.
    pub fn whole_days_between(&self, other: &Date) -> i64 {
        (other.timestamp.as_second() - self.timestamp.as_second()).abs() / 86_400
    }
}

fn split_zone(rest: &str) -> (&str, &str) {
    if let Some(stripped) = rest.strip_suffix(['Z', 'z']) {
        return (stripped.trim(), "Z");
    }
    if let Some(stripped) = rest.strip_suffix("UTC") {
        return (stripped.trim(), "UTC");
    }
    match rest.rfind(['+', '-']) {
        Some(index) if index > 0 => (rest[..index].trim(), &rest[index..]),
        _ => (rest, ""),
    }
}

fn parse_clock(clock: &str) -> Option<civil::Time> {
    let mut parts = clock.split(':');
    let hour: i8 = parts.next()?.parse().ok()?;
    let minute: i8 = parts.next()?.parse().ok()?;
    let seconds = parts.next().unwrap_or("0");
    let (second, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let second: i8 = second.parse().ok()?;
    let nanosecond: i32 = if fraction.is_empty() {
        0
    } else {
        format!("{fraction:0<9}")[..9].parse().ok()?
    };

    civil::Time::new(hour, minute, second, nanosecond).ok()
}

fn parse_offset(text: &str) -> Option<Offset> {
    let sign = match text.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits: String = text[1..].chars().filter(char::is_ascii_digit).collect();
    let (hours, minutes) = match digits.len() {
        2 => (digits.parse::<i32>().ok()?, 0),
        4 => (digits[..2].parse::<i32>().ok()?, digits[2..].parse::<i32>().ok()?),
        _ => return None,
    };

    Offset::from_seconds(sign * (hours * 3600 + minutes * 60)).ok()
}
