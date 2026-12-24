//! DTOs of the blog BC.
//!
//! These are the projections that the use cases hand to the pages and the
//! crawler endpoints. Plain data, no logic.

use serde::{Deserialize, Serialize};

use crate::domain::model::{BlogPost, BlogPostSummary};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlogPostDTO {
    pub post_id: String,
    pub title: String,
    pub slug: String,
    pub content: String,
    pub summary: String,
    pub author: String,
    pub tags: Vec<String>,
    pub status: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub published_at: Option<i64>,
}

impl From<BlogPost> for BlogPostDTO {
    fn from(post: BlogPost) -> Self {
        Self {
            post_id: post.post_id,
            title: post.title,
            slug: post.slug,
            content: post.content,
            summary: post.summary,
            author: post.author,
            tags: post.tags,
            status: post.status.as_str().to_string(),
            created_at: post.created_at,
            updated_at: post.updated_at,
            published_at: post.published_at,
        }
    }
}

/// Markdown projection: what `/blog/<slug>.md` serves.
///
/// Deliberately separate from [`BlogPostDTO`] — a page has no use for the raw
/// source, so it does not carry it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostMarkdownDTO {
    pub title: String,
    pub slug: String,
    pub content_md: String,
    pub status: String,
    pub updated_at: i64,
}

impl From<BlogPost> for PostMarkdownDTO {
    fn from(post: BlogPost) -> Self {
        Self {
            title: post.title,
            slug: post.slug,
            content_md: post.content_md,
            status: post.status.as_str().to_string(),
            updated_at: post.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlogPostSummaryDTO {
    pub post_id: String,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub author: String,
    pub tags: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub published_at: Option<i64>,
}

impl From<BlogPostSummary> for BlogPostSummaryDTO {
    fn from(summary: BlogPostSummary) -> Self {
        Self {
            post_id: summary.post_id,
            title: summary.title,
            slug: summary.slug,
            summary: summary.summary,
            author: summary.author,
            tags: summary.tags,
            created_at: summary.created_at,
            updated_at: summary.updated_at,
            published_at: summary.published_at,
        }
    }
}
