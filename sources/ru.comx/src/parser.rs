//! HTML and embedded JSON parsing.
//!
//! Selectors and the `window.__DATA__` / `window.__XFILTER__` formats follow the
//! COM-X markup (DLE engine). Check them against the live site after changes.

use crate::{base_url, is_ru_mirror};
use aidoku::{
	Chapter, ContentRating, HashMap, Manga, MangaPageResult, MangaStatus, Page, PageContent,
	Result, Viewer,
	alloc::{String, Vec, string::ToString},
	imports::{
		defaults::defaults_get,
		html::{Document, Element},
	},
	prelude::*,
};
use serde::Deserialize;
use serde_json::Value;

// ---------- lists ----------

pub fn parse_manga_list(html: &Document) -> MangaPageResult {
	let mut entries = Vec::new();
	if let Some(items) = html.select("#dle-content > .readed") {
		for item in items {
			let Some(link) = item.select_first(".readed__title > a") else {
				continue;
			};
			let Some(href) = link.attr("href") else {
				continue;
			};
			let Some(key) = path_from_href(&href) else {
				continue;
			};
			let raw_title = link.own_text().or_else(|| link.text()).unwrap_or_default();
			entries.push(Manga {
				url: Some(format!("{}{key}", base_url())),
				key,
				title: local_title(&raw_title),
				cover: item.select_first("img").and_then(|img| image_attr(&img)),
				..Default::default()
			});
		}
	}

	let has_next_page = html
		.select_first("div.pagination__pages")
		.and_then(|pages| pages.children().next_back())
		.and_then(|last| last.tag_name())
		.is_some_and(|tag| tag == "a");

	MangaPageResult {
		entries,
		has_next_page,
	}
}

/// "Original / Русское" -> "Русское".
fn local_title(title: &str) -> String {
	let title = title.trim();
	match title.rfind(" / ") {
		Some(i) => title[i + 3..].trim().to_string(),
		None => title.to_string(),
	}
}

fn path_from_href(href: &str) -> Option<String> {
	let path = if let Some(rest) = href
		.strip_prefix("https://")
		.or_else(|| href.strip_prefix("http://"))
	{
		&rest[rest.find('/')?..]
	} else {
		href
	};
	path.starts_with('/').then(|| path.to_string())
}

fn image_attr(img: &Element) -> Option<String> {
	img.attr("abs:data-src")
		.filter(|s| !s.is_empty())
		.or_else(|| img.attr("abs:src").filter(|s| !s.is_empty()))
		.or_else(|| {
			img.attr("data-src")
				.or_else(|| img.attr("src"))
				.map(|s| absolute(&s))
		})
}

fn absolute(url: &str) -> String {
	if url.starts_with("http") {
		url.to_string()
	} else if url.starts_with("//") {
		format!("https:{url}")
	} else if url.starts_with('/') {
		format!("{}{url}", base_url())
	} else {
		format!("{}/{url}", base_url())
	}
}

// ---------- details ----------

fn info_item(html: &Document, label: &str) -> Option<String> {
	for li in html.select(".page__list > li")? {
		let Some(name) = li.select_first("div").and_then(|d| d.text()) else {
			continue;
		};
		if !name.contains(label) {
			continue;
		}
		let clean = |s: String| {
			let s = s.trim().trim_start_matches(':').trim().to_string();
			(!s.is_empty()).then_some(s)
		};
		let value = li
			.select_first("a")
			.and_then(|a| a.text())
			.and_then(clean)
			.or_else(|| {
				// Full item text without the label.
				let full = li.text()?;
				clean(full.replacen(name.as_str(), "", 1))
			});
		if value.is_some() {
			return value;
		}
	}
	None
}

fn split_people(value: Option<String>) -> Option<Vec<String>> {
	let list: Vec<String> = value?
		.split(',')
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty())
		.collect();
	(!list.is_empty()).then_some(list)
}

