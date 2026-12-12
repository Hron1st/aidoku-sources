//! MangaHub (mangahub.ru). The site has no public API: catalog, title pages,
//! chapter lists and the reader are HTML. Checked on the live site in December 2026.
#![no_std]

mod parser;

use aidoku::{
	Chapter, ContentRating, DeepLinkHandler, DeepLinkResult, DynamicFilters, Filter, FilterValue,
	Home, HomeComponent, HomeComponentValue, HomeLayout, HomePartialResult, ImageRequestProvider,
	Link, Listing, ListingKind, ListingProvider, Manga, MangaPageResult, MangaStatus,
	MultiSelectFilter, NotificationHandler, Page, PageContent, PageContext, Result, Source, Viewer,
	alloc::{String, Vec, borrow::Cow, format, string::ToString, vec},
	helpers::uri::encode_uri_component,
	imports::{
		defaults::defaults_get,
		html::{Document, Element},
		net::{Request, TimeUnit, set_rate_limit},
		std::send_partial_result,
	},
	prelude::*,
};
use parser::*;

const DEFAULT_URL: &str = "https://mangahub.ru";
const USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";

const DEFAULT_RATE_LIMIT: i32 = 3;
const RATE_LIMIT_OPTIONS: [i32; 4] = [3, 5, 10, 20];
const RATE_LIMIT_NOTIFICATION: &str = "rateLimit.changed";

/// Sort values in the same order as res/filters.json.
const SORTS: [&str; 6] = [
	"rating",
	"update",
	"date",
	"views",
	"num_votes",
	"num_items",
];

/// Filter groups on /explore: (form id, URL prefix, title, is genre).
/// The URL must list them in this order or the site answers 404.
const FILTER_GROUPS: [(&str, &str, &str, bool); 8] = [
	("type", "type", "Тип", false),
	("formats", "formats", "Формат выпуска", false),
	("genres", "genres", "Жанры", true),
	("status", "status", "Статус", false),
	("statusTranslation", "translation", "Статус перевода", false),
	("ageRating", "age", "Возраст", false),
	("country", "country", "Страна", false),
	("tags", "tags", "Теги", true),
];

