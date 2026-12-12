#![no_std]
extern crate alloc;

mod net;
mod parser;

use aidoku::{
	Chapter, DeepLinkHandler, DeepLinkResult, DynamicFilters, Filter, FilterValue, HashMap, Home,
	HomeComponent, HomeComponentValue, HomeLayout, HomePartialResult, ImageRequestProvider, Link,
	Listing, ListingKind, ListingProvider, Manga, MangaPageResult, MultiSelectFilter,
	NotificationHandler, Page, PageContext, Result, Source, WebLoginHandler,
	alloc::{String, Vec, borrow::Cow, string::ToString},
	helpers::uri::encode_uri_component,
	imports::{
		html::Html,
		net::Request,
		std::{current_date, send_partial_result},
	},
	prelude::*,
};

use net::Client;

/// Default requests per second. COM-X checks the browser on bursts.
const DEFAULT_RATE_LIMIT: i32 = 3;

/// Setting key for the request rate limit.
pub(crate) const RATE_LIMIT_KEY: &str = "rateLimit";
/// Notification sent when the rate limit setting changes.
pub(crate) const RATE_LIMIT_NOTIFICATION: &str = "rateLimit.changed";
const RATE_LIMIT_OPTIONS: [i32; 4] = [3, 5, 10, 20];

/// Requests per second from the settings. Unknown values fall back to the default.
pub(crate) fn rate_limit_permits() -> i32 {
	aidoku::imports::defaults::defaults_get::<String>(RATE_LIMIT_KEY)
		.and_then(|value| value.parse::<i32>().ok())
		.filter(|value| RATE_LIMIT_OPTIONS.contains(value))
		.unwrap_or(DEFAULT_RATE_LIMIT)
}

/// Applies the rate limit from the settings to every request of the source.
pub(crate) fn apply_rate_limit() {
	aidoku::imports::net::set_rate_limit(
		rate_limit_permits(),
		1,
		aidoku::imports::net::TimeUnit::Seconds,
	);
}

pub const MAIN_URL: &str = "https://com-x.life";
pub const RU_URL: &str = "https://ru.com-x.life";

/// Site address picked in the "Base URL" setting (allowsBaseUrlSelect, key "url").
pub fn base_url() -> String {
	aidoku::imports::defaults::defaults_get::<String>("url")
		.map(|url| String::from(url.trim_end_matches('/')))
		.filter(|url| url == MAIN_URL || url == RU_URL)
		.unwrap_or_else(|| MAIN_URL.into())
}

/// True when the Russian mirror ru.com-x.life is selected.
pub fn is_ru_mirror() -> bool {
	base_url() == RU_URL
}

/// Host of the selected mirror, e.g. "com-x.life".
pub fn host() -> String {
	String::from(base_url().trim_start_matches("https://"))
}

/// Sort options in the same order as res/filters.json.
const SORT_VALUES: [&str; 6] = [
	"date",
	"editdate",
	"rating",
	"news_read",
	"comm_num",
	"ltitle",
];

struct ComX {
	client: Client,
}

impl Source for ComX {
	fn new() -> Self {
		apply_rate_limit();
		Self {
			client: Client::new(),
		}
	}

	fn get_search_manga_list(
		&self,
		query: Option<String>,
		page: i32,
		filters: Vec<FilterValue>,
	) -> Result<MangaPageResult> {
		if let Some(query) = query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
			let url = format!(
				"{}/search/{}/page/{page}/",
				base_url(),
				encode_uri_component(query)
			);
			let html = self.client.get_html(&url)?;
			return Ok(parser::parse_manga_list(&html));
		}

		let mut sort = "rating";
		let mut direction = "desc";
		let mut segments: Vec<String> = Vec::new();
		let this_year = current_year();
		let mut year_from = 1980;
		let mut year_to = this_year;

