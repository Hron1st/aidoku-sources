//! Shared code for the GroupLe sites: ReadManga, MintManga, Usagi and SelfManga.
//!
//! Catalog and search use the site JSON API (`/api/catalog/search`). Title pages,
//! chapter lists and the reader are HTML. Checked on the live sites in December 2026.
#![no_std]

pub mod parser;

use aidoku::{
	Chapter, ContentRating, DeepLinkResult, Filter, FilterValue, HomeComponent, HomeComponentValue,
	HomeLayout, HomePartialResult, Link, Listing, ListingKind, Manga, MangaPageResult, MangaStatus,
	MultiSelectFilter, Page, PageContent, Result, Viewer,
	alloc::{String, Vec, borrow::Cow, format, string::ToString, vec},
	helpers::uri::encode_uri_component,
	imports::{
		defaults::defaults_get,
		html::{Document, Html},
		net::{Request, TimeUnit, set_rate_limit},
		std::{parse_date, send_partial_result},
	},
	prelude::*,
};
use core::marker::PhantomData;

/// The reader page shows this login window to guests.
const AUTH_REQUIRED_MARKER: &str = "auth-required-win";
use serde::Deserialize;

pub use parser::*;

/// What differs between the GroupLe sites.
pub trait Site {
	/// Name shown in error messages.
	const NAME: &'static str;
	/// Mirror used when nothing is chosen in the settings.
	const DEFAULT_URL: &'static str;
	/// Rating for titles without an age mark.
	const RATING: ContentRating;
}

pub struct GroupLe<S: Site> {
	site: PhantomData<S>,
}

/// User agent the sites expect. With a browser user agent they answer 404.
pub const DEFAULT_USER_AGENT: &str = "arora";
const PAGE_SIZE: i32 = 50;
const SORT_TYPES: [&str; 6] = [
	"RATING",
	"POPULARITY",
	"DATE_UPDATE",
	"DATE_CREATE",
	"NAME",
	"YEAR",
];

pub const RATE_LIMIT_NOTIFICATION: &str = "rateLimit.changed";
const RATE_LIMIT_OPTIONS: [i32; 4] = [3, 5, 10, 20];
const DEFAULT_RATE_LIMIT: i32 = 3;

pub const HOME_SECTIONS: [(&str, &str, bool); 3] = [
	("popular", "Популярное", true),
	("updated", "Обновления", false),
	("new", "Новинки", false),
];

/// Filter groups loaded from `/api/catalog/elementsByType?type=N`.
const ELEMENT_FILTERS: [(&str, &str, bool); 4] = [
	("2", "Жанры", true),
	("40", "Теги", true),
	("3", "Категории", false),
	("9", "Разное", false),
];

pub fn rate_limit_permits() -> i32 {
	defaults_get::<String>("rateLimit")
		.and_then(|value| value.parse::<i32>().ok())
		.filter(|value| RATE_LIMIT_OPTIONS.contains(value))
		.unwrap_or(DEFAULT_RATE_LIMIT)
}

pub fn apply_rate_limit() {
	set_rate_limit(rate_limit_permits(), 1, TimeUnit::Seconds);
}

impl<S: Site> GroupLe<S> {
	pub fn new() -> Self {
		apply_rate_limit();
		Self { site: PhantomData }
	}

	/// Own address from the settings, else the chosen mirror, else the default.
	pub fn base_url(&self) -> String {
		defaults_get::<String>("customUrl")
			.and_then(|url| normalize_url(&url))
			.or_else(|| defaults_get::<String>("url").and_then(|url| normalize_url(&url)))
			.unwrap_or_else(|| S::DEFAULT_URL.to_string())
	}

	fn host(&self) -> String {
		self.base_url().trim_start_matches("https://").to_string()
	}

	fn user_agent(&self) -> String {
		defaults_get::<String>("userAgent")
			.map(|ua| ua.trim().to_string())
			.filter(|ua| !ua.is_empty())
			.unwrap_or_else(|| DEFAULT_USER_AGENT.to_string())
	}

	fn request(&self, url: &str, accept: &str) -> Result<Request> {
		Ok(Request::get(url)?
			.header("User-Agent", &self.user_agent())
			.header("Accept", accept)
			.header("Referer", &format!("{}/", self.base_url())))
	}

