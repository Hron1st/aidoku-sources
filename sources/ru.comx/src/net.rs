//! HTTP layer: cookies, user agent and the site's browser check (/_c).
//!
//! COM-X answers every page with a redirect to /_c until the browser passes a
//! JavaScript check. The check pauses while the page is hidden and can ask for
//! a captcha, so it only passes in a window the reader sees. The source does
//! not try to pass it on its own: it asks the reader to press «Пройти проверку»
//! in the settings, then sends the cookies of that window and the WebView user
//! agent with its own requests.

use crate::{MAIN_URL, RU_URL, base_url, host, is_ru_mirror};
use aidoku::{
	AidokuError, HashMap, Result,
	alloc::{String, Vec, string::ToString},
	imports::{
		defaults::defaults_get,
		html::{Document, Html},
		js::WebView,
		net::{Request, Response},
		std::current_date,
	},
	prelude::*,
};
use core::cell::RefCell;

const CHECK_NEEDED: &str = "COM-X просит пройти проверку браузера. Открой настройки источника и нажми «Пройти проверку» для выбранного адреса.";

pub struct Client {
	web_view: RefCell<Option<WebView>>,
	user_agent: RefCell<Option<String>>,
}

impl Client {
	pub fn new() -> Self {
		Self {
			web_view: RefCell::new(None),
			user_agent: RefCell::new(None),
		}
	}

	fn with_web_view<T>(&self, f: impl FnOnce(&WebView) -> T) -> T {
		let mut slot = self.web_view.borrow_mut();
		let web_view = slot.get_or_insert_with(WebView::new);
		f(web_view)
	}

	/// User agent of the WebView, so the check cookie matches our requests.
	fn user_agent(&self) -> Option<String> {
		if let Some(ua) = self.user_agent.borrow().as_ref() {
			return Some(ua.clone());
		}
		let ua = self.with_web_view(|wv| {
			let _ = wv.load_html_blocking("<html><body></body></html>", Some(&base_url()));
			wv.eval("navigator.userAgent").ok()
		})?;
		if ua.is_empty() {
			return None;
		}
		*self.user_agent.borrow_mut() = Some(ua.clone());
		Some(ua)
	}

	/// Site cookies from the login settings and from the WebView store.
	fn cookies(&self) -> HashMap<String, String> {
		let mut map = HashMap::new();
		// The app saves cookies of a web login under "<key>.keys" / "<key>.values".
		let keys = if is_ru_mirror() {
			["verify_ru", "login_ru"]
		} else {
			["verify", "login"]
		};
		for key in keys {
			let names: Option<Vec<String>> = defaults_get(&format!("{key}.keys"));
			let values: Option<Vec<String>> = defaults_get(&format!("{key}.values"));
			if let (Some(names), Some(values)) = (names, values) {
				for (name, value) in names.into_iter().zip(values) {
					map.insert(name, value);
				}
			}
		}
		let live = self.with_web_view(|wv| wv.get_cookies().unwrap_or_default());
		let host = host();
		let now = current_date();
		for cookie in live {
			// An expired cookie of the WebView must not replace a fresh one from settings.
			let expired = cookie.expires_date.is_some_and(|date| date <= now);
			if !expired && !cookie.value.is_empty() && cookie_matches(&cookie.domain, &host) {
				map.insert(cookie.name, cookie.value);
			}
		}
		map
	}

	fn decorate_with(&self, mut request: Request, cookies: &HashMap<String, String>) -> Request {
		if let Some(ua) = self.user_agent() {
			request.set_header("User-Agent", &ua);
		}
		if !cookies.is_empty() {
			let header = cookies
				.iter()
				.map(|(k, v)| format!("{k}={v}"))
				.collect::<Vec<_>>()
				.join("; ");
			request.set_header("Cookie", &header);
		}
		request.set_header("Referer", &format!("{}/", base_url()));
		request.set_header(
			"Accept",
			"text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
		);
		request.set_header("Accept-Language", "ru-RU,ru;q=0.9");
		request
	}

	fn decorate(&self, request: Request) -> Request {
		let cookies = self.cookies();
		self.decorate_with(request, &cookies)
	}

	fn is_challenge(response: &Response) -> bool {
		response
			.get_url()
			.is_some_and(|u| u.contains("/_c?") || u.ends_with("/_c"))
	}

