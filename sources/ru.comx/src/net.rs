//! HTTP layer: cookies, user agent and the site's browser check (/_c).
//!
//! COM-X answers every page with a redirect to /_c until the browser passes a
//! JavaScript check, which then sets the `__guard_trust` cookie. The source does
//! not imitate that check. It opens the page in Aidoku's own WebView (real
//! WebKit on the device), waits for the site to set the cookie, then sends the
//! cookie and the WebView user agent with its own requests.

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

pub const TRUST_COOKIE: &str = "__guard_trust";
/// iOS slows down scripts in a hidden WebView, so the check there often never
/// finishes. Do not keep the reader spinning for long.
const SOLVE_TIMEOUT_SECONDS: i64 = 10;
/// After a failed check, fail at once for this long instead of waiting again.
/// A new trust cookie (the button in settings) ends the pause at once.
const FAILED_PAUSE_SECONDS: i64 = 60;
const CHECK_FAILED: &str = "COM-X просит пройти проверку браузера. Открой настройки источника и нажми «Пройти проверку» для выбранного адреса.";

pub struct Client {
	web_view: RefCell<Option<WebView>>,
	user_agent: RefCell<Option<String>>,
	last_solve: RefCell<i64>,
	last_failure: RefCell<i64>,
	/// Trust cookie that was sent when the check failed.
	failed_trust: RefCell<Option<String>>,
}

impl Client {
	pub fn new() -> Self {
		Self {
			web_view: RefCell::new(None),
			user_agent: RefCell::new(None),
			last_solve: RefCell::new(0),
			last_failure: RefCell::new(0),
			failed_trust: RefCell::new(None),
		}
	}

	fn with_web_view<T>(&self, f: impl FnOnce(&WebView) -> T) -> T {
		let mut slot = self.web_view.borrow_mut();
		let web_view = slot.get_or_insert_with(WebView::new);
		f(web_view)
	}

	/// User agent of the WebView, so the trust cookie matches our requests.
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

	/// Site cookies from the WebView store and from the login settings.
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

	fn current_trust(&self) -> Option<String> {
		self.cookies().remove(TRUST_COOKIE)
	}

	fn mark_failure(&self) {
		*self.last_failure.borrow_mut() = current_date();
		*self.failed_trust.borrow_mut() = self.current_trust();
	}

	fn has_trust_cookie(&self) -> bool {
		self.with_web_view(|wv| {
			wv.get_cookies()
				.unwrap_or_default()
				.iter()
				.any(|c| c.name == TRUST_COOKIE && !c.value.is_empty())
		})
	}

	fn decorate(&self, mut request: Request) -> Request {
		if let Some(ua) = self.user_agent() {
			request.set_header("User-Agent", &ua);
		}
		let cookies = self.cookies();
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

	/// Opens `url` in the hidden WebView and waits until the site sets the trust cookie.
	fn solve(&self, url: &str) -> Result<()> {
		let now = current_date();
		// Parallel requests can all hit the check. Do not reopen the page right after a pass.
		if now - *self.last_solve.borrow() < 5 && self.has_trust_cookie() {
			return Ok(());
		}
		// The check failed a moment ago with the same cookie: do not make every
		// request wait again. A new cookie from settings gets a fresh try.
		if now - *self.last_failure.borrow() < FAILED_PAUSE_SECONDS
			&& *self.failed_trust.borrow() == self.current_trust()
		{
			bail!("{CHECK_FAILED}");
		}

		self.with_web_view(|wv| -> Result<()> {
			if let Ok(cookies) = wv.get_cookies() {
				for cookie in cookies.into_iter().filter(|c| c.name == TRUST_COOKIE) {
					let _ = wv.delete_cookie(cookie);
				}
			}
			wv.load(Request::get(url)?)?;
			Ok(())
		})?;

		let started = current_date();
		while current_date() - started < SOLVE_TIMEOUT_SECONDS {
			sleep(1);
			if self.has_trust_cookie() {
				*self.last_solve.borrow_mut() = current_date();
				*self.last_failure.borrow_mut() = 0;
				return Ok(());
			}
		}
		self.mark_failure();
		bail!("{CHECK_FAILED}")
	}

	fn is_challenge(response: &Response) -> bool {
		response
			.get_url()
			.is_some_and(|u| u.contains("/_c?") || u.ends_with("/_c"))
	}

	/// Sends a request, passing the browser check once if the site asks for it.
	fn send(&self, build: impl Fn() -> Result<Request>, solve_url: &str) -> Result<Response> {
		let response = self.decorate(build()?).send()?;
		let response = if Self::is_challenge(&response) {
			self.solve(solve_url)?;
			let retry = self.decorate(build()?).send()?;
			if Self::is_challenge(&retry) {
				self.mark_failure();
				bail!("{CHECK_FAILED}");
			}
			retry
		} else {
			response
		};
		check_status(&response)?;
		Ok(response)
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
