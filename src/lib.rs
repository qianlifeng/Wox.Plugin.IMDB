mod rating_digits;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};
use wox_plugin::{
    export_wox_plugin, ActionContext, Context, CopyParams, HttpFetchBatchOption, HttpFetchOption,
    InitParams, InvokePluginToolHandlerOption, InvokePluginToolHandlerResult, OpenUrlOption,
    PluginResult, Query, QueryLayout, QueryRefinement, QueryRefinementOption, QueryResponse,
    QueryResult, QueryResultAction, QueryResultRestore, QueryResultTail, ReadCacheOption,
    RestoreQueryResultRequest, ShowToastMsgOption, WoxApi, WoxImage, WoxPlugin, WoxPreview,
    WriteCacheOption,
};

const TMDB_API: &str = "https://api.themoviedb.org/3/";
const SEARCH_TTL_MS: i64 = 60_000;
const DETAILS_TTL_MS: i64 = 86_400_000;
const MAX_TITLES: usize = 200;
const TITLES_CACHE_KEY: &str = "titles";
const ERROR_CODES: [&str; 5] = ["key_required", "invalid_key", "quota", "invalid_data", "network"];

// Authored colors are intentionally kept: the original plugin uses colored action icons.
fn icon_svg(body: &str) -> WoxImage {
    WoxImage::svg(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    ))
}

fn open_icon() -> WoxImage {
    WoxImage::svg(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="var(--wox-theme-icon-color)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 5h5v5M19 5l-9 9"/><path d="M13 7H6a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h9a2 2 0 0 0 2-2v-7"/></svg>"#,
    )
}

fn link_icon() -> WoxImage {
    WoxImage::svg(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="var(--wox-theme-icon-color)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M9 15l6-6M10 7l1.8-1.8a5 5 0 0 1 7 7L17 14M14 17l-1.8 1.8a5 5 0 0 1-7-7L7 10"/></svg>"#,
    )
}

fn id_icon() -> WoxImage {
    WoxImage::svg(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="var(--wox-theme-icon-color)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M10 4 7 20M17 4l-3 16M4 9h16M3 15h16"/></svg>"#,
    )
}

fn details_icon() -> WoxImage {
    WoxImage::svg(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="var(--wox-theme-icon-color)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3h8l4 4v14H6z"/><path d="M14 3v5h5M9 12h6M9 16h6"/></svg>"#,
    )
}

fn search_icon() -> WoxImage {
    WoxImage::svg(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="var(--wox-theme-icon-color)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/></svg>"#,
    )
}

fn title_icon() -> WoxImage {
    icon_svg(
        r##"<rect fill="#f5c518" stroke="#f5c518" x="2" y="2" width="20" height="20" rx="4"/><path stroke="#171717" d="M6 8h12M6 12h12M6 16h8"/>"##,
    )
}

/// Failure categories shared by queries, actions and plugin tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImdbError {
    KeyRequired,
    InvalidKey,
    Quota,
    InvalidData,
    Network,
    InvalidArguments,
}

impl ImdbError {
    fn code(self) -> &'static str {
        match self {
            ImdbError::KeyRequired => "key_required",
            ImdbError::InvalidKey => "invalid_key",
            ImdbError::Quota => "quota",
            ImdbError::InvalidData | ImdbError::InvalidArguments => "invalid_data",
            ImdbError::Network => "network",
        }
    }
}

