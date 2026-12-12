//! WaManga (wamanga.ru). The site is built on SvelteKit: every page has a
//! `__data.json` twin with the same data. Checked on the live site in December 2026.
#![no_std]

mod svelte;

use aidoku::{
	Chapter, ContentRating, DeepLinkHandler, DeepLinkResult, FilterValue, Home, HomeComponent,
	HomeComponentValue, HomeLayout, HomePartialResult, ImageRequestProvider, Link, Listing,
	ListingKind, ListingProvider, Manga, MangaPageResult, MangaStatus, NotificationHandler, Page,
	PageContent, PageContext, Result, Source, Viewer,
	alloc::{String, Vec, format, string::ToString},
	helpers::uri::encode_uri_component,
	imports::{
		defaults::defaults_get,
		net::{Request, TimeUnit, set_rate_limit},
		std::send_partial_result,
	},
	prelude::*,
};
use serde_json::Value;
use svelte::{page_data, parse_iso_date};

const DEFAULT_URL: &str = "https://wamanga.ru";
const PAGE_SIZE: i32 = 24;
const DATA_SUFFIX: &str = "__data.json?x-sveltekit-invalidated=001";

const DEFAULT_RATE_LIMIT: i32 = 3;
const RATE_LIMIT_OPTIONS: [i32; 4] = [3, 5, 10, 20];
const RATE_LIMIT_NOTIFICATION: &str = "rateLimit.changed";

/// Sort keys in the same order as res/filters.json.
const SORTS: [&str; 5] = ["updatedAt", "likes", "createdAt", "views", "alphabetical"];

/// Multi-select filter ids in res/filters.json and their query names.
const FILTER_PARAMS: [(&str, &str); 4] = [
	("types", "types"),
	("statuses", "statuses"),
	("translation", "translationStatuses"),
	("pegi", "pegiRatings"),
];

/// Title types used in URLs.
const TYPES: [&str; 5] = ["manga", "manhwa", "manhua", "comic", "manuscript"];

/// Home sections: (sort, listing id, title, big scroller).
const HOME_SECTIONS: [(&str, &str, &str, bool); 3] = [
	("likes", "popular", "Популярное", true),
	("updatedAt", "updated", "Обновления", false),
	("createdAt", "new", "Новинки", false),
];

fn rate_limit_permits() -> i32 {
	defaults_get::<String>("rateLimit")
		.and_then(|value| value.parse::<i32>().ok())
		.filter(|value| RATE_LIMIT_OPTIONS.contains(value))
		.unwrap_or(DEFAULT_RATE_LIMIT)
}

fn apply_rate_limit() {
	set_rate_limit(rate_limit_permits(), 1, TimeUnit::Seconds);
}

fn normalize_url(raw: &str) -> Option<String> {
	let raw = raw.trim();
	let rest = raw
		.strip_prefix("https://")
		.or_else(|| raw.strip_prefix("http://"))
		.unwrap_or(raw);
	let host = rest.split('/').next()?.trim();
	host.contains('.').then(|| format!("https://{host}"))
}

fn base_url() -> String {
	defaults_get::<String>("customUrl")
		.and_then(|url| normalize_url(&url))
		.or_else(|| defaults_get::<String>("url").and_then(|url| normalize_url(&url)))
		.unwrap_or_else(|| DEFAULT_URL.to_string())
}

fn get_data(url: &str) -> Result<Value> {
	let response = Request::get(url)?
		.header("Accept", "application/json, */*")
		.header("Referer", &format!("{}/", base_url()))
		.send()?;
	let status = response.status_code();
	if status == 404 {
		bail!("WaManga: страница не найдена (404). Возможно, тайтл удалён.");
	}
	if status >= 400 {
		bail!("WaManga ответил ошибкой {status}.");
	}
	let body = response.get_string()?;
	page_data(&body).ok_or_else(|| error!("WaManga: не удалось прочитать ответ сайта."))
}

fn str_of(value: &Value, key: &str) -> Option<String> {
	value
		.get(key)
		.and_then(Value::as_str)
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty())
}

fn strings(value: &Value, key: &str) -> Option<Vec<String>> {
	let list: Vec<String> = value
		.get(key)?
		.as_array()?
		.iter()
		.filter_map(Value::as_str)
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty() && s != "N/A")
		.collect();
	(!list.is_empty()).then_some(list)
}

/// "manga/slug" key from a site URL or path.
fn key_from_path(path: &str) -> Option<String> {
	let rest = path
		.strip_prefix("https://")
		.or_else(|| path.strip_prefix("http://"))
		.map(|r| r.split_once('/').map(|(_, p)| p).unwrap_or(""))
		.unwrap_or(path)
		.trim_start_matches('/');
	let mut parts = rest.split(['/', '?', '#']);
	let kind = parts.next()?;
	let slug = parts.next()?;
	(TYPES.contains(&kind) && !slug.is_empty()).then(|| format!("{kind}/{slug}"))
}

