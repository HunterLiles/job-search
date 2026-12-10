use crate::{
    AppResult,
    crawl::{self, Listing},
    db,
    model::{Flan, MiniLm, duty_excerpt},
};
use chrono::NaiveDate;
use regex::Regex;
use reqwest::blocking::Client;
use rusqlite::{Connection, TransactionBehavior};
use std::{
    collections::HashSet,
    path::Path,
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const DAILY_LIMIT: usize = 30;
const GRADUATION_YEAR: &str = "2028";
const GRADUATION_TERM: &str = "spring";
const PROFILES: &[&str] = &[
    "Computer graphics, rendering engines, shaders, real-time 3D, Vulkan, GPU programming and C++.",
    "Systems programming, Rust, C++, compilers, operating systems, robotics and performance engineering.",
    "Software engineering, computer science, frontend and backend development, APIs, and engineering internships.",
    "Applied mathematics, statistics, scientific computing, data science, data engineering and undergraduate research.",
];

static INTERNSHIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:interns?|internships?|co[- ]?ops?|cooperative education)\b").unwrap()
});
static PART_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:part[- ]time|work[- ]study)\b").unwrap());
static TOPIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:software|computer science|computer engineering|computer vision|programming|programmer|developer|graphics|rendering|game engine|robotics|machine learning|deep learning|artificial intelligence|AI|data (?:scien\w+|engineer\w*|analy\w+)|statistic\w*|math(?:s|ematics|ematical)?|cybersecurity|security engineer|scientific computing|quant(?:itative)?|compilers?)\b").unwrap()
});
static PREFERRED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:graphics|rendering|shader\w*|vulkan|rust|systems programming|compilers?|game engine|applied math)\b|\bC\+\+").unwrap()
});
static OTHER_FIELDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:marketing|sales|legal|recruiting|human resources|talent acquisition|accounting|public relations|product design(?:er)?|service design(?:er)?)\b").unwrap()
});
static GRADUATION_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bgrad(?:uation)? year:\s*(?:(spring|summer|fall|winter)\s+)?(\d{4})\s*[)\]]")
        .unwrap()
});
static UNDERGRAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:undergrad(?:uate)?s?|bachelor|baccalaureate|b[.]?s[.]?c?)\b").unwrap()
});
static GRADUATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:ph[.]?d|doctor(?:al|ate)|master'?s?|m[.]?s[.]?c?|mba|graduate(?:[- ]level| (?:students?|program|degree)))\b").unwrap()
});
static ENROLLMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:enrolled|enrollment|pursuing|in pursuit of|working toward\w*|students? only|current (?:college |university )?students?)\b").unwrap()
});
static STUDENT_PROGRAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:students?|degree|bachelor|colleges?|universit(?:y|ies)|academic program)\b",
    )
    .unwrap()
});
static COMPLETED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:(?:completed|earned|hold|have|possess)\s+(?:(?:an?|your)\s+)?(?:bachelor'?s?|undergraduate|four[- ]year|college|university)\s+degree|(?:bachelor'?s?|undergraduate|four[- ]year|college|university)\s+degree(?:\s+in\s+[^.!?]{1,75})?\s+(?:is\s+)?required)\b").unwrap()
});
static CLEARANCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:active|current|existing)\b[^.!?]{0,55}\bclearance\b|\b(?:must|require[sd]?)\b[^.!?]{0,30}\b(?:hold|possess|have)\b[^.!?]{0,55}\bclearance\b").unwrap()
});
static US_LOCATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:united states|u\.s\.a?\.?|usa|alabama|alaska|arizona|arkansas|california|colorado|connecticut|delaware|florida|hawaii|idaho|illinois|indiana|iowa|kansas|kentucky|louisiana|maine|maryland|massachusetts|michigan|minnesota|mississippi|missouri|montana|nebraska|nevada|new hampshire|new jersey|new mexico|new york|north carolina|north dakota|ohio|oklahoma|oregon|pennsylvania|rhode island|south carolina|south dakota|tennessee|texas|utah|vermont|virginia|wisconsin|wyoming|washington|seattle|san francisco|los angeles|silicon valley|boston|chicago)\b",
        r"|(?-i:\b(?:US|AL|AK|AZ|AR|CA|CO|CT|DE|DC|FL|GA|HI|ID|IL|IN|IA|KS|KY|LA|ME|MD|MA|MI|MN|MS|MO|MT|NE|NV|NH|NJ|NM|NY|NC|ND|OH|OK|OR|PA|RI|SC|SD|TN|TX|UT|VT|VA|WA|WV|WI|WY))\b"
    )).unwrap()
});
static NON_US_LOCATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:canada|vancouver|toronto|montreal|québec|quebec|ottawa|waterloo|ontario|united kingdom|england|london|europe|germany|france|paris|ireland|dublin|netherlands|amsterdam|lisbon|portugal|denmark|sweden|poland|switzerland|india|bengaluru|bangalore|hyderabad|australia|singapore|japan|tokyo|china|beijing|taiwan|israel|brazil|mexico)\b").unwrap()
});
static REMOTE_US: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:must (?:be based|be located|reside)|remote work|work remotely|this role is based)\s+(?:anywhere\s+)?(?:in|within|from)\s+(?:the\s+)?(?:united states|u\.s|usa|US)\b").unwrap()
});
static CLOSED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:no longer accepting applications|applications (?:are |have )?(?:now )?closed|posting (?:is |has )?(?:closed|expired)|position (?:has been|is) filled)\b").unwrap()
});
static DEADLINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:apply by|applications? (?:deadline|close|due)(?: (?:is|on))?)\s*:?\s*(\d{4}-\d{2}-\d{2}|\d{1,2}/\d{1,2}/\d{4}|[a-z]+\s+\d{1,2},?\s+\d{4})\b").unwrap()
});

