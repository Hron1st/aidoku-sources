#![no_std]

mod bookmarks;
mod filters;
mod graphql;
mod helpers;
mod models;

use aidoku::{
	Chapter, DeepLinkHandler, DeepLinkResult, DynamicFilters, Filter, FilterValue, Home,
	HomeLayout, Listing, ListingProvider, Manga, MangaPageResult, NotificationHandler, Page,
	PageContent, Result, Source, WebLoginHandler,
	alloc::{String, Vec},
	imports::std::send_partial_result,
	prelude::*,
};

use crate::graphql::{
	CHAPTERS_QUERY, ChaptersVariables, HOME_LATEST_QUERY, HOME_NEW_QUERY, HOME_POPULAR_QUERY,
	HomeVariables, MANGA_QUERY, OrderBy, READER_QUERY, ReaderVariables, SEARCH_QUERY,
	SearchVariables, SlugVariables,
};
use crate::models::{
	Branch, ChapterConnection, ChaptersData, HomeMangasData, MangaData, MangaInfo, ReaderData,
	SearchData,
};

/// Default requests per second to the Senkuro API.
const DEFAULT_RATE_LIMIT: i32 = 5;

/// Setting key: load chapters of the main translation only.
const ONLY_PRIMARY_BRANCH_KEY: &str = "onlyPrimaryBranch";

fn only_primary_branch() -> bool {
	aidoku::imports::defaults::defaults_get::<bool>(ONLY_PRIMARY_BRANCH_KEY).unwrap_or(false)
}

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
const DEFAULT_BASE_URL: &str = "https://senkuro.com";
const DOMAINS: [&str; 2] = ["https://senkuro.com", "https://senkuro.me"];

/// Site address chosen in settings: senkuro.com (Ukraine, Europe) or senkuro.me (Russia).
pub(crate) fn base_url() -> String {
	aidoku::imports::defaults::defaults_get::<String>("domain")
		.filter(|value| DOMAINS.contains(&value.as_str()))
		.unwrap_or_else(|| DEFAULT_BASE_URL.into())
}

#[cfg(test)]
/// GraphQL endpoint on the api. subdomain of the chosen site.
pub(crate) fn api_url() -> String {
	api_url_for(&base_url())
}

pub(crate) fn api_url_for(site: &str) -> String {
	let host = site.trim_start_matches("https://");
	format!("https://api.{host}/graphql")
}
/// Login setting key for senkuro.com. senkuro.me uses its own key: cookies differ per domain.
const AUTH_KEY: &str = "senkuro_login";
const AUTH_KEY_ME: &str = "senkuro_login_me";

/// Login key of the domain chosen in settings.
pub(crate) fn auth_key() -> &'static str {
	if base_url() == "https://senkuro.me" {
		AUTH_KEY_ME
	} else {
		AUTH_KEY
	}
}

fn site_for_auth_key(key: &str) -> Option<&'static str> {
	match key {
		AUTH_KEY => Some("https://senkuro.com"),
		AUTH_KEY_ME => Some("https://senkuro.me"),
		_ => None,
	}
}
const USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

struct Senkuro;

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
		if manga.branches.is_empty() {
			bail!("Senkuro: у тайтла нет ветки перевода");
		}
		// Every translation branch, the primary one first. Aidoku shows the team of
		// each chapter and lets the reader pick a team in the chapter list.
		let mut branches: Vec<&Branch> = manga.branches.iter().collect();
		branches.sort_by_key(|branch| !branch.primary_branch);
		// Fewer requests on library refresh: one branch instead of all of them.
		if only_primary_branch() {
			branches.truncate(1);
		}

		let mut chapters = Vec::new();
		for branch in branches {
			self.branch_chapters(manga, branch, &mut chapters)?;
		}
		// Newest first across branches. The sort is stable: the primary branch stays first.
		chapters.sort_by(|a, b| {
			b.chapter_number
				.unwrap_or(-1.0)
				.total_cmp(&a.chapter_number.unwrap_or(-1.0))
		});
		Ok(chapters)
	}

	fn branch_chapters(
		&self,
		manga: &MangaInfo,
		branch: &Branch,
		chapters: &mut Vec<Chapter>,
	) -> Result<()> {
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

		Ok(())
	}
}

impl Source for Senkuro {
	fn new() -> Self {
		// Library refresh sends many requests in a row. Senkuro answers too fast
		// bursts with errors, and Aidoku then skips the title silently.
		apply_rate_limit();
		Self
	}

	fn get_search_manga_list(
		&self,
		query: Option<String>,
		page: i32,
		filters: Vec<FilterValue>,
	) -> Result<MangaPageResult> {
		let text = query.as_deref().map(str::trim).filter(|q| !q.is_empty());
		let Some(query) = text
			.map(String::from)
			.filter(|_| !filters::has_active_filters(&filters))
		else {
			// Filters or browsing without a query: the catalog search.
			return self.catalog_search(text.map(String::from), page, filters);
		};
		if page > 1 {
			return Ok(MangaPageResult::default());
		}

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
			id if id.starts_with(bookmarks::LISTING_PREFIX) => self.bookmarks_listing(id, page),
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
			.flat_map(|domain| {
				[
					String::from(*domain),
					domain.replace("https://", "https://www."),
				]
			})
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

#[derive(serde::Deserialize)]
struct LoginViewer {
	viewer: Option<LoginViewerRoot>,
}

#[derive(serde::Deserialize)]
struct LoginViewerRoot {
	user: Option<LoginUser>,
}

#[derive(serde::Deserialize)]
struct LoginUser {
	id: String,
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

		// The login is valid when the API knows the current user.
		let data: Result<LoginViewer> = graphql::graphql_request(
			site,
			&cookie_header,
			"query Viewer { viewer { user { id } } }",
			(),
		);
		Ok(data
			.ok()
			.and_then(|data| data.viewer)
			.and_then(|viewer| viewer.user)
			.is_some_and(|user| !user.id.is_empty()))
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

impl DynamicFilters for Senkuro {
	fn get_dynamic_filters(&self) -> Result<Vec<Filter>> {
		// Without the label list the static filters still work.
		Ok(self.label_filters().unwrap_or_default())
	}
}

impl NotificationHandler for Senkuro {
	fn handle_notification(&self, notification: String) {
		if notification == RATE_LIMIT_NOTIFICATION {
			apply_rate_limit();
		}
	}
}

register_source!(
	Senkuro,
	NotificationHandler,
	DynamicFilters,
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
		assert!(
			source
				.handle_deep_link("https://example.com/manga/x".into())
				.unwrap()
				.is_none()
		);
	}
}
