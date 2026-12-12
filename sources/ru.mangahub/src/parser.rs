//! Text helpers for MangaHub pages. They do not touch the network.

use aidoku::alloc::{String, format, string::ToString};

/// Number after "Глава" in "Том 23. Глава 189 - Я безупречна".
pub fn chapter_number(title: &str) -> Option<f32> {
	number_after(title, "Глава")
}

/// Number after "Том".
pub fn volume_number(title: &str) -> Option<f32> {
	number_after(title, "Том")
}

/// Chapter name after " - ", if the site gives one.
pub fn chapter_name(title: &str) -> Option<String> {
	let (_, name) = title.split_once(" - ")?;
	let name = name.trim();
	(!name.is_empty()).then(|| name.to_string())
}

fn number_after(text: &str, word: &str) -> Option<f32> {
	let start = text.find(word)? + word.len();
	let digits: String = text[start..]
		.trim_start()
		.chars()
		.take_while(|c| c.is_ascii_digit() || *c == '.')
		.collect();
	digits.trim_end_matches('.').parse().ok()
}

/// "13.12.2026" -> seconds since 1970 (UTC midnight).
pub fn parse_date(text: &str) -> Option<i64> {
	let mut parts = text.trim().split('.');
	let day: i64 = parts.next()?.parse().ok()?;
	let month: i64 = parts.next()?.parse().ok()?;
	let year: i64 = parts.next()?.parse().ok()?;
	if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
		return None;
	}
	// Days from 1970-01-01, civil calendar algorithm by Howard Hinnant.
	let y = if month <= 2 { year - 1 } else { year };
	let era = if y >= 0 { y } else { y - 399 } / 400;
	let yoe = y - era * 400;
	let mp = (month + 9) % 12;
	let doy = (153 * mp + 2) / 5 + day - 1;
	let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
	Some((era * 146097 + doe - 719468) * 86400)
}

/// "//host/a.png" -> "https://host/a.png".
pub fn absolute(url: &str, base: &str) -> String {
	if url.starts_with("//") {
		format!("https:{url}")
	} else if url.starts_with('/') {
		format!("{base}{url}")
	} else {
		url.to_string()
	}
}

/// "mangahub.ru/x" or "https://mangahub.ru" -> "https://mangahub.ru".
pub fn normalize_url(raw: &str) -> Option<String> {
	let raw = raw.trim();
	let rest = raw
		.strip_prefix("https://")
		.or_else(|| raw.strip_prefix("http://"))
		.unwrap_or(raw);
	let host = rest.split('/').next()?.trim();
	(host.contains('.')).then(|| format!("https://{host}"))
}

/// "https://mangahub.ru/title/slug/chapters" -> "/title/slug".
pub fn title_key(path: &str) -> Option<String> {
	let path = &path[path.find("/title/")?..];
	let slug = path["/title/".len()..].split(['/', '?', '#']).next()?;
	(!slug.is_empty()).then(|| format!("/title/{slug}"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn chapter_titles() {
		let t = "Том 23. Глава 189 - Я безупречна";
		assert_eq!(chapter_number(t), Some(189.0));
		assert_eq!(volume_number(t), Some(23.0));
		assert_eq!(chapter_name(t).as_deref(), Some("Я безупречна"));
		assert_eq!(chapter_number("Том 1. Глава 10.5"), Some(10.5));
		assert_eq!(chapter_name("Том 1. Глава 2"), None);
	}

	#[aidoku_test]
	fn dates() {
		assert_eq!(parse_date("01.01.1970"), Some(0));
		assert_eq!(parse_date("13.12.2026"), Some(1_797_120_000));
		assert_eq!(parse_date("вчера"), None);
	}

	#[aidoku_test]
	fn urls() {
		assert_eq!(
			absolute("//1hubst.org/a.png", "https://mangahub.ru"),
			"https://1hubst.org/a.png"
		);
		assert_eq!(
			normalize_url("mangahub.ru/explore").as_deref(),
			Some("https://mangahub.ru")
		);
		assert_eq!(
			title_key("https://mangahub.ru/title/abc/chapters").as_deref(),
			Some("/title/abc")
		);
		assert_eq!(title_key("/read/1"), None);
	}
}