#[derive(Clone, Copy, PartialEq)]
enum Employment {
    Internship,
    PartTime,
}

fn employment(title: &str, commitment: &str) -> Option<Employment> {
    if INTERNSHIP.is_match(title) || INTERNSHIP.is_match(commitment) {
        Some(Employment::Internship)
    } else if PART_TIME.is_match(title) || PART_TIME.is_match(commitment) {
        Some(Employment::PartTime)
    } else {
        None
    }
}

pub fn candidate_title(title: &str, commitment: &str) -> bool {
    employment(title, commitment).is_some()
        && (!GRADUATE.is_match(title) || UNDERGRAD.is_match(title))
        && (!OTHER_FIELDS.is_match(title) || relevant_title(title))
        && GRADUATION_LABEL.captures(title).is_none_or(|date| {
            &date[2] == GRADUATION_YEAR
                && date
                    .get(1)
                    .is_none_or(|term| term.as_str().eq_ignore_ascii_case(GRADUATION_TERM))
        })
}

fn relevant_title(title: &str) -> bool {
    TOPIC.is_match(title) || PREFERRED.is_match(title)
}

pub fn run(path: &Path, stopping: &AtomicBool) -> AppResult<usize> {
    let mut connection = db::open(path)?;
    let today: String =
        connection.query_row("SELECT date('now', 'localtime')", [], |row| row.get(0))?;
    let today = NaiveDate::parse_from_str(&today, "%Y-%m-%d")?;
    let http = Client::builder()
        .user_agent("job-search/0.1 (personal job tracker)")
        .timeout(Duration::from_secs(20))
        .https_only(true)
        .build()?;
    let mut seen = known_urls(&connection)?;
    let listings = crawl::collect(&http, &mut seen, stopping)?;
    let mut candidates = listings
        .into_iter()
        .filter_map(|listing| rule_score(&listing, today).map(|score| Ranked { listing, score }))
        .collect::<Vec<_>>();
    if candidates.is_empty() || stopping.load(Ordering::Relaxed) {
        println!("Job search finished without new eligible postings");
        return Ok(0);
    }

    println!("Ranking {} eligible postings on CPU", candidates.len());
    {
        let mini = MiniLm::load(&http, stopping)?;
        let profiles = PROFILES
            .iter()
            .map(|profile| mini.embed(profile))
            .collect::<AppResult<Vec<_>>>()?;
        for candidate in &mut candidates {
            if stopping.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let listing = &candidate.listing;
            let text = format!("{}\n{}", listing.title, listing.description);
            let embedding = mini.embed(&text)?;
            let similarity = profiles
                .iter()
                .map(|profile| {
                    embedding
                        .iter()
                        .zip(profile)
                        .map(|(left, right)| left * right)
                        .sum::<f32>()
                })
                .fold(0.0, f32::max);
            candidate.score += 50.0 * similarity.clamp(0.0, 1.0);
        }
    }
    rank(&mut candidates);
    candidates.truncate(DAILY_LIMIT);

    let mut descriptions = Vec::with_capacity(candidates.len());
    {
        let mut flan = Flan::load(&http, stopping)?;
        for candidate in &mut candidates {
            if stopping.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let listing = &candidate.listing;
            candidate.score += flan.specialization_score(&listing.title, &listing.description)?;
            let summary = flan.describe(&listing.title, &listing.description)?;
            descriptions.push((candidate, summary));
        }
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut seen = known_urls(&transaction)?;
    let mut added = 0;
    for (candidate, description) in descriptions {
        let listing = &candidate.listing;
        if !crawl::url_key(&listing.url).is_some_and(|key| seen.insert(key)) {
            continue;
        }
        let job = db::JobInput {
            title: listing.title.chars().take(160).collect(),
            company: listing.company.clone(),
            location: display_location(&listing.location),
            url: listing.url.clone(),
            status: "opportunity".into(),
            notes: String::new(),
            applied_on: String::new(),
        };
        let posted = listing.posted_on.map(|date| date.to_string());
        added += usize::from(db::import_job(
            &transaction,
            &job,
            &description,
            posted.as_deref(),
            (100.0 - candidate.score).round() as i64,
        )?);
    }
    transaction.commit()?;
    println!("Job search finished: {added} postings added");
    Ok(added)
}

fn known_urls(connection: &Connection) -> AppResult<HashSet<String>> {
    let mut statement = connection.prepare("SELECT url FROM jobs")?;
    let mut known = HashSet::new();
    for url in statement.query_map([], |row| row.get::<_, String>(0))? {
        if let Some(key) = crawl::url_key(&url?) {
            known.insert(key);
        }
    }
    Ok(known)
}

fn display_location(location: &str) -> String {
    if location.chars().count() <= 160 {
        return location.to_owned();
    }
    let prefix: String = location.chars().take(157).collect();
    let visible = prefix
        .rsplit_once(';')
        .map_or(prefix.as_str(), |(first, _)| first);
    format!("{visible}…")
}

struct Ranked {
    listing: Listing,
    score: f32,
}

fn rank(candidates: &mut [Ranked]) {
    candidates.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left.listing.url.cmp(&right.listing.url))
    });
}

