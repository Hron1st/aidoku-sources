//! Search filters: genres and themes, type, format, status, age rating, sort.
//!
//! Uses the catalog query `mangaTachiyomiSearch` and the label list
//! `mangaTachiyomiSearchFilters`, as in the Keiyoushi Senkuro extension for Mihon.

use aidoku::{
	Filter, FilterValue, Manga, MangaPageResult, MultiSelectFilter, Result,
	alloc::{String, Vec, borrow::Cow, format},
};
use serde::{Deserialize, Serialize};

use crate::Senkuro;
use crate::base_url;
use crate::models::{Cover, Localized};

const PAGE_SIZE: usize = 10;
/// Sort options in the same order as res/filters.json.
const SORT_FIELDS: [&str; 2] = ["POPULARITY_SCORE", "SCORE"];
/// Label groups by root id, as on the site.
const LABEL_GROUPS: [(&str, &str); 5] = [
	("TEFCRUw6NQ", "Темы"),
	("TEFCRUw6NA", "Сеттинг"),
	("TEFCRUw6Ng", "Элементы"),
	("TEFCRUw6Mw", "Черты"),
	("TEFCRUw6Nw", "Демография"),
];
const LABEL_PREFIX: &str = "label-";

const CATALOG_QUERY: &str = r#"query Catalog(
  $query: String, $type: MangaTachiyomiSearchTypeFilter,
  $status: MangaTachiyomiSearchStatusFilter, $rating: MangaTachiyomiSearchRatingFilter,
  $format: MangaTachiyomiSearchFormatFilter,
  $translationStatus: MangaTachiyomiSearchTranslationStatusFilter,
  $label: MangaTachiyomiSearchLabelFilter, $orderBy: MangaTachiyomiOrder, $offset: Int
) {
  mangaTachiyomiSearch(
    query: $query, type: $type, status: $status, rating: $rating, format: $format,
    translationStatus: $translationStatus, label: $label, orderBy: $orderBy, offset: $offset
  ) {
    mangas { slug originalName { lang content } titles { lang content } cover { original { url } } }
  }
}"#;

const LABELS_QUERY: &str = "query Labels { mangaTachiyomiSearchFilters { labels { rootId slug titles { lang content } } } }";

#[derive(Serialize, Default)]
struct IncludeExclude {
	include: Vec<String>,
	exclude: Vec<String>,
}

impl IncludeExclude {
	fn is_empty(&self) -> bool {
		self.include.is_empty() && self.exclude.is_empty()
	}
}

fn some_if_set(value: IncludeExclude) -> Option<IncludeExclude> {
	if value.is_empty() { None } else { Some(value) }
}

