use sqlx::SqlitePool;

use super::models::{Board, PostDetail, PostSummary};

pub async fn list_boards(pool: &SqlitePool) -> sqlx::Result<Vec<Board>> {
    sqlx::query_as::<_, Board>("SELECT id, name, description FROM boards ORDER BY id")
        .fetch_all(pool)
        .await
}

pub async fn list_post_summaries(
    pool: &SqlitePool,
    board_id: i64,
) -> sqlx::Result<Vec<PostSummary>> {
    sqlx::query_as::<_, PostSummary>(
        "SELECT posts.id AS id, posts.subject AS subject, users.username AS author,
                posts.created_at AS created_at
         FROM posts JOIN users ON users.id = posts.author_id
         WHERE posts.board_id = ?
         ORDER BY posts.id",
    )
    .bind(board_id)
    .fetch_all(pool)
    .await
}

pub async fn get_post_detail(
    pool: &SqlitePool,
    board_id: i64,
    post_id: i64,
) -> sqlx::Result<Option<PostDetail>> {
    sqlx::query_as::<_, PostDetail>(
        "SELECT posts.subject AS subject, posts.body AS body, users.username AS author,
                posts.created_at AS created_at
         FROM posts JOIN users ON users.id = posts.author_id
         WHERE posts.id = ? AND posts.board_id = ?",
    )
    .bind(post_id)
    .bind(board_id)
    .fetch_optional(pool)
    .await
}

pub async fn create_post(
    pool: &SqlitePool,
    board_id: i64,
    author_id: i64,
    subject: &str,
    body: &str,
) -> sqlx::Result<i64> {
    let row: (i64,) = sqlx::query_as(
        "INSERT INTO posts (board_id, author_id, subject, body) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(board_id)
    .bind(author_id)
    .bind(subject)
    .bind(body)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}
