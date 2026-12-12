//! Pure text helpers for GroupLe pages. No network here, so they are easy to test.

use aidoku::alloc::{String, Vec, format, string::ToString};

/// Image arrays of the reader script: `rm_h.readerInit(chapterInfo, [['host','','path',w,h], ...]`.
/// Returns full image URLs in page order.
pub fn parse_reader_pages(script: &str, base_url: &str) -> Option<Vec<String>> {
	let marker = ["rm_h.readerDoInit(", "rm_h.readerInit("]
		.iter()
		.find_map(|m| script.find(m))?;
	let rest = &script[marker..];
	let end = rest.find(");").unwrap_or(rest.len());
	let segment = &rest[..end];

	let mut pages = Vec::new();
	let bytes = segment.as_bytes();
	let mut i = 0;
	while i < bytes.len() {
		// Each page starts with `[` directly followed by a quote.
		if bytes[i] == b'['
			&& i + 1 < bytes.len()
			&& (bytes[i + 1] == b'\'' || bytes[i + 1] == b'"')
		{
			let mut parts = Vec::new();
			let mut j = i + 1;
			while parts.len() < 3 && j < bytes.len() {
				let quote = bytes[j];
				if quote != b'\'' && quote != b'"' {
					break;
				}
				let start = j + 1;
				let Some(len) = segment[start..].find(quote as char) else {
					break;
				};
				parts.push(&segment[start..start + len]);
				j = start + len + 1;
				if j < bytes.len() && bytes[j] == b',' {
					j += 1;
				}
			}
			if parts.len() == 3 {
				pages.push(image_url(parts[0], parts[1], parts[2], base_url));
				i = j;
				continue;
			}
		}
		i += 1;
	}
	Some(pages)
}

/// Same rules as the site reader: host + path, or site static files.
fn image_url(host: &str, middle: &str, end: &str, base_url: &str) -> String {
	let mut url = if middle.is_empty() && end.starts_with("/static/") {
		format!("{base_url}{end}")
	} else if middle.ends_with("/manga/") {
		format!("{host}{end}")
	} else {
		format!("{middle}{host}{end}")
	};
	if !url.contains("://") {
		url = format!("https:{url}");
	}
	// This image host does not need the token.
	if url.contains("one-way.work")
		&& let Some(pos) = url.find('?')
	{
		url.truncate(pos);
	}
	url.replace("//resh", "//h")
}

/// Placeholder the site shows instead of pages it does not give out.
pub fn is_placeholder(url: &str) -> bool {
	url.contains("/static/deleted") || url.contains("/static/blocked")
}

/// "3 - 200 КОНЕЦ" -> Some("КОНЕЦ"), "1 - 5" -> None. Keeps the text when it has another shape.
pub fn chapter_title(text: &str, volume: &str, number: &str) -> Option<String> {
	let text = text.trim();
	let prefix = format!("{volume} - {number}");
	let rest = match text.strip_prefix(&prefix) {
		Some(rest) if rest.is_empty() || rest.starts_with(' ') => rest.trim(),
		_ => return Some(text.to_string()).filter(|t| !t.is_empty()),
	};
	let rest = rest.trim_start_matches(['-', '—', ':']).trim();
	if rest.is_empty() {
		None
	} else {
		Some(rest.to_string())
	}
}

/// `data-num` holds the chapter number times ten: 2000 -> 200, 1995 -> 199.5.
pub fn chapter_number(data_num: &str) -> Option<f32> {
	data_num.trim().parse::<f32>().ok().map(|n| n / 10.0)
}

/// Text form of a chapter number as the site prints it: 200.0 -> "200", 199.5 -> "199.5".
pub fn number_text(number: f32) -> String {
	if (number as i64) as f32 == number {
		format!("{}", number as i64)
	} else {
		format!("{number}")
	}
}

/// "https://site.org/", "site.org", " https://site.org/path " -> "https://site.org".
pub fn normalize_url(raw: &str) -> Option<String> {
	let raw = raw.trim();
	if raw.is_empty() {
		return None;
	}
	let without_scheme = raw
		.strip_prefix("https://")
		.or_else(|| raw.strip_prefix("http://"))
		.unwrap_or(raw);
	let host = without_scheme.split('/').next().unwrap_or("").trim();
	if host.is_empty() || !host.contains('.') {
		return None;
	}
	Some(format!("https://{host}"))
}

/// First path segment of a site URL: "https://h/slug/vol1/2" -> "/slug".
pub fn manga_key_from_url(url: &str, host: &str) -> Option<String> {
	let rest = url
		.strip_prefix("https://")
		.or_else(|| url.strip_prefix("http://"))?;
	let (url_host, path) = rest.split_once('/')?;
	if url_host != host {
		return None;
	}
	let slug = path.split(['/', '?', '#']).next()?;
	if slug.is_empty() || slug.contains('.') {
		return None;
	}
	Some(format!("/{slug}"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku::alloc::vec;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn reader_pages() {
		let script = "var x=1; rm_h.readerInit(chapterInfo, [['https://rm.one-way.work/','',\"auto/03/a.png?t=1&u=0&h=x\",600,800, ''],['','',\"/static/deleted1.png?t=1\",600,800, '']], false);";
		let pages = parse_reader_pages(script, "https://b.zazaza.me").unwrap();
		assert_eq!(
			pages,
			vec![
				"https://rm.one-way.work/auto/03/a.png".to_string(),
				"https://b.zazaza.me/static/deleted1.png?t=1".to_string(),
			]
		);
		assert!(is_placeholder(&pages[1]));
		assert!(parse_reader_pages("nothing", "https://x.y").is_none());
	}

	#[aidoku_test]
	fn titles_and_numbers() {
		assert_eq!(
			chapter_title("3 - 200 КОНЕЦ", "3", "200").as_deref(),
			Some("КОНЕЦ")
		);
		assert_eq!(chapter_title("1 - 5", "1", "5"), None);
		assert_eq!(chapter_title("Экстра", "1", "5").as_deref(), Some("Экстра"));
		assert_eq!(chapter_number("2000"), Some(200.0));
		assert_eq!(chapter_number("1995"), Some(199.5));
		assert_eq!(number_text(200.0), "200");
		assert_eq!(number_text(199.5), "199.5");
	}

	#[aidoku_test]
	fn urls() {
		assert_eq!(
			normalize_url(" readmanga.io/ ").as_deref(),
			Some("https://readmanga.io")
		);
		assert_eq!(
			normalize_url("https://b.zazaza.me/x").as_deref(),
			Some("https://b.zazaza.me")
		);
		assert_eq!(normalize_url("abc"), None);
		assert_eq!(
			manga_key_from_url(
				"https://b.zazaza.me/van_pis__A5664/vol62/607",
				"b.zazaza.me"
			)
			.as_deref(),
			Some("/van_pis__A5664")
		);
		assert_eq!(
			manga_key_from_url("https://other.me/x", "b.zazaza.me"),
			None
		);
		assert_eq!(
			manga_key_from_url("https://b.zazaza.me/favicon.ico", "b.zazaza.me"),
			None
		);
	}
}
