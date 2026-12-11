//! Temporary diagnostics: reads the Senkuro GraphQL schema with the user's login
//! and shows the parts related to bookmarks, so the bookmark query can be found.

use aidoku::{
	Chapter, Manga, MangaPageResult, Page, PageContent, Result,
	alloc::{String, Vec, string::ToString, vec},
	imports::{defaults::defaults_get_map, net::Request},
	prelude::*,
};
use serde_json::Value;

use crate::{USER_AGENT, api_url, auth_key, base_url};

pub const LISTING_ID: &str = "api-debug";
pub const KEY_PREFIX: &str = "__diag__/";
const CHUNK: usize = 2500;

const INTROSPECTION: &str = "query{__schema{queryType{name} mutationType{name} types{name kind fields(includeDeprecated:true){name args{name type{...T}} type{...T}} enumValues(includeDeprecated:true){name} inputFields{name type{...T}}}}} fragment T on __Type{kind name ofType{kind name ofType{kind name ofType{kind name}}}}";

const KEYWORDS: [&str; 14] = [
	"bookmark", "library", "viewer", "user", "profile", "list", "shelf", "favorit", "reading",
	"history", "collection", "progress", "folder", "status",
];

fn cookie_header() -> String {
	defaults_get_map(auth_key())
		.map(|map| {
			map.iter()
				.map(|(k, v)| format!("{k}={v}"))
				.collect::<Vec<_>>()
				.join("; ")
		})
		.unwrap_or_default()
}

fn post(query: &str) -> core::result::Result<(i32, String), String> {
	let body = serde_json::json!({ "query": query }).to_string();
	let mut request = Request::post(api_url())
		.map_err(|e| format!("{e:?}"))?
		.header("Content-Type", "application/json")
		.header("Accept", "application/json")
		.header("Origin", &base_url())
		.header("Referer", &format!("{}/", base_url()))
		.header("User-Agent", USER_AGENT);
	let cookie = cookie_header();
	if !cookie.is_empty() {
		request = request.header("Cookie", &cookie);
	}
	let response = request.body(body).send().map_err(|e| format!("{e:?}"))?;
	let status = response.status_code();
	let text = response.get_string().map_err(|e| format!("{e:?}"))?;
	Ok((status, text))
}

fn type_name(t: &Value) -> String {
	match t["kind"].as_str() {
		Some("NON_NULL") => format!("{}!", type_name(&t["ofType"])),
		Some("LIST") => format!("[{}]", type_name(&t["ofType"])),
		_ => t["name"].as_str().unwrap_or("?").to_string(),
	}
}

fn interesting(name: &str) -> bool {
	let lower = name.to_lowercase();
	!name.starts_with("__") && KEYWORDS.iter().any(|k| lower.contains(k))
}

fn field_line(field: &Value) -> String {
	let args: Vec<String> = field["args"]
		.as_array()
		.map(|args| {
			args.iter()
				.map(|a| format!("{}: {}", a["name"].as_str().unwrap_or("?"), type_name(&a["type"])))
				.collect()
		})
		.unwrap_or_default();
	let name = field["name"].as_str().unwrap_or("?");
	if args.is_empty() {
		format!("  {name}: {}", type_name(&field["type"]))
	} else {
		format!("  {name}({}): {}", args.join(", "), type_name(&field["type"]))
	}
}

fn describe_type(out: &mut String, t: &Value) {
	let name = t["name"].as_str().unwrap_or("?");
	let kind = t["kind"].as_str().unwrap_or("?");
	out.push_str(&format!("\n{kind} {name}\n"));
	for key in ["fields", "inputFields"] {
		if let Some(fields) = t[key].as_array() {
			for f in fields {
				out.push_str(&field_line(f));
				out.push('\n');
			}
		}
	}
	if let Some(values) = t["enumValues"].as_array() {
		let names: Vec<&str> = values.iter().filter_map(|v| v["name"].as_str()).collect();
		out.push_str(&format!("  = {}\n", names.join(" | ")));
	}
}

