//! AComics (acomics.ru): Russian web comics and translations. HTML only.
//! One comic issue is one page, so issues become chapters with a single page.
//! Checked on the live site in December 2026.
#![no_std]

use aidoku::{
	Chapter, ContentRating, DeepLinkHandler, DeepLinkResult, DynamicFilters, Filter, FilterValue,
	ImageRequestProvider, Listing, ListingProvider, Manga, MangaPageResult, MangaStatus,
	MultiSelectFilter, NotificationHandler, Page, PageContent, PageContext, Result, Source, Viewer,
	alloc::{String, Vec, borrow::Cow, format, string::ToString},
	helpers::uri::encode_uri_component,
	imports::{
		defaults::defaults_get,
		html::{Document, Element},
		net::{Request, TimeUnit, set_rate_limit},
	},
	prelude::*,
};

const DEFAULT_URL: &str = "https://acomics.ru";
const PAGE_SIZE: i32 = 10;

const DEFAULT_RATE_LIMIT: i32 = 3;
const RATE_LIMIT_OPTIONS: [i32; 4] = [3, 5, 10, 20];
const RATE_LIMIT_NOTIFICATION: &str = "rateLimit.changed";

/// Sort values in the same order as res/filters.json.
const SORTS: [&str; 4] = ["subscr_count", "last_update", "issue_count", "serial_name"];
/// Catalog sections in the same order as the "section" filter.
const SECTIONS: [&str; 3] = ["comics", "featured", "sandbox"];
/// Select filters with their query names and values, as in res/filters.json.
const SELECTS: [(&str, &[&str]); 3] = [
	("type", &["0", "orig", "trans"]),
	("updatable", &["0", "yes", "no"]),
	("subscribe", &["0", "yes", "no"]),
];
/// Age ratings NR, G, PG, PG-13, R. NC-17 (6) only when chosen in filters.
const DEFAULT_RATINGS: [&str; 5] = ["1", "2", "3", "4", "5"];

fn rate_limit_permits() -> i32 {
	defaults_get::<String>("rateLimit")
		.and_then(|value| value.parse::<i32>().ok())
		.filter(|value| RATE_LIMIT_OPTIONS.contains(value))
		.unwrap_or(DEFAULT_RATE_LIMIT)
}

fn apply_rate_limit() {
	set_rate_limit(rate_limit_permits(), 1, TimeUnit::Seconds);
}

fn get(url: &str) -> Result<Document> {
	let response = Request::get(url)?
		.header("Referer", &format!("{DEFAULT_URL}/"))
		// Without it the site hides 18+ comics behind an age question.
		.header("Cookie", "ageRestrict=18")
		.send()?;
	let status = response.status_code();
	if status >= 400 {
		bail!("AComics ответил ошибкой {status}.");
	}
	Ok(response.get_html()?)
}

fn text(el: Option<Element>) -> Option<String> {
	el.and_then(|e| e.text())
		.map(|t| t.trim().to_string())
		.filter(|t| !t.is_empty())
}

fn absolute(url: &str) -> String {
	if url.starts_with("//") {
		format!("https:{url}")
	} else if url.starts_with('/') {
		format!("{DEFAULT_URL}{url}")
	} else {
		url.to_string()
	}
}

/// "/~slug", "/~slug/about" or a full URL -> "/~slug".
fn comic_key(url: &str) -> Option<String> {
	let start = url.find("/~")?;
	let slug = url[start + 2..].split(['/', '?', '#']).next()?;
	(!slug.is_empty()).then(|| format!("/~{slug}"))
}

struct AComics;

impl AComics {
	fn catalog(&self, url: &str) -> Result<MangaPageResult> {
		let doc = get(url)?;
		let mut entries = Vec::new();
		if let Some(cards) = doc.select("section.serial-card") {
			for card in cards {
				let Some(link) = card.select_first("h2 > a") else {
					continue;
				};
				let Some(key) = link.attr("href").and_then(|h| comic_key(&h)) else {
					continue;
				};
				let rating = card
					.select_first(".age-rating-label")
					.and_then(|e| e.class_name())
					.unwrap_or_default();
				entries.push(Manga {
					url: Some(format!("{DEFAULT_URL}{key}/about")),
					key,
					title: text(Some(link)).unwrap_or_default(),
					cover: card
						.select_first("a > img")
						.and_then(|img| img.attr("data-real-src").or_else(|| img.attr("src")))
						.map(|src| absolute(&src)),
					description: text(card.select_first("p.about")),
					content_rating: if rating.contains("rating6") {
						ContentRating::NSFW
					} else if rating.contains("rating5") {
						ContentRating::Suggestive
					} else {
						ContentRating::Safe
					},
					viewer: Viewer::LeftToRight,
					..Default::default()
				});
			}
		}
		Ok(MangaPageResult {
			entries,
			has_next_page: doc.select_first("a.infinite-scroll").is_some(),
		})
	}