/// Normalized TMDB title; field names match the original plugin's cached records.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Title {
    #[serde(rename = "Title")]
    title: String,
    #[serde(rename = "Year")]
    year: String,
    #[serde(rename = "Type")]
    kind: String,
    #[serde(rename = "imdbID", skip_serializing_if = "Option::is_none")]
    imdb_id: Option<String>,
    #[serde(rename = "tmdbPath")]
    tmdb_path: String,
    #[serde(rename = "Sources")]
    sources: Vec<String>,
    #[serde(rename = "Poster")]
    poster: String,
    #[serde(rename = "tmdbRating", skip_serializing_if = "Option::is_none")]
    tmdb_rating: Option<String>,
    #[serde(rename = "Plot", skip_serializing_if = "Option::is_none")]
    plot: Option<String>,
    #[serde(rename = "Genre", skip_serializing_if = "Option::is_none")]
    genre: Option<String>,
    #[serde(rename = "Actors", skip_serializing_if = "Option::is_none")]
    actors: Option<String>,
    #[serde(rename = "Director", skip_serializing_if = "Option::is_none")]
    director: Option<String>,
    #[serde(rename = "Writer", skip_serializing_if = "Option::is_none")]
    writer: Option<String>,
    #[serde(rename = "Runtime", skip_serializing_if = "Option::is_none")]
    runtime: Option<String>,
    #[serde(rename = "Released", skip_serializing_if = "Option::is_none")]
    released: Option<String>,
    #[serde(rename = "totalSeasons", skip_serializing_if = "Option::is_none")]
    total_seasons: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct TitleEntry {
    time: i64,
    data: Title,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SearchResult {
    titles: Vec<Title>,
    total: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SearchCacheEntry {
    time: i64,
    key: String,
    data: SearchResult,
}

/// Translated labels used by the markdown preview.
#[derive(Debug, Clone, Default)]
struct Labels {
    plot: String,
    tmdb_rating: String,
    genre: String,
    runtime: String,
    released: String,
    director: String,
    writer: String,
    actors: String,
    seasons: String,
    source: String,
}

impl Labels {
    fn load(ctx: &Context, api: &WoxApi) -> Self {
        let t = |key: &str| api.get_translation(ctx, key);
        Self {
            plot: t("plot"),
            tmdb_rating: t("tmdb_rating"),
            genre: t("genre"),
            runtime: t("runtime"),
            released: t("released"),
            director: t("director"),
            writer: t("writer"),
            actors: t("actors"),
            seasons: t("seasons"),
            source: t("source"),
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn present(value: &str) -> bool {
    !value.trim().is_empty() && value != "N/A"
}

fn is_imdb_id(value: &str) -> bool {
    let digits = match value.strip_prefix("tt") {
        Some(d) => d,
        None => return false,
    };
    (7..=10).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

fn all_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

/// Accepts `movie/<id>`, `tv/<id>` and `tv/<id>/season/<n>/episode/<n>`.
fn tmdb_path_valid(value: &str) -> bool {
    let parts: Vec<&str> = value.split('/').collect();
    match parts.as_slice() {
        [kind, id] => (*kind == "movie" || *kind == "tv") && all_digits(id),
        [kind, id, "season", season, "episode", episode] => {
            (*kind == "movie" || *kind == "tv")
                && all_digits(id)
                && all_digits(season)
                && all_digits(episode)
        }
        _ => false,
    }
}

fn record_id_valid(value: &str) -> bool {
    is_imdb_id(value) || value.strip_prefix("tmdb:").map(tmdb_path_valid).unwrap_or(false)
}

fn identity(title: &Title) -> String {
    match &title.imdb_id {
        Some(id) if is_imdb_id(id) => id.clone(),
        _ => format!("tmdb:{}", title.tmdb_path),
    }
}

fn title_url(id: &str) -> String {
    format!("https://www.imdb.com/title/{id}/")
}

fn tmdb_url(path: &str) -> String {
    format!("https://www.themoviedb.org/{path}")
}

fn markdown_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// FNV-1a keeps cache keys short and filesystem-safe without extra dependencies.
fn fnv_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn translate_or(ctx: &Context, api: &WoxApi, key: &str, fallback: &str) -> String {
    let v = api.get_translation(ctx, key);
    if v.is_empty() || v == key {
        fallback.to_string()
    } else {
        v
    }
}

fn hotkey(platform: &str, key: &str) -> String {
    format!("{}+{key}", if platform == "darwin" { "cmd" } else { "ctrl" })
}

/// Extracts an IMDb title id from either a bare id or an imdb.com title URL.
fn parse_imdb_input(text: &str) -> Option<String> {
    let text = text.trim();
    if is_imdb_id(text) {
        return Some(text.to_string());
    }
    let rest = text.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &text[8..])?;
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..host_end].to_ascii_lowercase();
    if !["imdb.com", "www.imdb.com", "m.imdb.com"].contains(&host.as_str()) {
        return None;
    }
    let path = &rest[host_end..];
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let id_part = path.strip_prefix("/title/")?;
    let id = &id_part[..id_part.find('/').unwrap_or(id_part.len())];
    if is_imdb_id(id) {
        Some(id.to_string())
    } else {
        None
    }
}

/// Builds the inline rating tail: a star plus digit glyph paths, returns (width, svg).
fn rating_svg(value: &str) -> Option<(i32, String)> {
    if !present(value) {
        return None;
    }
    let score: f64 = value.trim().parse().ok()?;
    if !score.is_finite() || !(0.0..=10.0).contains(&score) {
        return None;
    }
    let text = format!("{score:.1}");
    let mut x = 24;
    let mut digits = String::new();
    for ch in text.chars() {
        let path = rating_digits::glyph(ch)?;
        digits.push_str(&format!(r#"<path transform="translate({x} 1)" d="{path}"/>"#));
        x += if ch == '.' { 4 } else { 8 };
    }
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{x}" height="22" viewBox="0 0 {x} 22"><g opacity="0.7"><path transform="translate(0 2) scale(0.75)" d="m12 3 2.8 5.7 6.3.9-4.6 4.5 1.1 6.3-5.6-3-5.6 3 1.1-6.3L2.9 9.6l6.3-.9Z" fill="none" stroke="var(--wox-theme-icon-color)" stroke-width="2" stroke-linejoin="round"/><g fill="var(--wox-theme-icon-color)">{digits}</g></g></svg>"#
    );
    Some((x, svg))
}

fn rating_tail(value: &str, source: &str) -> Option<QueryResultTail> {
    let (width, svg) = rating_svg(value)?;
    let score: f64 = value.trim().parse().ok()?;
    Some(
        QueryResultTail::image(WoxImage::svg(svg))
            .with_size(width as f64, 22.0)
            .with_tooltip(format!("{source}: {score:.1}")),
    )
}

/// Markdown preview body, also used by the "copy details" action.
fn preview_markdown(data: &Title, labels: &Labels) -> String {
    let fields: [(&str, &Option<String>); 8] = [
        (&labels.tmdb_rating, &data.tmdb_rating),
        (&labels.genre, &data.genre),
        (&labels.runtime, &data.runtime),
        (&labels.released, &data.released),
        (&labels.director, &data.director),
        (&labels.writer, &data.writer),
        (&labels.actors, &data.actors),
        (&labels.seasons, &data.total_seasons),
    ];
    let mut lines = vec![
        format!("# {} ({})", markdown_escape(&data.title), markdown_escape(&data.year)),
        String::new(),
    ];
    for (label, value) in fields {
        if let Some(v) = value.as_ref().filter(|v| present(v)) {
            lines.push(format!("**{label}:** {}  ", markdown_escape(v)));
        }
    }
    if let Some(plot) = data.plot.as_ref().filter(|p| present(p)) {
        lines.push(String::new());
        lines.push(format!("## {}", labels.plot));
        lines.push(String::new());
        lines.push(markdown_escape(plot));
    }
    if let Some(id) = data.imdb_id.as_ref().filter(|id| is_imdb_id(id)) {
        lines.push(String::new());
        lines.push(format!("[IMDb]({})", title_url(id)));
    }
    if tmdb_path_valid(&data.tmdb_path) {
        lines.push(String::new());
        lines.push(format!("[TMDB]({})", tmdb_url(&data.tmdb_path)));
        lines.push(String::new());
        lines.push("This product uses the TMDB API but is not endorsed or certified by TMDB.".to_string());
    }
    lines.push(String::new());
    lines.push(labels.source.clone());
    lines.join("\n")
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn first_nonempty<'a>(value: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter().map(|k| str_of(value, k)).find(|s| !s.is_empty()).unwrap_or("")
}

/// Joins unique, present `name` fields of the given items in order.
fn names<'a>(items: impl Iterator<Item = &'a Value>) -> String {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let name = str_of(item, "name");
        if present(name) && seen.insert(name.to_string()) {
            out.push(name.to_string());
        }
    }
    out.join(", ")
}

fn poster_url(path: &str) -> String {
    let valid = path.len() > 1
        && path.starts_with('/')
        && path[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-');
    if valid {
        format!("https://image.tmdb.org/t/p/w185{path}")
    } else {
        "N/A".to_string()
    }
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// Normalizes a TMDB movie/tv/episode object into a Title without mislabeling ratings as IMDb.
fn tmdb_record(data: &Value, media: &str, full: bool, record_path: Option<&str>) -> Result<Title, ImdbError> {
    let id = data.get("id").and_then(Value::as_i64).unwrap_or(0);
    let name = first_nonempty(data, &["title", "name"]);
    if id <= 0 || !present(name) {
        return Err(ImdbError::InvalidData);
    }
    let path = record_path.map(str::to_string).unwrap_or_else(|| format!("{media}/{id}"));
    let date = first_nonempty(data, &["release_date", "first_air_date", "air_date"]);
    let external_imdb = data
        .get("external_ids")
        .map(|e| str_of(e, "imdb_id"))
        .unwrap_or("");
    let imdb_raw = if !str_of(data, "imdb_id").is_empty() {
        str_of(data, "imdb_id")
    } else {
        external_imdb
    };
    let poster_path = first_nonempty(data, &["poster_path", "still_path"]);
    let vote_count = data.get("vote_count").and_then(Value::as_f64).unwrap_or(0.0);
    let rating = data
        .get("vote_average")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && vote_count > 0.0)
        .map(|v| format!("{v:.1}"));
    let mut title = Title {
        title: name.to_string(),
        year: date.chars().take(4).collect(),
        kind: if path.contains("/episode/") {
            "episode"
        } else if media == "movie" {
            "movie"
        } else {
            "series"
        }
        .to_string(),
        imdb_id: if is_imdb_id(imdb_raw) { Some(imdb_raw.to_string()) } else { None },
        tmdb_path: path,
        sources: vec!["TMDB".to_string()],
        poster: poster_url(poster_path),
        tmdb_rating: rating,
        ..Default::default()
    };
    if full {
        let empty = Vec::new();
        let credits = data.get("credits");
        let list = |key: &str| -> &Vec<Value> {
            credits.and_then(|c| c.get(key)).and_then(Value::as_array).unwrap_or(&empty)
        };
        let crew = list("crew");
        let runtime = data.get("runtime").and_then(Value::as_f64).unwrap_or(0.0);
        let runtime_text = if runtime > 0.0 {
            format!("{} min", runtime as i64)
        } else {
            data.get("episode_run_time")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_f64)
                        .map(|v| format!("{} min", v as i64))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default()
        };
        let seasons = data.get("number_of_seasons").and_then(Value::as_i64).unwrap_or(0);
        let overview = str_of(data, "overview");
        title.plot = Some(if overview.is_empty() { "N/A".to_string() } else { overview.to_string() });
        title.genre = non_empty(names(
            data.get("genres").and_then(Value::as_array).map(|a| a.iter()).into_iter().flatten(),
        ));
        title.actors = non_empty(names(list("cast").iter().take(12)));
        title.director = non_empty(names(crew.iter().filter(|c| str_of(c, "job") == "Director")));
        title.writer = non_empty(names(crew.iter().filter(|c| str_of(c, "department") == "Writing")));
        title.runtime = non_empty(runtime_text);
        title.released = non_empty(date.to_string());
        title.total_seasons = if seasons > 0 { Some(seasons.to_string()) } else { None };
    }
    Ok(title)
}

/// A prepared TMDB request: v3 keys go in the query, read-access tokens in a bearer header.
struct TmdbRequest {
    url: String,
    bearer: Option<String>,
}

fn build_tmdb_request(endpoint: &str, language: &str, params: &[(&str, String)], key: &str) -> TmdbRequest {
    let key = key.trim();
    let token = match key.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("bearer ") => key[7..].trim(),
        _ => key,
    };
    let is_v3_key = token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit());
    let mut query = vec![format!("language={}", url_encode(language))];
    for (k, v) in params {
        query.push(format!("{}={}", url_encode(k), url_encode(v)));
    }
    if is_v3_key {
        query.push(format!("api_key={}", url_encode(token)));
    }
    TmdbRequest {
        url: format!("{TMDB_API}{endpoint}?{}", query.join("&")),
        bearer: if is_v3_key { None } else { Some(token.to_string()) },
    }
}

/// Maps an HTTP status to an error, or `Ok(false)` for 404 (no data).
fn classify_status(status: i32) -> Result<bool, ImdbError> {
    match status {
        401 | 403 => Err(ImdbError::InvalidKey),
        429 => Err(ImdbError::Quota),
        404 => Ok(false),
        200..=299 => Ok(true),
        _ => Err(ImdbError::Network),
    }
}

fn valid_search_type(kind: &str) -> bool {
    matches!(kind, "all" | "movie" | "series")
}

fn read_json_cache<T: for<'de> Deserialize<'de>>(ctx: &Context, api: &WoxApi, key: &str) -> Option<T> {
    let res = api.read_cache(ctx, ReadCacheOption::new(key));
    if !res.success || !res.found {
        return None;
    }
    serde_json::from_str(&res.data).ok()
}

fn write_json_cache<T: Serialize>(ctx: &Context, api: &WoxApi, key: &str, value: &T) {
    if let Ok(data) = serde_json::to_string(value) {
        api.write_cache(ctx, WriteCacheOption::new(key, data));
    }
}

/// Loads the title cache, dropping entries that fail the original plugin's validation.
fn load_titles(ctx: &Context, api: &WoxApi) -> Vec<(String, TitleEntry)> {
    let entries: Vec<(String, TitleEntry)> = read_json_cache(ctx, api, TITLES_CACHE_KEY).unwrap_or_default();
    let skip = entries.len().saturating_sub(MAX_TITLES);
    entries
        .into_iter()
        .skip(skip)
        .filter(|(id, e)| {
            tmdb_path_valid(&e.data.tmdb_path)
                && e.data.sources == ["TMDB"]
                && record_id_valid(id)
                && identity(&e.data) == *id
                && present(&e.data.title)
        })
        .collect()
}

fn remember_title(ctx: &Context, api: &WoxApi, data: &Title) {
    let id = identity(data);
    let mut entries = load_titles(ctx, api);
    entries.retain(|(k, _)| *k != id);
    entries.push((id, TitleEntry { time: now_ms(), data: data.clone() }));
    let skip = entries.len().saturating_sub(MAX_TITLES);
    let entries: Vec<_> = entries.into_iter().skip(skip).collect();
    write_json_cache(ctx, api, TITLES_CACHE_KEY, &entries);
}

fn tmdb_key(ctx: &Context, api: &WoxApi) -> Result<String, ImdbError> {
    let key = api.get_setting(ctx, "tmdb_key").trim().to_string();
    if key.is_empty() {
        Err(ImdbError::KeyRequired)
    } else {
        Ok(key)
    }
}

/// Calls TMDB and returns `None` for 404.
fn tmdb_get(
    ctx: &Context,
    api: &WoxApi,
    endpoint: &str,
    params: &[(&str, String)],
    key: &str,
) -> Result<Option<Value>, ImdbError> {
    let language = translate_or(ctx, api, "tmdb_language", "en-US");
    let request = build_tmdb_request(endpoint, &language, params, key);
    let mut option = HttpFetchOption::new(request.url).timeout_ms(8_000);
    if let Some(token) = request.bearer {
        option = option.header("Authorization", format!("Bearer {token}"));
    }
    let resp = api.http_fetch(ctx, option);
    if !resp.success {
        return Err(ImdbError::Network);
    }
    if !classify_status(resp.status_code)? {
        return Ok(None);
    }
    let data: Value = serde_json::from_str(&resp.body).map_err(|_| ImdbError::InvalidData)?;
    if data.get("success") == Some(&Value::Bool(false)) {
        return Err(ImdbError::InvalidData);
    }
    Ok(Some(data))
}

/// Searches the selected TMDB endpoint (60s cached) without per-result detail requests.
fn search_titles(ctx: &Context, api: &WoxApi, text: &str, kind: &str, page: i64) -> Result<SearchResult, ImdbError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 || !valid_search_type(kind) || !(1..=100).contains(&page) {
        return Err(ImdbError::InvalidArguments);
    }
    let key = tmdb_key(ctx, api)?;
    let cache_key_raw = json!([text.to_lowercase(), kind, page]).to_string();
    let cache_key = format!("search_{}", fnv_hex(&cache_key_raw));
    if let Some(entry) = read_json_cache::<SearchCacheEntry>(ctx, api, &cache_key) {
        if entry.key == cache_key_raw && now_ms() - entry.time < SEARCH_TTL_MS {
            return Ok(entry.data);
        }
    }
    let media = match kind {
        "movie" => "movie",
        "series" => "tv",
        _ => "multi",
    };
    let params = [
        ("query", text.to_string()),
        ("page", page.to_string()),
        ("include_adult", "false".to_string()),
    ];
    let data = tmdb_get(ctx, api, &format!("search/{media}"), &params, &key)?;
    let results = data
        .as_ref()
        .and_then(|d| d.get("results"))
        .and_then(Value::as_array)
        .ok_or(ImdbError::InvalidData)?;
    let mut titles = Vec::new();
    for item in results {
        let item_media = if media == "multi" { str_of(item, "media_type") } else { media };
        if !matches!(item_media, "movie" | "tv") {
            continue;
        }
        titles.push(tmdb_record(item, item_media, false, None)?);
    }
    let total = data
        .as_ref()
        .and_then(|d| d.get("total_results"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let result = SearchResult { titles, total };
    write_json_cache(
        ctx,
        api,
        &cache_key,
        &SearchCacheEntry { time: now_ms(), key: cache_key_raw, data: result.clone() },
    );
    Ok(result)
}

/// Resolves an IMDb/TMDB id to a full record via find + details (credits, external ids).
fn tmdb_details(ctx: &Context, api: &WoxApi, id: &str, known: Option<&Title>, key: &str) -> Result<Option<Title>, ImdbError> {
    let mut record_path = known
        .map(|k| k.tmdb_path.clone())
        .filter(|p| !p.is_empty())
        .or_else(|| id.strip_prefix("tmdb:").map(str::to_string));
    if record_path.is_none() {
        let params = [("external_source", "imdb_id".to_string())];
        let found = tmdb_get(ctx, api, &format!("find/{id}"), &params, key)?;
        if let Some(found) = found {
            let first = |k: &str| found.get(k).and_then(Value::as_array).and_then(|a| a.first()).cloned();
            record_path = if let Some(m) = first("movie_results") {
                Some(format!("movie/{}", m.get("id").and_then(Value::as_i64).unwrap_or(0)))
            } else if let Some(t) = first("tv_results") {
                Some(format!("tv/{}", t.get("id").and_then(Value::as_i64).unwrap_or(0)))
            } else {
                first("tv_episode_results").map(|e| {
                    let n = |k: &str| e.get(k).and_then(Value::as_i64).unwrap_or(0);
                    format!("tv/{}/season/{}/episode/{}", n("show_id"), n("season_number"), n("episode_number"))
                })
            };
        }
    }
    let record_path = match record_path {
        Some(p) => p,
        None => return Ok(None),
    };
    if !tmdb_path_valid(&record_path) {
        return Err(ImdbError::InvalidData);
    }
    let params = [("append_to_response", "credits,external_ids".to_string())];
    let data = match tmdb_get(ctx, api, &record_path, &params, key)? {
        Some(d) => d,
        None => return Ok(None),
    };
    let media = if record_path.starts_with("movie/") { "movie" } else { "tv" };
    let mut title = tmdb_record(&data, media, true, Some(&record_path))?;
    if is_imdb_id(id) {
        title.imdb_id = Some(id.to_string());
    }
    Ok(Some(title))
}

/// Details lookup with a 24h cache; requires the credential even for cached data.
fn title_details(ctx: &Context, api: &WoxApi, id: &str) -> Result<Option<Title>, ImdbError> {
    if !record_id_valid(id) {
        return Err(ImdbError::InvalidArguments);
    }
    let key = tmdb_key(ctx, api)?;
    let cached = load_titles(ctx, api).into_iter().find(|(k, _)| k == id).map(|(_, e)| e);
    if let Some(entry) = &cached {
        if entry.data.plot.is_some() && now_ms() - entry.time < DETAILS_TTL_MS {
            return Ok(Some(entry.data.clone()));
        }
    }
    let data = tmdb_details(ctx, api, id, cached.as_ref().map(|e| &e.data), &key)?;
    if let Some(d) = &data {
        remember_title(ctx, api, d);
    }
    Ok(data)
}

/// Downloads posters in one batch into the plugin cache; returns url -> absolute file path.
fn fetch_posters(ctx: &Context, api: &WoxApi, titles: &[Title]) -> HashMap<String, String> {
    let mut urls: Vec<String> = Vec::new();
    for t in titles {
        if t.poster.starts_with("https://") && !urls.contains(&t.poster) {
            urls.push(t.poster.clone());
        }
    }
    let mut posters = HashMap::new();
    if urls.is_empty() {
        return posters;
    }
    let requests = urls
        .iter()
        .map(|u| {
            HttpFetchOption::new(u)
                .save_to_cache(true)
                .cache_key(format!("poster_{}", fnv_hex(u)))
                .max_response_bytes(5 * 1024 * 1024)
                .timeout_ms(4_000)
        })
        .collect();
    let batch = api.http_fetch_batch(ctx, HttpFetchBatchOption::new(requests).max_concurrency(8));
    for (url, res) in urls.iter().zip(batch.results.iter()) {
        if res.success && (200..300).contains(&res.status_code) && !res.cached_file_path.is_empty() {
            posters.insert(url.clone(), res.cached_file_path.clone());
        }
    }
    posters
}

#[derive(Debug, Clone, Copy)]
enum ActionKind {
    OpenTmdb,
    CopyUrl,
    CopyId,
    CopyDetails,
}

fn perform_action(ctx: &Context, api: &WoxApi, kind: ActionKind, data: &Title) -> bool {
    let id = identity(data);
    if !load_titles(ctx, api).iter().any(|(k, _)| *k == id) {
        remember_title(ctx, api, data);
    }
    match kind {
        ActionKind::OpenTmdb => api.open_url(ctx, OpenUrlOption::new(tmdb_url(&data.tmdb_path))).success,
        ActionKind::CopyUrl => {
            api.copy(ctx, CopyParams::text(tmdb_url(&data.tmdb_path)));
            true
        }
        ActionKind::CopyId => {
            api.copy(ctx, CopyParams::text(data.imdb_id.clone().unwrap_or_default()));
            true
        }
        ActionKind::CopyDetails => {
            api.copy(ctx, CopyParams::text(preview_markdown(data, &Labels::load(ctx, api))));
            true
        }
    }
}

fn title_action(
    api: &WoxApi,
    ctx: &Context,
    label: &str,
    icon: WoxImage,
    kind: ActionKind,
    data: &Title,
    hotkey: Option<String>,
) -> QueryResultAction {
    let owned = data.clone();
    let context = HashMap::from([("id".to_string(), identity(data))]);
    let mut action = api
        .action(ctx, format!("i18n:{label}"), move |act_ctx, act_api, _: ActionContext| {
            if !perform_action(act_ctx, act_api, kind, &owned) {
                let msg = act_api.get_translation(act_ctx, "network");
                let _ = act_api.show_toast_msg(act_ctx, ShowToastMsgOption::new(msg));
            }
        })
        .with_icon(icon)
        .with_context_data(context);
    if let Some(key) = hotkey {
        action = action.with_hotkey(key);
    }
    if matches!(kind, ActionKind::OpenTmdb) {
        action = action.with_default(true);
    }
    action
}

/// Action that opens a TMDB web search for fallback rows.
fn web_search_action(api: &WoxApi, ctx: &Context, text: &str) -> QueryResultAction {
    let url = format!("https://www.themoviedb.org/search?query={}", url_encode(text));
    api.action(ctx, "i18n:web", move |act_ctx, act_api, _| {
        let _ = act_api.open_url(act_ctx, OpenUrlOption::new(&url));
    })
    .with_icon(search_icon())
    .with_default(true)
}

fn fallback_row(api: &WoxApi, ctx: &Context, title: &str, subtitle: &str, text: &str) -> QueryResult {
    QueryResult::new(format!("i18n:{title}"))
        .with_subtitle(subtitle)
        .with_icon(title_icon())
        .with_actions(vec![web_search_action(api, ctx, text)])
}

/// Builds one result row; the poster map supplies cached poster files.
fn build_result(
    api: &WoxApi,
    ctx: &Context,
    platform: &str,
    labels: &Labels,
    data: &Title,
    score: i64,
    posters: &HashMap<String, String>,
) -> QueryResult {
    let id = identity(data);
    let full = data.plot.is_some();
    let mut tails = Vec::new();
    if data.kind == "series" {
        tails.push(QueryResultTail::text("i18n:series"));
    }
    if let Some(tail) = data.tmdb_rating.as_deref().and_then(|r| rating_tail(r, "TMDB")) {
        tails.push(tail);
    }
    let title = if present(&data.year) {
        format!("{} ({})", data.title, data.year)
    } else {
        data.title.clone()
    };
    let mut subtitle_parts = Vec::new();
    if full {
        if let Some(g) = data.genre.as_ref().filter(|g| present(g)) {
            subtitle_parts.push(g.clone());
        }
    }
    subtitle_parts.push(id.clone());
    let icon = posters
        .get(&data.poster)
        .map(|p| WoxImage::absolute_path(p))
        .unwrap_or_else(title_icon);
    let mut actions = vec![
        title_action(
            api,
            ctx,
            "open_tmdb",
            open_icon(),
            ActionKind::OpenTmdb,
            data,
            None,
        ),
        title_action(
            api,
            ctx,
            "copy_tmdb",
            link_icon(),
            ActionKind::CopyUrl,
            data,
            Some(hotkey(platform, "c")),
        ),
    ];
    if data.imdb_id.as_deref().map(is_imdb_id).unwrap_or(false) {
        actions.push(title_action(
            api,
            ctx,
            "copy_id",
            id_icon(),
            ActionKind::CopyId,
            data,
            None,
        ));
    }
    if full {
        actions.push(title_action(
            api,
            ctx,
            "copy_details",
            details_icon(),
            ActionKind::CopyDetails,
            data,
            None,
        ));
    }
    let mut result = QueryResult::new(title)
        .with_subtitle(subtitle_parts.join(" 路 "))
        .with_icon(icon)
        .with_score(score)
        .with_identity_key(id.clone())
        .with_tails(tails)
        .with_actions(actions)
        .with_restore(QueryResultRestore::new().with_data(HashMap::from([("id".to_string(), id)])));
    if full {
        result = result.with_preview(WoxPreview::markdown(preview_markdown(data, labels)));
    }
    result
}

/// Query text comes from the `title` argument element, falling back to the plain search.
fn extract_query_text(query: &Query) -> String {
    let argument = query
        .query_hint
        .as_ref()
        .and_then(|h| h.elements.iter().find(|e| e.id == "title" && e.kind == "argument"));
    match argument {
        Some(e) => e.value.trim().to_string(),
        None => query.search.trim().to_string(),
    }
}

fn build_refinements(platform: &str) -> Vec<QueryRefinement> {
    let types = ["all", "movie", "series"]
        .iter()
        .map(|v| QueryRefinementOption::new(*v, format!("i18n:{v}")))
        .collect();
    let pages = (1..=100)
        .map(|p| QueryRefinementOption::new(p.to_string(), p.to_string()))
        .collect();
    vec![
        QueryRefinement::single_select("type", "i18n:type", types)
            .with_default_value(vec!["all".to_string()])
            .with_hotkey(hotkey(platform, "t")),
        QueryRefinement::single_select("page", "i18n:page", pages)
            .with_default_value(vec!["1".to_string()])
            .with_hotkey(hotkey(platform, "p")),
    ]
}

fn tool_error(err: ImdbError) -> InvokePluginToolHandlerResult {
    let code = if err == ImdbError::InvalidArguments {
        "INVALID_ARGUMENTS"
    } else {
        "EXECUTION_FAILED"
    };
    let message = if err == ImdbError::InvalidArguments { "INVALID_ARGUMENTS" } else { err.code() };
    InvokePluginToolHandlerResult::err(code, message)
}

#[derive(Default)]
pub struct ImdbPlugin {
    platform: String,
}

impl ImdbPlugin {
    /// Resolves a direct id/URL lookup or a TMDB search into result rows.
    fn run_query(&self, ctx: &Context, api: &WoxApi, query: &Query, text: &str) -> Result<Vec<QueryResult>, ImdbError> {
        let kind = query.refinements.get("type").map(String::as_str).unwrap_or("all");
        let page = query
            .refinements
            .get("page")
            .map(|p| p.parse::<i64>().unwrap_or(0))
            .unwrap_or(1);
        let titles = match parse_imdb_input(text) {
            Some(id) => title_details(ctx, api, &id)?.into_iter().collect(),
            None => search_titles(ctx, api, text, kind, page)?.titles,
        };
        let posters = fetch_posters(ctx, api, &titles);
        let labels = Labels::load(ctx, api);
        Ok(titles
            .iter()
            .enumerate()
            .map(|(i, t)| build_result(api, ctx, &self.platform, &labels, t, 100 - i as i64, &posters))
            .collect())
    }
}

impl WoxPlugin for ImdbPlugin {
    fn init(&mut self, _ctx: &Context, _api: &WoxApi, params: InitParams) -> PluginResult<()> {
        self.platform = params.platform;
        Ok(())
    }

    fn query(&mut self, ctx: &Context, api: &WoxApi, query: Query) -> PluginResult<QueryResponse> {
        let text = extract_query_text(&query);
        if text.is_empty() {
            return Ok(QueryResponse::default());
        }
        let refinements = build_refinements(&self.platform);
        match self.run_query(ctx, api, &query, &text) {
            Ok(results) => {
                let results = if results.is_empty() {
                    vec![fallback_row(api, ctx, "empty", "i18n:empty_sub", &text)]
                } else {
                    results
                };
                Ok(QueryResponse::from_results(results)
                    .with_refinements(refinements)
                    .with_layout(QueryLayout::default().preview_width_ratio(0.55)))
            }
            Err(err) => {
                let label = if ERROR_CODES.contains(&err.code()) { err.code() } else { "invalid_data" };
                Ok(QueryResponse::from_results(vec![fallback_row(
                    api,
                    ctx,
                    "error",
                    &format!("i18n:{label}"),
                    &text,
                )])
                .with_refinements(refinements))
            }
        }
    }

    fn restore_query_result(
        &mut self,
        ctx: &Context,
        api: &WoxApi,
        request: RestoreQueryResultRequest,
    ) -> PluginResult<Option<QueryResult>> {
        let id = request.data.get("id").cloned().unwrap_or_default();
        if !record_id_valid(&id) {
            return Ok(None);
        }
        let entry = match load_titles(ctx, api).into_iter().find(|(k, _)| *k == id) {
            Some((_, e)) => e,
            None => return Ok(None),
        };
        let posters = fetch_posters(ctx, api, std::slice::from_ref(&entry.data));
        let labels = Labels::load(ctx, api);
        Ok(Some(build_result(api, ctx, &self.platform, &labels, &entry.data, 100, &posters)))
    }

    fn on_manifest_tool(
        &mut self,
        ctx: &Context,
        api: &WoxApi,
        handler: &str,
        option: InvokePluginToolHandlerOption,
    ) -> InvokePluginToolHandlerResult {
        let args = &option.arguments;
        let output = match handler {
            "search" => {
                let text = match args.get("text").and_then(Value::as_str) {
                    Some(t) => t,
                    None => return tool_error(ImdbError::InvalidArguments),
                };
                let kind = match args.get("type") {
                    None => "all",
                    Some(v) => match v.as_str() {
                        Some(s) => s,
                        None => return tool_error(ImdbError::InvalidArguments),
                    },
                };
                let page = match args.get("page") {
                    None => 1,
                    Some(v) => match v.as_i64() {
                        Some(p) => p,
                        None => return tool_error(ImdbError::InvalidArguments),
                    },
                };
                search_titles(ctx, api, text, kind, page)
                    .map(|r| json!({ "titles": r.titles, "total": r.total }))
            }
            "details" => match args.get("id").and_then(Value::as_str) {
                Some(id) => title_details(ctx, api, id).map(|t| json!({ "title": t })),
                None => Err(ImdbError::InvalidArguments),
            },
            _ => {
                return InvokePluginToolHandlerResult::err(
                    "TOOL_NOT_FOUND",
                    format!("unhandled manifest tool handler: {handler}"),
                )
            }
        };
        match output {
            Ok(Value::Object(map)) => InvokePluginToolHandlerResult::ok(map),
            Ok(_) => tool_error(ImdbError::InvalidData),
            Err(err) => tool_error(err),
        }
    }
}

export_wox_plugin!(ImdbPlugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids_and_paths() {
        assert!(is_imdb_id("tt0111161"));
        assert!(is_imdb_id("tt1234567890"));
        assert!(!is_imdb_id("tt123456"));
        assert!(!is_imdb_id("nm0111161"));
        assert!(tmdb_path_valid("movie/278"));
        assert!(tmdb_path_valid("tv/1396/season/1/episode/2"));
        assert!(!tmdb_path_valid("movie/abc"));
        assert!(!tmdb_path_valid("person/1"));
        assert!(record_id_valid("tmdb:tv/1396"));
        assert!(!record_id_valid("tmdb:tv/"));
    }

    #[test]
    fn parses_imdb_urls() {
        assert_eq!(parse_imdb_input("tt0111161").as_deref(), Some("tt0111161"));
        assert_eq!(
            parse_imdb_input("https://www.imdb.com/title/tt0111161/?ref_=x").as_deref(),
            Some("tt0111161")
        );
        assert_eq!(parse_imdb_input("https://m.imdb.com/title/tt0111161").as_deref(), Some("tt0111161"));
        assert_eq!(parse_imdb_input("http://www.imdb.com/title/tt0111161/"), None);
        assert_eq!(parse_imdb_input("https://example.com/title/tt0111161/"), None);
        assert_eq!(parse_imdb_input("https://www.imdb.com/title/tt0111161x/"), None);
        assert_eq!(parse_imdb_input("the matrix"), None);
    }

    #[test]
    fn builds_requests_for_key_and_token() {
        let key = "0123456789abcdef0123456789ABCDEF";
        let req = build_tmdb_request("search/multi", "en-US", &[("query", "a b".to_string())], key);
        assert!(req.bearer.is_none());
        assert_eq!(
            req.url,
            format!("https://api.themoviedb.org/3/search/multi?language=en-US&query=a%20b&api_key={key}")
        );
        let req = build_tmdb_request("movie/1", "zh-CN", &[], "Bearer eyJhbGciOi.token");
        assert_eq!(req.bearer.as_deref(), Some("eyJhbGciOi.token"));
        assert!(!req.url.contains("api_key"));
    }

    #[test]
    fn classifies_statuses() {
        assert_eq!(classify_status(200), Ok(true));
        assert_eq!(classify_status(404), Ok(false));
        assert_eq!(classify_status(401), Err(ImdbError::InvalidKey));
        assert_eq!(classify_status(429), Err(ImdbError::Quota));
        assert_eq!(classify_status(500), Err(ImdbError::Network));
    }

    #[test]
    fn normalizes_search_item() {
        let item = json!({"id": 278, "title": "The Shawshank Redemption", "release_date": "1994-09-23",
            "poster_path": "/abc.jpg", "vote_average": 8.7061, "vote_count": 100});
        let t = tmdb_record(&item, "movie", false, None).unwrap();
        assert_eq!(t.year, "1994");
        assert_eq!(t.kind, "movie");
        assert_eq!(t.tmdb_path, "movie/278");
        assert_eq!(t.poster, "https://image.tmdb.org/t/p/w185/abc.jpg");
        assert_eq!(t.tmdb_rating.as_deref(), Some("8.7"));
        assert!(t.plot.is_none());
        assert_eq!(identity(&t), "tmdb:movie/278");
        assert_eq!(tmdb_record(&json!({"id": 0, "title": "x"}), "movie", false, None).unwrap_err(), ImdbError::InvalidData);
    }

    #[test]
    fn normalizes_full_details() {
        let data = json!({"id": 1396, "name": "Breaking Bad", "first_air_date": "2008-01-20", "number_of_seasons": 5,
            "episode_run_time": [45, 47], "overview": "Teacher.", "vote_count": 0, "vote_average": 9.0,
            "genres": [{"name": "Drama"}, {"name": "Crime"}, {"name": "Drama"}],
            "credits": {"cast": [{"name": "Bryan Cranston"}], "crew": [{"name": "Vince Gilligan", "job": "Director", "department": "Directing"},
                {"name": "Peter Gould", "job": "Writer", "department": "Writing"}]},
            "external_ids": {"imdb_id": "tt0903747"}, "poster_path": "bad path"});
        let t = tmdb_record(&data, "tv", true, None).unwrap();
        assert_eq!(t.kind, "series");
        assert_eq!(t.imdb_id.as_deref(), Some("tt0903747"));
        assert_eq!(identity(&t), "tt0903747");
        assert_eq!(t.genre.as_deref(), Some("Drama, Crime"));
        assert_eq!(t.director.as_deref(), Some("Vince Gilligan"));
        assert_eq!(t.writer.as_deref(), Some("Peter Gould"));
        assert_eq!(t.runtime.as_deref(), Some("45 min, 47 min"));
        assert_eq!(t.total_seasons.as_deref(), Some("5"));
        assert_eq!(t.poster, "N/A");
        assert!(t.tmdb_rating.is_none());
        let ep = tmdb_record(&json!({"id": 5, "name": "Pilot"}), "tv", true, Some("tv/1396/season/1/episode/1")).unwrap();
        assert_eq!(ep.kind, "episode");
    }

    #[test]
    fn renders_rating_svg() {
        let (width, svg) = rating_svg("8.7").unwrap();
        assert_eq!(width, 24 + 8 + 4 + 8);
        assert!(svg.contains("translate(24 1)"));
        assert!(svg.contains("var(--wox-theme-icon-color)"));
        assert!(rating_svg("10.0").is_some());
        assert!(rating_svg("11").is_none());
        assert!(rating_svg("N/A").is_none());
        let tail = rating_tail("7.25", "TMDB").unwrap();
        assert_eq!(tail.tooltip, "TMDB: 7.2");
    }

    #[test]
    fn renders_preview_markdown() {
        let labels = Labels {
            plot: "Plot".into(),
            tmdb_rating: "TMDB rating".into(),
            genre: "Genre".into(),
            source: "Data and posters: TMDB.".into(),
            ..Default::default()
        };
        let t = Title {
            title: "A_B".into(),
            year: "2000".into(),
            imdb_id: Some("tt0111161".into()),
            tmdb_path: "movie/1".into(),
            tmdb_rating: Some("8.0".into()),
            genre: Some("Drama".into()),
            plot: Some("Hello *world*".into()),
            ..Default::default()
        };
        let md = preview_markdown(&t, &labels);
        assert!(md.starts_with("# A\\_B (2000)"));
        assert!(md.contains("**TMDB rating:** 8.0  "));
        assert!(md.contains("## Plot\n\nHello \\*world\\*"));
        assert!(md.contains("[IMDb](https://www.imdb.com/title/tt0111161/)"));
        assert!(md.contains("[TMDB](https://www.themoviedb.org/movie/1)"));
        assert!(md.ends_with("Data and posters: TMDB."));
    }

    #[test]
    fn extracts_query_text_from_hint() {
        use wox_plugin::{QueryHint, QueryHintElement};
        let mut q = Query { search: " fallback ".into(), ..Default::default() };
        assert_eq!(extract_query_text(&q), "fallback");
        let mut el = QueryHintElement::default();
        el.id = "title".into();
        el.kind = "argument".into();
        el.value = " Heat ".into();
        q.query_hint = Some(QueryHint::new(vec![el]));
        assert_eq!(extract_query_text(&q), "Heat");
    }

    #[test]
    fn builds_refinements_with_hotkeys() {
        let r = build_refinements("darwin");
        assert_eq!(r[0].hotkey, "cmd+t");
        assert_eq!(r[1].hotkey, "cmd+p");
        assert_eq!(r[1].options.len(), 100);
        assert_eq!(build_refinements("windows")[0].hotkey, "ctrl+t");
    }

    #[test]
    fn title_round_trips_with_original_field_names() {
        let t = Title {
            title: "X".into(),
            tmdb_path: "movie/1".into(),
            sources: vec!["TMDB".into()],
            ..Default::default()
        };
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(v["Title"], "X");
        assert_eq!(v["tmdbPath"], "movie/1");
        assert!(v.get("imdbID").is_none());
        let back: Title = serde_json::from_value(v).unwrap();
        assert_eq!(back.sources, vec!["TMDB"]);
    }

    #[test]
    fn hashes_are_stable() {
        assert_eq!(fnv_hex("a"), fnv_hex("a"));
        assert_ne!(fnv_hex("a"), fnv_hex("b"));
        assert_eq!(fnv_hex("").len(), 16);
    }
}