		for filter in filters {
			match filter {
				FilterValue::Sort {
					index, ascending, ..
				} => {
					sort = SORT_VALUES.get(index as usize).copied().unwrap_or("rating");
					direction = if ascending { "asc" } else { "desc" };
				}
				FilterValue::MultiSelect {
					id,
					included,
					excluded,
				} => {
					if !included.is_empty() {
						segments.push(format!("{id}={}", included.join(",")));
					}
					if !excluded.is_empty() {
						segments.push(format!("exc_{id}={}", excluded.join(",")));
					}
				}
				FilterValue::Range { from, to, .. } => {
					if let Some(from) = from {
						let from = from as i32;
						if (1980..=this_year).contains(&from) {
							year_from = from;
						}
					}
					if let Some(to) = to {
						let to = to as i32;
						if (1980..=this_year).contains(&to) {
							year_to = to;
						}
					}
				}
				_ => {}
			}
		}

		// The site redirects to /comix-read/ in a loop without the year segments.
		let mut url = format!("{}/ComicList/", base_url());
		for segment in segments {
			url.push_str(&segment);
			url.push('/');
		}
		url.push_str(&format!("y[from]={year_from}/y[to]={year_to}/"));
		if page > 1 {
			url.push_str(&format!("page/{page}/"));
		}

		let body = format!(
			"dlenewssortby={sort}&dledirection={direction}&set_new_sort=dle_sort_xfilter&set_direction_sort=dle_direction_xfilter"
		);
		let html = self.client.post_form_html(&url, &body)?;
		Ok(parser::parse_manga_list(&html))
	}

	fn get_manga_update(
		&self,
		mut manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		let url = manga_url(&manga.key);
		let source = self.client.get_string(&url)?;
		let html = Html::parse_with_url(source.as_bytes(), &url)?;

		if needs_details {
			parser::parse_manga_details(&html, &mut manga);
			manga.url = Some(url.clone());
		}
		if needs_chapters {
			manga.chapters = Some(parser::parse_chapters(&html, &source)?);
		}
		Ok(manga)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		let url = format!("{}/reader/{}", base_url(), chapter.key);
		let response = self.client.get(&url)?;
		if response.get_url().is_some_and(|u| u.contains("/404.html")) {
			bail!("Глава недоступна. Войди в аккаунт в настройках источника.");
		}
		let body = response.get_string()?;
		if body.contains("Выпуск был удален по требованию правообладателя")
		{
			bail!("Глава удалена по требованию правообладателя.");
		}
		parser::parse_pages(&body)
	}
}

impl ListingProvider for ComX {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		let sort = match listing.id.as_str() {
			"updated" => "editdate",
			"new" => "date",
			_ => "rating",
		};
		let mut url = format!("{}/comix-read/", base_url());
		if page > 1 {
			url.push_str(&format!("page/{page}/"));
		}
		let body = format!(
			"dlenewssortby={sort}&dledirection=desc&set_new_sort=dle_sort_cat_1&set_direction_sort=dle_direction_cat_1"
		);
		let html = self.client.post_form_html(&url, &body)?;
		Ok(parser::parse_manga_list(&html))
	}
}

/// Home sections: listing id, title, big carousel or not.
const HOME_SECTIONS: [(&str, &str, bool); 3] = [
	("popular", "Популярное", true),
	("updated", "Обновления", false),
	("new", "Новинки", false),
];

fn home_component(title: &str, value: HomeComponentValue) -> HomeComponent {
	HomeComponent {
		title: Some(title.into()),
		subtitle: None,
		value,
	}
}

