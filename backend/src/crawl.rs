use crate::{AppResult, search::candidate_title};
use reqwest::{StatusCode, Url, blocking::Client};
use scraper::{Html, Node};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::HashSet,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Greenhouse,
    Lever,
}

use Source::{Greenhouse, Lever};

#[derive(Deserialize)]
struct Board {
    source: Source,
    slug: String,
    company: String,
}

#[derive(Deserialize)]
struct BoardsFile {
    board: Vec<Board>,
}

fn boards_path() -> PathBuf {
    env::var_os("JOB_SEARCH_BOARDS")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("boards.toml"))
}

fn load_boards() -> AppResult<Vec<Board>> {
    let path = boards_path();
    let parsed: BoardsFile = toml::from_str(&fs::read_to_string(&path)?)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if parsed.board.is_empty() {
        return Err(format!("{} lists no boards", path.display()).into());
    }
    Ok(parsed.board)
}

pub struct Listing {
    pub title: String,
    pub company: String,
    pub location: String,
    pub country: Option<String>,
    pub commitment: String,
    pub url: String,
    pub description: String,
    pub posted_on: Option<chrono::NaiveDate>,
}

#[derive(Deserialize)]
struct GreenhouseBoard {
    jobs: Vec<GreenhouseJob>,
}

#[derive(Deserialize)]
struct GreenhouseJob {
    id: u64,
    internal_job_id: Option<u64>,
    title: String,
    absolute_url: String,
    location: GreenhouseLocation,
    first_published: Option<String>,
    #[serde(default)]
    content: String,
    #[serde(default)]
    offices: Vec<GreenhouseOffice>,
    #[serde(default)]
    metadata: Option<Vec<GreenhouseMetadata>>,
}

#[derive(Deserialize)]
struct GreenhouseLocation {
    name: String,
}

#[derive(Deserialize)]
struct GreenhouseOffice {
    location: Option<String>,
}

#[derive(Deserialize)]
struct GreenhouseMetadata {
    name: String,
    value: serde_json::Value,
}

impl GreenhouseJob {
    fn commitment(&self) -> &str {
        self.metadata
            .iter()
            .flatten()
            .find(|field| {
                matches!(
                    field.name.to_ascii_lowercase().as_str(),
                    "employment type" | "job type" | "commitment"
                )
            })
            .and_then(|field| field.value.as_str())
            .unwrap_or("")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeverJob {
    id: String,
    text: String,
    hosted_url: String,
    country: Option<String>,
    categories: LeverCategories,
    #[serde(default)]
    description_plain: String,
    #[serde(default)]
    additional_plain: String,
    #[serde(default)]
    lists: Vec<LeverSection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeverCategories {
    #[serde(default)]
    location: String,
    #[serde(default)]
    all_locations: Vec<String>,
    #[serde(default)]
    commitment: String,
}

#[derive(Deserialize)]
struct LeverSection {
    text: String,
    content: String,
}

pub fn collect(
    http: &Client,
    seen: &mut HashSet<String>,
    stopping: &AtomicBool,
) -> AppResult<Vec<Listing>> {
    let boards = load_boards()?;
    let mut listings = Vec::new();
    let mut boards_read = 0;
    for board in &boards {
        if stopping.load(Ordering::Relaxed) {
            break;
        }
        let result = match board.source {
            Greenhouse => greenhouse(
                http,
                &board.slug,
                &board.company,
                seen,
                stopping,
                &mut listings,
            ),
            Lever => lever(
                http,
                &board.slug,
                &board.company,
                seen,
                stopping,
                &mut listings,
            ),
        };
        match result {
            Ok(()) => boards_read += 1,
            Err(error) => eprintln!("Job board {}: {error}", board.company),
        }
    }
    if boards_read == 0 && !stopping.load(Ordering::Relaxed) {
        return Err("Could not read any employer job board".into());
    }
    println!(
        "Read {boards_read} employer boards, verified {} new postings",
        listings.len()
    );
    Ok(listings)
}

fn greenhouse(
    http: &Client,
    slug: &str,
    company: &str,
    seen: &mut HashSet<String>,
    stopping: &AtomicBool,
    listings: &mut Vec<Listing>,
) -> AppResult<()> {
    let endpoint = format!("https://boards-api.greenhouse.io/v1/boards/{slug}/jobs");
    let board: GreenhouseBoard = get(http, &endpoint)?.ok_or("Board is missing")?;
    for job in board.jobs {
        if stopping.load(Ordering::Relaxed) {
            break;
        }
        if job.internal_job_id.is_none()
            || !candidate_title(&job.title, job.commitment())
            || url_key(&job.absolute_url).is_none_or(|key| seen.contains(&key))
        {
            continue;
        }
        let detail: GreenhouseJob = match get(http, &format!("{endpoint}/{}", job.id)) {
            Ok(Some(detail)) => detail,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("Job posting {company}/{}: {error}", job.id);
                continue;
            }
        };
        if detail.id != job.id || detail.internal_job_id.is_none() {
            continue;
        }
        let commitment = if detail.commitment().is_empty() {
            job.commitment()
        } else {
            detail.commitment()
        }
        .to_owned();
        let location = if detail.location.name.trim().is_empty() {
            detail
                .offices
                .into_iter()
                .filter_map(|office| office.location)
                .collect::<Vec<_>>()
                .join("; ")
        } else {
            detail.location.name
        };
        add(
            listings,
            seen,
            Listing {
                title: detail.title,
                company: company.to_owned(),
                location,
                country: None,
                commitment,
                url: detail.absolute_url,
                description: html_text(&detail.content),
                posted_on: detail.first_published.as_deref().and_then(|stamp| {
                    chrono::DateTime::parse_from_rfc3339(stamp)
                        .ok()
                        .map(|date| date.date_naive())
                }),
            },
        );
    }
    Ok(())
}

fn lever(
    http: &Client,
    slug: &str,
    company: &str,
    seen: &mut HashSet<String>,
    stopping: &AtomicBool,
    listings: &mut Vec<Listing>,
) -> AppResult<()> {
    let endpoint = format!("https://api.lever.co/v0/postings/{slug}");
    let jobs: Vec<LeverJob> =
        get(http, &format!("{endpoint}?mode=json"))?.ok_or("Board is missing")?;
    for job in jobs {
        if stopping.load(Ordering::Relaxed) {
            break;
        }
        if !candidate_title(&job.text, &job.categories.commitment)
            || url_key(&job.hosted_url).is_none_or(|key| seen.contains(&key))
            || job.id.len() != 36
            || !job
                .id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        {
            continue;
        }
        let detail: LeverJob = match get(http, &format!("{endpoint}/{}?mode=json", job.id)) {
            Ok(Some(detail)) => detail,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("Job posting {company}/{}: {error}", job.id);
                continue;
            }
        };
        if detail.id != job.id {
            continue;
        }
        let mut description = detail.description_plain;
        for section in detail.lists {
            description.push_str(&format!(
                "\n{}\n{}",
                section.text,
                html_text(&section.content)
            ));
        }
        description.push('\n');
        description.push_str(&detail.additional_plain);
        add(
            listings,
            seen,
            Listing {
                title: detail.text,
                company: company.to_owned(),
                location: if detail.categories.all_locations.is_empty() {
                    detail.categories.location
                } else {
                    detail.categories.all_locations.join("; ")
                },
                country: detail.country,
                commitment: detail.categories.commitment,
                url: detail.hosted_url,
                description,
                posted_on: None,
            },
        );
    }
    Ok(())
}

fn get<T: DeserializeOwned>(http: &Client, url: &str) -> AppResult<Option<T>> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let response = http.get(url).send()?;
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::GONE) {
        return Ok(None);
    }
    let mut data = Vec::new();
    response
        .error_for_status()?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err("Job board response exceeded 16 MiB".into());
    }
    Ok(Some(serde_json::from_slice(&data)?))
}

