use sqlx::SqlitePool;

use crate::auth;
use crate::db::boards;
use crate::db::models::User;
use crate::db::users;
use crate::terminal::{self, GREEN, RED, RESET, YELLOW};

const MIN_USERNAME_LEN: usize = 3;
const MAX_USERNAME_LEN: usize = 20;
const MIN_PASSWORD_LEN: usize = 4;

enum State {
    AwaitUsername,
    AwaitRegisterUsername,
    AwaitNewPassword {
        username: String,
    },
    AwaitNewPasswordConfirm {
        username: String,
        password: String,
    },
    AwaitPassword {
        username: String,
    },
    MainMenu,
    BoardList,
    BoardView {
        board_id: i64,
    },
    ComposeSubject {
        board_id: i64,
    },
    ComposeBody {
        board_id: i64,
        subject: String,
        body: String,
    },
    Goodbye,
}

/// Per-connection BBS state machine. The SSH transport layer (`crate::ssh`) feeds it
/// complete lines and writes back whatever bytes `handle_line` returns; this struct
/// has no knowledge of sockets, PTYs, or echoing.
pub struct BbsSession {
    pool: SqlitePool,
    state: State,
    user: Option<User>,
    pub closing: bool,
}

impl BbsSession {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            state: State::AwaitUsername,
            user: None,
            closing: false,
        }
    }

    pub fn welcome(&self) -> Vec<u8> {
        format!("{}Username (or NEW to register): ", terminal::banner()).into_bytes()
    }

    /// True while the current prompt expects a password, so the transport layer
    /// can mask typed characters instead of echoing them.
    pub fn is_password_state(&self) -> bool {
        matches!(
            self.state,
            State::AwaitNewPassword { .. }
                | State::AwaitNewPasswordConfirm { .. }
                | State::AwaitPassword { .. }
        )
    }

    pub async fn handle_line(&mut self, line: &str) -> Vec<u8> {
        let line = line.trim();
        match std::mem::replace(&mut self.state, State::AwaitUsername) {
            State::AwaitUsername => self.on_await_username(line).await,
            State::AwaitRegisterUsername => self.on_await_register_username(line).await,
            State::AwaitNewPassword { username } => self.on_await_new_password(username, line),
            State::AwaitNewPasswordConfirm { username, password } => {
                self.on_await_new_password_confirm(username, password, line)
                    .await
            }
            State::AwaitPassword { username } => self.on_await_password(username, line).await,
            State::MainMenu => self.on_main_menu(line).await,
            State::BoardList => self.on_board_list(line).await,
            State::BoardView { board_id } => self.on_board_view(board_id, line).await,
            State::ComposeSubject { board_id } => self.on_compose_subject(board_id, line),
            State::ComposeBody {
                board_id,
                subject,
                body,
            } => self.on_compose_body(board_id, subject, body, line).await,
            State::Goodbye => {
                self.closing = true;
                Vec::new()
            }
        }
    }

    async fn on_await_username(&mut self, line: &str) -> Vec<u8> {
        if line.eq_ignore_ascii_case("new") {
            self.state = State::AwaitRegisterUsername;
            return b"\r\nChoose a username: ".to_vec();
        }
        if line.is_empty() {
            self.state = State::AwaitUsername;
            return b"\r\nUsername (or NEW to register): ".to_vec();
        }
        match users::find_user_by_username(&self.pool, line).await {
            Ok(Some(_)) => {
                self.state = State::AwaitPassword {
                    username: line.to_string(),
                };
                b"\r\nPassword: ".to_vec()
            }
            Ok(None) => {
                self.state = State::AwaitUsername;
                format!(
                    "\r\n{RED}No such user.{RESET} Type NEW to register.\r\nUsername (or NEW to register): "
                )
                .into_bytes()
            }
            Err(e) => {
                tracing::error!("db error looking up user: {e}");
                self.state = State::AwaitUsername;
                b"\r\nInternal error, please try again.\r\nUsername (or NEW to register): ".to_vec()
            }
        }
    }

    async fn on_await_register_username(&mut self, line: &str) -> Vec<u8> {
        if let Some(msg) = validate_username(line) {
            self.state = State::AwaitRegisterUsername;
            return format!("\r\n{RED}{msg}{RESET}\r\nChoose a username: ").into_bytes();
        }
        match users::find_user_by_username(&self.pool, line).await {
            Ok(Some(_)) => {
                self.state = State::AwaitRegisterUsername;
                format!("\r\n{RED}That username is taken.{RESET}\r\nChoose a username: ")
                    .into_bytes()
            }
            Ok(None) => {
                self.state = State::AwaitNewPassword {
                    username: line.to_string(),
                };
                b"\r\nChoose a password: ".to_vec()
            }
            Err(e) => {
                tracing::error!("db error checking username: {e}");
                self.state = State::AwaitRegisterUsername;
                b"\r\nInternal error, please try again.\r\nChoose a username: ".to_vec()
            }
        }
    }

    fn on_await_new_password(&mut self, username: String, line: &str) -> Vec<u8> {
        if line.len() < MIN_PASSWORD_LEN {
            self.state = State::AwaitNewPassword { username };
            return format!(
                "\r\n{RED}Password must be at least {MIN_PASSWORD_LEN} characters.{RESET}\r\nChoose a password: "
            )
            .into_bytes();
        }
        self.state = State::AwaitNewPasswordConfirm {
            username,
            password: line.to_string(),
        };
        b"\r\nConfirm password: ".to_vec()
    }

    async fn on_await_new_password_confirm(
        &mut self,
        username: String,
        password: String,
        line: &str,
    ) -> Vec<u8> {
        if line != password {
            self.state = State::AwaitNewPassword { username };
            return format!("\r\n{RED}Passwords didn't match.{RESET}\r\nChoose a password: ")
                .into_bytes();
        }
        let hash = match auth::hash_password(&password) {
            Ok(h) => h,
            Err(e) => {
                tracing::error!("failed to hash password: {e}");
                self.state = State::AwaitUsername;
                return b"\r\nInternal error, please try again.\r\nUsername (or NEW to register): "
                    .to_vec();
            }
        };
        match users::create_user(&self.pool, &username, &hash).await {
            Ok(user) => {
                self.user = Some(user);
                self.state = State::MainMenu;
                format!(
                    "\r\n{GREEN}Account created. Welcome, {username}!{RESET}\r\n{}",
                    self.render_main_menu()
                )
                .into_bytes()
            }
            Err(e) => {
                tracing::error!("failed to create user: {e}");
                self.state = State::AwaitUsername;
                b"\r\nInternal error, please try again.\r\nUsername (or NEW to register): ".to_vec()
            }
        }
    }

    async fn on_await_password(&mut self, username: String, line: &str) -> Vec<u8> {
        match users::find_user_by_username(&self.pool, &username).await {
            Ok(Some(user)) if auth::verify_password(line, &user.password_hash) => {
                self.user = Some(user);
                self.state = State::MainMenu;
                format!(
                    "\r\n{GREEN}Welcome back, {username}!{RESET}\r\n{}",
                    self.render_main_menu()
                )
                .into_bytes()
            }
            Ok(_) => {
                self.state = State::AwaitUsername;
                format!("\r\n{RED}Invalid password.{RESET}\r\nUsername (or NEW to register): ")
                    .into_bytes()
            }
            Err(e) => {
                tracing::error!("db error during login: {e}");
                self.state = State::AwaitUsername;
                b"\r\nInternal error, please try again.\r\nUsername (or NEW to register): ".to_vec()
            }
        }
    }

    async fn on_main_menu(&mut self, line: &str) -> Vec<u8> {
        match line.to_ascii_lowercase().as_str() {
            "m" => {
                self.state = State::BoardList;
                self.render_board_list().await
            }
            "l" => {
                self.state = State::Goodbye;
                self.closing = true;
                format!("\r\n{YELLOW}Thanks for visiting RUST-BBS. Goodbye!{RESET}\r\n")
                    .into_bytes()
            }
            _ => {
                self.state = State::MainMenu;
                format!(
                    "\r\n{RED}Unknown command.{RESET}\r\n{}",
                    self.render_main_menu()
                )
                .into_bytes()
            }
        }
    }

    async fn render_board_list(&self) -> Vec<u8> {
        match boards::list_boards(&self.pool).await {
            Ok(list) => {
                let mut out = format!("\r\n{YELLOW}=== Message Boards ==={RESET}\r\n");
                for (i, board) in list.iter().enumerate() {
                    out.push_str(&format!(
                        "  {}. {} - {}\r\n",
                        i + 1,
                        board.name,
                        board.description
                    ));
                }
                out.push_str("\r\nEnter a board number, or [B] to go back.\r\n> ");
                out.into_bytes()
            }
            Err(e) => {
                tracing::error!("db error listing boards: {e}");
                b"\r\nInternal error.\r\n> ".to_vec()
            }
        }
    }

    async fn on_board_list(&mut self, line: &str) -> Vec<u8> {
        if line.eq_ignore_ascii_case("b") {
            self.state = State::MainMenu;
            return format!("\r\n{}", self.render_main_menu()).into_bytes();
        }
        let list = match boards::list_boards(&self.pool).await {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("db error listing boards: {e}");
                self.state = State::BoardList;
                return b"\r\nInternal error.\r\n> ".to_vec();
            }
        };
        match line
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| list.get(i))
        {
            Some(board) => {
                let board_id = board.id;
                self.state = State::BoardView { board_id };
                self.render_board_view(board_id).await
            }
            None => {
                self.state = State::BoardList;
                let mut out = format!("\r\n{RED}Invalid selection.{RESET}").into_bytes();
                out.extend(self.render_board_list().await);
                out
            }
        }
    }

    async fn render_board_view(&self, board_id: i64) -> Vec<u8> {
        match boards::list_post_summaries(&self.pool, board_id).await {
            Ok(posts) => {
                let mut out = format!("\r\n{YELLOW}=== Posts ==={RESET}\r\n");
                if posts.is_empty() {
                    out.push_str("  (no posts yet)\r\n");
                } else {
                    for (i, post) in posts.iter().enumerate() {
                        out.push_str(&format!(
                            "  {}. {}  (by {}, {})\r\n",
                            i + 1,
                            post.subject,
                            post.author,
                            post.created_at
                        ));
                    }
                }
                out.push_str("\r\n[R]<num> read, [P]ost new, [B]ack\r\n> ");
                out.into_bytes()
            }
            Err(e) => {
                tracing::error!("db error listing posts: {e}");
                b"\r\nInternal error.\r\n> ".to_vec()
            }
        }
    }

    async fn on_board_view(&mut self, board_id: i64, line: &str) -> Vec<u8> {
        let lower = line.to_ascii_lowercase();
        if lower == "b" {
            self.state = State::MainMenu;
            return format!("\r\n{}", self.render_main_menu()).into_bytes();
        }
        if lower == "p" {
            self.state = State::ComposeSubject { board_id };
            return b"\r\nSubject: ".to_vec();
        }
        if let Some(rest) = lower.strip_prefix('r') {
            let rest = rest.trim();
            if let Ok(n) = rest.parse::<usize>() {
                return self.read_post(board_id, n).await;
            }
        }
        self.state = State::BoardView { board_id };
        let mut out = format!("\r\n{RED}Unknown command.{RESET}").into_bytes();
        out.extend(self.render_board_view(board_id).await);
        out
    }

    async fn read_post(&mut self, board_id: i64, n: usize) -> Vec<u8> {
        let posts = match boards::list_post_summaries(&self.pool, board_id).await {
            Ok(p) => p,
            Err(e) => {
                tracing::error!("db error listing posts: {e}");
                self.state = State::BoardView { board_id };
                return b"\r\nInternal error.\r\n> ".to_vec();
            }
        };
        let Some(post_id) = n.checked_sub(1).and_then(|i| posts.get(i)).map(|p| p.id) else {
            self.state = State::BoardView { board_id };
            let mut out = format!("\r\n{RED}No such post.{RESET}").into_bytes();
            out.extend(self.render_board_view(board_id).await);
            return out;
        };
        self.state = State::BoardView { board_id };
        match boards::get_post_detail(&self.pool, board_id, post_id).await {
            Ok(Some(detail)) => {
                let mut out = format!(
                    "\r\n{YELLOW}--- {} ---{RESET}\r\nby {} on {}\r\n\r\n{}\r\n",
                    detail.subject,
                    detail.author,
                    detail.created_at,
                    detail.body.replace('\n', "\r\n")
                )
                .into_bytes();
                out.extend(self.render_board_view(board_id).await);
                out
            }
            Ok(None) => {
                let mut out = format!("\r\n{RED}No such post.{RESET}").into_bytes();
                out.extend(self.render_board_view(board_id).await);
                out
            }
            Err(e) => {
                tracing::error!("db error reading post: {e}");
                b"\r\nInternal error.\r\n> ".to_vec()
            }
        }
    }

    fn on_compose_subject(&mut self, board_id: i64, line: &str) -> Vec<u8> {
        if line.is_empty() {
            self.state = State::ComposeSubject { board_id };
            return b"\r\nSubject cannot be empty. Subject: ".to_vec();
        }
        self.state = State::ComposeBody {
            board_id,
            subject: line.to_string(),
            body: String::new(),
        };
        b"\r\nEnter your message. End with a single '.' on its own line:\r\n".to_vec()
    }

    async fn on_compose_body(
        &mut self,
        board_id: i64,
        subject: String,
        mut body: String,
        line: &str,
    ) -> Vec<u8> {
        if line == "." {
            let Some(user) = &self.user else {
                self.state = State::BoardView { board_id };
                return self.render_board_view(board_id).await;
            };
            match boards::create_post(&self.pool, board_id, user.id, &subject, body.trim_end())
                .await
            {
                Ok(_) => {
                    self.state = State::BoardView { board_id };
                    let mut out = format!("\r\n{GREEN}Posted.{RESET}").into_bytes();
                    out.extend(self.render_board_view(board_id).await);
                    out
                }
                Err(e) => {
                    tracing::error!("db error creating post: {e}");
                    self.state = State::BoardView { board_id };
                    let mut out = format!("\r\n{RED}Failed to save post.{RESET}").into_bytes();
                    out.extend(self.render_board_view(board_id).await);
                    out
                }
            }
        } else {
            body.push_str(line);
            body.push('\n');
            self.state = State::ComposeBody {
                board_id,
                subject,
                body,
            };
            Vec::new()
        }
    }

    fn render_main_menu(&self) -> String {
        let username = self
            .user
            .as_ref()
            .map(|u| u.username.as_str())
            .unwrap_or("guest");
        format!(
            "{YELLOW}=== Main Menu ==={RESET}\r\nLogged in as {username}\r\n  [M] Message Boards\r\n  [L] Logoff\r\n> "
        )
    }
}