impl Home for ComX {
	fn get_home(&self) -> Result<HomeLayout> {
		// Empty sections first, so the screen appears at once and fills up as pages load.
		let components = HOME_SECTIONS
			.iter()
			.map(|(_, title, big)| {
				home_component(
					title,
					if *big {
						HomeComponentValue::empty_big_scroller()
					} else {
						HomeComponentValue::empty_scroller()
					},
				)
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
			let entries = match self.get_manga_list(listing.clone(), 1) {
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
			send_partial_result(&HomePartialResult::Component(home_component(title, value)));
		}

		match last_error {
			Some(error) if loaded == 0 => Err(error),
			_ => Ok(HomeLayout::default()),
		}
	}
}

impl DynamicFilters for ComX {
	fn get_dynamic_filters(&self) -> Result<Vec<Filter>> {
		let html = self
			.client
			.get_string(&format!("{}/comix-read/", base_url()))?;
		let groups = parser::parse_xfilter(&html)?;
		let mut filters = Vec::new();
		for (id, title) in [
			("g", "Жанры"),
			("p.cat", "Разделы"),
			("t", "Тип выпуска"),
			("st", "Статус"),
		] {
			let Some(values) = groups.get(id) else {
				continue;
			};
			if values.is_empty() {
				continue;
			}
			filters.push(
				MultiSelectFilter {
					id: Cow::Owned(id.into()),
					title: Some(Cow::Owned(title.into())),
					is_genre: id == "g",
					can_exclude: true,
					uses_tag_style: id == "g",
					options: values
						.iter()
						.map(|(_, name)| Cow::Owned(name.clone()))
						.collect(),
					ids: Some(
						values
							.iter()
							.map(|(value_id, _)| Cow::Owned(value_id.clone()))
							.collect(),
					),
					..Default::default()
				}
				.into(),
			);
		}
		Ok(filters)
	}
}

impl ImageRequestProvider for ComX {
	fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
		self.client.image_request(&url)
	}
}

impl DeepLinkHandler for ComX {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		let Some(path) = path_of(&url) else {
			return Ok(None);
		};

		// https://com-x.life/reader/13693/373790
		if let Some(rest) = path.strip_prefix("/reader/") {
			let mut parts = rest.trim_end_matches('/').split('/');
			let (Some(manga_id), Some(chapter_id)) = (parts.next(), parts.next()) else {
				return Ok(None);
			};
			if !is_digits(manga_id) || !is_digits(chapter_id) {
				return Ok(None);
			}
			let reader_url = format!("{}{path}", base_url());
			let Some(manga_key) = self.client.find_manga_path(&reader_url, manga_id)? else {
				return Ok(None);
			};
			return Ok(Some(DeepLinkResult::Chapter {
				manga_key,
				key: format!("{manga_id}/{chapter_id}"),
			}));
		}

		// https://com-x.life/13693-sword-master-with-stars-zvezdnyj-master-mecha.html
		let file = path.trim_start_matches('/');
		if file.ends_with(".html")
			&& !file.contains('/')
			&& file.split('-').next().is_some_and(is_digits)
		{
			return Ok(Some(DeepLinkResult::Manga {
				key: format!("/{file}"),
			}));
		}
		Ok(None)
	}
}

impl WebLoginHandler for ComX {
	fn handle_web_login(&self, key: String, cookies: HashMap<String, String>) -> Result<bool> {
		let has = |name: &str| cookies.get(name).is_some_and(|v| !v.is_empty() && v != "0");
		match key.as_str() {
			// DLE keeps the session in dle_user_id + dle_password.
			"login" | "login_ru" => Ok(has("dle_user_id") && has("dle_password")),
			"verify" => Ok(self.client.check_passed(MAIN_URL, &cookies)),
			"verify_ru" => Ok(self.client.check_passed(RU_URL, &cookies)),
			_ => Ok(false),
		}
	}
}

/// Manga keys are site paths like "/13693-slug.html".
pub fn manga_url(key: &str) -> String {
	if key.starts_with("http") {
		key.to_string()
	} else {
		format!("{}{key}", base_url())
	}
}

/// Returns the path (with query) of a COM-X url, or None for other hosts.
fn path_of(url: &str) -> Option<&str> {
	let rest = url
		.strip_prefix("https://")
		.or_else(|| url.strip_prefix("http://"))?;
	let (host, path) = match rest.find('/') {
		Some(i) => (&rest[..i], &rest[i..]),
		None => (rest, "/"),
	};
	if host == "com-x.life" || host.ends_with(".com-x.life") {
		Some(path.split(['#', '?']).next().unwrap_or(path))
	} else {
		None
	}
}

fn is_digits(s: &str) -> bool {
	!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn current_year() -> i32 {
	let days = current_date().div_euclid(86_400);
	parser::civil_from_days(days).0
}

impl NotificationHandler for ComX {
	fn handle_notification(&self, notification: String) {
		if notification == RATE_LIMIT_NOTIFICATION {
			apply_rate_limit();
		}
	}
}

register_source!(
	ComX,
	NotificationHandler,
	ListingProvider,
	Home,
	DynamicFilters,
	ImageRequestProvider,
	DeepLinkHandler,
	WebLoginHandler
);
