use crate::chapters::{ChaptersCache, TimedVec};
use crate::context::Context;
use crate::models::chapter::LibGroupChapterListItem;
use aidoku::alloc::{string::ToString, vec};
use aidoku_test::aidoku_test;

fn test_context() -> Context {
	Context {
		api_url: "http://fake.api".to_string(),
		base_url: "http://fake.base".to_string(),
		site_id: 1,
		cover_quality: "high".to_string(),
	}
}

static mut MOCK_TIME: i64 = 1_000_000;

fn mock_now() -> i64 {
	unsafe { MOCK_TIME }
}

fn make_cache_with_ttl(ttl: Option<i64>) -> ChaptersCache {
	unsafe { MOCK_TIME = 1_000_000 };
	ChaptersCache::new_with_ttl(ttl, mock_now)
}

fn make_item(id: &str) -> LibGroupChapterListItem {
	LibGroupChapterListItem {
		volume: "1".to_string(),
		number: id.to_string(),
		name: Some("Test Chapter".to_string()),
		branches: vec![],
	}
}

#[aidoku_test]
fn cache_hit_returns_same_data() {
	let ctx = test_context();
	let cache = make_cache_with_ttl(None);
	let manga_key = "manga1";

	{
		let mut guard = cache.cache.write();
		guard.insert(
			manga_key.to_string(),
			TimedVec::new(vec![make_item("ch1")], mock_now()),
		);
	}

	let chapters = cache.get_chapters(manga_key, &ctx);
	assert!(chapters.is_ok());
	let chs = chapters.unwrap();
	assert_eq!(chs.len(), 1);
	assert_eq!(chs[0].number, "ch1");
}

#[aidoku_test]
fn ttl_expiration_detected() {
	let cache = make_cache_with_ttl(Some(10));
	let manga_key = "manga2";

	{
		let mut guard = cache.cache.write();
		guard.insert(
			manga_key.to_string(),
			TimedVec::new(vec![make_item("old")], mock_now()),
		);
	}

	// Advance time by 20 seconds
	unsafe { MOCK_TIME += 20 };

	// Manually check expiration logic
	let guard = cache.cache.read();
	let expired = guard
		.get(manga_key)
		.unwrap()
		.is_expired(mock_now(), Some(10));
	assert!(expired);
}

#[aidoku_test]
fn clear_removes_all_entries() {
	let cache = make_cache_with_ttl(None);
	let manga_key = "manga3";

	{
		let mut guard = cache.cache.write();
		guard.insert(
			manga_key.to_string(),
			TimedVec::new(vec![make_item("ch1")], mock_now()),
		);
	}

	cache.clear();
	assert!(cache.cache.read().is_empty());
}

#[aidoku_test]
fn keep_primary_branch_leaves_largest_team() {
	use crate::models::chapter::LibGroupChapterBranch;
	let branch = |id: i32, branch_id: i32| LibGroupChapterBranch {
		id,
		branch_id: Some(branch_id),
		..Default::default()
	};
	let mut items = vec![make_item("1"), make_item("2"), make_item("3")];
	items[0].branches = vec![branch(10, 1), branch(11, 2)];
	items[1].branches = vec![branch(20, 1)];
	items[2].branches = vec![branch(31, 2), branch(30, 1)];
	LibGroupChapterListItem::keep_primary_branch(&mut items);
	assert_eq!(items.len(), 3);
	assert!(
		items
			.iter()
			.all(|item| item.branches.len() == 1 && item.branches[0].branch_id == Some(1))
	);

	let mut items = vec![make_item("1"), make_item("2")];
	items[0].branches = vec![branch(10, 1)];
	items[1].branches = vec![branch(20, 2), branch(21, 2)];
	items[1].branches.truncate(1);
	items.push(make_item("3"));
	items[2].branches = vec![branch(30, 2)];
	LibGroupChapterListItem::keep_primary_branch(&mut items);
	assert_eq!(items.len(), 2);
}
