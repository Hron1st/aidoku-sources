#![no_std]
use aidoku::{ContentRating, Source, prelude::*};
use grouple::{GroupLe, Site, grouple_source};

pub struct ReadManga(GroupLe<Self>);

impl Site for ReadManga {
	const NAME: &'static str = "ReadManga";
	const DEFAULT_URL: &'static str = "https://b.zazaza.me";
	const RATING: ContentRating = ContentRating::Safe;
}

grouple_source!(ReadManga);