	fn catalog_url(&self, section: &str, params: &str, page: i32) -> String {
		let mut url = format!("{DEFAULT_URL}/{section}?{}", params.trim_start_matches('&'));
		if page > 1 {
			url.push_str(&format!("&skip={}", (page - 1) * PAGE_SIZE));
		}
		url
	}
}

fn default_params(sort: &str) -> String {
	let mut params = format!("&sort={sort}");
	for rating in DEFAULT_RATINGS {
		params.push_str(&format!("&ratings[]={rating}"));
	}
	params.push_str("&type=0&updatable=0&subscribe=0&issue_count=2");
	params
}

impl Source for AComics {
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
		if let Some(query) = query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
			if query.chars().count() < 3 {
				bail!("AComics ищет по запросу от 3 символов.");
			}
			let mut url = format!(
				"{DEFAULT_URL}/search?keyword={}",
				encode_uri_component(query)
			);
			if page > 1 {
				url.push_str(&format!("&skip={}", (page - 1) * PAGE_SIZE));
			}
			return self.catalog(&url);
		}

		let mut section = SECTIONS[0];
		let mut sort = SORTS[0];
		let mut ratings: Option<Vec<String>> = None;
		let mut params = String::new();
		let mut selects: [&str; 3] = ["0", "0", "0"];
		let mut min_issues = String::from("2");
		for filter in &filters {
			match filter {
				FilterValue::Sort { index, .. } => {
					sort = SORTS.get(*index as usize).copied().unwrap_or(sort);
				}
				FilterValue::Select { id, value } => {
					if id == "section" {
						if let Some(s) = SECTIONS.iter().find(|s| **s == value) {
							section = s;
						}
					} else if let Some(pos) = SELECTS.iter().position(|s| s.0 == id)
						&& let Some(v) = SELECTS[pos].1.iter().find(|v| **v == value)
					{
						selects[pos] = v;
					}
				}
				FilterValue::MultiSelect { id, included, .. } => {
					if id == "categories" {
						for value in included {
							params.push_str(&format!(
								"&categories[]={}",
								encode_uri_component(value)
							));
						}
					} else if id == "ratings" && !included.is_empty() {
						ratings = Some(included.clone());
					}
				}
				FilterValue::Text { id, value } if id == "issues" => {
					if let Ok(n) = value.trim().parse::<u32>() {
						min_issues = n.min(9999).to_string();
					}
				}
				_ => {}
			}
		}
		params.push_str(&format!("&sort={sort}"));
		match ratings {
			Some(list) => {
				for rating in list {
					params.push_str(&format!("&ratings[]={}", encode_uri_component(&rating)));
				}
			}
			None => {
				for rating in DEFAULT_RATINGS {
					params.push_str(&format!("&ratings[]={rating}"));
				}
			}
		}
		for (i, (name, _)) in SELECTS.iter().enumerate() {
			params.push_str(&format!("&{name}={}", selects[i]));
		}
		params.push_str(&format!("&issue_count={min_issues}"));
		self.catalog(&self.catalog_url(section, &params, page))
	}

	fn get_manga_update(
		&self,
		mut manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		if !needs_details && !needs_chapters {
			return Ok(manga);
		}
		let doc = get(&format!("{DEFAULT_URL}{}/about", manga.key))?;
		let article = doc
			.select_first("article.common-article")
			.ok_or_else(|| error!("AComics: страница комикса не найдена."))?;
		if needs_details {
			if let Some(title) = text(article.select_first(".page-header-with-menu h1")) {
				manga.title = title;
			}
			if let Some(header) = doc
				.select_first("img.serial-header-image")
				.and_then(|img| img.attr("src"))
				&& manga.cover.is_none()
			{
				manga.cover = Some(absolute(&header));
			}
			let tags: Vec<String> = article
				.select("p.serial-about-badges a.category")
				.map(|list| list.filter_map(|a| text(Some(a))).collect())
				.unwrap_or_default();
			manga.tags = (!tags.is_empty()).then_some(tags);
			let mut authors: Vec<String> = Vec::new();
			if let Some(paragraphs) = article.select("p") {
				for p in paragraphs {
					let label = text(p.select_first("b")).unwrap_or_default();
					if label.starts_with("Автор") {
						let names: Vec<String> = p
							.select("a")
							.map(|list| list.filter_map(|a| text(Some(a))).collect())
							.unwrap_or_default();
						if names.is_empty() {
							if let Some(all) = p.text()
								&& let Some((_, name)) = all.split_once(':')
								&& !name.trim().is_empty()
							{
								authors.push(name.trim().to_string());
							}
						} else {
							authors.extend(names);
						}
					}
				}
			}
			authors.dedup();
			manga.authors = (!authors.is_empty()).then_some(authors);
			manga.description = text(article.select_first("section.serial-about-text"));
			manga.status = if article
				.select_first("p.serial-about-badges .completed")
				.is_some()
			{
				MangaStatus::Completed
			} else {
				MangaStatus::Ongoing
			};
			manga.viewer = Viewer::LeftToRight;
			manga.url = Some(format!("{DEFAULT_URL}{}/about", manga.key));
		}
		if needs_chapters {
			let count = article
				.select("p")
				.and_then(|mut list| {
					list.find(|p| {
						text(p.select_first("b"))
							.map(|b| b.starts_with("Количество выпусков"))
							.unwrap_or(false)
					})
				})
				.and_then(|p| p.text())
				.and_then(|t| {
					let digits: String = t
						.rsplit(':')
						.next()
						.unwrap_or_default()
						.chars()
						.filter(char::is_ascii_digit)
						.collect();
					digits.parse::<i32>().ok()
				})
				.ok_or_else(|| error!("AComics: не удалось узнать число выпусков."))?;
			manga.chapters = Some(
				(1..=count)
					.rev()
					.map(|n| Chapter {
						key: format!("{}/{n}", manga.key),
						url: Some(format!("{DEFAULT_URL}{}/{n}", manga.key)),
						title: Some(format!("Выпуск {n}")),
						chapter_number: Some(n as f32),
						..Default::default()
					})
					.collect(),
			);
		}
		Ok(manga)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		let doc = get(&format!("{DEFAULT_URL}{}", chapter.key))?;
		let src = doc
			.select_first("img.issue")
			.and_then(|img| img.attr("src"))
			.ok_or_else(|| error!("AComics: в выпуске нет картинки."))?;
		Ok(Vec::from([Page {
			content: PageContent::url(absolute(&src)),
			..Default::default()
		}]))
	}
}