fn add(listings: &mut Vec<Listing>, seen: &mut HashSet<String>, mut listing: Listing) {
    let Some(url) = canonical_url(&listing.url) else {
        return;
    };
    listing.title = clean_line(&listing.title);
    listing.location = clean_line(&listing.location);
    if !listing.title.is_empty()
        && !listing.description.trim().is_empty()
        && seen.insert(url_key(url.as_str()).expect("validated URL"))
    {
        listing.url = url.into();
        listings.push(listing);
    }
}

fn canonical_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > 2048
    {
        return None;
    }
    let mut pairs = url
        .query_pairs()
        .filter(|(key, _)| {
            !key.starts_with("utm_")
                && !matches!(
                    key.as_ref(),
                    "gclid" | "fbclid" | "trk" | "trackingId" | "gh_src" | "lever-source"
                )
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    pairs.sort_unstable();
    url.set_fragment(None);
    url.set_query(None);
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs);
    }
    Some(url)
}

pub fn url_key(raw: &str) -> Option<String> {
    let url = canonical_url(raw)?;
    let greenhouse_id = url
        .query_pairs()
        .find(|(key, _)| key == "gh_jid")
        .map(|(_, id)| id.into_owned())
        .or_else(|| {
            let hosted = matches!(
                url.host_str(),
                Some("boards.greenhouse.io" | "job-boards.greenhouse.io")
            );
            let (path, id) = url.path().trim_end_matches('/').rsplit_once('/')?;
            (hosted && path.ends_with("/jobs")).then(|| id.to_owned())
        });
    if let Some(id) = greenhouse_id.filter(|id| id.parse::<u64>().is_ok()) {
        return Some(format!("greenhouse:{id}"));
    }
    Some(url.into())
}

fn clean_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn html_text(html: &str) -> String {
    let decoded;
    let html = if html.trim_start().starts_with("&lt;") {
        decoded = Html::parse_fragment(html)
            .root_element()
            .text()
            .collect::<String>();
        &decoded
    } else {
        html
    };
    let document = Html::parse_fragment(html);
    let mut text = String::new();
    for node in document.root_element().descendants() {
        match node.value() {
            Node::Element(element) if matches!(
                element.name(), "p" | "div" | "li" | "br" | "h1" | "h2" | "h3" | "h4" | "tr"
            ) => text.push('\n'),
            Node::Text(value) if !node.ancestors().any(|ancestor| {
                matches!(ancestor.value(), Node::Element(element) if matches!(element.name(), "script" | "style"))
            }) => text.push_str(value),
            _ => {}
        }
    }
    text.lines()
        .map(clean_line)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
