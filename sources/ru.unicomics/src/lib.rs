//! UniComics (unicomics.ru): translated western comics. HTML only.
//! Every reader page is a separate HTML page, so the image address is read
//! when the page is shown. Checked on the live site in December 2026.
#![no_std]

use aidoku::{
	Chapter, ContentRating, DeepLinkHandler, DeepLinkResult, DynamicFilters, Filter, FilterValue,
	ImageRequestProvider, Listing, ListingProvider, Manga, MangaPageResult, MangaStatus,
	NotificationHandler, Page, PageContent, PageContext, Result, SelectFilter, Source, Viewer,
	alloc::{String, Vec, borrow::Cow, format, string::ToString, vec},
	imports::{
		defaults::defaults_get,
		html::{Document, Element},
		net::{Request, TimeUnit, set_rate_limit},
	},
	prelude::*,
};

const BASE_URL: &str = "https://unicomics.ru";

const DEFAULT_RATE_LIMIT: i32 = 3;
const RATE_LIMIT_OPTIONS: [i32; 4] = [3, 5, 10, 20];
const RATE_LIMIT_NOTIFICATION: &str = "rateLimit.changed";

/// Series lists on the site have at most this many pages. Protects updates from loops.
const MAX_LIST_PAGES: usize = 200;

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
		.header("Referer", &format!("{BASE_URL}/"))
		.send()?;
	let status = response.status_code();
	if status >= 400 {
		bail!("UniComics ответил ошибкой {status}.");
	}
	Ok(response.get_html()?)
}

fn text(el: Option<Element>) -> Option<String> {
	el.and_then(|e| e.text())
		.map(|t| t.trim().to_string())
		.filter(|t| !t.is_empty())
}

/// Path of a site link: "https://unicomics.ru/a/b" -> "/a/b", "comics/x" -> "/comics/x".
fn path_of(url: &str) -> String {
	let rest = url
		.strip_prefix("https://")
		.or_else(|| url.strip_prefix("http://"))
		.map(|r| r.find('/').map(|i| &r[i..]).unwrap_or("/"))
		.unwrap_or(url);
	if rest.starts_with('/') {
		rest.to_string()
	} else {
		format!("/{rest}")
	}
}

fn absolute(url: &str) -> String {
	if url.starts_with("http") {
		url.to_string()
	} else {
		format!("{BASE_URL}{}", path_of(url))
	}
}

/// Number after "№" in "Удивительный Человек-паук №12".
fn issue_number(title: &str) -> Option<f32> {
	let start = title.find('№')? + '№'.len_utf8();
	let digits: String = title[start..]
		.trim_start()
		.chars()
		.take_while(|c| c.is_ascii_digit() || *c == '.')
		.collect();
	digits.trim_end_matches('.').parse().ok()
}

/// Lowercase words of a search query.
fn tokens(query: &str) -> Vec<String> {
	query
		.to_lowercase()
		.split(|c: char| !c.is_alphanumeric())
		.filter(|t| !t.is_empty())
		.map(String::from)
		.collect()
}

/// Option values of the page selector. The site can show the selector twice.
fn page_options(doc: &Document) -> Vec<String> {
	let mut out: Vec<String> = Vec::new();
	if let Some(options) = doc.select("select.mobilePageSelector option") {
		for value in options.filter_map(|o| o.attr("value")) {
			if !out.contains(&value) {
				out.push(value);
			}
		}
	}
	out
}

/// Cards of a ".comics-grid" list page.
fn cards(doc: &Document) -> Vec<Element> {
	doc.select(".comics-grid .comic-card")
		.map(|list| list.collect())
		.unwrap_or_default()
}

/// Card title: Russian, else English, else link text.
fn card_title(card: &Element) -> Option<String> {
	text(card.select_first(".comic-title-ru"))
		.or_else(|| text(card.select_first(".comic-title-en")))
		.or_else(|| text(card.select_first(".comic-title-link")))
}

fn has_next_page(doc: &Document) -> bool {
	doc.select("select.mobilePageSelector option")
		.map(|list| {
			let options: Vec<Element> = list.collect();
			let selected = options.iter().position(|o| o.has_attr("selected"));
			matches!(selected, Some(i) if i + 1 < options.len())
		})
		.unwrap_or(false)
}

struct UniComics;

impl UniComics {
	fn grid(&self, url: &str) -> Result<MangaPageResult> {
		let doc = get(url)?;
		let entries = cards(&doc)
			.iter()
			.filter_map(|card| {
				let href = card.select_first(".comic-title-link")?.attr("href")?;
				let key = path_of(&href);
				Some(Manga {
					url: Some(absolute(&key)),
					key,
					title: card_title(card)?,
					cover: card
						.select_first(".comic-image-link img, img")
						.and_then(|img| img.attr("src"))
						.map(|src| absolute(&src)),
					viewer: Viewer::LeftToRight,
					content_rating: ContentRating::Safe,
					..Default::default()
				})
			})
			.collect();
		Ok(MangaPageResult {
			entries,
			has_next_page: has_next_page(&doc),
		})
	}