impl ListingProvider for AComics {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		let (section, sort) = match listing.id.as_str() {
			"updated" => ("comics", "last_update"),
			"featured" => ("featured", "subscr_count"),
			_ => ("comics", "subscr_count"),
		};
		self.catalog(&self.catalog_url(section, &default_params(sort), page))
	}
}

impl DynamicFilters for AComics {
	fn get_dynamic_filters(&self) -> Result<Vec<Filter>> {
		let doc = get(&format!("{DEFAULT_URL}/comics"))?;
		let mut filters = Vec::new();
		for (class, id, title, is_genre) in [
			("categories", "categories", "Категории", true),
			("age-ratings", "ratings", "Возрастной рейтинг", false),
		] {
			let Some(labels) = doc.select(format!(".{class} label")) else {
				continue;
			};
			let mut names = Vec::new();
			let mut ids = Vec::new();
			for label in labels {
				let Some(value) = label.select_first("input").and_then(|i| i.attr("value")) else {
					continue;
				};
				let Some(name) = text(Some(label)) else {
					continue;
				};
				names.push(Cow::Owned(name));
				ids.push(Cow::Owned(value));
			}
			if names.is_empty() {
				continue;
			}
			filters.push(
				MultiSelectFilter {
					id: Cow::Borrowed(id),
					title: Some(Cow::Borrowed(title)),
					is_genre,
					can_exclude: false,
					uses_tag_style: is_genre,
					options: names,
					ids: Some(ids),
					..Default::default()
				}
				.into(),
			);
		}
		Ok(filters)
	}
}

impl ImageRequestProvider for AComics {
	fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
		Ok(Request::get(url)?.header("Referer", &format!("{DEFAULT_URL}/")))
	}
}

impl DeepLinkHandler for AComics {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		Ok(comic_key(&url).map(|key| DeepLinkResult::Manga { key }))
	}
}

impl NotificationHandler for AComics {
	fn handle_notification(&self, notification: String) {
		if notification == RATE_LIMIT_NOTIFICATION {
			apply_rate_limit();
		}
	}
}

register_source!(
	AComics,
	ListingProvider,
	DynamicFilters,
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
			comic_key("https://acomics.ru/~LwHG/about").as_deref(),
			Some("/~LwHG")
		);
		assert_eq!(comic_key("/~LwHG").as_deref(), Some("/~LwHG"));
		assert_eq!(comic_key("/comics"), None);
		assert_eq!(absolute("/upload/a.jpg"), "https://acomics.ru/upload/a.jpg");
	}
}