	fn api<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
		let response = self
			.request(url, "application/json, text/plain, */*")?
			.header("X-Requested-With", "XMLHttpRequest")
			.send()?;
		if response.status_code() == 404 {
			bail!(
				"{}: каталог не открылся (404). Смени «Адрес сайта» или «User-Agent» в настройках источника.",
				S::NAME
			);
		}
		if !(200..300).contains(&response.status_code()) {
			bail!("{}: ошибка сайта {}.", S::NAME, response.status_code());
		}
		response.get_json_owned::<T>()
	}

	fn catalog(
		&self,
		sort: &str,
		page: i32,
		query: Option<&str>,
		filters: &[FilterValue],
	) -> Result<MangaPageResult> {
		let mut url = format!(
			"{}/api/catalog/search?offset={}",
			self.base_url(),
			PAGE_SIZE * (page.max(1) - 1)
		);
		if let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) {
			url.push_str(&format!("&q={}", encode_uri_component(query)));
		}
		let mut sort = sort;
		for filter in filters {
			match filter {
				FilterValue::Sort { index, .. } => {
					sort = SORT_TYPES.get(*index as usize).copied().unwrap_or(sort);
				}
				FilterValue::MultiSelect {
					included, excluded, ..
				} => {
					for id in included {
						url.push_str(&format!("&includeElementIds={}", encode_uri_component(id)));
					}
					for id in excluded {
						url.push_str(&format!("&excludeElementIds={}", encode_uri_component(id)));
					}
				}
				_ => {}
			}
		}
		url.push_str(&format!("&sortType={sort}"));

		let result: SearchResponse = self.api(&url)?;
		let base = self.base_url();
		let has_next_page = result.offset + result.limit < result.total;
		let entries = result
			.list
			.into_iter()
			.map(|item| {
				let key = format!("/{}", item.element_id.link_name);
				Manga {
					url: Some(format!("{base}{key}")),
					key,
					title: item.name,
					cover: item.pic_url,
					..Default::default()
				}
			})
			.collect();
		Ok(MangaPageResult {
			entries,
			has_next_page,
		})
	}

	pub fn search(
		&self,
		query: Option<String>,
		page: i32,
		filters: Vec<FilterValue>,
	) -> Result<MangaPageResult> {
		self.catalog(SORT_TYPES[0], page, query.as_deref(), &filters)
	}

	pub fn listing(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		let sort = match listing.id.as_str() {
			"updated" => "DATE_UPDATE",
			"new" => "DATE_CREATE",
			_ => "RATING",
		};
		self.catalog(sort, page, None, &[])
	}

	pub fn home(&self) -> Result<HomeLayout> {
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

		let mut last_error = None;
		let mut loaded = 0;
		for (id, title, big) in HOME_SECTIONS {
			let listing = Listing {
				id: id.into(),
				name: title.into(),
				kind: ListingKind::Default,
			};
			let entries = match self.listing(listing.clone(), 1) {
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
					listing: Some(listing),
				}
			};
			send_partial_result(&HomePartialResult::Component(HomeComponent {
				title: Some(title.into()),
				subtitle: None,
				value,
			}));
		}
		match last_error {
			Some(error) if loaded == 0 => Err(error),
			_ => Ok(HomeLayout::default()),
		}
	}

	pub fn manga_update(
		&self,
		mut manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		let url = format!("{}{}", self.base_url(), manga.key);
		let response = self
			.request(&url, "text/html,application/xhtml+xml,*/*;q=0.8")?
			.send()?;
		let final_url = response.get_url().unwrap_or_else(|| url.clone());
		if final_url.contains("internal/redirect") || !final_url.contains(&self.host()) {
			bail!(
				"{}: адрес тайтла изменился. Найди тайтл заново через поиск.",
				S::NAME
			);
		}
		if response.status_code() == 404 {
			bail!(
				"{}: тайтл не найден (404). Найди его заново через поиск.",
				S::NAME
			);
		}
		if !(200..300).contains(&response.status_code()) {
			bail!("{}: ошибка сайта {}.", S::NAME, response.status_code());
		}
		let doc = Html::parse_with_url(&response.get_data()?, &final_url)?;

		if needs_details {
			self.parse_details(&doc, &mut manga);
			manga.url = Some(url.clone());
			if needs_chapters {
				send_partial_result(&manga);
			}
		}
		if needs_chapters {
			manga.chapters = Some(self.parse_chapters(&doc)?);
		}
		Ok(manga)
	}

	fn parse_details(&self, doc: &Document, manga: &mut Manga) {
		if let Some(title) = doc
			.select_first(".cr-hero-names__main")
			.and_then(|e| e.text())
			.or_else(|| {
				doc.select_first("meta[itemprop=name]")
					.and_then(|e| e.attr("content"))
			}) {
			manga.title = title;
		}
		if let Some(poster) = doc.select_first(".cr-hero-poster__img") {
			manga.cover = ["abs:src", "abs:data-src", "abs:data-original"]
				.iter()
				.find_map(|attr| poster.attr(attr).filter(|v| !v.is_empty()))
				.or(manga.cover.take());
		}
		manga.description = doc
			.select_first("meta[itemprop=description]")
			.and_then(|e| e.attr("content"))
			.map(|d| d.trim().to_string())
			.filter(|d| !d.is_empty());

		let mut release = String::new();
		let mut translation = String::new();
		if let Some(items) = doc.select(".cr-info-details .cr-info-details-item") {
			for item in items {
				let title = item
					.select_first(".cr-info-details-item__title")
					.and_then(|e| e.text())
					.unwrap_or_default()
					.to_lowercase();
				let value = item
					.select_first(".cr-info-details-item__status")
					.and_then(|e| e.text())
					.unwrap_or_default()
					.to_lowercase();
				if title == "выпуск" && release.is_empty() {
					release = value;
				} else if title == "перевод" && translation.is_empty() {
					translation = value;
				}
			}
		}
		manga.status = if release.contains("продолж") || release.contains("начат") {
			MangaStatus::Ongoing
		} else if release.contains("заверш") {
			MangaStatus::Completed
		} else if release.contains("приост") || release.contains("заморож") {
			MangaStatus::Hiatus
		} else if release.contains("отмен") || release.contains("брошен") {
			MangaStatus::Cancelled
		} else {
			MangaStatus::Unknown
		};

		let mut authors = Vec::new();
		let mut artists = Vec::new();
		if let Some(people) = doc.select(".cr-main-person-item") {
			for person in people {
				let role = person
					.select_first(".cr-main-person-item__role")
					.and_then(|e| e.text())
					.unwrap_or_default()
					.to_lowercase();
				let Some(name) = person
					.select_first(".cr-main-person-item__name")
					.and_then(|e| e.text())
					.filter(|n| !n.is_empty())
				else {
					continue;
				};
				if (role.contains("автор") || role.contains("сценар")) && !authors.contains(&name)
				{
					authors.push(name);
				} else if (role.contains("худож") || role.contains("иллюст"))
					&& !artists.contains(&name)
				{
					artists.push(name);
				}
			}
		}
		manga.authors = Some(authors).filter(|a| !a.is_empty());
		manga.artists = Some(artists).filter(|a| !a.is_empty());

		let category = doc
			.select_first(".cr-hero-short-details a[href*=\"/list/category/\"]")
			.and_then(|e| e.text())
			.unwrap_or_default();
		let age = doc
			.select_first(".cr-hero-short-details a[href*=\"/list/limitation/\"]")
			.and_then(|e| e.text())
			.unwrap_or_default();
		let mut tags: Vec<String> = Vec::new();
		if !category.is_empty() {
			tags.push(category.clone());
		}
		if let Some(items) = doc.select(
			".creation-element-tags .creation-element-tags__item:not(.creation-element-tags__item--misc) span:not(.text-secondary)",
		) {
			for item in items {
				if let Some(text) = item.text().filter(|t| !t.is_empty())
					&& !tags.contains(&text)
				{
					tags.push(text);
				}
			}
		}
		manga.tags = Some(tags).filter(|t| !t.is_empty());

		manga.content_rating = match age.as_str() {
			"NC-17" | "R18+" => ContentRating::NSFW,
			"R" => ContentRating::Suggestive,
			_ => S::RATING,
		};
		let category = category.to_lowercase();
		manga.viewer = if category.contains("манхва") || category.contains("маньхуа") {
			Viewer::Webtoon
		} else if category.contains("комикс") {
			Viewer::LeftToRight
		} else {
			Viewer::RightToLeft
		};
	}

	fn parse_chapters(&self, doc: &Document) -> Result<Vec<Chapter>> {
		if doc
			.select_first(".alert.alert-warning")
			.and_then(|e| e.text())
			.is_some_and(|t| t.contains("Запрещена публикация"))
		{
			bail!("{}: главы удалены по требованию правообладателя.", S::NAME);
		}
		let base = self.base_url();
		let mut chapters = Vec::new();
		let Some(rows) = doc.select("tr.item-row") else {
			return Ok(chapters);
		};
		for row in rows {
			// Announced chapters have a highlighted date and no pages yet.
			if row.select_first("td.date.text-info").is_some() {
				continue;
			}
			let Some(link) = row.select_first("a.chapter-link") else {
				continue;
			};
			let Some(href) = link.attr("href").filter(|h| h.starts_with('/')) else {
				continue;
			};
			let info = row.select_first("td.item-title");
			let volume = info
				.as_ref()
				.and_then(|e| e.attr("data-vol"))
				.unwrap_or_default();
			let number = info
				.as_ref()
				.and_then(|e| e.attr("data-num"))
				.and_then(|n| chapter_number(&n));
			let text = link.own_text().or_else(|| link.text()).unwrap_or_default();
			let title = number.and_then(|n| chapter_title(&text, &volume, &number_text(n)));
			let date = row
				.select_first("td.date")
				.and_then(|e| e.attr("data-date-raw"))
				.and_then(|raw| raw.get(..19).map(String::from))
				.and_then(|raw| parse_date(raw, "yyyy-MM-dd HH:mm:ss"));
			let scanlators = link
				.attr("title")
				.map(|t| {
					t.replace(" (Переводчик)", "")
						.replace("(Переводчик),", ",")
						.replace(" Переводчик", "")
				})
				.filter(|t| !t.trim().is_empty())
				.map(|t| vec![t.trim().to_string()]);
			chapters.push(Chapter {
				key: href.clone(),
				title,
				chapter_number: number,
				volume_number: volume.parse::<f32>().ok().filter(|v| *v > 0.0),
				date_uploaded: date,
				scanlators,
				url: Some(format!("{base}{href}")),
				..Default::default()
			});
		}
		Ok(chapters)
	}

	pub fn page_list(&self, chapter: Chapter) -> Result<Vec<Page>> {
		let separator = if chapter.key.contains('?') { '&' } else { '?' };
		let url = format!("{}{}{separator}mtr=true", self.base_url(), chapter.key);
		let (mut status, mut body) = self.reader_page(&url)?;
		if body.contains(AUTH_REQUIRED_MARKER) {
			// The site keeps its login on the grouple.co account server.
			// This request copies an existing login to the current mirror.
			let _ = self
				.request(
					&format!("{}/internal/auth", self.base_url()),
					"text/html,*/*;q=0.8",
				)
				.and_then(|r| Ok(r.send()?));
			(status, body) = self.reader_page(&url)?;
			if body.contains(AUTH_REQUIRED_MARKER) {
				bail!(
					"{}: эта глава открывается только после входа. Нажми «Войти через сайт» в настройках источника.",
					S::NAME
				);
			}
		}

		if body.contains("purchase-form") {
			bail!("{}: эта глава платная. Купить её можно на сайте.", S::NAME);
		}
		if body.contains("требуется премиум") {
			bail!("{}: для этой главы нужна премиум-подписка сайта.", S::NAME);
		}
		let pages = parse_reader_pages(&body, &self.base_url());
		let Some(pages) = pages.filter(|p| !p.is_empty()) else {
			if status == 404 {
				bail!("{}: глава не найдена (404).", S::NAME);
			}
			bail!(
				"{}: не удалось найти страницы главы. Возможно, сайт обновил читалку.",
				S::NAME
			);
		};
		if pages.iter().all(|p| is_placeholder(p)) {
			bail!(
				"{}: сайт не отдаёт эту главу без входа в аккаунт или убрал её по требованию правообладателя. Прочитать можно на сайте.",
				S::NAME
			);
		}
		Ok(pages
			.into_iter()
			.map(|url| Page {
				content: PageContent::url(url),
				..Default::default()
			})
			.collect())
	}

	fn reader_page(&self, url: &str) -> Result<(i32, String)> {
		let response = self
			.request(url, "text/html,application/xhtml+xml,*/*;q=0.8")?
			.send()?;
		let status = response.status_code();
		Ok((status, response.get_string()?))
	}

	pub fn image_request(&self, url: &str) -> Result<Request> {
		Ok(Request::get(url)?
			.header("User-Agent", &self.user_agent())
			.header("Referer", &format!("{}/", self.base_url()))
			.header("Accept", "image/avif,image/webp,image/*,*/*;q=0.8"))
	}

	pub fn dynamic_filters(&self) -> Result<Vec<Filter>> {
		let mut filters = Vec::new();
		for (kind, title, is_genre) in ELEMENT_FILTERS {
			let url = format!("{}/api/catalog/elementsByType?type={kind}", self.base_url());
			let Ok(response) = self.api::<ElementsResponse>(&url) else {
				continue;
			};
			let elements = response.results.unwrap_or_default();
			if elements.is_empty() {
				continue;
			}
			filters.push(
				MultiSelectFilter {
					id: Cow::Owned(format!("elements-{kind}")),
					title: Some(Cow::Borrowed(title)),
					is_genre,
					can_exclude: true,
					uses_tag_style: is_genre,
					options: elements
						.iter()
						.map(|e| Cow::Owned(e.text.clone()))
						.collect(),
					ids: Some(elements.iter().map(|e| Cow::Owned(e.id.clone())).collect()),
					..Default::default()
				}
				.into(),
			);
		}
		Ok(filters)
	}

	pub fn deep_link(&self, url: &str) -> Option<DeepLinkResult> {
		let key = manga_key_from_url(url, &self.host())?;
		Some(DeepLinkResult::Manga { key })
	}
}