/// Returns `Some(error message)` if `username` is invalid for registration.
fn validate_username(username: &str) -> Option<String> {
    if username.len() < MIN_USERNAME_LEN || username.len() > MAX_USERNAME_LEN {
        return Some(format!(
            "Username must be {MIN_USERNAME_LEN}-{MAX_USERNAME_LEN} characters."
        ));
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Some("Username may only contain letters, numbers, and underscores.".to_string());
    }
    if username.eq_ignore_ascii_case("new") {
        return Some("That username is reserved.".to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new().connect(":memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn register_login_post_and_read_flow() {
        let pool = test_pool().await;
        let mut session = BbsSession::new(pool);

        let out = session.handle_line("new").await;
        assert!(String::from_utf8_lossy(&out).contains("Choose a username"));

        let out = session.handle_line("alice").await;
        assert!(String::from_utf8_lossy(&out).contains("Choose a password"));
        assert!(session.is_password_state());

        let out = session.handle_line("secret1").await;
        assert!(String::from_utf8_lossy(&out).contains("Confirm password"));

        let out = session.handle_line("secret1").await;
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("Welcome, alice"));
        assert!(text.contains("Main Menu"));

        let out = session.handle_line("m").await;
        assert!(String::from_utf8_lossy(&out).contains("Message Boards"));

        let out = session.handle_line("1").await;
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("no posts yet"));

        let out = session.handle_line("p").await;
        assert!(String::from_utf8_lossy(&out).contains("Subject"));

        let out = session.handle_line("Hello world").await;
        assert!(String::from_utf8_lossy(&out).contains("Enter your message"));

        session.handle_line("This is my first post.").await;
        let out = session.handle_line(".").await;
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("Posted"));
        assert!(text.contains("Hello world"));

        let out = session.handle_line("r1").await;
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("Hello world"));
        assert!(text.contains("This is my first post."));
        assert!(text.contains("by alice"));
    }

    #[tokio::test]
    async fn rejects_duplicate_username() {
        let pool = test_pool().await;
        let mut session = BbsSession::new(pool.clone());
        session.handle_line("new").await;
        session.handle_line("bob").await;
        session.handle_line("password1").await;
        session.handle_line("password1").await;

        let mut other = BbsSession::new(pool);
        other.handle_line("new").await;
        let out = other.handle_line("bob").await;
        assert!(String::from_utf8_lossy(&out).contains("taken"));
    }
}
