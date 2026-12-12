use aidoku::{
	alloc::{String, format},
	imports::{defaults::defaults_get, net::Request, std::current_date},
};
use spin::RwLock;

const BASE_URL_KEY: &str = "baseUrl";

const API_URL_KEY: &str = "apiUrl";
const IMAGE_SERVER_KEY: &str = "imageServerUrl";
const COVER_QUALITY_KEY: &str = "coverQuality";

const DEFAULT_API_URL: &str = "https://api.imglib.info";
const DEFAULT_IMAGE_SERVER: &str = "compress";
const DEFAULT_COVER_QUALITY: &str = "default";

/// Get the base URL
pub fn get_base_url() -> String {
	defaults_get::<String>(BASE_URL_KEY).unwrap_or_default()
}

/// Value of the API setting that picks a working server automatically.
const AUTO_API: &str = "auto";
/// API servers in the order they are tried in automatic mode.
const API_SERVERS: [&str; 4] = [
	"https://api.cdnlibs.org",
	"https://api2.mangalib.me",
	"https://hapi.hentaicdn.org",
	"https://api.imglib.info",
];
/// How long a server found in automatic mode is reused before checking again.
const AUTO_TTL_SECONDS: i64 = 600;

static AUTO_API_CACHE: RwLock<Option<(String, i64)>> = RwLock::new(None);

/// Get the API base URL
pub fn get_api_url() -> String {
	match defaults_get::<String>(API_URL_KEY) {
		Some(url) if url != AUTO_API && !url.is_empty() => url,
		// No choice yet or "auto": use the first server that answers.
		_ => auto_api_url(),
	}
}

/// First API server that answers, cached for a while.
fn auto_api_url() -> String {
	let now = current_date();
	if let Some((url, checked)) = AUTO_API_CACHE.read().as_ref()
		&& now - checked < AUTO_TTL_SECONDS
	{
		return url.clone();
	}
	let url = API_SERVERS
		.iter()
		.find(|server| server_answers(server))
		.unwrap_or(&DEFAULT_API_URL);
	*AUTO_API_CACHE.write() = Some((String::from(*url), now));
	String::from(*url)
}

/// Light request to check that an API server works.
fn server_answers(server: &str) -> bool {
	let Ok(request) = Request::get(format!("{server}/api/constants?fields[]=imageServers")) else {
		return false;
	};
	request
		.header("User-Agent", crate::auth::USER_AGENT)
		.send()
		.is_ok_and(|response| response.status_code() == 200)
}

/// Get the image server base URL
pub fn get_image_server_url() -> String {
	defaults_get::<String>(IMAGE_SERVER_KEY).unwrap_or_else(|| DEFAULT_IMAGE_SERVER.into())
}

/// Get the cover quality setting
pub fn get_cover_quality_url() -> String {
	defaults_get::<String>(COVER_QUALITY_KEY).unwrap_or_else(|| DEFAULT_COVER_QUALITY.into())
}

/// Default requests per second to the API.
const DEFAULT_RATE_LIMIT: i32 = 10;

/// Setting key for the request rate limit.
pub const RATE_LIMIT_KEY: &str = "rateLimit";
/// Notification sent when the rate limit setting changes.
pub const RATE_LIMIT_NOTIFICATION: &str = "rateLimit.changed";
const RATE_LIMIT_OPTIONS: [i32; 4] = [3, 5, 10, 20];

/// Requests per second from the settings. Unknown values fall back to the default.
pub fn rate_limit_permits() -> i32 {
	aidoku::imports::defaults::defaults_get::<String>(RATE_LIMIT_KEY)
		.and_then(|value| value.parse::<i32>().ok())
		.filter(|value| RATE_LIMIT_OPTIONS.contains(value))
		.unwrap_or(DEFAULT_RATE_LIMIT)
}

/// Applies the rate limit from the settings to every request of the source.
pub fn apply_rate_limit() {
	aidoku::imports::net::set_rate_limit(
		rate_limit_permits(),
		1,
		aidoku::imports::net::TimeUnit::Seconds,
	);
}

/// Setting «Переводы»: "primary" keeps only the team with the most chapters.
pub fn only_primary_translation() -> bool {
	defaults_get::<String>("translations").as_deref() == Some("primary")
}
