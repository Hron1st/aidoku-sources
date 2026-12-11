#![no_std]

mod diag;
mod graphql;
mod helpers;
mod models;

use aidoku::{
	Chapter, DeepLinkHandler, DeepLinkResult, FilterValue, Home, HomeLayout, Listing,
	ListingProvider, Manga, MangaPageResult, Page, PageContent, Result, Source, WebLoginHandler,
	alloc::{String, Vec},
	imports::{net::Request, std::send_partial_result},
	prelude::*,
};

use crate::graphql::{
	CHAPTERS_QUERY, ChaptersVariables, HOME_LATEST_QUERY, HOME_NEW_QUERY, HOME_POPULAR_QUERY,
	HomeVariables, MANGA_QUERY, OrderBy, READER_QUERY, ReaderVariables, SEARCH_QUERY,
	SearchVariables, SlugVariables,
};
use crate::models::{
	ChapterConnection, ChaptersData, HomeMangasData, MangaData, MangaInfo, ReaderData, SearchData,
};

const DEFAULT_BASE_URL: &str = "https://senkuro.com";
const DOMAINS: [&str; 2] = ["https://senkuro.com", "https://senkuro.me"];

/// Site address chosen in settings: senkuro.com (Ukraine, Europe) or senkuro.me (Russia).
pub(crate) fn base_url() -> String {
	aidoku::imports::defaults::defaults_get::<String>("domain")
		.filter(|value| DOMAINS.contains(&value.as_str()))
		.unwrap_or_else(|| DEFAULT_BASE_URL.into())
}

/// GraphQL endpoint on the api. subdomain of the chosen site.
pub(crate) fn api_url() -> String {
	let base = base_url();
	let host = base.trim_start_matches("https://");
	format!("https://api.{host}/graphql")
}
/// Login setting key for senkuro.com. senkuro.me uses its own key: cookies differ per domain.
const AUTH_KEY: &str = "senkuro_login";
const AUTH_KEY_ME: &str = "senkuro_login_me";

/// Login key of the domain chosen in settings.
pub(crate) fn auth_key() -> &'static str {
	if base_url() == "https://senkuro.me" { AUTH_KEY_ME } else { AUTH_KEY }
}

fn site_for_auth_key(key: &str) -> Option<&'static str> {
	match key {
		AUTH_KEY => Some("https://senkuro.com"),
		AUTH_KEY_ME => Some("https://senkuro.me"),
		_ => None,
	}
}
const USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

struct Senkuro {
	/// Temporary API diagnostics report, split into parts.
	diag: core::cell::RefCell<Option<Vec<String>>>,
}

impl Senkuro {
	fn home_manga_page(&self, query: &str, page: i32) -> Result<MangaPageResult> {
		let mut cursor: Option<String> = None;
		let mut current_page = 1;
		loop {
			let data: HomeMangasData = self.graphql(
				query,
				HomeVariables {
					after: cursor.as_deref(),
				},
			)?;
			let connection = data.mangas;
			let has_next_page = connection.page_info.has_next_page;
			let next_cursor = connection.page_info.end_cursor;

			if current_page == page {
				return Ok(MangaPageResult {
					entries: connection
						.edges
						.into_iter()
						.map(|edge| Self::home_manga(edge.node))
						.collect(),
					has_next_page,
				});
			}

			if !has_next_page {
				return Ok(MangaPageResult {
					entries: Vec::new(),
					has_next_page: false,
				});
			}

			cursor = Some(
				next_cursor.ok_or_else(|| error!("Senkuro: Home listing has no next cursor"))?,
			);
			current_page += 1;
		}
	}

	fn chapter_list(&self, manga: &MangaInfo) -> Result<Vec<Chapter>> {
		let branch = manga
			.branches
			.iter()
			.find(|branch| branch.primary_branch)
			.or_else(|| manga.branches.first())
			.ok_or_else(|| error!("Senkuro: у тайтла нет ветки перевода"))?;

		let mut chapters = Vec::new();
		let mut cursor: Option<String> = None;

		loop {
			let data: ChaptersData = self.graphql(
				CHAPTERS_QUERY,
				ChaptersVariables {
					branch_id: &branch.id,
					number: None,
					after: cursor.as_deref(),
					order_by: OrderBy {
						field: "NUMBER",
						direction: "DESC",
					},
				},
			)?;

			let ChapterConnection { edges, page_info } = data.manga_chapters;
			let has_next_page = page_info.has_next_page;
			let next_cursor = page_info.end_cursor;

			chapters.extend(edges.into_iter().map(|edge| {
				let chapter = edge.node;
				let scanlators = branch
					.team_activities
					.iter()
					.filter(|activity| chapter.team_ids.contains(&activity.team.id))
					.map(|activity| activity.team.name.clone())
					.collect::<Vec<_>>();

				Chapter {
					key: chapter.slug,
					title: chapter.name,
					chapter_number: chapter.number.parse::<f32>().ok(),
					volume_number: chapter.volume.parse::<f32>().ok(),
					scanlators: if scanlators.is_empty() {
						None
					} else {
						Some(scanlators)
					},
					url: Some(format!("{}/manga/{}/chapters", base_url(), manga.slug)),
					locked: false,
					..Default::default()
				}
			}));

			if !has_next_page {
				break;
			}

			let next_cursor = next_cursor
				.ok_or_else(|| error!("Senkuro: у списка глав нет следующего курсора"))?;
			if cursor.as_deref() == Some(next_cursor.as_str()) {
				return Err(error!("Senkuro: пагинация списка глав зациклилась"));
			}
			cursor = Some(next_cursor);
		}

		Ok(chapters)
	}
}