/// Builds the report text.
pub fn report() -> String {
	let mut out = format!(
		"Senkuro API: {}\nВход: {}\n",
		api_url(),
		if cookie_header().is_empty() { "нет" } else { "есть" }
	);

	let (status, text) = match post(INTROSPECTION) {
		Ok(r) => r,
		Err(e) => return format!("{out}\nОшибка запроса: {e}"),
	};
	out.push_str(&format!("HTTP {status}\n"));

	let json: Value = match serde_json::from_str(&text) {
		Ok(v) => v,
		Err(_) => {
			let head: String = text.chars().take(1500).collect();
			return format!("{out}\nОтвет не JSON:\n{head}");
		}
	};
	if let Some(errors) = json["errors"].as_array() {
		for e in errors {
			out.push_str(&format!("Ошибка: {}\n", e["message"].as_str().unwrap_or("?")));
		}
	}

	let schema = &json["data"]["__schema"];
	let Some(types) = schema["types"].as_array() else {
		out.push_str("\nСхема недоступна (интроспекция отключена?).\n");
		for guess in ["{viewer{__typename}}", "{me{__typename}}", "{currentUser{__typename}}"] {
			match post(guess) {
				Ok((s, t)) => {
					let head: String = t.chars().take(400).collect();
					out.push_str(&format!("\n{guess} -> HTTP {s}\n{head}\n"));
				}
				Err(e) => out.push_str(&format!("\n{guess} -> {e}\n")),
			}
		}
		return out;
	};

	let query_name = schema["queryType"]["name"].as_str().unwrap_or("Query");
	let mutation_name = schema["mutationType"]["name"].as_str().unwrap_or("Mutation");

	for t in types {
		if t["name"].as_str() == Some(query_name) {
			out.push_str("\n== Запросы ==");
			describe_type(&mut out, t);
		}
	}
	for t in types {
		if t["name"].as_str() == Some(mutation_name) {
			let names: Vec<&str> = t["fields"]
				.as_array()
				.map(|f| f.iter().filter_map(|x| x["name"].as_str()).collect())
				.unwrap_or_default();
			out.push_str(&format!("\n== Мутации ==\n{}\n", names.join(", ")));
		}
	}
	out.push_str("\n== Типы про закладки и пользователя ==");
	for t in types {
		let name = t["name"].as_str().unwrap_or("");
		if name != query_name && name != mutation_name && interesting(name) {
			describe_type(&mut out, t);
		}
	}
	out
}

fn chunks(text: &str) -> Vec<String> {
	let mut parts = Vec::new();
	let mut current = String::new();
	for line in text.lines() {
		if current.len() + line.len() > CHUNK && !current.is_empty() {
			parts.push(core::mem::take(&mut current));
		}
		current.push_str(line);
		current.push('\n');
	}
	if !current.is_empty() {
		parts.push(current);
	}
	parts
}

pub fn listing(cache: &mut Option<Vec<String>>) -> MangaPageResult {
	let parts = cache.get_or_insert_with(|| chunks(&report()));
	let total = parts.len();
	let entries = parts
		.iter()
		.enumerate()
		.map(|(i, part)| Manga {
			key: format!("{KEY_PREFIX}{i}"),
			title: format!("Диагностика API: часть {} из {total}", i + 1),
			description: Some(part.clone()),
			..Default::default()
		})
		.collect();
	MangaPageResult {
		entries,
		has_next_page: false,
	}
}

pub fn manga(cache: &mut Option<Vec<String>>, mut manga: Manga) -> Manga {
	let parts = cache.get_or_insert_with(|| chunks(&report()));
	let index: usize = manga.key[KEY_PREFIX.len()..].parse().unwrap_or(0);
	let text = parts.get(index).cloned().unwrap_or_default();
	manga.title = format!("Диагностика API: часть {} из {}", index + 1, parts.len());
	manga.description = Some(text);
	manga.chapters = Some(vec![Chapter {
		key: manga.key.clone(),
		title: Some("Открыть текст".into()),
		chapter_number: Some(1.0),
		..Default::default()
	}]);
	manga
}

pub fn pages(cache: &mut Option<Vec<String>>, key: &str) -> Result<Vec<Page>> {
	let parts = cache.get_or_insert_with(|| chunks(&report()));
	let index: usize = key[KEY_PREFIX.len()..].parse().unwrap_or(0);
	let text = parts.get(index).cloned().unwrap_or_default();
	Ok(vec![Page {
		content: PageContent::Text(format!("```\n{text}\n```")),
		..Default::default()
	}])
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn formats_types() {
		let field: Value = serde_json::from_str(r#"{"name":"bookmarks","args":[{"name":"first","type":{"kind":"SCALAR","name":"Int"}}],"type":{"kind":"NON_NULL","name":null,"ofType":{"kind":"LIST","name":null,"ofType":{"kind":"OBJECT","name":"Bookmark"}}}}"#).unwrap();
		assert_eq!(field_line(&field), "  bookmarks(first: Int): [Bookmark]!");
		assert!(interesting("MangaBookmark"));
		assert!(!interesting("__Type"));
		let text = "a\n".repeat(3000);
		let parts = chunks(&text);
		assert!(parts.len() > 1);
		assert_eq!(parts.concat(), text);
	}
}