	fn search(&self, query: &str) -> Result<MangaPageResult> {
		let words = tokens(query);
		if words.is_empty() {
			return Ok(MangaPageResult::default());
		}
		// The site search is a Yandex widget. The /map page lists every series
		// by Russian and English title, so the search runs over it here.
		let doc = get(&format!("{BASE_URL}/map"))?;
		let mut entries: Vec<Manga> = Vec::new();
		if let Some(links) = doc.select("a[href^=\"/comics/series/\"]") {
			for link in links {
				let Some(href) = link.attr("href") else {
					continue;
				};
				let Some(title) = text(Some(link)) else {
					continue;
				};
				let haystack = format!("{} {}", title.to_lowercase(), href.to_lowercase());
				if !words.iter().all(|w| haystack.contains(w.as_str())) {
					continue;
				}
				if entries.iter().any(|m| m.key == href) {
					continue;
				}
				entries.push(Manga {
					url: Some(absolute(&href)),
					key: href,
					title,
					viewer: Viewer::LeftToRight,
					..Default::default()
				});
			}
		}
		Ok(MangaPageResult {
			entries,
			has_next_page: false,
		})
	}

	fn parse_details(&self, doc: &Document, mut manga: Manga) -> Manga {
		let is_issue = doc.select_first(".issue-info-grid").is_some();
		if is_issue {
			if let Some(title) = text(doc.select_first(".issue-info h1")) {
				manga.title = title;
			}
			if let Some(cover) = doc
				.select_first(".issue-cover img")
				.and_then(|img| img.attr("src"))
			{
				manga.cover = Some(absolute(&cover));
			}
		} else {
			let ru = text(doc.select_first(".series-main h1"));
			let en = text(doc.select_first(".series-main h2"));
			if let Some(title) = ru.clone().or_else(|| en.clone()) {
				manga.title = title;
			}
			if let Some(cover) = doc
				.select_first(".cover-series img, .cover-series-mobile img")
				.and_then(|img| img.attr("src"))
			{
				manga.cover = Some(absolute(&cover));
			}
			let description = text(doc.select_first(".series-description")).map(|d| {
				d.trim_start_matches("Описание серии комиксов:")
					.trim()
					.to_string()
			});
			manga.description = match (
				en.filter(|e| ru.is_some() && Some(e) != ru.as_ref()),
				description,
			) {
				(Some(en), Some(d)) => Some(format!("{en}\n\n{d}")),
				(Some(en), None) => Some(en),
				(None, d) => d,
			};
		}
		// Label and value pairs: "Издательство:" "Marvel", "Год выпуска:" "2019".
		let labels: Vec<Element> = doc
			.select(".series-info-grid .label, .issue-info-grid .issue-info-label")
			.map(|l| l.collect())
			.unwrap_or_default();
		let values: Vec<Element> = doc
			.select(".series-info-grid .value, .issue-info-grid .issue-info-value")
			.map(|l| l.collect())
			.unwrap_or_default();
		for (label, value) in labels.iter().zip(values.iter()) {
			let label = label.text().unwrap_or_default();
			if label.trim().trim_end_matches(':') == "Издательство"
				&& let Some(name) = value.text().map(|t| t.trim().to_string())
				&& !name.is_empty()
			{
				manga.authors = Some(vec![name]);
			}
		}
		manga.status = MangaStatus::Unknown;
		manga.viewer = Viewer::LeftToRight;
		manga.content_rating = ContentRating::Safe;
		manga.url = Some(absolute(&manga.key));
		manga
	}

	fn chapter_from_card(&self, card: &Element) -> Option<Chapter> {
		let read = card
			.select("a.btn-common-grid")
			.and_then(|mut links| {
				links.find(|a| a.text().map(|t| t.contains("Читать")).unwrap_or(false))
			})
			.and_then(|a| a.attr("href"))
			.or_else(|| {
				card.select_first(".comic-title-link")
					.and_then(|a| a.attr("href"))
			})?;
		let key = path_of(&read);
		let title = card_title(card)?;
		Some(Chapter {
			url: Some(absolute(&key)),
			key,
			chapter_number: issue_number(&title),
			title: Some(title),
			..Default::default()
		})
	}
}