impl Source for Senkuro {
	fn new() -> Self {
		Self {
			diag: core::cell::RefCell::new(None),
		}
	}

	fn get_search_manga_list(
		&self,
		query: Option<String>,
		_page: i32,
		_filters: Vec<FilterValue>,
	) -> Result<MangaPageResult> {
		let Some(query) = query else {
			return Ok(MangaPageResult::default());
		};

		let data: SearchData = self.graphql(
			SEARCH_QUERY,
			SearchVariables {
				query: &query,
				search_type: "MANGA",
			},
		)?;

		Ok(MangaPageResult {
			entries: data
				.search
				.edges
				.into_iter()
				.map(|edge| self.search_manga(edge.node))
				.collect(),
			has_next_page: false,
		})
	}

	fn get_manga_update(
		&self,
		mut manga: Manga,
		needs_details: bool,
		needs_chapters: bool,
	) -> Result<Manga> {
		if manga.key.starts_with(diag::KEY_PREFIX) {
			return Ok(diag::manga(&mut self.diag.borrow_mut(), manga));
		}
		let data: MangaData = self.graphql(MANGA_QUERY, SlugVariables { slug: &manga.key })?;
		let mut remote = data.manga;

		if needs_details {
			manga.title = Self::title(&remote.original_name.content, &remote.titles);
			manga.cover = Self::cover(remote.cover.take());
			manga.url = Some(format!("{}/manga/{}", base_url(), remote.slug));
			manga.status = Self::status(&remote.manga_status);
			manga.content_rating = Self::rating(&remote.rating);
			let authors =
				Self::staff_names(&remote.main_staff, &["AUTHOR", "WRITER", "STORY", "SCRIPT"]);
			manga.authors = if authors.is_empty() {
				None
			} else {
				Some(authors)
			};
			let artists = Self::staff_names(
				&remote.main_staff,
				&["ART", "ARTIST", "ILLUSTRATOR", "DRAWER"],
			);
			manga.artists = if artists.is_empty() {
				None
			} else {
				Some(artists)
			};
			manga.description = self.fetch_description(&remote.slug);

			let mut tags = Vec::new();
			for label in &remote.labels {
				let label_title = Self::title(&label.slug, &label.titles);
				if !label_title.is_empty() {
					tags.push(label_title);
				}
			}
			manga.tags = Some(tags);
		}

		if needs_chapters {
			if needs_details {
				send_partial_result(&manga);
			}
			manga.chapters = Some(self.chapter_list(&remote)?);
		}

		Ok(manga)
	}

	fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
		if chapter.key.starts_with(diag::KEY_PREFIX) {
			return diag::pages(&mut self.diag.borrow_mut(), &chapter.key);
		}
		let data: ReaderData = self.graphql(
			READER_QUERY,
			ReaderVariables {
				slug: &chapter.key,
				cdn_quality: "red",
			},
		)?;

		Ok(data
			.manga_chapter
			.pages
			.into_iter()
			.filter_map(|page| {
				let url = page.image?.original?.url;
				Some(Page {
					content: PageContent::url(url),
					..Default::default()
				})
			})
			.collect())
	}
}

impl ListingProvider for Senkuro {
	fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
		match listing.id.as_str() {
			diag::LISTING_ID => {
				// Rebuild the report each time the listing opens.
				*self.diag.borrow_mut() = None;
				Ok(diag::listing(&mut self.diag.borrow_mut()))
			}
			"latest-updates" => self.home_manga_page(HOME_LATEST_QUERY, page),
			"new-titles" => self.home_manga_page(HOME_NEW_QUERY, page),
			"popular-day" => Ok(MangaPageResult {
				entries: self.home_static_list(HOME_POPULAR_QUERY)?,
				has_next_page: false,
			}),
			"recommendations" => Ok(MangaPageResult {
				entries: self.home_recommendations()?,
				has_next_page: false,
			}),
			_ => bail!("Senkuro: неизвестная Home-секция"),
		}
	}
}

