//! Reader for SvelteKit `__data.json` answers.
//!
//! The page data is a flat array ("devalue" format). Objects and arrays inside
//! it hold numbers that point to other items of the same array. Negative
//! numbers mean "no value".

use aidoku::alloc::{String, Vec};
use serde_json::{Map, Value};

/// Decodes the payload of the last `data` node from the first line of the answer.
pub fn page_data(body: &str) -> Option<Value> {
	let line = body.lines().find(|l| !l.trim().is_empty())?;
	let root: Value = serde_json::from_str(line).ok()?;
	let node = root
		.get("nodes")?
		.as_array()?
		.iter()
		.rev()
		.find(|n| n.get("type").and_then(Value::as_str) == Some("data"))?;
	let pool = node.get("data")?.as_array()?;
	Some(resolve(pool, pool.first()?, 0))
}

const MAX_DEPTH: usize = 64;

fn resolve(pool: &[Value], value: &Value, depth: usize) -> Value {
	if depth > MAX_DEPTH {
		return Value::Null;
	}
	match value {
		Value::Array(items) => Value::Array(
			items
				.iter()
				.map(|item| reference(pool, item, depth + 1))
				.collect::<Vec<_>>(),
		),
		Value::Object(map) => {
			let mut out = Map::new();
			for (key, item) in map {
				out.insert(String::from(key.as_str()), reference(pool, item, depth + 1));
			}
			Value::Object(out)
		}
		other => other.clone(),
	}
}

fn reference(pool: &[Value], value: &Value, depth: usize) -> Value {
	let Some(index) = value.as_i64() else {
		return resolve(pool, value, depth);
	};
	if index < 0 {
		return Value::Null;
	}
	match pool.get(index as usize) {
		Some(target @ (Value::Array(_) | Value::Object(_))) => resolve(pool, target, depth),
		Some(target) => target.clone(),
		None => value.clone(),
	}
}

/// "2026-12-12T22:36:11.450Z" -> seconds since 1970.
pub fn parse_iso_date(text: &str) -> Option<i64> {
	let (date, time) = text.split_once('T')?;
	let mut d = date.split('-');
	let year: i64 = d.next()?.parse().ok()?;
	let month: i64 = d.next()?.parse().ok()?;
	let day: i64 = d.next()?.parse().ok()?;
	let mut t = time.trim_end_matches('Z').split(':');
	let hour: i64 = t.next()?.parse().ok()?;
	let minute: i64 = t.next()?.parse().ok()?;
	let second: i64 = t
		.next()
		.and_then(|s| s.split('.').next())
		.and_then(|s| s.parse().ok())
		.unwrap_or(0);
	if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
		return None;
	}
	let y = if month <= 2 { year - 1 } else { year };
	let era = if y >= 0 { y } else { y - 399 } / 400;
	let yoe = y - era * 400;
	let mp = (month + 9) % 12;
	let doy = (153 * mp + 2) / 5 + day - 1;
	let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
	let days = era * 146097 + doe - 719468;
	Some(days * 86400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn decode() {
		let body = r#"{"type":"data","nodes":[{"type":"skip"},{"type":"data","data":[{"list":1,"n":4},[2],{"title":3,"gone":-1},"Тайтл",7]}]}
{"type":"chunk","id":1}"#;
		let data = page_data(body).unwrap();
		assert_eq!(data["n"], 7);
		assert_eq!(data["list"][0]["title"], "Тайтл");
		assert!(data["list"][0]["gone"].is_null());
	}

	#[aidoku_test]
	fn dates() {
		assert_eq!(parse_iso_date("1970-01-02T00:00:01.000Z"), Some(86401));
		assert_eq!(
			parse_iso_date("2026-12-12T22:36:11.450Z"),
			Some(1_797_114_971)
		);
		assert_eq!(parse_iso_date("bad"), None);
	}
}
