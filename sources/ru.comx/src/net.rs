//! HTTP layer: cookies, user agent and the site's browser check (/_c).
//!
//! COM-X answers every page with a redirect to /_c until the browser passes a
//! JavaScript check. The source does not imitate that check. It opens the page
//! in Aidoku's own WebView (real WebKit on the device) and waits until the site
//! lets the page through, then sends the WebView cookies and user agent with its
//! own requests. If that does not happen in time, the reader passes the check
//! with «Пройти проверку» in the settings.

use crate::{MAIN_URL, RU_URL, base_url, host, is_ru_mirror};
use aidoku::{
	AidokuError, HashMap, Result,
	alloc::{String, Vec, string::ToString},
	imports::{
		defaults::defaults_get,
		html::{Document, Html},
		js::WebView,
		net::{Request, Response},
		std::{current_date, sleep},
	},
	prelude::*,
};
use core::cell::RefCell;

const CHECK_NEEDED: &str = "COM-X не пропустил проверку браузера. Открой настройки источника и нажми «Пройти проверку» для выбранного адреса.";
const SOLVE_TIMEOUT_SECONDS: i64 = 20;
/// After a failed check, fail at once for this long instead of waiting again.
/// New cookies (the button in settings) end the pause at once.
const FAILED_PAUSE_SECONDS: i64 = 60;

pub struct Client {
	web_view: RefCell<Option<WebView>>,
	user_agent: RefCell<Option<String>>,
	last_solve: RefCell<i64>,
	last_failure: RefCell<i64>,
	/// Cookies that were sent when the check failed.
	failed_cookies: RefCell<Option<String>>,
}

impl Client {
	pub fn new() -> Self {
		Self {
			web_view: RefCell::new(None),
			user_agent: RefCell::new(None),
			last_solve: RefCell::new(0),
			last_failure: RefCell::new(0),
			failed_cookies: RefCell::new(None),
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

	fn cookie_header(&self) -> String {
		let mut pairs = self
			.cookies()
			.into_iter()
			.map(|(k, v)| format!("{k}={v}"))
			.collect::<Vec<_>>();
		pairs.sort();
		pairs.join("; ")
	}

	fn mark_failure(&self) {
		*self.last_failure.borrow_mut() = current_date();
		*self.failed_cookies.borrow_mut() = Some(self.cookie_header());
	}

	/// Opens `url` in the WebView and waits until the site lets the page through
	/// the check (the page leaves /_c).
	fn solve(&self, url: &str) -> Result<()> {
		let now = current_date();
		// Parallel requests can all hit the check. Do not reopen the page right after a pass.
		if now - *self.last_solve.borrow() < 5 {
			return Ok(());
		}
		// The check failed a moment ago with the same cookies: do not make every
		// request wait again.
		if now - *self.last_failure.borrow() < FAILED_PAUSE_SECONDS
			&& self.failed_cookies.borrow().as_deref() == Some(self.cookie_header().as_str())
		{
			bail!("{CHECK_NEEDED}");
		}

		self.with_web_view(|wv| wv.load(Request::get(url)?).map_err(AidokuError::from))?;

		let started = current_date();
		let mut seen_check = false;
		while current_date() - started < SOLVE_TIMEOUT_SECONDS {
			sleep(1);
			let href = self
				.with_web_view(|wv| wv.eval("location.href").ok())
				.unwrap_or_default();
			if href.contains("/_c") {
				seen_check = true;
				continue;
			}
			// Left the check page for the site itself.
			if seen_check && href.starts_with("http") {
				*self.last_solve.borrow_mut() = current_date();
				*self.last_failure.borrow_mut() = 0;
				return Ok(());
			}
		}
		// No visible pass in time. The retry of the request decides.
		Ok(())
	}

	/// Sends a request, passing the browser check once if the site asks for it.
	fn send(&self, build: impl Fn() -> Result<Request>, solve_url: &str) -> Result<Response> {
		let response = self.decorate(build()?).send()?;
		let response = if Self::is_challenge(&response) {
			self.solve(solve_url)?;
			let retry = self.decorate(build()?).send()?;
			if Self::is_challenge(&retry) {
				self.mark_failure();
				bail!("{CHECK_NEEDED}");
			}
			retry
		} else {
			response
		};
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
		self.send(|| Ok(Request::get(url)?), url)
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
			|| {
				Ok(Request::post(url)?
					.header("Content-Type", "application/x-www-form-urlencoded")
					.body(body.as_bytes()))
			},
			// A POST cannot be replayed in the WebView: pass the check on the main page.
			&format!("{}/", base_url()),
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
