#![allow(dead_code)]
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


fn interesting(name: &str) -> bool {
	let lower = name.to_lowercase();
	!name.starts_with("__") && KEYWORDS.iter().any(|k| lower.contains(k))
}



const ROOT_CANDIDATES: &[&str] = &[
	"viewer", "bookmarks", "bookmark", "mangaBookmarks", "mangaBookmark", "userBookmarks",
	"viewerBookmarks", "bookmarkFolders", "user", "users", "userProfile", "profile", "library",
	"mangaLibrary", "userLibrary", "libraryEntries", "lists", "mangaLists", "readingHistory",
	"history", "mangaHistory", "readingProgress", "collections", "collection", "favorites",
];

const CANDIDATES: &[&str] = &[
	"id", "slug", "name", "title", "username", "nickname", "status", "statuses", "type", "count",
	"totalCount", "edges", "nodes", "node", "pageInfo", "cursor", "manga", "mangas", "chapter",
	"chapters", "lastChapter", "lastReadChapter", "readChapter", "chapterNumber", "number",
	"progress", "readAt", "createdAt", "updatedAt", "folder", "folders", "user", "profile",
	"account", "settings", "bookmarks", "bookmark", "mangaBookmarks", "mangaBookmark",
	"bookmarkFolders", "bookmarkFolder", "bookmarkLists", "bookmarkStatus", "library",
	"libraries", "libraryEntries", "mangaLibrary", "lists", "list", "mangaLists", "collections",
	"favorites", "favourites", "shelves", "readingList", "readingLists", "reading", "readings",
	"history", "readingHistory", "mangaHistory", "readHistory", "readProgress", "mangaProgress",
	"chapterProgress", "subscriptions", "follows", "statistics", "stats", "notifications",
	"ratings", "votes", "mangaStatuses", "entries", "records", "isAuthenticated", "isLoggedIn",
	"email", "role", "avatar", "viewerBookmark", "viewerStatus", "items", "branch", "readChapters",
	"lastReadAt", "readCount", "mangaId", "chapterId", "position", "page",
];

/// Fields not worth exploring further.
const SKIP_EXPAND: &[&str] = &[
	"manga", "mangas", "pageInfo", "cover", "titles", "originalName", "avatar", "settings",
	"notifications", "statistics", "stats", "ratings", "votes", "branch", "chapters", "chapter",
];

const MAX_REQUESTS: usize = 40;
const MAX_DEPTH: usize = 4;

/// Wraps `inner` into the selection path: ["viewer", "bookmarks"] -> viewer{bookmarks{inner}}.
fn nest(path: &[String], inner: &str) -> String {
	let mut query = String::from(inner);
	for field in path.iter().rev() {
		query = format!("{field}{{{query}}}");
	}
	format!("{{{query}}}")
}

/// First quoted word after `marker` in `message`.
fn quoted_after(message: &str, marker: &str) -> Option<String> {
	let rest = &message[message.find(marker)? + marker.len()..];
	let start = rest.find('"')? + 1;
	let end = rest[start..].find('"')? + start;
	Some(rest[start..end].to_string())
}

struct Probe {
	type_name: Option<String>,
	existing: Vec<(String, Vec<String>)>,
	hints: Vec<String>,
	note: Option<String>,
}

/// Asks the server which of `candidates` exist at `path`.
fn probe(path: &[String], candidates: &[&str], requests: &mut usize) -> Probe {
	let mut result = Probe {
		type_name: None,
		existing: Vec::new(),
		hints: Vec::new(),
		note: None,
	};
	let inner = candidates
		.iter()
		.map(|c| format!("{c}{{__typename}}"))
		.collect::<Vec<_>>()
		.join(" ");
	let query = nest(path, &inner);
	*requests += 1;
	let (status, text) = match post(&query) {
		Ok(r) => r,
		Err(e) => {
			result.note = Some(format!("ошибка запроса: {e}"));
			return result;
		}
	};
	let json: Value = match serde_json::from_str(&text) {
		Ok(v) => v,
		Err(_) => {
			let head: String = text.chars().take(300).collect();
			result.note = Some(format!("HTTP {status}, не JSON: {head}"));
			return result;
		}
	};
	analyze(candidates, &json, status, result)
}

