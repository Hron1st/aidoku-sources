//! "Мои закладки": the user's Senkuro bookmarks.
//!
//! Found with the API diagnostics (introspection is closed):
//! viewer { user { id } } and
//! userBookmarks(userId, subjectType: MANGA, first, after) -> UserBookmarkConnection
//! with nodes { status number updatedAt entity { ... on Manga } }.

use aidoku::{
	Manga, MangaPageResult, Result,
	alloc::{String, Vec},
	prelude::*,
};
use serde::Deserialize;
use serde_json::Value;

use crate::Senkuro;
use crate::models::{HomeManga, PageInfo};

pub(crate) const LISTING_PREFIX: &str = "bookmarks-";
const PAGE_SIZE: i32 = 50;
const MAX_PAGES: usize = 40;

#[derive(Deserialize)]
struct ViewerData {
	viewer: Option<Viewer>,
}

#[derive(Deserialize)]
struct Viewer {
	user: Option<User>,
}

#[derive(Deserialize)]
struct User {
	id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BookmarksData {
	user_bookmarks: BookmarkConnection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BookmarkConnection {
	edges: Vec<BookmarkEdge>,
	page_info: PageInfo,
}

#[derive(Deserialize)]
struct BookmarkEdge {
	node: BookmarkNode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BookmarkNode {
	status: Option<String>,
	updated_at: Option<String>,
	entity: Option<Value>,
}

pub(crate) struct Bookmark {
	pub(crate) status: String,
	pub(crate) updated_at: String,
	pub(crate) manga: HomeManga,
}

/// Listing id -> statuses it shows. An empty list means all bookmarks.
fn statuses(listing_id: &str) -> Option<&'static [&'static str]> {
	match listing_id.strip_prefix(LISTING_PREFIX)? {
		"watching" => Some(&["WATCHING"]),
		"planning" => Some(&["PLANNING"]),
		"all" => Some(&[]),
		"other" => Some(&[]),
		_ => None,
	}
}

fn json_string(value: &str) -> String {
	serde_json::to_string(value).unwrap_or_else(|_| String::from("\"\""))
}

impl Senkuro {
	fn viewer_id(&self) -> Result<String> {
		let data: ViewerData = self.graphql("query Viewer { viewer { user { id } } }", ())?;
		data.viewer
			.and_then(|viewer| viewer.user)
			.map(|user| user.id)
			.ok_or_else(|| {
				error!("Войди в Senkuro в настройках источника, чтобы увидеть закладки.")
			})
	}

	pub(crate) fn fetch_bookmarks(&self) -> Result<Vec<Bookmark>> {
		let user_id = self.viewer_id()?;
		let mut bookmarks = Vec::new();
		let mut cursor: Option<String> = None;

		for _ in 0..MAX_PAGES {
			let after = cursor
				.as_deref()
				.map(|c| format!(", after: {}", json_string(c)))
				.unwrap_or_default();
			let query = format!(
				"query Bookmarks {{ userBookmarks(userId: {}, subjectType: MANGA, first: {PAGE_SIZE}{after}) {{ \
				pageInfo {{ hasNextPage endCursor }} \
				edges {{ node {{ status updatedAt entity {{ __typename ... on Manga {{ \
				slug originalName {{ lang content }} titles {{ lang content }} status rating cover {{ original {{ url }} }} \
				}} }} }} }} }} }}",
				json_string(&user_id)
			);
			let data: BookmarksData = self.graphql(&query, ())?;
			let connection = data.user_bookmarks;

			for edge in connection.edges {
				let node = edge.node;
				let Some(entity) = node.entity else { continue };
				if entity["__typename"].as_str() != Some("Manga") {
					continue;
				}
				let Ok(manga) = serde_json::from_value::<HomeManga>(entity) else {
					continue;
				};
				bookmarks.push(Bookmark {
					status: node.status.unwrap_or_default(),
					updated_at: node.updated_at.unwrap_or_default(),
					manga,
				});
			}

			if !connection.page_info.has_next_page {
				break;
			}
			match connection.page_info.end_cursor {
				Some(next) => cursor = Some(next),
				None => break,
			}
		}

		// Recently updated first.
		bookmarks.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
		Ok(bookmarks)
	}

	pub(crate) fn bookmarks_listing(&self, listing_id: &str, page: i32) -> Result<MangaPageResult> {
		let Some(wanted) = statuses(listing_id) else {
			bail!("Неизвестный раздел закладок");
		};
		// The whole list comes on the first page.
		if page > 1 {
			return Ok(MangaPageResult {
				entries: Vec::new(),
				has_next_page: false,
			});
		}
		let other = listing_id.ends_with("other");
		let entries: Vec<Manga> = self
			.fetch_bookmarks()?
			.into_iter()
			.filter(|b| {
				if other {
					b.status != "WATCHING" && b.status != "PLANNING"
				} else {
					wanted.is_empty() || wanted.contains(&b.status.as_str())
				}
			})
			.map(|b| Self::home_manga(b.manga))
			.collect();
		Ok(MangaPageResult {
			entries,
			has_next_page: false,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn parses_bookmarks_page() {
		let json = r#"{"userBookmarks":{"pageInfo":{"hasNextPage":false,"endCursor":"x"},"edges":[
			{"node":{"status":"WATCHING","updatedAt":"2000-01-02T00:00:00","entity":{"__typename":"Manga","slug":"example-title","originalName":{"lang":"EN","content":"Example Title"},"titles":[{"lang":"EN","content":"Example Title"},{"lang":"RU","content":"Пример тайтла"}],"status":"ONGOING","rating":"GENERAL","cover":{"original":{"url":"https://img/c.jpg"}}}}},
			{"node":{"status":"PLANNING","updatedAt":"2000-01-01T00:00:00","entity":{"__typename":"Ranobe"}}}
		]}}"#;
		let data: BookmarksData = serde_json::from_str(json).unwrap();
		assert_eq!(data.user_bookmarks.edges.len(), 2);
		let entity = data
			.user_bookmarks
			.edges
			.into_iter()
			.next()
			.unwrap()
			.node
			.entity
			.unwrap();
		let manga: HomeManga = serde_json::from_value(entity).unwrap();
		let manga = Senkuro::home_manga(manga);
		assert_eq!(manga.key, "example-title");
		assert_eq!(manga.title, "Пример тайтла");
		assert_eq!(manga.cover.as_deref(), Some("https://img/c.jpg"));
	}

	#[aidoku_test]
	fn listing_ids() {
		assert_eq!(statuses("bookmarks-watching"), Some(&["WATCHING"][..]));
		assert!(statuses("latest-updates").is_none());
		assert_eq!(json_string("a\"b"), "\"a\\\"b\"");
	}
}
