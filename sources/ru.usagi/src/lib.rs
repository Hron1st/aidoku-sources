#![no_std]
use aidoku::{ContentRating, Source, prelude::*};
use grouple::{GroupLe, Site, grouple_source};

pub struct Usagi(GroupLe<Self>);

impl Site for Usagi {
	const NAME: &'static str = "Usagi";
	const DEFAULT_URL: &'static str = "https://web.usagi.one";
	const RATING: ContentRating = ContentRating::Safe;
}

grouple_source!(Usagi);