pub fn parse_manga_details(html: &Document, manga: &mut Manga) {
	if let Some(title) = html
		.select_first("header.page__header h1")
		.and_then(|e| e.text())
	{
		manga.title = title;
	}
	if let Some(cover) = html
		.select_first("div.page__poster img")
		.and_then(|img| image_attr(&img))
	{
		manga.cover = Some(cover);
	}

	let mut description = html
		.select_first("div.page__text")
		.and_then(|e| e.text())
		.unwrap_or_default();
	if let Some(original) = html
		.select_first(".page__title-original")
		.and_then(|e| e.text())
	{
		description = format!("{description}\n\nОригинальное название: {original}");
	}
	let description = description.trim().to_string();
	manga.description = (!description.is_empty()).then_some(description);

	manga.authors = split_people(info_item(html, "Автор"));
	manga.artists = split_people(info_item(html, "Художник"));

	let category = html
		.select(".speedbar a")
		.and_then(|mut list| list.next_back())
		.and_then(|a| a.text())
		.unwrap_or_default()
		.to_lowercase();

	let mut tags: Vec<String> = Vec::new();
	tags.push(
		match category.as_str() {
			"manga" => "Манга",
			"manhwa" => "Манхва",
			"manhua" => "Маньхуа",
			_ => "Комикс",
		}
		.to_string(),
	);
	if let Some(list) = html.select("div.page__tags a") {
		for tag in list {
			if let Some(text) = tag.text()
				&& !text.is_empty()
				&& !tags.contains(&text)
			{
				tags.push(text);
			}
		}
	}

	manga.viewer = match category.as_str() {
		"manga" => Viewer::RightToLeft,
		"manhwa" | "manhua" => Viewer::Webtoon,
		_ => Viewer::LeftToRight,
	};
	manga.status = parse_status(info_item(html, "Статус").as_deref());
	manga.content_rating = if tags
		.iter()
		.any(|t| matches!(t.to_lowercase().as_str(), "18+" | "хентай" | "эротика"))
	{
		ContentRating::NSFW
	} else {
		ContentRating::Safe
	};
	manga.tags = Some(tags);
}

fn parse_status(status: Option<&str>) -> MangaStatus {
	let Some(status) = status else {
		return MangaStatus::Unknown;
	};
	let lower = status.to_lowercase();
	if lower.contains("перевод продолжается") {
		// The original is finished, the translation is not.
		MangaStatus::Ongoing
	} else if lower.contains("продолжается") || lower.contains(" из ") || lower.contains("онгоинг")
	{
		MangaStatus::Ongoing
	} else if ["заверш", "лимитка", "ван шот", "графический роман"]
		.iter()
		.any(|s| lower.contains(s))
	{
		MangaStatus::Completed
	} else if lower.contains("заморожен") || lower.contains("приостановлен") {
		MangaStatus::Hiatus
	} else if lower.contains("заброшен") || lower.contains("отменён") || lower.contains("отменен")
	{
		MangaStatus::Cancelled
	} else {
		MangaStatus::Unknown
	}
}

// ---------- embedded JSON ----------

/// Reads the first JSON value that follows `window.<name> =` in the page.
fn embedded_json<T: for<'de> Deserialize<'de>>(html: &str, name: &str) -> Option<T> {
	let marker = format!("window.{name}");
	let start = html.find(&marker)? + marker.len();
	let rest = html[start..].trim_start();
	let rest = rest.strip_prefix('=')?.trim_start();
	let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<T>();
	stream.next()?.ok()
}

#[derive(Deserialize)]
struct ChapterData {
	news_id: Value,
	#[serde(default)]
	chapters: Vec<ChapterItem>,
}

#[derive(Deserialize)]
struct ChapterItem {
	id: Value,
	#[serde(default)]
	title: String,
	#[serde(default)]
	number: Option<Value>,
	#[serde(default)]
	date: Option<String>,
}

fn value_str(v: &Value) -> String {
	match v {
		Value::String(s) => s.clone(),
		other => other.to_string(),
	}
}

fn value_f32(v: &Value) -> Option<f32> {
	match v {
		Value::Number(n) => n.as_f64().map(|f| f as f32),
		Value::String(s) => s.trim().parse().ok(),
		_ => None,
	}
}

pub fn parse_chapters(html: &Document, source: &str) -> Result<Vec<Chapter>> {
	if html
		.select_first(".message-info__content")
		.and_then(|e| e.text())
		.is_some_and(|t| t.contains("не имеют доступа"))
	{
		bail!("Главы доступны только после входа. Войди в аккаунт в настройках источника.");
	}

	let Some(data) = embedded_json::<ChapterData>(source, "__DATA__") else {
		bail!("Не найден список глав на странице COM-X.");
	};
	let manga_id = value_str(&data.news_id);

	// The site lists chapters newest first, which is the order Aidoku expects.
	let chapters = data
		.chapters
		.into_iter()
		.map(|item| {
			let id = value_str(&item.id);
			let title = clean_title(&item.title);
			let number = item
				.number
				.as_ref()
				.and_then(value_f32)
				.filter(|n| *n > 0.0)
				.or_else(|| number_from_title(&title));
			Chapter {
				url: Some(format!("{}/reader/{manga_id}/{id}", base_url())),
				key: format!("{manga_id}/{id}"),
				title: (!title.is_empty()).then_some(title),
				chapter_number: number,
				date_uploaded: item.date.as_deref().and_then(parse_date),
				..Default::default()
			}
		})
		.collect();
	Ok(chapters)
}

