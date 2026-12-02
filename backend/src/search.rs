use crate::{AppResult, db, model};
use reqwest::{Client, Url};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, env, fs, path::Path, time::Duration};
use tokio::time;

const RESULTS_PER_SEARCH: usize = 5;
const TEXT_LIMIT: usize = 6000;
const DESC_LIMIT: usize = 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchQuery {
    query: String,
    #[serde(default)]
    domains: Vec<String>,
}

#[derive(Deserialize)]
struct Candidate {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct SearchResults {
    results: Vec<Candidate>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Decision {
    Keep,
    Skip,
    Review,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assessment {
    decision: Decision,
    title: String,
    company: String,
    location: String,
    description: String,
    posted_on: Option<String>,
    score: u8,
}

pub async fn run(path: &Path) -> AppResult<()> {
    let contents = fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/searches.json"))
        .map_err(|error| format!("Could not read searches.json: {error}"))?;
    let searches: Vec<SearchQuery> = serde_json::from_slice(&contents)
        .map_err(|error| format!("Invalid searches.json: {error}"))?;
    if searches.is_empty() || searches.iter().any(|search| search.query.trim().is_empty()) {
        return Err("searches.json must contain at least one search and no blank queries".into());
    }
    let prompt = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/job-prompt.txt"))
        .map_err(|error| format!("Could not read job-prompt.txt: {error}"))?;
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("job-prompt.txt is empty".into());
    }
    let mut model = model::Model::start()?;
    let outcome = tokio::select! {
        result = async {
            model::wait_ready(&model.client, &model.url).await?;
            println!("Qwen3.5-4B is ready");
            collect(path, &model.client, &model.url, &searches, prompt).await
        } => result,
        status = model.child.wait() => Err(format!("Model process stopped: {status:?}").into()),
    };
    if let Err(error) = model.child.kill().await {
        eprintln!("Model cleanup: {error}");
    }
    outcome
}

async fn collect(
    path: &Path,
    model: &Client,
    model_url: &str,
    searches: &[SearchQuery],
    prompt: &str,
) -> AppResult<()> {
    let mut connection = db::open(path)?;
    let day: String =
        connection.query_row("SELECT date('now', 'localtime')", [], |row| row.get(0))?;
    let http = Client::builder().timeout(Duration::from_secs(60)).build()?;
    let endpoint = env::var("JOB_SEARCH_MCP_URL")
        .unwrap_or_else(|_| "https://mcp.exa.ai/mcp?tools=web_search_advanced_exa".into());
    let mut config = StreamableHttpClientTransportConfig::with_uri(endpoint);
    config.auth_header = env::var("JOB_SEARCH_MCP_KEY")
        .ok()
        .map(|key| format!("Bearer {key}"));
    config.max_concurrent_requests = 1;
    config.max_json_response_size = 512 * 1024;
    config.max_sse_event_size = 512 * 1024;
    let transport = StreamableHttpClientTransport::with_client(http, config);
    let mcp = time::timeout(
        Duration::from_secs(60),
        ClientConfig::default().serve(transport),
    )
    .await??;
    connection.execute(
        "DELETE FROM checked_listings WHERE checked_on < date('now', 'localtime', '-7 days')",
        [],
    )?;
    let mut seen = HashSet::new();
    {
        let mut statement =
            connection.prepare("SELECT url FROM jobs UNION SELECT url FROM checked_listings")?;
        for url in statement.query_map([], |row| row.get::<_, String>(0))? {
            if let Some(url) = canonical_url(&url?) {
                seen.insert(url);
            }
        }
    }
    let mut checked = 0;
    let mut added = 0;
    let mut invalid = 0;
    println!("Searching for jobs through MCP");
    for search in searches {
        let query = search.query.trim();
        let mut arguments = json!({
            "query": format!("As of {day}. {query}"), "type": "auto",
            "numResults": RESULTS_PER_SEARCH, "textMaxCharacters": TEXT_LIMIT,
            "maxAgeHours": 24, "userLocation": "US",
        });
        if !search.domains.is_empty() {
            arguments["includeDomains"] = json!(search.domains);
        }
        let request = CallToolRequestParams::new("web_search_advanced_exa")
            .with_arguments(arguments.as_object().expect("search arguments").clone());
        let result = time::timeout(Duration::from_secs(60), mcp.call_tool(request)).await??;
        if result.is_error == Some(true) {
            return Err("Search MCP returned an error".into());
        }
        // Exa advanced search returns JSON in a text block on older MCP versions
        let payload = if let Some(value) = result
            .structured_content
            .filter(|value| value.get("results").is_some())
        {
            value
        } else {
            let text = result
                .content
                .iter()
                .filter_map(|block| block.as_text())
                .map(|block| block.text.as_str())
                .collect::<String>();
            serde_json::from_str(&text).map_err(|_| "Search MCP did not return listing JSON")?
        };
        let results: SearchResults = serde_json::from_value(payload)?;
        for candidate in results.results.into_iter().take(RESULTS_PER_SEARCH) {
            let Some(url) = canonical_url(&candidate.url) else {
                continue;
            };
            if candidate.text.trim().is_empty()
                || !first_pass(&candidate.title, &url)
                || !seen.insert(url.clone())
            {
                continue;
            }
            let assessment = match assess(model, model_url, &candidate, &day, prompt).await {
                Ok(assessment) => assessment,
                Err(error) if error.is::<reqwest::Error>() => return Err(error),
                Err(error) => {
                    invalid += 1;
                    eprintln!("Skipped {url}: {error}");
                    continue;
                }
            };
            checked += 1;
            let transaction = connection.transaction()?;
            if !matches!(assessment.decision, Decision::Skip) {
                let job = db::JobInput {
                    title: assessment.title,
                    company: assessment.company,
                    location: assessment.location,
                    url: url.clone(),
                    status: "opportunity".into(),
                    notes: String::new(),
                    applied_on: String::new(),
                };
                added += db::import_job(
                    &transaction,
                    &job,
                    &assessment.description,
                    assessment.posted_on.as_deref().map(str::trim),
                    100 - i64::from(assessment.score),
                )? as usize;
            }
            transaction.execute(
                "INSERT OR REPLACE INTO checked_listings (url) VALUES (?1)",
                [&url],
            )?;
            transaction.commit()?;
        }
    }
    mcp.cancel().await?;
    println!("Job search finished: {checked} checked, {added} added, {invalid} invalid responses");
    if checked == 0 && invalid > 0 {
        return Err("No valid model responses. See the skipped-listing errors above".into());
    }
    Ok(())
}

fn canonical_url(raw: &str) -> Option<String> {
    if raw.len() > 2048 || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return None;
    }
    match host
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
        .ok()
    {
        Some(std::net::IpAddr::V4(ip))
            if ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() =>
        {
            return None;
        }
        Some(std::net::IpAddr::V6(ip))
            if ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_unspecified() =>
        {
            return None;
        }
        _ => {}
    }
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| {
            !key.starts_with("utm_")
                && !matches!(key.as_ref(), "gclid" | "fbclid" | "trk" | "trackingId")
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_fragment(None);
    url.set_query(None);
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs);
    }
    let url: String = url.into();
    (url.len() <= 2048).then_some(url)
}