/// Chapter number as text: 958 -> "958", "12.5" -> "12.5".
fn position_text(value: &Value) -> Option<String> {
	match value {
		Value::Number(n) => Some(n.to_string()),
		Value::String(s) => Some(s.trim().to_string()),
		_ => None,
	}
	.filter(|s| !s.is_empty())
}

fn parse_manga(item: &Value, base: &str) -> Option<Manga> {
	let kind = str_of(item, "type")?;
	let slug = str_of(item, "slug")?;
	let key = format!("{kind}/{slug}");
	let pegi = str_of(item, "pegiRating").unwrap_or_default();
	let adult = item
		.get("isAdult")
		.and_then(Value::as_bool)
		.unwrap_or(false);
	Some(Manga {
		url: Some(format!("{base}/{key}")),
		key,
		title: str_of(item, "title").unwrap_or_default(),
		cover: str_of(item, "coverUrl")
			.or_else(|| str_of(item, "imageUrl"))
			.map(|c| format!("{base}/{}", c.trim_start_matches('/'))),
		authors: strings(item, "authors"),
		artists: strings(item, "artists"),
		description: str_of(item, "description"),
		tags: strings(item, "genres"),
		status: match str_of(item, "statusTitle").as_deref() {
			Some("ongoing") | Some("announced") => MangaStatus::Ongoing,
			Some("completed") => MangaStatus::Completed,
			Some("hiatus") | Some("paused") => MangaStatus::Hiatus,
			Some("cancelled") | Some("abandoned") => MangaStatus::Cancelled,
			_ => MangaStatus::Unknown,
		},
		content_rating: if adult || pegi == "18+" {
			ContentRating::NSFW
		} else if pegi == "16+" {
			ContentRating::Suggestive
		} else {
			ContentRating::Safe
		},
		viewer: match kind.as_str() {
			"manhwa" | "manhua" => Viewer::Webtoon,
			"manga" => Viewer::RightToLeft,
			_ => Viewer::LeftToRight,
		},
		..Default::default()
	})
}

struct WaManga;

impl WaManga {
	fn catalog(&self, params: &str, page: i32) -> Result<MangaPageResult> {
		let base = base_url();
		let url = format!(
			"{base}/catalog/__data.json?offset={}&limit={PAGE_SIZE}&x-sveltekit-invalidated=001{params}",
			(page - 1) * PAGE_SIZE
		);
		let data = get_data(&url)?;
		let entries: Vec<Manga> = data
			.get("initialMangas")
			.and_then(Value::as_array)
			.map(|list| list.iter().filter_map(|m| parse_manga(m, &base)).collect())
			.unwrap_or_default();
		Ok(MangaPageResult {
			has_next_page: entries.len() as i32 >= PAGE_SIZE,
			entries,
		})
	}
}

impl Source for WaManga {
	fn new() -> Self {
		apply_rate_limit();
		Self
	}

	fn get_search_manga_list(
		&self,
		query: Option<String>,
		page: i32,
		filters: Vec<FilterValue>,
	) -> Result<MangaPageResult> {
		let mut params = String::new();
		if let Some(query) = query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
			params.push_str(&format!("&query={}", encode_uri_component(query)));
		}
		let mut sort = ("updatedAt", true);
		for filter in &filters {
			match filter {
				FilterValue::Sort {
					index, ascending, ..
				} => {
					if let Some(key) = SORTS.get(*index as usize) {
						sort = (key, !ascending);
					}
				}
				FilterValue::MultiSelect { id, included, .. } => {
					let Some((_, name)) = FILTER_PARAMS.iter().find(|p| p.0 == id) else {
						continue;
					};
					for value in included {
						params.push_str(&format!("&{name}={}", encode_uri_component(value)));
					}
				}
				FilterValue::Text { id, value } if id == "genre" => {
					params.push_str(&format!("&genres={}", encode_uri_component(value)));
				}
				_ => {}
			}
		}
		params.push_str(&format!("&sortKey={}&sortDescending={}", sort.0, sort.1));
		self.catalog(&params, page)
	}

	fn get_manga_update(
		&self,
		manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		if !needs_details && !needs_chapters {
			return Ok(manga);
		}
		let base = base_url();
		let data = get_data(&format!("{base}/{}/{DATA_SUFFIX}", manga.key))?;
		let item = data
			.get("manga")
			.ok_or_else(|| error!("WaManga: в ответе нет данных тайтла."))?;
		let mut result = if needs_details {
			parse_manga(item, &base).unwrap_or(manga)
		} else {
			manga
		};
		if needs_chapters {
			let teams = item
				.get("teams")
				.and_then(Value::as_array)
				.map(|list| {
					list.iter()
						.filter_map(|t| t.as_str().map(String::from).or_else(|| str_of(t, "name")))
						.collect::<Vec<_>>()
				})
				.filter(|list| !list.is_empty());
			let chapters = item
				.get("chapters")
				.and_then(Value::as_array)
				.map(|list| {
					list.iter()
						.filter(|c| {
							!c.get("isProcessing")
								.and_then(Value::as_bool)
								.unwrap_or(false)
						})
						.filter_map(|c| {
							let position = position_text(c.get("position")?)?;
							let key = format!("{}/glava-{position}", result.key);
							Some(Chapter {
								url: Some(format!("{base}/{key}")),
								key,
								title: str_of(c, "title"),
								chapter_number: position.parse::<f32>().ok(),
								date_uploaded: str_of(c, "createdAt")
									.and_then(|d| parse_iso_date(&d)),
								scanlators: teams.clone(),
								..Default::default()
							})
						})
						.collect::<Vec<_>>()
				})
				.unwrap_or_default();
			result.chapters = Some(chapters);
		}
		Ok(result)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		let base = base_url();
		let data = get_data(&format!("{base}/{}/{DATA_SUFFIX}", chapter.key))?;
		let mut files: Vec<(f64, String)> = data
			.get("chapter")
			.and_then(|c| c.get("files"))
			.and_then(Value::as_array)
			.map(|list| {
				list.iter()
					.filter_map(|f| {
						let path = str_of(f, "diskFile")?;
						let order = f
							.get("position")
							.and_then(position_text)
							.and_then(|p| p.parse::<f64>().ok())
							.unwrap_or(0.0);
						Some((order, format!("{base}/{}", path.trim_start_matches('/'))))
					})
					.collect()
			})
			.unwrap_or_default();
		if files.is_empty() {
			let licensed = data
				.get("manga")
				.and_then(|m| m.get("licensed"))
				.and_then(Value::as_bool)
				.unwrap_or(false);
			if licensed {
				bail!("WaManga: глава закрыта по требованию правообладателя.");
			}
			bail!("WaManga: в главе нет страниц. Возможно, она ещё загружается на сайт.");
		}
		files.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
		Ok(files
			.into_iter()
			.map(|(_, url)| Page {
				content: PageContent::url(url),
				..Default::default()
			})
			.collect())
	}
}