/// Home sections: (sort, title, big scroller).
const HOME_SECTIONS: [(&str, &str, bool); 3] = [
	("rating", "Популярное", true),
	("update", "Обновления", false),
	("date", "Новинки", false),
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

fn base_url() -> String {
	defaults_get::<String>("customUrl")
		.and_then(|url| normalize_url(&url))
		.or_else(|| defaults_get::<String>("url").and_then(|url| normalize_url(&url)))
		.unwrap_or_else(|| DEFAULT_URL.to_string())
}

fn get(url: &str) -> Result<Document> {
	let base = base_url();
	let response = Request::get(url)?
		.header("User-Agent", USER_AGENT)
		.header("Referer", &format!("{base}/"))
		// The site asks guests to confirm their age once.
		.header("Cookie", "confirm_age=1")
		.send()?;
	let status = response.status_code();
	if status == 403 {
		bail!("MangaHub закрыл доступ (403). Попробуй позже или открой сайт в браузере.");
	}
	if status >= 400 {
		bail!("MangaHub ответил ошибкой {status}.");
	}
	Ok(response.get_html()?)
}

fn text(el: Option<Element>) -> Option<String> {
	el.and_then(|e| e.text())
		.map(|t| t.trim().to_string())
		.filter(|t| !t.is_empty())
}

/// Value block next to an ".attr-name" label, for example "Переводчик".
fn attr_value(doc: &Document, label: &str) -> Option<Element> {
	doc.select(".attr-name")?
		.find(|name| name.text().map(|t| t.trim() == label).unwrap_or(false))?
		.parent()?
		.select_first(".attr-value")
}

/// Link texts in the value block of a label.
fn attr_links(doc: &Document, label: &str) -> Vec<String> {
	let Some(value) = attr_value(doc, label) else {
		return Vec::new();
	};
	let Some(links) = value.select("a") else {
		return Vec::new();
	};
	let mut out: Vec<String> = links
		.filter_map(|a| text(Some(a)))
		.map(|t| t.trim_end_matches(',').trim().to_string())
		.filter(|t| !t.is_empty())
		.collect();
	out.dedup();
	out
}

struct MangaHub;

impl MangaHub {
	fn catalog(&self, url: String) -> Result<MangaPageResult> {
		let base = base_url();
		let doc = get(&url)?;
		let mut entries = Vec::new();
		if let Some(items) = doc.select("div.item-grid") {
			for item in items {
				let Some(link) = item.select_first("a.fw-medium") else {
					continue;
				};
				let Some(key) = link.attr("href").and_then(|h| title_key(&h)) else {
					continue;
				};
				entries.push(Manga {
					url: Some(format!("{base}{key}")),
					key,
					title: text(Some(link)).unwrap_or_default(),
					cover: item
						.select_first("img.item-grid-image")
						.and_then(|img| img.attr("src"))
						.map(|src| absolute(&src, &base)),
					..Default::default()
				});
			}
		}
		let has_next_page = doc.select_first(".pagination a[rel=next]").is_some();
		Ok(MangaPageResult {
			entries,
			has_next_page,
		})
	}

	fn explore_url(&self, sort: &str, segments: &[String], page: i32) -> String {
		let mut url = format!("{}/explore", base_url());
		for segment in segments {
			url.push('/');
			url.push_str(segment);
		}
		url.push_str(&format!("/sort-is-{sort}"));
		if page > 1 {
			url.push_str(&format!("?page={page}"));
		}
		url
	}

	fn parse_manga(&self, doc: &Document, mut manga: Manga) -> Manga {
		let base = base_url();
		if let Some(title) = text(doc.select_first(".detail-panel h1, h1")) {
			manga.title = title;
		}
		if let Some(cover) = doc
			.select_first("img.cover-detail")
			.and_then(|e| e.attr("src"))
		{
			manga.cover = Some(absolute(&cover, &base));
		}
		manga.description = text(doc.select_first(".markdown-style.text-expandable-content"));

		let mut authors = attr_links(doc, "Автор");
		for name in attr_links(doc, "Сценарист") {
			if !authors.contains(&name) {
				authors.push(name);
			}
		}
		let artists = attr_links(doc, "Художник");
		manga.authors = (!authors.is_empty()).then_some(authors);
		manga.artists = (!artists.is_empty()).then_some(artists);
		let volumes = text(attr_value(doc, "Томов"));
		let translation = text(attr_value(doc, "Перевод"));

		let volumes = volumes.unwrap_or_default().to_lowercase();
		let translation = translation.unwrap_or_default().to_lowercase();
		manga.status = if volumes.contains("приостановлен") || translation.contains("заморожен")
		{
			MangaStatus::Hiatus
		} else if volumes.contains("продолжается") {
			MangaStatus::Ongoing
		} else if volumes.contains("завершен") || volumes.contains("прекращён") {
			if translation.contains("заверш") {
				MangaStatus::Completed
			} else {
				MangaStatus::Ongoing
			}
		} else if translation.contains("заброшен") {
			MangaStatus::Cancelled
		} else {
			MangaStatus::Unknown
		};

		let tags: Vec<String> = doc
			.select("a.tag")
			.map(|list| {
				list.filter_map(|a| text(Some(a)))
					.map(|t| t.trim_start_matches('#').trim().to_string())
					.filter(|t| !t.is_empty())
					.collect()
			})
			.unwrap_or_default();

		// Short line under the title: "манга · 2019 · онгоинг · 18+".
		let short: Vec<String> = doc
			.select(".detail-panel .text-muted span")
			.map(|list| list.filter_map(|s| text(Some(s))).collect())
			.unwrap_or_default();
		let kind = short.first().map(|s| s.to_lowercase()).unwrap_or_default();
		manga.content_rating = if short.iter().any(|s| s == "18+") {
			ContentRating::NSFW
		} else if short.iter().any(|s| s == "16+")
			|| tags.iter().any(|t| t == "Эротика" || t == "Этти")
		{
			ContentRating::Suggestive
		} else {
			ContentRating::Safe
		};
		manga.viewer = if kind.contains("манхва") || kind.contains("маньхуа") {
			Viewer::Webtoon
		} else if kind.contains("манга") && !kind.contains("руманга") {
			Viewer::RightToLeft
		} else {
			Viewer::LeftToRight
		};
		manga.tags = (!tags.is_empty()).then_some(tags);
		manga.url = Some(format!("{base}{}", manga.key));
		manga
	}

	fn parse_chapters(&self, doc: &Document, scanlator: Option<String>) -> Vec<Chapter> {
		let base = base_url();
		let mut chapters = Vec::new();
		let Some(items) = doc.select(".detail-items .detail-item") else {
			return chapters;
		};
		for item in items {
			let Some(link) = item.select_first("a[href^=\"/read/\"]") else {
				continue;
			};
			let Some(key) = link.attr("href") else {
				continue;
			};
			let full = text(Some(link)).unwrap_or_default();
			let full: String = full.split_whitespace().collect::<Vec<_>>().join(" ");
			let number = chapter_number(&full).or_else(|| {
				item.attr("data-item-number")
					.and_then(|n| n.parse::<f32>().ok())
			});
			chapters.push(Chapter {
				url: Some(format!("{base}{key}")),
				key,
				title: chapter_name(&full),
				chapter_number: number,
				volume_number: volume_number(&full),
				date_uploaded: text(item.select_first(".detail-item-date"))
					.and_then(|d| parse_date(&d)),
				scanlators: scanlator.clone().map(|s| vec![s]),
				..Default::default()
			});
		}
		chapters
	}
}

impl Source for MangaHub {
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
		if let Some(query) = query.filter(|q| !q.trim().is_empty()) {
			let mut url = format!(
				"{}/search/title?query={}",
				base_url(),
				encode_uri_component(query.trim())
			);
			if page > 1 {
				url.push_str(&format!("&page={page}"));
			}
			return self.catalog(url);
		}
		let mut sort = "rating";
		let mut groups: Vec<(usize, String)> = Vec::new();
		for filter in &filters {
			match filter {
				FilterValue::Sort { index, .. } => {
					sort = SORTS.get(*index as usize).copied().unwrap_or(sort);
				}
				FilterValue::MultiSelect {
					id,
					included,
					excluded,
				} => {
					let Some(pos) = FILTER_GROUPS.iter().position(|g| g.0 == id) else {
						continue;
					};
					let mut included = included.clone();
					let mut excluded = excluded.clone();
					// The site expects sorted values.
					included.sort();
					excluded.sort();
					let mut parts = Vec::new();
					if !included.is_empty() {
						parts.push(included.join("-or-"));
					}
					if !excluded.is_empty() {
						parts.push(format!("nor-{}", excluded.join("-nor-")));
					}
					if !parts.is_empty() {
						groups.push((
							pos,
							format!("{}-is-{}", FILTER_GROUPS[pos].1, parts.join("-")),
						));
					}
				}
				_ => {}
			}
		}
		groups.sort_by_key(|g| g.0);
		let segments: Vec<String> = groups.into_iter().map(|g| g.1).collect();
		self.catalog(self.explore_url(sort, &segments, page))
	}

	fn get_manga_update(
		&self,
		manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		let base = base_url();
		let mut manga = manga;
		let mut scanlator = None;
		if needs_details || needs_chapters {
			let doc = get(&format!("{base}{}", manga.key))?;
			if needs_details {
				manga = self.parse_manga(&doc, manga);
			}
			let translators = attr_links(&doc, "Переводчик");
			scanlator = (!translators.is_empty()).then(|| translators.join(", "));
		}
		if needs_chapters {
			let doc = get(&format!("{base}{}/chapters", manga.key))?;
			manga.chapters = Some(self.parse_chapters(&doc, scanlator));
		}
		Ok(manga)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		let base = base_url();
		let doc = get(&format!("{base}{}", chapter.key))?;
		let pages: Vec<Page> = doc
			.select("img.reader-viewer-img")
			.map(|list| {
				list.filter_map(|img| {
					img.attr("data-src")
						.filter(|s| !s.is_empty())
						.or_else(|| img.attr("src"))
				})
				.map(|src| Page {
					content: PageContent::url(absolute(&src, &base)),
					..Default::default()
				})
				.collect()
			})
			.unwrap_or_default();
		if pages.is_empty() {
			if doc.select_first("a[href=\"/login\"]").is_some()
				&& doc.select_first(".reader-viewer").is_none()
			{
				bail!("MangaHub: эта глава открывается только после входа на сайте.");
			}
			bail!("MangaHub: не удалось найти страницы главы.");
		}
		Ok(pages)
	}
}

