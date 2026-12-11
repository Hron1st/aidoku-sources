//! "Мои закладки": the user's Remanga bookmarks.
//!
//! Endpoints as used by the open-source ReManga iOS client (XITRIX/ReManga-iOS):
//! - GET {API_APP}/users/current/ -> { id, username }
//! - GET {API_APP}/users/{id}/user_bookmarks/ -> { results: [{ id, name }] }
//! - GET {API_APP}/users/{id}/bookmarks/?ordering=-chapter_date&count=N&page=P
//!   -> { results: [{ type, title: { dir, main_name, secondary_name, cover } }], next }

use crate::auth::{AuthedRequest, access_token};
use crate::models::TitleCard;
use crate::settings::API_APP;
use aidoku::{
	Listing, ListingKind, Manga, MangaPageResult, Result,
	alloc::{String, Vec, format, string::ToString, vec},
	imports::net::Request,
	prelude::*,
};
use serde::{Deserialize, de::IgnoredAny};

pub const LISTING_PREFIX: &str = "bookmarks-";
const ALL: &str = "all";
const PAGE_SIZE: i32 = 30;
const MAX_PAGES: i32 = 40;

#[derive(Deserialize)]
struct CurrentUser {
	id: i64,
}

#[derive(Deserialize)]
struct Page<T> {
	results: Vec<T>,
	next: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct BookmarkType {
	id: i64,
	name: String,
}

#[derive(Deserialize)]
struct Bookmark {
	#[serde(rename = "type")]
	bookmark_type: Option<i64>,
	title: Option<TitleCard>,
}

fn user_id() -> Result<i64> {
	if access_token().is_none() {
		bail!("Войди в Remanga в настройках источника, чтобы увидеть закладки.");
	}
	let user = Request::get(format!("{API_APP}/users/current/"))?
		.remanga()
		.json_owned::<CurrentUser>()
		.map_err(|_| error!("Remanga: не удалось получить профиль. Войди заново."))?;
	Ok(user.id)
}

/// Listings for the user's bookmark folders. Empty when not logged in.
pub fn bookmark_listings() -> Result<Vec<Listing>> {
	if access_token().is_none() {
		return Ok(Vec::new());
	}
	let id = user_id()?;
	let types = Request::get(format!("{API_APP}/users/{id}/user_bookmarks/"))?
		.remanga()
		.json_owned::<Page<BookmarkType>>()
		.map(|page| page.results)
		.unwrap_or_default();

	let mut listings = vec![listing(ALL, "Мои закладки: все")];
	for t in types {
		listings.push(listing(
			&t.id.to_string(),
			&format!("Мои закладки: {}", t.name),
		));
	}
	Ok(listings)
}

fn listing(id: &str, name: &str) -> Listing {
	Listing {
		id: format!("{LISTING_PREFIX}{id}"),
		name: name.into(),
		kind: ListingKind::Default,
	}
}

/// All bookmarks of one folder ("all" for every folder), newest chapters first.
pub fn bookmarks_listing(listing_id: &str, page: i32) -> Result<MangaPageResult> {
	// The whole list is returned on the first page.
	if page > 1 {
		return Ok(MangaPageResult::default());
	}
	let folder = listing_id.strip_prefix(LISTING_PREFIX).unwrap_or(ALL);
	let folder: Option<i64> = if folder == ALL {
		None
	} else {
		Some(
			folder
				.parse()
				.map_err(|_| error!("Remanga: неизвестная папка закладок"))?,
		)
	};

	let id = user_id()?;
	let mut entries: Vec<Manga> = Vec::new();
	for page in 1..=MAX_PAGES {
		let url = format!(
			"{API_APP}/users/{id}/bookmarks/?ordering=-chapter_date&count={PAGE_SIZE}&page={page}"
		);
		let response = Request::get(url)?
			.remanga()
			.json_owned::<Page<Bookmark>>()
			.map_err(|_| error!("Remanga: не удалось загрузить закладки"))?;
		let has_next = response.next.is_some();
		entries.extend(
			response
				.results
				.into_iter()
				.filter(|b| folder.is_none() || b.bookmark_type == folder)
				.filter_map(|b| b.title.and_then(TitleCard::into_manga)),
		);
		if !has_next {
			break;
		}
	}

	Ok(MangaPageResult {
		entries,
		has_next_page: false,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn parses_bookmarks_page() {
		let json = r#"{"next":null,"results":[
			{"id":1,"type":0,"view_state":0,"title":{"id":5,"dir":"example-title","main_name":"Пример тайтла","secondary_name":"Example Title","cover":{"high":"/media/a.jpg","mid":null,"low":null}}},
			{"id":2,"type":1,"view_state":0,"title":{"id":6,"dir":"other-title","main_name":"Другой","secondary_name":null,"cover":{"high":null,"mid":"/media/b.jpg","low":null}}}
		]}"#;
		let page: Page<Bookmark> = serde_json::from_str(json).unwrap();
		assert!(page.next.is_none());
		assert_eq!(page.results.len(), 2);
		assert_eq!(page.results[1].bookmark_type, Some(1));
		let manga = page
			.results
			.into_iter()
			.next()
			.unwrap()
			.title
			.unwrap()
			.into_manga()
			.unwrap();
		assert_eq!(manga.key, "example-title");
		assert_eq!(manga.title, "Пример тайтла");
		assert_eq!(
			manga.cover.as_deref(),
			Some("https://remanga.org/media/a.jpg")
		);
	}

	#[aidoku_test]
	fn parses_types_and_user() {
		let types: Page<BookmarkType> =
			serde_json::from_str(r#"{"next":null,"results":[{"id":0,"name":"Читаю"}]}"#).unwrap();
		assert_eq!(types.results[0].name, "Читаю");
		let user: CurrentUser = serde_json::from_str(r#"{"id":42,"username":"x"}"#).unwrap();
		assert_eq!(user.id, 42);
	}
}