fn clean_title(title: &str) -> String {
	let unescaped = title
		.replace("&quot;", "\"")
		.replace("&#039;", "'")
		.replace("&amp;", "&")
		.replace("&lt;", "<")
		.replace("&gt;", ">")
		.replace("&nbsp;", " ");
	unescaped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "Глава 12.5" / "#12" / "12 - ..." -> 12.5
fn number_from_title(title: &str) -> Option<f32> {
	let lower = title.to_lowercase();
	let from = lower
		.find("глава")
		.map(|i| i + "глава".len())
		.or_else(|| lower.find('#').map(|i| i + 1))
		.unwrap_or(0);
	let tail = &lower[from..];
	let start = tail.find(|c: char| c.is_ascii_digit())?;
	let digits: String = tail[start..]
		.chars()
		.take_while(|c| c.is_ascii_digit() || *c == '.')
		.collect();
	digits.trim_end_matches('.').parse().ok()
}

/// "d.M.yyyy" -> unix seconds (UTC midnight).
fn parse_date(date: &str) -> Option<i64> {
	let mut parts = date.trim().split('.');
	let day: i64 = parts.next()?.trim().parse().ok()?;
	let month: i64 = parts.next()?.trim().parse().ok()?;
	let year: i64 = parts.next()?.trim().get(..4)?.parse().ok()?;
	if !(1..=31).contains(&day) || !(1..=12).contains(&month) {
		return None;
	}
	Some(days_from_civil(year, month, day) * 86_400)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
	let y = if m <= 2 { y - 1 } else { y };
	let era = y.div_euclid(400);
	let yoe = y - era * 400;
	let mp = (m + 9) % 12;
	let doy = (153 * mp + 2) / 5 + d - 1;
	let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
	era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
	let z = z + 719_468;
	let era = z.div_euclid(146_097);
	let doe = z - era * 146_097;
	let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
	let y = yoe + era * 400;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
	let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
	((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

#[derive(Deserialize)]
struct PageData {
	#[serde(default)]
	host: Option<String>,
	#[serde(default)]
	host_ru: Option<String>,
	#[serde(default)]
	images: Vec<String>,
}

pub fn parse_pages(html: &str) -> Result<Vec<Page>> {
	let Some(data) = embedded_json::<PageData>(html, "__DATA__") else {
		bail!("Не найдены страницы главы. Возможно, нужен вход в аккаунт.");
	};
	if data.images.is_empty() {
		bail!("В главе нет страниц. Возможно, нужен вход в аккаунт.");
	}

	let setting: Option<String> = defaults_get("imageHost");
	// "auto" follows the mirror: the Russian mirror uses the Russian image host.
	let setting = match setting.as_deref() {
		Some("img") | Some("rus") => setting,
		_ if is_ru_mirror() => Some("rus".into()),
		_ => setting,
	};
	let host = match setting.as_deref() {
		Some("rus") => data
			.host_ru
			.clone()
			.or(data.host.clone())
			.unwrap_or_else(|| "rus.com-x.life".into()),
		Some("img") => data
			.host
			.clone()
			.or(data.host_ru.clone())
			.unwrap_or_else(|| "img.com-x.life".into()),
		_ => data
			.host
			.clone()
			.or(data.host_ru.clone())
			.unwrap_or_else(|| "img.com-x.life".into()),
	};
	let host = host.trim_end_matches('/').to_string();
	let base = if host.starts_with("http") {
		format!("{host}/comix/")
	} else {
		format!("https://{host}/comix/")
	};

	Ok(data
		.images
		.into_iter()
		.map(|image| {
			let url = if image.starts_with("http") {
				image
			} else if image.starts_with("//") {
				format!("https:{image}")
			} else {
				format!("{base}{}", image.trim_start_matches('/'))
			};
			Page {
				content: PageContent::url(url),
				..Default::default()
			}
		})
		.collect())
}

#[derive(Deserialize)]
struct XFilter {
	filter_items: HashMap<String, XFilterGroup>,
}

#[derive(Deserialize)]
struct XFilterGroup {
	#[serde(default)]
	values: Vec<XFilterValue>,
}

#[derive(Deserialize)]
struct XFilterValue {
	id: Value,
	value: String,
}

/// filter id -> [(value id, name)]
pub fn parse_xfilter(html: &str) -> Result<HashMap<String, Vec<(String, String)>>> {
	let Some(data) = embedded_json::<XFilter>(html, "__XFILTER__") else {
		bail!("Не найдены фильтры каталога COM-X.");
	};
	Ok(data
		.filter_items
		.into_iter()
		.map(|(id, group)| {
			let values = group
				.values
				.into_iter()
				.map(|v| (value_str(&v.id), v.value))
				.collect();
			(id, values)
		})
		.collect())
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku::imports::html::Html;
	use aidoku_test::aidoku_test;

	const LIST: &str = r#"<html><body><div id="dle-content">
		<div class="readed"><a href="/1.html"><img data-src="/uploads/a.jpg"></a>
			<h3 class="readed__title"><a href="https://com-x.life/13693-sword-master-with-stars-zvezdnyj-master-mecha.html">Sword Master with Stars / Звёздный мастер меча</a></h3></div>
		<div class="readed"><img src="https://img.com-x.life/b.jpg">
			<h3 class="readed__title"><a href="/2-test.html">Тест</a></h3></div>
		</div>
		<div class="pagination__pages"><span>1</span><a href="/page/2/">2</a></div>
	</body></html>"#;

	const DETAILS: &str = r#"<html><body>
		<div class="speedbar"><a href="/">COM-X</a> » <a href="/manhwa/">Manhwa</a></div>
		<header class="page__header"><h1>Звёздный мастер меча</h1><div class="page__title-original">Sword Master with Stars</div></header>
		<div class="page__poster"><img src="/uploads/posts/cover.jpg"></div>
		<ul class="page__list">
			<li><div>Статус:</div> Продолжается</li>
			<li><div>Автор:</div><a href="/a">Иван Иванов</a></li>
		</ul>
		<div class="page__tags"><a>Фэнтези</a><a>Боевик</a></div>
		<div class="page__text">Описание тайтла.</div>
		<script>window.__DATA__ = {"news_id":13693,"chapters":[{"id":373791,"title":"Глава 2 &quot;Бой&quot;","number":2,"date":"10.12.2026"},{"id":373790,"title":"Глава 1","number":1,"date":"1.1.2026"}]};</script>
	</body></html>"#;

	#[aidoku_test]
	fn manga_list() {
		let html = Html::parse_with_url(LIST, "https://com-x.life/comix-read/").unwrap();
		let result = parse_manga_list(&html);
		assert_eq!(result.entries.len(), 2);
		let first = &result.entries[0];
		assert_eq!(
			first.key,
			"/13693-sword-master-with-stars-zvezdnyj-master-mecha.html"
		);
		assert_eq!(first.title, "Звёздный мастер меча");
		assert_eq!(
			first.cover.as_deref(),
			Some("https://com-x.life/uploads/a.jpg")
		);
		assert_eq!(result.entries[1].key, "/2-test.html");
		assert!(result.has_next_page);
	}

	#[aidoku_test]
	fn details_and_chapters() {
		let html = Html::parse_with_url(DETAILS, "https://com-x.life/13693-x.html").unwrap();
		let mut manga = Manga::default();
		parse_manga_details(&html, &mut manga);
		assert_eq!(manga.title, "Звёздный мастер меча");
		assert_eq!(
			manga.cover.as_deref(),
			Some("https://com-x.life/uploads/posts/cover.jpg")
		);
		assert_eq!(manga.status, MangaStatus::Ongoing);
		assert_eq!(manga.viewer, Viewer::Webtoon);
		assert_eq!(
			manga.authors,
			Some(aidoku::alloc::vec!["Иван Иванов".into()])
		);
		let tags = manga.tags.unwrap();
		assert_eq!(tags[0], "Манхва");
		assert!(tags.contains(&"Фэнтези".into()));
		assert!(manga.description.unwrap().starts_with("Описание тайтла."));

		let chapters = parse_chapters(&html, DETAILS).unwrap();
		assert_eq!(chapters.len(), 2);
		assert_eq!(chapters[0].key, "13693/373791");
		assert_eq!(chapters[0].title.as_deref(), Some("Глава 2 \"Бой\""));
		assert_eq!(chapters[0].chapter_number, Some(2.0));
		assert_eq!(chapters[1].date_uploaded, Some(1767225600));
	}

	#[aidoku_test]
	fn pages() {
		let html = r#"<script>window.__DATA__ = {"host":"img.com-x.life","host_ru":"rus.com-x.life","images":["a/1.jpg","a/2.jpg"]};window.__X = 1;</script>"#;
		let pages = parse_pages(html).unwrap();
		assert_eq!(pages.len(), 2);
		match &pages[0].content {
			PageContent::Url(url, _) => assert_eq!(url, "https://img.com-x.life/comix/a/1.jpg"),
			_ => panic!("expected url"),
		}
	}

	#[aidoku_test]
	fn helpers() {
		assert_eq!(number_from_title("Том 3 Глава 12.5: Начало"), Some(12.5));
		assert_eq!(number_from_title("#7"), Some(7.0));
		assert_eq!(parse_date("10.12.2026"), Some(1796860800));
		assert_eq!(civil_from_days(1796860800 / 86400), (2026, 12, 10));
		assert_eq!(local_title("A / B / В"), "В");
	}
}