/// Sorts the server answer into existing fields, hints and notes.
fn analyze(candidates: &[&str], json: &Value, status: i32, mut result: Probe) -> Probe {
	let messages: Vec<String> = json["errors"]
		.as_array()
		.map(|errors| {
			errors
				.iter()
				.filter_map(|e| e["message"].as_str().map(String::from))
				.collect()
		})
		.unwrap_or_default();

	let mut unknown: Vec<String> = Vec::new();
	let mut about: Vec<(String, String)> = Vec::new();
	for message in &messages {
		if message.starts_with("Unknown field") {
			if let Some(name) = quoted_after(message, "Unknown field") {
				unknown.push(name);
			}
			if result.type_name.is_none() {
				result.type_name = quoted_after(message, "on type");
			}
			if message.contains("Did you mean") {
				let hint = &message[message.find("Did you mean").unwrap_or(0)..];
				if !result.hints.iter().any(|h| h == hint) {
					result.hints.push(hint.to_string());
				}
			}
		} else if let Some(name) = quoted_after(message, "ield") {
			about.push((name, message.clone()));
		} else if result.note.is_none() {
			result.note = Some(message.clone());
		}
	}
	if messages.is_empty() && json["data"].is_null() {
		result.note = Some(format!("HTTP {status}, пустой ответ"));
	}
	// Only one error for many unknown names: the server stops at the first error.
	if unknown.len() == 1 && messages.len() == 1 && candidates.len() > 1 {
		result.note = Some("сервер сообщает только первую ошибку, поиск неполный".into());
	}

	for candidate in candidates {
		if unknown.iter().any(|u| u == candidate) {
			continue;
		}
		let notes: Vec<String> = about
			.iter()
			.filter(|(name, _)| name == candidate)
			.map(|(_, message)| message.clone())
			.collect();
		result.existing.push((candidate.to_string(), notes));
	}
	result
}

fn is_scalar(notes: &[String]) -> bool {
	notes.iter().any(|n| n.contains("must not have a selection") || n.contains("no subfields"))
}

const SUBJECT_CANDIDATES: &[&str] = &[
	"subject", "target", "entity", "item", "object", "content", "subjectId", "subjectType",
	"subjectSlug", "mangaSlug", "slug", "title", "chapterId", "chapterNumber", "chapterSlug",
	"lastChapter", "chapter", "branchId", "branch", "volume", "rating", "score", "note",
	"isPublic", "favorite", "readAt", "lastReadAt", "progress",
];

const SUBJECT_TYPES: &[&str] = &["MANGA", "Manga", "BOOK", "TITLE", "COMIC", "RANOBE", "NOVEL"];

fn short(text: &str, limit: usize) -> String {
	let head: String = text.chars().take(limit).collect();
	if head.len() < text.len() { format!("{head}…") } else { head }
}

fn raw(out: &mut String, title: &str, query: &str, limit: usize) -> Option<Value> {
	out.push_str(&format!("\n## {title}\n{query}\n"));
	match post(query) {
		Ok((status, text)) => {
			out.push_str(&format!("HTTP {status}\n{}\n", short(&text, limit)));
			serde_json::from_str(&text).ok()
		}
		Err(e) => {
			out.push_str(&format!("ошибка: {e}\n"));
			None
		}
	}
}