impl Source for UniComics {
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
			if page > 1 {
				return Ok(MangaPageResult::default());
			}
			return self.search(query);
		}
		for filter in &filters {
			if let FilterValue::Select { id, value } = filter
				&& id == "publisher"
				&& !value.is_empty()
				&& value
					.chars()
					.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
			{
				return self.grid(&format!("{BASE_URL}/comics/publishers/{value}/page/{page}"));
			}
		}
		self.grid(&format!("{BASE_URL}/comics/series/page/{page}"))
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
		let doc = get(&absolute(&manga.key))?;
		let mut manga = if needs_details {
			self.parse_details(&doc, manga)
		} else {
			manga
		};
		if needs_chapters {
			let mut chapters = Vec::new();
			if doc.select_first(".issue-info-grid").is_some() {
				// A single issue page: one chapter.
				let read = doc
					.select_first(".btn-read-online-issues")
					.and_then(|a| a.attr("href"))
					.map(|h| path_of(&h))
					.unwrap_or_else(|| manga.key.clone());
				let title = text(doc.select_first(".issue-info h1")).unwrap_or_default();
				chapters.push(Chapter {
					url: Some(absolute(&read)),
					key: read,
					chapter_number: issue_number(&title).or(Some(1.0)),
					title: (!title.is_empty()).then_some(title),
					..Default::default()
				});
			} else {
				chapters.extend(cards(&doc).iter().filter_map(|c| self.chapter_from_card(c)));
				for page in page_options(&doc).iter().skip(1).take(MAX_LIST_PAGES) {
					let list = get(&absolute(page))?;
					chapters.extend(
						cards(&list)
							.iter()
							.filter_map(|c| self.chapter_from_card(c)),
					);
				}
				let mut seen: Vec<String> = Vec::new();
				chapters.retain(|c| {
					if seen.contains(&c.key) {
						false
					} else {
						seen.push(c.key.clone());
						true
					}
				});
				chapters.reverse();
			}
			manga.chapters = Some(chapters);
		}
		Ok(manga)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		let doc = get(&absolute(&chapter.key))?;
		let mut pages = page_options(&doc);
		if pages.is_empty() {
			pages.push(chapter.key.clone());
		}
		Ok(pages
			.into_iter()
			.map(|path| Page {
				content: PageContent::url(absolute(&path)),
				..Default::default()
			})
			.collect())
	}
}

impl ListingProvider for UniComics {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		let path = match listing.id.as_str() {
			"online" => "comics/online",
			_ => "comics/series",
		};
		self.grid(&format!("{BASE_URL}/{path}/page/{page}"))
	}
}

impl DynamicFilters for UniComics {
	fn get_dynamic_filters(&self) -> Result<Vec<Filter>> {
		let doc = get(&format!("{BASE_URL}/comics/publishers"))?;
		let mut names: Vec<Cow<'static, str>> = vec![Cow::Borrowed("Все")];
		let mut ids: Vec<Cow<'static, str>> = vec![Cow::Borrowed("")];
		if let Some(cards) = doc.select(".publishers-card") {
			for card in cards {
				let Some(link) = card.select_first("a") else {
					continue;
				};
				let Some(slug) = link
					.attr("href")
					.and_then(|h| h.rsplit('/').next().map(String::from))
					.filter(|s| !s.is_empty())
				else {
					continue;
				};
				let Some(name) = text(Some(link)) else {
					continue;
				};
				names.push(Cow::Owned(name));
				ids.push(Cow::Owned(slug));
			}
		}
		if names.len() < 2 {
			return Ok(Vec::new());
		}
		Ok(vec![
			SelectFilter {
				id: Cow::Borrowed("publisher"),
				title: Some(Cow::Borrowed("Издательство")),
				options: names,
				ids: Some(ids),
				..Default::default()
			}
			.into(),
		])
	}
}

impl ImageRequestProvider for UniComics {
	fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
		// Reader pages are HTML: read the image address first.
		let image = if path_of(&url).starts_with("/comics/online/") {
			let doc = get(&url)?;
			doc.select_first(".image_online, #b_image, #image")
				.and_then(|img| img.attr("src"))
				.map(|src| absolute(&src))
				.ok_or_else(|| error!("UniComics: на странице нет картинки."))?
		} else {
			url
		};
		Ok(Request::get(image)?.header("Referer", &format!("{BASE_URL}/")))
	}
}

impl DeepLinkHandler for UniComics {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		let path = path_of(&url);
		let slug = path
			.strip_prefix("/comics/series/")
			.and_then(|rest| rest.split(['/', '?', '#']).next())
			.filter(|s| !s.is_empty());
		Ok(slug.map(|slug| DeepLinkResult::Manga {
			key: format!("/comics/series/{slug}"),
		}))
	}
}

impl NotificationHandler for UniComics {
	fn handle_notification(&self, notification: String) {
		if notification == RATE_LIMIT_NOTIFICATION {
			apply_rate_limit();
		}
	}
}

register_source!(
	UniComics,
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
	fn helpers() {
		assert_eq!(
			path_of("https://unicomics.ru/comics/online/x-001"),
			"/comics/online/x-001"
		);
		assert_eq!(
			path_of("comics/publishers/marvel"),
			"/comics/publishers/marvel"
		);
		assert_eq!(issue_number("Удивительный Человек-паук №12"), Some(12.0));
		assert_eq!(issue_number("Без номера"), None);
		assert_eq!(tokens("Человек-паук 2"), vec!["человек", "паук", "2"]);
	}
}