impl ListingProvider for WaManga {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		let sort = HOME_SECTIONS
			.iter()
			.find(|s| s.1 == listing.id)
			.map(|s| s.0)
			.unwrap_or("likes");
		self.catalog(&format!("&sortKey={sort}&sortDescending=true"), page)
	}
}

impl Home for WaManga {
	fn get_home(&self) -> Result<HomeLayout> {
		let components = HOME_SECTIONS
			.iter()
			.map(|(_, _, title, big)| HomeComponent {
				title: Some((*title).into()),
				subtitle: None,
				value: if *big {
					HomeComponentValue::empty_big_scroller()
				} else {
					HomeComponentValue::empty_scroller()
				},
			})
			.collect();
		send_partial_result(&HomePartialResult::Layout(HomeLayout { components }));

		let mut loaded = 0;
		let mut last_error = None;
		for (sort, id, title, big) in HOME_SECTIONS {
			let entries = match self.catalog(&format!("&sortKey={sort}&sortDescending=true"), 1) {
				Ok(result) => result.entries,
				Err(error) => {
					last_error = Some(error);
					continue;
				}
			};
			loaded += 1;
			let value = if big {
				HomeComponentValue::BigScroller {
					entries,
					auto_scroll_interval: Some(5.0),
				}
			} else {
				HomeComponentValue::Scroller {
					entries: entries.into_iter().map(Link::from).collect(),
					listing: Some(Listing {
						id: id.into(),
						name: title.into(),
						kind: ListingKind::Default,
					}),
				}
			};
			send_partial_result(&HomePartialResult::Component(HomeComponent {
				title: Some(title.into()),
				subtitle: None,
				value,
			}));
		}
		if loaded == 0
			&& let Some(error) = last_error
		{
			return Err(error);
		}
		Ok(HomeLayout::default())
	}
}

impl ImageRequestProvider for WaManga {
	fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
		Ok(Request::get(url)?.header("Referer", &format!("{}/", base_url())))
	}
}

impl DeepLinkHandler for WaManga {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		Ok(key_from_path(&url).map(|key| DeepLinkResult::Manga { key }))
	}
}

impl NotificationHandler for WaManga {
	fn handle_notification(&self, notification: String) {
		if notification == RATE_LIMIT_NOTIFICATION {
			apply_rate_limit();
		}
	}
}

register_source!(
	WaManga,
	ListingProvider,
	Home,
	ImageRequestProvider,
	DeepLinkHandler,
	NotificationHandler
);

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn keys() {
		assert_eq!(
			key_from_path("https://wamanga.ru/manhua/abc/glava-3").as_deref(),
			Some("manhua/abc")
		);
		assert_eq!(key_from_path("/catalog").as_deref(), None);
		assert_eq!(position_text(&Value::from(958)).as_deref(), Some("958"));
		assert_eq!(position_text(&Value::from("12.5")).as_deref(), Some("12.5"));
	}
}