/// Builds the report text.
pub fn report() -> String {
	let mut out = format!(
		"Senkuro API: {}\nВход: {}\nДиагностика v4: закладки\n",
		api_url(),
		if cookie_header().is_empty() { "нет" } else { "есть" }
	);

	let me = raw(&mut out, "Мой пользователь", "{viewer{user{id slug name}}}", 400);
	let Some(user_id) = me
		.as_ref()
		.and_then(|v| v["data"]["viewer"]["user"]["id"].as_str().map(String::from))
	else {
		out.push_str("\nНе получил id пользователя. Проверь вход.\n");
		return out;
	};

	// Which subjectType value is accepted.
	let mut subject_type = None;
	for value in SUBJECT_TYPES {
		let query = format!(
			"{{userBookmarks(userId:\"{user_id}\",subjectType:{value},first:1){{totalCount}}}}"
		);
		if let Some(v) = raw(&mut out, &format!("subjectType {value}"), &query, 400) {
			if v["data"]["userBookmarks"]["totalCount"].is_number() {
				subject_type = Some(*value);
				break;
			}
		}
	}
	let Some(subject_type) = subject_type else {
		out.push_str("\nНи одно значение subjectType не подошло.\n");
		return out;
	};

	// Which fields of a bookmark exist besides the known ones.
	let path = [
		format!("userBookmarks(userId:\"{user_id}\",subjectType:{subject_type},first:1)"),
		"edges".to_string(),
		"node".to_string(),
	];
	let mut requests = 0;
	let result = probe(&path, SUBJECT_CANDIDATES, &mut requests);
	out.push_str(&format!(
		"\n## Поля закладки (тип {})\n",
		result.type_name.as_deref().unwrap_or("?")
	));
	if let Some(note) = &result.note {
		out.push_str(&format!("  ! {note}\n"));
	}
	for (name, notes) in &result.existing {
		let note = notes.first().map(|n| short(n, 160)).unwrap_or_default();
		out.push_str(&format!("  + {name} {note}\n"));
	}
	for hint in &result.hints {
		out.push_str(&format!("  ? {hint}\n"));
	}

	// Real data: first bookmarks with the object fields asked by __typename.
	let objects: Vec<&str> = result
		.existing
		.iter()
		.filter(|(_, notes)| !is_scalar(notes))
		.map(|(name, _)| name.as_str())
		.collect();
	let scalars: Vec<&str> = result
		.existing
		.iter()
		.filter(|(_, notes)| is_scalar(notes))
		.map(|(name, _)| name.as_str())
		.collect();
	let mut fields = String::from("id status number page createdAt updatedAt");
	for name in &scalars {
		fields.push(' ');
		fields.push_str(name);
	}
	for name in &objects {
		fields.push_str(&format!(
			" {name}{{__typename ... on Manga{{id slug titles{{lang content}}}}}}"
		));
	}
	let query = format!(
		"{{userBookmarks(userId:\"{user_id}\",subjectType:{subject_type},first:3){{totalCount pageInfo{{hasNextPage endCursor}} edges{{node{{{fields}}}}}}}}}"
	);
	raw(&mut out, "Первые закладки", &query, 3000);

	// Same without the Manga fragment, in case the subject type is named differently.
	if !objects.is_empty() {
		let mut plain = String::from("id status number");
		for name in &objects {
			plain.push_str(&format!(" {name}{{__typename}}"));
		}
		let query = format!(
			"{{userBookmarks(userId:\"{user_id}\",subjectType:{subject_type},first:3){{edges{{node{{{plain}}}}}}}}}"
		);
		raw(&mut out, "Типы связанных объектов", &query, 1500);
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

	fn empty() -> Probe {
		Probe { type_name: None, existing: Vec::new(), hints: Vec::new(), note: None }
	}

	#[aidoku_test]
	fn finds_existing_fields() {
		let json: Value = serde_json::from_str(r#"{"data":null,"errors":[
			{"message":"Unknown field \"me\" on type \"ViewerRoot\". Did you mean \"meta\"?"},
			{"message":"Unknown field \"library\" on type \"ViewerRoot\"."},
			{"message":"Field \"id\" must not have a selection since type \"ID!\" has no subfields."}
		]}"#).unwrap();
		let probe = analyze(&["me", "library", "id", "bookmarks"], &json, 200, empty());
		assert_eq!(probe.type_name.as_deref(), Some("ViewerRoot"));
		let names: Vec<&str> = probe.existing.iter().map(|(n, _)| n.as_str()).collect();
		assert_eq!(names, ["id", "bookmarks"]);
		assert!(is_scalar(&probe.existing[0].1));
		assert_eq!(probe.hints.len(), 1);
	}

	#[aidoku_test]
	fn nests_path() {
		let path = ["viewer".to_string(), "bookmarks".to_string()];
		assert_eq!(nest(&path, "id"), "{viewer{bookmarks{id}}}");
		assert_eq!(nest(&[], "viewer{id}"), "{viewer{id}}");
	}
}
