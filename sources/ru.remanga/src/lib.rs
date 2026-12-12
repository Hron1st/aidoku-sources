#![no_std]
extern crate alloc;

mod auth;
mod bookmarks;
mod helpers;
mod models;
mod settings;

use crate::auth::{
	apply_token_from_settings, auth_hint, handle_web_login, is_logged_in, logout,
	refresh_account_info, stored_balance, stored_username, take_just_logged_in,
};
use crate::helpers::{fetch_chapters, fetch_manga_with_branches, fetch_pages, search};
use crate::settings::{SITE_URL, USER_AGENT, settings_access_token};
use aidoku::imports::net::Request;
use aidoku::imports::std::send_partial_result;
use aidoku::{
	Chapter, DeepLinkHandler, DeepLinkResult, DynamicListings, DynamicSettings, FilterValue,
	GroupSetting, HashMap, ImageRequestProvider, Listing, ListingProvider, Manga, MangaPageResult,
	NotificationHandler, Page, PageContext, Result, Setting, Source, WebLoginHandler,
	alloc::{String, Vec, format, vec},
	prelude::*,
};

/// Default requests per second to the ReManga API.
const DEFAULT_RATE_LIMIT: i32 = 10;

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

struct Remanga;

impl Source for Remanga {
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
		search(query, page, filters)
	}

	fn get_manga_update(
		&self,
		manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		let (mut item, branches) = if needs_details {
			fetch_manga_with_branches(manga)
		} else {
			(manga, None)
		};

		if needs_chapters {
			if needs_details {
				send_partial_result(&item);
			}
			fetch_chapters(&mut item, branches)?;
		}

		Ok(item)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		fetch_pages(&chapter.key)
	}
}

impl ListingProvider for Remanga {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		if listing.id.starts_with(bookmarks::LISTING_PREFIX) {
			bookmarks::bookmarks_listing(&listing.id, page)
		} else {
			bail!("Remanga: неизвестный раздел")
		}
	}
}

impl DynamicListings for Remanga {
	fn get_dynamic_listings(&self) -> Result<Vec<Listing>> {
		// Without a login or if the API fails, simply show no bookmark sections.
		Ok(bookmarks::bookmark_listings().unwrap_or_default())
	}
}

impl DeepLinkHandler for Remanga {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		// Aidoku only forwards URLs matching `source.json` base URL.
		let Some(path) = url
			.strip_prefix(SITE_URL)
			.or_else(|| url.strip_prefix("https://remanga.org"))
			.map(|p| p.trim_start_matches('/'))
		else {
			return Ok(None);
		};

		let mut parts = path.split('/').filter(|p| !p.is_empty());
		let section = parts.next().unwrap_or("");
		if section != "manga" && section != "titles" && section != "title" {
			return Ok(None);
		}
		let Some(slug) = parts.next() else {
			return Ok(None);
		};
		if let Some(chapter) = parts.next()
			&& chapter.chars().all(|c| c.is_ascii_digit())
		{
			return Ok(Some(DeepLinkResult::Chapter {
				manga_key: slug.into(),
				key: chapter.into(),
			}));
		}
		Ok(Some(DeepLinkResult::Manga { key: slug.into() }))
	}
}

impl ImageRequestProvider for Remanga {
	fn get_image_request(&self, url: String, _context: Option<PageContext>) -> Result<Request> {
		Ok(Request::get(url)?
			.header("Referer", &format!("{SITE_URL}/"))
			.header("User-Agent", USER_AGENT))
	}
}

impl WebLoginHandler for Remanga {
	fn handle_web_login(&self, _key: String, cookies: HashMap<String, String>) -> Result<bool> {
		handle_web_login(cookies)
	}
}

impl NotificationHandler for Remanga {
	fn handle_notification(&self, notification: String) {
		if notification == RATE_LIMIT_NOTIFICATION {
			apply_rate_limit();
			return;
		}
		match notification.as_str() {
			"login" => {
				if take_just_logged_in() {
					// A web login has just succeeded.
					let _ = refresh_account_info();
				} else if is_logged_in() {
					// The login button now works as "log out".
					logout();
				}
				// Otherwise the web login failed: keep the hint that explains why.
			}
			"token.changed" => {
				let adopted = apply_token_from_settings().unwrap_or(false);
				// The token came from settings, not from the login button.
				take_just_logged_in();
				if !adopted && settings_access_token().is_none() && !is_logged_in() {
					logout();
				}
			}
			_ => {}
		}
	}
}

impl DynamicSettings for Remanga {
	fn get_dynamic_settings(&self) -> Result<Vec<Setting>> {
		let footer = if is_logged_in() {
			let name = stored_username().unwrap_or_else(|| "аккаунт".into());
			match stored_balance() {
				Some(balance) => format!("Вход выполнен: {name}\nБаланс: {balance}"),
				None => format!("Вход выполнен: {name}"),
			}
		} else {
			auth_hint()
				.unwrap_or_else(|| {
					"Вход не выполнен. Нажми «Войти через remanga.org», войди на сайте и закрой окно.".into()
				})
		};

		Ok(vec![
			GroupSetting {
				key: "accountStatus".into(),
				title: "Статус".into(),
				items: Vec::new(),
				footer: Some(footer.into()),
				..Default::default()
			}
			.into(),
		])
	}
}

register_source!(
	Remanga,
	ListingProvider,
	DynamicListings,
	DeepLinkHandler,
	ImageRequestProvider,
	WebLoginHandler,
	NotificationHandler,
	DynamicSettings
);
