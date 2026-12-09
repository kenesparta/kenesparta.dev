//! PostgreSQL adapter for the blog BC (implements the `BlogRepository` port).
//!
//! Maps between the Postgres schema (uuid, timestamptz, text[]) and the
//! runtime-agnostic domain model (String ids, Unix-seconds i64).

use async_trait::async_trait;
use bc_blog::domain::model::{BlogPost, PostStatus};
use bc_blog::domain::repository::{BlogRepository, RepositoryError};
use sqlx::PgPool;
use sqlx::types::Json;
use utc_time::DateTime;
use uuid::Uuid;

use super::timestamptz::Timestamptz;

#[derive(sqlx::FromRow)]
struct BlogPostRow {
    post_id: Uuid,
    title: String,
    slug: String,
    content: String,
    content_md: String,
    summary: String,
    author: String,
    /// jsonb since the move to Aurora DSQL, which stores no array columns
    /// (personal-infra G51).
    tags: Json<Vec<String>>,
    status: String,
    created_at: Timestamptz,
    updated_at: Timestamptz,
    published_at: Option<Timestamptz>,
}

impl From<BlogPostRow> for BlogPost {
    fn from(row: BlogPostRow) -> Self {
        Self {
            post_id: row.post_id.to_string(),
            status: match row.status.as_str() {
                "published" => PostStatus::Published,
                _ => PostStatus::Draft,
            },
            created_at: row.created_at.0.timestamp(),
            updated_at: row.updated_at.0.timestamp(),
            published_at: row.published_at.map(|t| t.0.timestamp()),
            title: row.title,
            slug: row.slug,
            content: row.content,
            content_md: row.content_md,
            summary: row.summary,
            author: row.author,
            tags: row.tags.0,
        }
    }
}

fn infra(err: sqlx::Error) -> RepositoryError {
    RepositoryError::Infrastructure(err.to_string())
}

fn to_timestamptz(secs: i64) -> Result<Timestamptz, RepositoryError> {
    DateTime::from_timestamp(secs, 0)
        .map(Timestamptz)
        .ok_or_else(|| RepositoryError::Infrastructure(format!("timestamp out of range: {secs}")))
}

pub struct PostgresBlogRepository {
    pool: PgPool,
}

impl PostgresBlogRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl BlogRepository for PostgresBlogRepository {
    async fn list_published(&self, limit: i32) -> Result<Vec<BlogPost>, RepositoryError> {
        let rows: Vec<BlogPostRow> = sqlx::query_as(
            "SELECT post_id, title, slug, content, content_md, summary, author, \
             tags, status, created_at, updated_at, published_at \
             FROM blog_posts \
             WHERE status = 'published' \
             ORDER BY created_at DESC \
             LIMIT $1",
        )
        .bind(i64::from(limit.max(0)))
        .fetch_all(&self.pool)
        .await
        .map_err(infra)?;

        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn find_by_slug(&self, slug: &str) -> Result<Option<BlogPost>, RepositoryError> {
        let row: Option<BlogPostRow> = sqlx::query_as(
            "SELECT post_id, title, slug, content, content_md, summary, author, \
             tags, status, created_at, updated_at, published_at \
             FROM blog_posts \
             WHERE slug = $1",
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(infra)?;

        Ok(row.map(Into::into))
    }

    async fn find_by_id(&self, post_id: &str) -> Result<Option<BlogPost>, RepositoryError> {
        // A malformed uuid cannot match any row: "not found", not an error.
        let Ok(id) = Uuid::parse_str(post_id) else {
            return Ok(None);
        };

        let row: Option<BlogPostRow> = sqlx::query_as(
            "SELECT post_id, title, slug, content, content_md, summary, author, \
             tags, status, created_at, updated_at, published_at \
             FROM blog_posts \
             WHERE post_id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(infra)?;

        Ok(row.map(Into::into))
    }

    async fn upsert(&self, post: &BlogPost) -> Result<(), RepositoryError> {
        let post_id = Uuid::parse_str(&post.post_id)
            .map_err(|e| RepositoryError::Infrastructure(format!("invalid post_id: {e}")))?;
        let published_at = post.published_at.map(to_timestamptz).transpose()?;

        // post_id and created_at are intentionally NOT updated on conflict:
        // ids and URLs stay stable across re-ingests.
        sqlx::query(
            "INSERT INTO blog_posts \
               (post_id, title, slug, content, content_md, summary, author, tags, status, \
                created_at, updated_at, published_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
             ON CONFLICT (slug) DO UPDATE SET \
               title = EXCLUDED.title, \
               content = EXCLUDED.content, \
               content_md = EXCLUDED.content_md, \
               summary = EXCLUDED.summary, \
               author = EXCLUDED.author, \
               tags = EXCLUDED.tags, \
               status = EXCLUDED.status, \
               updated_at = EXCLUDED.updated_at, \
               published_at = EXCLUDED.published_at",
        )
        .bind(post_id)
        .bind(&post.title)
        .bind(&post.slug)
        .bind(&post.content)
        .bind(&post.content_md)
        .bind(&post.summary)
        .bind(&post.author)
        .bind(Json(&post.tags))
        .bind(post.status.as_str())
        .bind(to_timestamptz(post.created_at)?)
        .bind(to_timestamptz(post.updated_at)?)
        .bind(published_at)
        .execute(&self.pool)
        .await
        .map_err(infra)?;

        Ok(())
    }

    async fn delete_not_in(&self, keep: &[String]) -> Result<Vec<String>, RepositoryError> {
        let rows: Vec<(String,)> =
            sqlx::query_as("DELETE FROM blog_posts WHERE slug <> ALL($1) RETURNING slug")
                .bind(keep)
                .fetch_all(&self.pool)
                .await
                .map_err(infra)?;

        Ok(rows.into_iter().map(|(slug,)| slug).collect())
    }
}