	/// Sends a request. If the site asks for the browser check, fails at once
	/// with a hint instead of waiting.
	fn send(&self, request: Request) -> Result<Response> {
		let response = self.decorate(request).send()?;
		if Self::is_challenge(&response) {
			bail!("{CHECK_NEEDED}");
		}
		check_status(&response)?;
		Ok(response)
	}

	/// After «Пройти проверку»: the check counts as passed when the site opens
	/// its main page with these cookies instead of sending us to /_c.
	pub fn check_passed(&self, site: &str, cookies: &HashMap<String, String>) -> bool {
		let Ok(request) = Request::get(format!("{site}/")) else {
			return false;
		};
		match self.decorate_with(request, cookies).send() {
			Ok(response) => !Self::is_challenge(&response) && response.status_code() == 200,
			Err(_) => false,
		}
	}

	pub fn get(&self, url: &str) -> Result<Response> {
		self.send(Request::get(url)?)
	}

	pub fn get_string(&self, url: &str) -> Result<String> {
		self.get(url)?.get_string()
	}

	pub fn get_html(&self, url: &str) -> Result<Document> {
		let response = self.get(url)?;
		Ok(Html::parse_with_url(response.get_data()?, url)?)
	}

	pub fn post_form_html(&self, url: &str, body: &str) -> Result<Document> {
		let response = self.send(
			Request::post(url)?
				.header("Content-Type", "application/x-www-form-urlencoded")
				.body(body.as_bytes()),
		)?;
		Ok(Html::parse_with_url(response.get_data()?, url)?)
	}

	pub fn image_request(&self, url: &str) -> Result<Request> {
		let mut request = Request::get(url)?;
		if let Some(ua) = self.user_agent() {
			request.set_header("User-Agent", &ua);
		}
		request.set_header("Referer", &format!("{}/", base_url()));
		request.set_header("Accept", "image/avif,image/webp,image/*,*/*;q=0.8");
		Ok(request)
	}

	/// Finds the manga page path ("/13693-slug.html") for a reader url.
	pub fn find_manga_path(&self, reader_url: &str, manga_id: &str) -> Result<Option<String>> {
		let html = self.get_html(reader_url)?;
		let prefix = format!("/{manga_id}-");
		if let Some(links) = html.select("a[href]") {
			for link in links {
				let Some(href) = link.attr("href") else {
					continue;
				};
				let path = href
					.strip_prefix(MAIN_URL)
					.or_else(|| href.strip_prefix(RU_URL))
					.unwrap_or(&href);
				if path.starts_with(&prefix) && path.ends_with(".html") {
					return Ok(Some(path.to_string()));
				}
			}
		}
		Ok(None)
	}
}

/// Cookie domain rules: "host" matches only itself, ".domain" also matches subdomains.
fn cookie_matches(domain: &str, host: &str) -> bool {
	match domain.strip_prefix('.') {
		Some(parent) => host == parent || host.ends_with(&format!(".{parent}")),
		None => host == domain,
	}
}

fn check_status(response: &Response) -> Result<()> {
	match response.status_code() {
		200..=299 => Ok(()),
		403 => Err(AidokuError::message(
			"COM-X: доступ запрещён (403). Войди в аккаунт или пройди проверку в настройках источника.",
		)),
		404 => Err(AidokuError::message("COM-X: страница не найдена (404).")),
		code @ 500..=599 => Err(AidokuError::message(format!(
			"COM-X: ошибка сервера ({code}). Попробуй позже."
		))),
		code => Err(AidokuError::message(format!("COM-X: ошибка HTTP {code}."))),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn cookie_domains() {
		assert!(cookie_matches("com-x.life", "com-x.life"));
		assert!(!cookie_matches("com-x.life", "ru.com-x.life"));
		assert!(cookie_matches(".com-x.life", "ru.com-x.life"));
		assert!(cookie_matches(".com-x.life", "com-x.life"));
		assert!(!cookie_matches("ru.com-x.life", "com-x.life"));
	}

	#[aidoku_test]
	fn default_mirror() {
		assert_eq!(base_url(), "https://com-x.life");
		assert_eq!(host(), "com-x.life");
		assert!(!is_ru_mirror());
	}
}
