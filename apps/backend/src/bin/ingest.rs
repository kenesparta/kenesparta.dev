//! Ingest CLI: content/posts/*.md → HTML → upsert into Postgres by slug.
//!
//! Reuses the exact same composition as the server (pool + migrations), so it
//! also bootstraps an empty database. The web app never writes; this bin is
//! the only write path.
//!
//! Usage: `ingest [content-dir] [--prune]` (default: `content/posts`), with
//! the database chosen by the environment (`Configuration::from_env`):
//! `DATABASE_URL` for the local Postgres, or `DSQL_ENDPOINT` / `DSQL_USER` /
//! `DSQL_SCHEMA` for production's Aurora DSQL. `--prune`
//! deletes every DB post whose slug has no matching `.md` file, so the database
//! mirrors the content dir exactly. It applies pending migrations first: it is
//! the only migrator. Typically run via `make blog/ingest` (local, sops
//! exec-env) or `make blog/publish` (production, IAM — no secret at all).

use std::io;
use std::path::{Path, PathBuf};

use backend::configuration::Configuration;
use backend::{composition, migrations};
use bc_blog::application::use_cases::{UpsertPostCommand, UseCaseError};
use bc_blog::domain::model::is_valid_slug;
use pulldown_cmark::{Options, Parser, html};
use serde::Deserialize;
use utc_time::DateTime;

/// TOML frontmatter between `+++` fences (Zola-style).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frontmatter {
    title: String,
    summary: String,
    /// RFC 3339, e.g. "2026-07-21T00:00:00Z". Becomes created_at (first
    /// ingest) and published_at (when status = "published").
    date: String,
    #[serde(default = "default_author")]
    author: String,
    #[serde(default)]
    tags: Vec<String>,
    /// Defaults to draft: nothing goes public by omission.
    #[serde(default)]
    status: Status,
    /// Defaults to the file stem. Set it explicitly to rename the file
    /// without breaking the URL (the slug is the upsert key).
    slug: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    #[default]
    Draft,
    Published,
}

fn default_author() -> String {
    "Ken Esparta".to_string()
}

/// Splits `+++\n<toml>\n+++` from the markdown body.
fn split_frontmatter(raw: &str) -> Result<(&str, &str), String> {
    let rest = raw
        .strip_prefix("+++")
        .ok_or("file must start with a `+++` frontmatter fence")?;
    let end = rest
        .find("\n+++")
        .ok_or("unclosed `+++` frontmatter fence")?;
    let body = rest[end + 4..].trim_start_matches('\n');
    Ok((&rest[..end], body))
}

fn render_markdown(markdown: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES | Options::ENABLE_STRIKETHROUGH;
    let mut out = String::with_capacity(markdown.len() * 2);
    html::push_html(&mut out, Parser::new_ext(markdown, options));
    out
}

fn parse_post(path: &Path) -> Result<UpsertPostCommand, Box<dyn std::error::Error>> {
    let raw = std::fs::read_to_string(path)?;
    let (front, body) = split_frontmatter(&raw)?;
    let fm: Frontmatter = toml::from_str(front)?;
    let date = DateTime::parse_from_rfc3339(&fm.date)
        .map_err(|e| format!("invalid `date` (want RFC 3339): {e}"))?
        .timestamp();
    let slug = match fm.slug {
        Some(slug) => slug,
        None => path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("file name is not valid UTF-8")?
            .to_string(),
    };
    if !is_valid_slug(&slug) {
        return Err(UseCaseError::InvalidSlug.into());
    }

    Ok(UpsertPostCommand {
        title: fm.title,
        slug,
        content_html: render_markdown(body),
        // The body verbatim, minus the frontmatter: `/blog/<slug>.md` serves
        // it back to agents, so it stays the authored source, not a round-trip.
        content_md: body.to_string(),
        summary: fm.summary,
        author: fm.author,
        tags: fm.tags,
        published: matches!(fm.status, Status::Published),
        date,
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    backend::telemetry::init();

    let mut dir = "content/posts".to_string();
    let mut prune = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--prune" => prune = true,
            flag if flag.starts_with('-') => {
                return Err(format!(
                    "unknown flag `{flag}` (usage: ingest [content-dir] [--prune])"
                )
                .into());
            }
            path => dir = path.to_string(),
        }
    }

    let entries =
        std::fs::read_dir(&dir).map_err(|e| format!("cannot read content dir `{dir}`: {e}"))?;
    // Read and check every post before the database is even selected: a mistake
    // in one file must not leave the others published (SEC-045).
    let posts = read_posts(&dir, entries.map(|entry| entry.map(|e| e.path())))?;
    store(&dir, prune, posts).await
}