#[derive(Serialize)]
struct OrderBy {
	direction: &'static str,
	field: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogVariables {
	query: Option<String>,
	#[serde(rename = "type")]
	kind: Option<IncludeExclude>,
	status: Option<IncludeExclude>,
	rating: Option<IncludeExclude>,
	format: Option<IncludeExclude>,
	translation_status: Option<IncludeExclude>,
	label: Option<IncludeExclude>,
	order_by: OrderBy,
	offset: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogData {
	manga_tachiyomi_search: CatalogResult,
}

#[derive(Deserialize)]
struct CatalogResult {
	mangas: Vec<CatalogManga>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogManga {
	slug: String,
	original_name: Option<Localized>,
	#[serde(default)]
	titles: Vec<Localized>,
	cover: Option<Cover>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LabelsData {
	manga_tachiyomi_search_filters: LabelList,
}

#[derive(Deserialize)]
struct LabelList {
	labels: Vec<Label>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Label {
	root_id: Option<String>,
	slug: String,
	#[serde(default)]
	titles: Vec<Localized>,
}

/// True when the user picked any filter or a non-default sort.
pub(crate) fn has_active_filters(filters: &[FilterValue]) -> bool {
	filters.iter().any(|filter| match filter {
		FilterValue::MultiSelect {
			included, excluded, ..
		} => !included.is_empty() || !excluded.is_empty(),
		FilterValue::Sort {
			index, ascending, ..
		} => *index != 0 || *ascending,
		_ => false,
	})
}

fn build_variables(
	query: Option<String>,
	page: i32,
	filters: Vec<FilterValue>,
) -> CatalogVariables {
	let mut vars = CatalogVariables {
		query: query.filter(|q| !q.trim().is_empty()),
		kind: None,
		status: None,
		rating: None,
		format: None,
		translation_status: None,
		label: None,
		order_by: OrderBy {
			direction: "DESC",
			field: SORT_FIELDS[0],
		},
		offset: (page.max(1) - 1) * PAGE_SIZE as i32,
	};
	let mut labels = IncludeExclude::default();

	for filter in filters {
		match filter {
			FilterValue::Sort {
				index, ascending, ..
			} => {
				vars.order_by = OrderBy {
					direction: if ascending { "ASC" } else { "DESC" },
					field: SORT_FIELDS
						.get(index as usize)
						.copied()
						.unwrap_or(SORT_FIELDS[0]),
				};
			}
			FilterValue::MultiSelect {
				id,
				included,
				excluded,
			} => {
				let value = IncludeExclude {
					include: included,
					exclude: excluded,
				};
				match id.as_str() {
					"type" => vars.kind = some_if_set(value),
					"status" => vars.status = some_if_set(value),
					"rating" => vars.rating = some_if_set(value),
					"format" => vars.format = some_if_set(value),
					"translation_status" => vars.translation_status = some_if_set(value),
					id if id.starts_with(LABEL_PREFIX) => {
						labels.include.extend(value.include);
						labels.exclude.extend(value.exclude);
					}
					_ => {}
				}
			}
			_ => {}
		}
	}
	vars.label = some_if_set(labels);
	vars
}

impl Senkuro {
	/// Catalog search with filters. Also used for browsing without a query.
	pub(crate) fn catalog_search(
		&self,
		query: Option<String>,
		page: i32,
		filters: Vec<FilterValue>,
	) -> Result<MangaPageResult> {
		let data: CatalogData =
			self.graphql(CATALOG_QUERY, build_variables(query, page, filters))?;
		let mangas = data.manga_tachiyomi_search.mangas;
		let has_next_page = mangas.len() >= PAGE_SIZE;
		let entries = mangas
			.into_iter()
			.map(|item| {
				let original = item.original_name.map(|n| n.content).unwrap_or_default();
				let title = Self::title(&original, &item.titles);
				Manga {
					url: Some(format!("{}/manga/{}", base_url(), item.slug)),
					key: item.slug,
					title,
					cover: Self::cover(item.cover),
					..Default::default()
				}
			})
			.collect();
		Ok(MangaPageResult {
			entries,
			has_next_page,
		})
	}

	/// Genre and theme filters loaded from the site.
	pub(crate) fn label_filters(&self) -> Result<Vec<Filter>> {
		let data: LabelsData = self.graphql(LABELS_QUERY, ())?;
		let labels = data.manga_tachiyomi_search_filters.labels;
		let mut filters = Vec::new();
		for (root, title) in LABEL_GROUPS {
			let group: Vec<&Label> = labels
				.iter()
				.filter(|label| label.root_id.as_deref() == Some(root))
				.collect();
			if group.is_empty() {
				continue;
			}
			let names = group
				.iter()
				.map(|label| {
					let name = label
						.titles
						.iter()
						.find(|t| t.lang == "RU")
						.map(|t| capitalize(&t.content))
						.unwrap_or_else(|| label.slug.clone());
					Cow::Owned(name)
				})
				.collect();
			let ids = group
				.iter()
				.map(|label| Cow::Owned(label.slug.clone()))
				.collect();
			filters.push(
				MultiSelectFilter {
					id: Cow::Owned(format!("{LABEL_PREFIX}{root}")),
					title: Some(Cow::Borrowed(title)),
					is_genre: true,
					can_exclude: true,
					uses_tag_style: true,
					options: names,
					ids: Some(ids),
					..Default::default()
				}
				.into(),
			);
		}
		Ok(filters)
	}
}

fn capitalize(text: &str) -> String {
	let mut chars = text.chars();
	match chars.next() {
		Some(first) => first.to_uppercase().chain(chars).collect(),
		None => String::new(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidoku::alloc::vec;
	use aidoku_test::aidoku_test;

	#[aidoku_test]
	fn builds_variables() {
		let vars = build_variables(
			None,
			3,
			vec![
				FilterValue::MultiSelect {
					id: "type".into(),
					included: vec!["MANHWA".into()],
					excluded: vec![],
				},
				FilterValue::MultiSelect {
					id: "label-TEFCRUw6NQ".into(),
					included: vec!["action".into()],
					excluded: vec!["horror".into()],
				},
			],
		);
		let json = serde_json::to_string(&vars).unwrap();
		assert!(json.contains(r#""type":{"include":["MANHWA"],"exclude":[]}"#));
		assert!(json.contains(r#""label":{"include":["action"],"exclude":["horror"]}"#));
		assert!(json.contains(r#""offset":20"#));
		assert!(json.contains(r#""orderBy":{"direction":"DESC","field":"POPULARITY_SCORE"}"#));
		assert!(json.contains(r#""status":null"#));
	}

	#[aidoku_test]
	fn parses_catalog_and_labels() {
		let data: CatalogData = serde_json::from_str(
			r#"{"mangaTachiyomiSearch":{"mangas":[{"slug":"example-title","originalName":{"lang":"EN","content":"Example"},"titles":[{"lang":"RU","content":"Пример"}],"cover":null}]}}"#,
		)
		.unwrap();
		assert_eq!(data.manga_tachiyomi_search.mangas[0].slug, "example-title");
		let labels: LabelsData = serde_json::from_str(
			r#"{"mangaTachiyomiSearchFilters":{"labels":[{"rootId":"TEFCRUw6NQ","slug":"action","titles":[{"lang":"RU","content":"экшен"}]}]}}"#,
		)
		.unwrap();
		assert_eq!(
			labels.manga_tachiyomi_search_filters.labels[0].slug,
			"action"
		);
		assert_eq!(capitalize("экшен"), "Экшен");
		assert!(!has_active_filters(&[]));
	}
}