fn first_pass(title: &str, url: &str) -> bool {
    let title = title.to_lowercase();
    let senior = [
        "senior software",
        "senior developer",
        "senior engineer",
        "senior data scientist",
        "principal engineer",
        "principal software",
        "staff software engineer",
        "director of engineering",
    ]
    .iter()
    .any(|prefix| title.starts_with(prefix));
    !((senior && !title.contains("intern"))
        || url.contains("/jobs/search")
        || url.contains("/jobs/collections"))
}

async fn assess(
    client: &Client,
    model_url: &str,
    listing: &Candidate,
    day: &str,
    prompt: &str,
) -> AppResult<Assessment> {
    let schema = json!({
        "type": "object", "additionalProperties": false,
        "required": ["decision", "title", "company", "location", "description", "posted_on", "score"],
        "properties": {
            "decision": {"type": "string", "enum": ["keep", "skip", "review"]},
            "title": {"type": "string", "minLength": 1, "maxLength": 160},
            "company": {"type": "string", "minLength": 1, "maxLength": 120},
            "location": {"type": "string", "maxLength": 160},
            "description": {"type": "string", "maxLength": DESC_LIMIT},
            "posted_on": {"type": "string", "maxLength": 10},
            "score": {"type": "integer", "minimum": 0, "maximum": 100},
        }
    });
    let response: Value = client.post(format!("{model_url}/v1/chat/completions"))
        .json(&json!({
            "model": "job-search", "stream": false, "temperature": 0.2, "max_tokens": 512,
            "response_format": {"type": "json_schema", "json_schema": {"name": "job_match", "schema": schema}},
            "messages": [
                {"role": "system", "content": prompt},
                {"role": "user", "content": json!({
                    "today": day.to_string(), "url": listing.url,
                    "title": listing.title.chars().take(300).collect::<String>(),
                    "text": listing.text.chars().take(TEXT_LIMIT).collect::<String>()
                }).to_string()}
            ]
        })).send().await?.error_for_status()?.json().await?;
    if response["choices"][0]["finish_reason"] != "stop" {
        return Err("Model did not finish its JSON response".into());
    }
    let content = response["choices"][0]["message"]["content"]
        .as_str()
        .ok_or("Model returned no content")?;
    let mut assessment: Assessment = serde_json::from_str(content)?;
    for field in [
        &mut assessment.title,
        &mut assessment.company,
        &mut assessment.location,
        &mut assessment.description,
    ] {
        *field = field.trim().to_owned();
    }
    // A rejected listing is not saved so its descriptive fields do not need database validation
    if matches!(assessment.decision, Decision::Skip) {
        return Ok(assessment);
    }
    for (name, value, limit) in [
        ("title", &assessment.title, 160),
        ("company", &assessment.company, 120),
        ("location", &assessment.location, 160),
        ("description", &assessment.description, DESC_LIMIT),
    ] {
        let length = value.chars().count();
        if length > limit {
            return Err(format!("Model {name} has {length} characters, maximum {limit}").into());
        }
        if length == 0 && matches!(name, "title" | "company") {
            return Err(format!("Model {name} is empty").into());
        }
    }
    if assessment.score > 100 {
        return Err(format!("Model score {} is above 100", assessment.score).into());
    }
    Ok(assessment)
}
