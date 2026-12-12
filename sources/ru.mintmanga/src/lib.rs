#![no_std]
use aidoku::{ContentRating, Source, prelude::*};
use grouple::{GroupLe, Site, grouple_source};

pub struct MintManga(GroupLe<Self>);

impl Site for MintManga {
	const NAME: &'static str = "MintManga";
	const DEFAULT_URL: &'static str = "https://2.mintmanga.one";
	const RATING: ContentRating = ContentRating::Suggestive;
}

grouple_source!(MintManga);