fn rule_score(listing: &Listing, today: NaiveDate) -> Option<f32> {
    let kind = employment(&listing.title, &listing.commitment)?;
    let title = &listing.title;
    let description = listing.description.replace('’', "'");
    let domestic = listing.location.split([';', '|', '/']).any(|location| {
        US_LOCATION.is_match(location)
            && !NON_US_LOCATION.is_match(&location.to_ascii_lowercase().replace("new mexico", ""))
    });
    let in_us = listing.country.as_deref() == Some("US")
        || (listing.country.is_none() && domestic)
        || (listing.country.is_none()
            && (listing.location.is_empty()
                || listing.location.to_ascii_lowercase().contains("remote"))
            && !NON_US_LOCATION.is_match(&listing.location)
            && REMOTE_US.is_match(&description));
    if !in_us
        || CLOSED.is_match(&description)
        || !candidate_title(title, &listing.commitment)
        || expired(&description, today)
    {
        return None;
    }

    let mut student = false;
    let mut undergraduate_student = false;
    let mut technical_duty = false;
    for line in description.lines().flat_map(|line| line.split(". ")) {
        let lower = line.to_ascii_lowercase();
        let undergraduate = UNDERGRAD.is_match(line);
        let enrolling = ENROLLMENT.is_match(line);
        let can_obtain = lower.contains("obtain");
        let preferred = lower.contains("preferred") || lower.contains("nice to have");
        if (CLEARANCE.is_match(line) && !can_obtain && !preferred)
            || (COMPLETED.is_match(line)
                && !enrolling
                && !preferred
                && !lower.contains("or equivalent"))
            || (GRADUATE.is_match(line)
                && (enrolling || lower.contains("required") || lower.contains("must have"))
                && !undergraduate
                && !preferred)
        {
            return None;
        }
        undergraduate_student |=
            undergraduate && enrolling || lower.contains("undergraduate student");
        student |= enrolling && STUDENT_PROGRAM.is_match(line);
        technical_duty |= duty_excerpt(line) && relevant_title(line);
    }
    if kind == Employment::PartTime && !student && !undergraduate_student {
        return None;
    }
    let topical = relevant_title(title);
    if !topical && !technical_duty {
        return None;
    }
    let topic = if topical { 18.0 } else { 8.0 };
    let preferred = if PREFERRED.is_match(title) || PREFERRED.is_match(&description) {
        7.0
    } else {
        0.0
    };
    let undergraduate = if undergraduate_student { 10.0 } else { 0.0 };
    let recent = listing
        .posted_on
        .filter(|date| *date <= today)
        .map_or(0.0, |date| {
            let days_old = (today - date).num_days().min(30);
            10.0 * (1.0 - days_old as f32 / 30.0)
        });
    Some(topic + preferred + undergraduate + recent)
}

fn expired(description: &str, today: NaiveDate) -> bool {
    DEADLINE.captures_iter(description).any(|captures| {
        let date = &captures[1];
        [
            "%Y-%m-%d",
            "%m/%d/%Y",
            "%B %d, %Y",
            "%B %d %Y",
            "%b %d, %Y",
            "%b %d %Y",
        ]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(date, format).ok())
        .is_some_and(|deadline| deadline < today)
    })
}