impl ListingProvider for MangaHub {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		let sort = match listing.id.as_str() {
			"updated" => "update",
			"new" => "date",
			_ => "rating",
		};
		self.catalog(self.explore_url(sort, &[], page))
	}
}

impl Home for MangaHub {
	fn get_home(&self) -> Result<HomeLayout> {
		let components = HOME_SECTIONS
			.iter()
			.map(|(_, title, big)| HomeComponent {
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
		for (sort, title, big) in HOME_SECTIONS {
			let entries = match self.catalog(self.explore_url(sort, &[], 1)) {
				Ok(result) => result.entries,
				Err(error) => {
					last_error = Some(error);
					continue;
				}
			};
			loaded += 1;
			let id = match sort {
				"update" => "updated",
				"date" => "new",
				_ => "popular",
			};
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

impl DynamicFilters for MangaHub {
	fn get_dynamic_filters(&self) -> Result<Vec<Filter>> {
		let doc = get(&format!("{}/explore", base_url()))?;
		let mut filters = Vec::new();
		for (form_id, _, title, is_genre) in FILTER_GROUPS {
			let Some(items) = doc.select(format!("#filter_{form_id} .filter-item")) else {
				continue;
			};
			let mut names = Vec::new();
			let mut ids = Vec::new();
			for item in items {
				let Some(value) = item.select_first("input").and_then(|i| i.attr("value")) else {
					continue;
				};
				let Some(label) = text(item.select_first("label")) else {
					continue;
				};
				names.push(Cow::Owned(label));
				ids.push(Cow::Owned(value));
			}
			if names.is_empty() {
				continue;
			}
			filters.push(
				MultiSelectFilter {
					id: Cow::Borrowed(form_id),
					title: Some(Cow::Borrowed(title)),
					is_genre,
					can_exclude: true,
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

impl ImageRequestProvider for MangaHub {
	fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
		Ok(Request::get(url)?
			.header("User-Agent", USER_AGENT)
			.header("Referer", &format!("{}/", base_url())))
	}
}

impl DeepLinkHandler for MangaHub {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		Ok(title_key(&url).map(|key| DeepLinkResult::Manga { key }))
	}
}

impl NotificationHandler for MangaHub {
	fn handle_notification(&self, notification: String) {
		if notification == RATE_LIMIT_NOTIFICATION {
			apply_rate_limit();
		}
	}
}

register_source!(
	MangaHub,
	ListingProvider,
	Home,
	DynamicFilters,
	ImageRequestProvider,
	DeepLinkHandler,
	NotificationHandler
);