impl<S: Site> Default for GroupLe<S> {
	fn default() -> Self {
		Self::new()
	}
}

#[derive(Deserialize)]
struct SearchResponse {
	total: i32,
	offset: i32,
	limit: i32,
	list: Vec<SearchItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchItem {
	name: String,
	pic_url: Option<String>,
	element_id: ElementId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElementId {
	link_name: String,
}

#[derive(Deserialize)]
struct ElementsResponse {
	results: Option<Vec<Element>>,
}

#[derive(Deserialize)]
struct Element {
	id: String,
	text: String,
}

/// Implements the Aidoku traits for a GroupLe site type.
#[macro_export]
macro_rules! grouple_source {
	($source:ident) => {
		impl aidoku::Source for $source {
			fn new() -> Self {
				Self(grouple::GroupLe::new())
			}
			fn get_search_manga_list(
				&self,
				query: Option<aidoku::alloc::String>,
				page: i32,
				filters: aidoku::alloc::Vec<aidoku::FilterValue>,
			) -> aidoku::Result<aidoku::MangaPageResult> {
				self.0.search(query, page, filters)
			}
			fn get_manga_update(
				&self,
				manga: aidoku::Manga,
				needs_details: bool,
				needs_chapters: bool,
			) -> aidoku::Result<aidoku::Manga> {
				self.0.manga_update(manga, needs_details, needs_chapters)
			}
			fn get_page_list(
				&self,
				_manga: aidoku::Manga,
				chapter: aidoku::Chapter,
			) -> aidoku::Result<aidoku::alloc::Vec<aidoku::Page>> {
				self.0.page_list(chapter)
			}
		}
		impl aidoku::ListingProvider for $source {
			fn get_manga_list(
				&self,
				listing: aidoku::Listing,
				page: i32,
			) -> aidoku::Result<aidoku::MangaPageResult> {
				self.0.listing(listing, page)
			}
		}
		impl aidoku::Home for $source {
			fn get_home(&self) -> aidoku::Result<aidoku::HomeLayout> {
				self.0.home()
			}
		}
		impl aidoku::DynamicFilters for $source {
			fn get_dynamic_filters(&self) -> aidoku::Result<aidoku::alloc::Vec<aidoku::Filter>> {
				self.0.dynamic_filters()
			}
		}
		impl aidoku::ImageRequestProvider for $source {
			fn get_image_request(
				&self,
				url: aidoku::alloc::String,
				_context: Option<aidoku::PageContext>,
			) -> aidoku::Result<aidoku::imports::net::Request> {
				self.0.image_request(&url)
			}
		}
		impl aidoku::DeepLinkHandler for $source {
			fn handle_deep_link(
				&self,
				url: aidoku::alloc::String,
			) -> aidoku::Result<Option<aidoku::DeepLinkResult>> {
				Ok(self.0.deep_link(&url))
			}
		}
		impl aidoku::NotificationHandler for $source {
			fn handle_notification(&self, notification: aidoku::alloc::String) {
				if notification == grouple::RATE_LIMIT_NOTIFICATION {
					grouple::apply_rate_limit();
				}
			}
		}
		aidoku::prelude::register_source!(
			$source,
			ListingProvider,
			Home,
			DynamicFilters,
			ImageRequestProvider,
			DeepLinkHandler,
			NotificationHandler
		);
	};
}