impl Home for Senkuro {
	fn get_home(&self) -> Result<HomeLayout> {
		let latest = self.home_manga_page(HOME_LATEST_QUERY, 1)?.entries;
		let popular = self.home_static_list(HOME_POPULAR_QUERY)?;
		let new_titles = self.home_manga_page(HOME_NEW_QUERY, 1)?.entries;

		if latest.is_empty() || popular.is_empty() || new_titles.is_empty() {
			bail!("Senkuro: Home не вернула обязательные секции");
		}

		let mut components = Vec::new();
		components.push(Self::home_component(
			"Свежие обновления",
			"latest-updates",
			latest,
		));
		components.push(Self::home_component(
			"Популярное за день",
			"popular-day",
			popular,
		));
		components.push(Self::home_component(
			"Новые тайтлы",
			"new-titles",
			new_titles,
		));

		let recommendations = self.home_recommendations()?;
		if !recommendations.is_empty() {
			components.push(Self::home_component(
				"Рекомендации",
				"recommendations",
				recommendations,
			));
		}

		Ok(HomeLayout { components })
	}
}

impl DeepLinkHandler for Senkuro {
	fn handle_deep_link(&self, url: String) -> Result<Option<DeepLinkResult>> {
		let Some(path) = DOMAINS
			.iter()
			.flat_map(|domain| [String::from(*domain), domain.replace("https://", "https://www.")])
			.find_map(|domain| url.strip_prefix(domain.as_str()).map(String::from))
			.map(|path| String::from(path.trim_start_matches('/')))
		else {
			return Ok(None);
		};

		let mut parts = path.split('/').filter(|part| !part.is_empty());
		if parts.next() != Some("manga") {
			return Ok(None);
		}

		let Some(slug) = parts.next() else {
			return Ok(None);
		};

		Ok(Some(DeepLinkResult::Manga { key: slug.into() }))
	}
}

impl WebLoginHandler for Senkuro {
	fn handle_web_login(
		&self,
		key: String,
		cookies: aidoku::HashMap<String, String>,
	) -> Result<bool> {
		let Some(site) = site_for_auth_key(&key) else {
			return Ok(false);
		};
		if cookies.is_empty() {
			return Ok(false);
		}

		let mut cookie_header = String::new();
		for (name, value) in cookies.iter() {
			if !cookie_header.is_empty() {
				cookie_header.push_str("; ");
			}
			cookie_header.push_str(name);
			cookie_header.push('=');
			cookie_header.push_str(value);
		}

		let response = Request::get(format!(
			"{site}/manga/i-took-it-instead-of-my-husband/chapters"
		))?
		.header("User-Agent", USER_AGENT)
		.header(
			"Accept",
			"text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
		)
		.header("Referer", &format!("{site}/"))
		.header("Cookie", &cookie_header)
		.send()?;

		if response.status_code() >= 400 {
			return Ok(false);
		}

		let body = response
			.get_html()?
			.select_first("body")
			.and_then(|element| element.text())
			.unwrap_or_default();

		Ok(body.contains("18+") && !body.contains("Авторизуйтесь для чтения"))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::graphql::GraphqlResponse;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn decodes_senkuro_chapter_detail_contract() {
		let payload = r#"{
          "data": {
            "manga": {
              "slug": "demo",
              "original_name": {"lang": "EN", "content": "Demo"},
              "titles": [],
              "manga_status": "ONGOING",
              "rating": "EXPLICIT",
              "mainStaff": [],
              "branches": [{"id": "branch-1", "primaryBranch": true, "teamActivities": []}],
              "cover": null,
              "labels": []
            }
          }
        }"#;

		let parsed: GraphqlResponse<MangaData> = serde_json::from_str(payload).unwrap();
		assert_eq!(parsed.data.unwrap().manga.branches[0].id, "branch-1");
	}
}

register_source!(
	Senkuro,
	WebLoginHandler,
	ListingProvider,
	Home,
	DeepLinkHandler
);

#[cfg(test)]
mod domain_tests {
	use super::*;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn default_domain_is_com() {
		assert_eq!(base_url(), "https://senkuro.com");
		assert_eq!(api_url(), "https://api.senkuro.com/graphql");
		assert_eq!(auth_key(), "senkuro_login");
	}

	#[aidoku_test]
	fn deep_links_from_both_domains() {
		let source = Senkuro::new();
		for url in [
			"https://senkuro.com/manga/some-title/chapters",
			"https://senkuro.me/manga/some-title",
			"https://www.senkuro.com/manga/some-title",
		] {
			match source.handle_deep_link(url.into()).unwrap() {
				Some(DeepLinkResult::Manga { key }) => assert_eq!(key, "some-title"),
				_ => panic!("no deep link for {url}"),
			}
		}
		assert!(source.handle_deep_link("https://example.com/manga/x".into()).unwrap().is_none());
	}
}
