use rusqlite::{Connection, OptionalExtension, Result, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

#[derive(Serialize)]
pub struct Job {
    id: i64,
    title: String,
    company: String,
    location: String,
    url: String,
    status: String,
    notes: String,
    added_on: String,
    applied_on: Option<String>,
    description: String,
    posted_on: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobInput {
    pub title: String,
    pub company: String,
    #[serde(default)]
    pub location: String,
    pub url: String,
    pub status: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub applied_on: String,
}

#[derive(Serialize)]
pub struct Counts {
    opportunities: i64,
    applied: i64,
    dismissed: i64,
    replies: i64,
    offers: i64,
    response_rate: i64,
}

#[derive(Serialize)]
pub struct JobList {
    jobs: Vec<Job>,
    counts: Counts,
}

pub fn open(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    Ok(connection)
}

pub fn initialize(path: &Path) -> Result<()> {
    let mut connection = open(path)?;
    connection.execute_batch(include_str!("../schema.sql"))?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (column, statement) in [
        (
            "description",
            "ALTER TABLE jobs ADD COLUMN description TEXT NOT NULL DEFAULT ''",
        ),
        ("posted_on", "ALTER TABLE jobs ADD COLUMN posted_on TEXT"),
    ] {
        let exists = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('jobs') WHERE name = ?1)",
            [column],
            |row| row.get::<_, bool>(0),
        )?;
        if !exists {
            transaction.execute(statement, [])?;
        }
    }
    transaction.commit()
}

pub fn claim_scheduled_search(connection: &Connection) -> Result<bool> {
    let day: Option<String> = connection
        .query_row(
            "SELECT date('now', 'localtime')
             WHERE strftime('%H:%M', 'now', 'localtime') = '06:30'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(day) = day else {
        return Ok(false);
    };
    // Claim the date before starting the search so a restart cannot run it twice.
    let added = connection.execute(
        "INSERT INTO scheduled_searches (run_on) VALUES (?1)
         ON CONFLICT (run_on) DO NOTHING",
        [day],
    )?;
    Ok(added == 1)
}

pub fn list_jobs(connection: &mut Connection, view: &str) -> Result<JobList> {
    // Read the rows and counts together so they agree if another worker writes
    let transaction = connection.transaction()?;
    let mut counts = transaction.query_row(
        "SELECT
            count(*) FILTER (WHERE status = 'opportunity'),
            count(*) FILTER (WHERE status NOT IN ('opportunity', 'dismissed')),
            count(*) FILTER (WHERE status = 'dismissed'),
            count(*) FILTER (WHERE status IN ('replied', 'interview', 'offer', 'rejected')),
            count(*) FILTER (WHERE status = 'offer')
         FROM jobs",
        [],
        |row| {
            Ok(Counts {
                opportunities: row.get(0)?,
                applied: row.get(1)?,
                dismissed: row.get(2)?,
                replies: row.get(3)?,
                offers: row.get(4)?,
                response_rate: 0,
            })
        },
    )?;
    // Calculate for this response without storing it in SQLite
    if counts.applied > 0 {
        counts.response_rate = (counts.replies * 100 + counts.applied / 2) / counts.applied;
    }

    let jobs = {
        let mut statement = transaction.prepare(
            "SELECT id, title, company, location, url, status,
                    notes, added_on, applied_on, description, posted_on
             FROM jobs
             WHERE ?1 = 'all'
                OR (?1 = 'opportunities' AND status = 'opportunity')
                OR (?1 = 'applied' AND status NOT IN ('opportunity', 'dismissed'))
                OR (?1 = 'dismissed' AND status = 'dismissed')
             ORDER BY
                CASE WHEN status = 'opportunity' THEN rank END IS NULL,
                CASE WHEN status = 'opportunity' THEN rank END,
                id DESC",
        )?;
        let rows = statement.query_map([view], |row| {
            Ok(Job {
                id: row.get(0)?,
                title: row.get(1)?,
                company: row.get(2)?,
                location: row.get(3)?,
                url: row.get(4)?,
                status: row.get(5)?,
                notes: row.get(6)?,
                added_on: row.get(7)?,
                applied_on: row.get(8)?,
                description: row.get(9)?,
                posted_on: row.get(10)?,
            })
        })?;
        rows.collect::<Result<Vec<_>>>()?
    };
    transaction.commit()?;
    Ok(JobList { jobs, counts })
}

pub fn insert(connection: &Connection, job: &JobInput) -> Result<i64> {
    connection.execute(
        "INSERT INTO jobs (title, company, location, url, status, notes, applied_on)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6,
            CASE WHEN ?5 IN ('opportunity', 'dismissed') THEN NULL
                 ELSE coalesce(nullif(?7, ''), date('now', 'localtime')) END)",
        params![
            job.title,
            job.company,
            job.location,
            job.url,
            job.status,
            job.notes,
            job.applied_on
        ],
    )?;
    Ok(connection.last_insert_rowid())
}

pub fn update(connection: &Connection, id: i64, job: &JobInput) -> Result<bool> {
    let changed = connection.execute(
        "UPDATE jobs SET title = ?1, company = ?2, location = ?3, url = ?4,
            status = ?5, notes = ?6,
            applied_on = CASE WHEN ?5 IN ('opportunity', 'dismissed') THEN NULL
                ELSE coalesce(nullif(?7, ''), applied_on, date('now', 'localtime')) END
         WHERE id = ?8",
        params![
            job.title,
            job.company,
            job.location,
            job.url,
            job.status,
            job.notes,
            job.applied_on,
            id
        ],
    )?;
    Ok(changed > 0)
}

pub fn delete(connection: &Connection, id: i64) -> Result<bool> {
    Ok(connection.execute("DELETE FROM jobs WHERE id = ?1", [id])? > 0)
}

pub fn import_job(
    connection: &Connection,
    job: &JobInput,
    description: &str,
    posted_on: Option<&str>,
    rank: i64,
) -> Result<bool> {
    // Collection only inserts new postings and never changes application history
    Ok(connection.execute(
        "INSERT INTO jobs (title, company, location, url, description, posted_on, rank)
         SELECT ?1, ?2, ?3, ?4, ?5,
             CASE WHEN length(?6) = 10 AND date(?6, '+0 days') = ?6
                  AND ?6 <= date('now', 'localtime') THEN ?6 END,
             ?7
         WHERE NOT EXISTS (SELECT 1 FROM jobs WHERE url = ?4)",
        params![
            job.title,
            job.company,
            job.location,
            job.url,
            description,
            posted_on,
            rank
        ],
    )? > 0)
}