/// Reads and checks every post. It never looks at the database configuration,
/// so its tests cannot write anywhere, whatever the environment holds.
fn read_posts(
    dir: &str,
    entries: impl IntoIterator<Item = io::Result<PathBuf>>,
) -> Result<Vec<UpsertPostCommand>, Box<dyn std::error::Error>> {
    // A partial inventory cannot establish that a post is absent (SEC-034).
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| format!("cannot enumerate content dir `{dir}`: {e}"))?;
        if path.extension().is_some_and(|ext| ext == "md") {
            paths.push(path);
        }
    }
    paths.sort();

    let mut posts: Vec<UpsertPostCommand> = Vec::with_capacity(paths.len());
    for path in &paths {
        let post = parse_post(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Two files with one slug would overwrite each other in silence.
        if let Some(first) = posts.iter().position(|other| other.slug == post.slug) {
            return Err(format!(
                "{} and {} both use the slug `{}`",
                paths[first].display(),
                path.display(),
                post.slug
            )
            .into());
        }
        posts.push(post);
    }
    Ok(posts)
}

/// Applies the pending migrations and writes the posts.
async fn store(
    dir: &str,
    prune: bool,
    posts: Vec<UpsertPostCommand>,
) -> Result<(), Box<dyn std::error::Error>> {
    let config = Configuration::from_env()?;
    let database = composition::connect(&config.database).await?;
    // The only migrator (backend::migrations): the web server never runs them.
    migrations::run(&database.pool).await?;
    tracing::info!("migrations applied");
    let container = composition::wire(database.pool);

    if posts.is_empty() {
        // An empty content dir still migrates, which bootstraps a new database.
        // It deliberately skips --prune: an empty (or mistyped) dir must never
        // wipe the whole table.
        tracing::warn!(dir = %dir, "no .md files — nothing to do");
        return Ok(());
    }

    let mut slugs = Vec::with_capacity(posts.len());
    for post in posts {
        let slug = post.slug.clone();
        container
            .blog
            .upsert
            .execute(post)
            .await
            .map_err(|e| format!("{slug}: {e}"))?;
        tracing::info!(slug = %slug, "upserted");
        slugs.push(slug);
    }

    if prune {
        let pruned = container.blog.prune.execute(&slugs).await?;
        for slug in &pruned {
            tracing::info!(slug = %slug, "pruned");
        }
        tracing::info!(upserted = slugs.len(), pruned = pruned.len(), "done");
    } else {
        tracing::info!(upserted = slugs.len(), "done");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Reads `files` (name, extra frontmatter) and returns the slugs or the error.
    fn read(files: &[(&str, &str)]) -> Result<Vec<String>, String> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ingest-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temporary directory");
        for (name, front) in files {
            let post = format!("+++\ntitle = \"T\"\nsummary = \"S\"\n{front}\n+++\n\nBody\n");
            std::fs::write(dir.join(name), post).expect("post");
        }
        let entries = files.iter().map(|(name, _)| Ok(dir.join(name)));
        let posts = read_posts("posts", entries);
        std::fs::remove_dir_all(&dir).expect("clean up");
        match posts {
            Ok(posts) => Ok(posts.into_iter().map(|post| post.slug).collect()),
            Err(error) => Err(error.to_string()),
        }
    }

    const DATE: &str = "date = \"2026-01-01T00:00:00Z\"";

    // SEC-045: every post is checked before the first one is written.
    #[test]
    fn a_malformed_post_aborts_before_database_work() {
        let error = read(&[("a.md", DATE), ("b.md", "date = \"not-a-date\"")]).unwrap_err();
        assert!(error.contains("b.md") && error.contains("date"), "{error}");

        let error = read(&[("a.md", DATE), ("Not A Slug.md", DATE)]).unwrap_err();
        assert!(
            error.contains("Not A Slug.md") && error.contains("slug"),
            "{error}"
        );
    }

    #[test]
    fn a_repeated_slug_aborts_before_database_work() {
        let copy = format!("{DATE}\nslug = \"a\"");
        let error = read(&[("a.md", DATE), ("b.md", &copy)]).unwrap_err();
        assert!(
            error.contains("a.md") && error.contains("b.md") && error.contains("`a`"),
            "{error}"
        );
    }

    #[test]
    fn valid_posts_are_read_in_order_and_other_files_are_not() {
        let slugs = read(&[("b.md", DATE), ("a.md", DATE), ("notes.txt", DATE)]);
        assert_eq!(slugs.unwrap(), ["a", "b"]);
    }

    #[test]
    fn partial_inventory_aborts_before_database_work() {
        let entries = [
            Ok(PathBuf::from("first.md")),
            Err(io::Error::other("directory read failed")),
        ];
        let error = read_posts("posts", entries).expect_err("partial inventory must abort ingest");
        assert_eq!(
            error.to_string(),
            "cannot enumerate content dir `posts`: directory read failed"
        );
    }
}
