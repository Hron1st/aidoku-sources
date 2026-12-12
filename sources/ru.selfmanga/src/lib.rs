#![no_std]
use aidoku::{ContentRating, Source, prelude::*};
use grouple::{GroupLe, Site, grouple_source};

pub struct SelfManga(GroupLe<Self>);

impl Site for SelfManga {
	const NAME: &'static str = "SelfManga";
	const DEFAULT_URL: &'static str = "https://1.selfmanga.live";
	const RATING: ContentRating = ContentRating::Safe;
}

grouple_source!(SelfManga);
