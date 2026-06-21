use russh::keys::PublicKey;
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId};
use sqlx::SqlitePool;

use crate::session::BbsSession;

pub struct BbsServer {
    pool: SqlitePool,
}

impl BbsServer {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

impl server::Server for BbsServer {
    type Handler = BbsHandler;

    fn new_client(&mut self, _addr: Option<std::net::SocketAddr>) -> BbsHandler {
        BbsHandler {
            bbs: BbsSession::new(self.pool.clone()),
            input_buf: String::new(),
        }
    }

    fn handle_session_error(&mut self, error: <Self::Handler as server::Handler>::Error) {
        tracing::error!("session error: {error:#?}");
    }
}

/// One per SSH connection. SSH transport auth always succeeds (see CLAUDE.md for why) --
/// the BBS does its own username/password login inside the terminal session.
pub struct BbsHandler {
    bbs: BbsSession,
    input_buf: String,
}

impl server::Handler for BbsHandler {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn auth_publickey(&mut self, _user: &str, _key: &PublicKey) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    async fn pty_request(
        &mut self,
        _channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(_channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        let welcome = self.bbs.welcome();
        session.data(channel, welcome)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        _channel: ChannelId,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        for &byte in data {
            match byte {
                b'\r' | b'\n' => {
                    session.data(channel, b"\r\n".to_vec())?;
                    let line = std::mem::take(&mut self.input_buf);
                    let output = self.bbs.handle_line(&line).await;
                    session.data(channel, output)?;
                    if self.bbs.closing {
                        session.close(channel)?;
                    }
                }
                0x7f | 0x08 => {
                    if self.input_buf.pop().is_some() {
                        session.data(channel, b"\x08 \x08".to_vec())?;
                    }
                }
                0x03 => return Err(russh::Error::Disconnect),
                0x20..=0x7e => {
                    self.input_buf.push(byte as char);
                    let echoed = if self.bbs.is_password_state() {
                        b'*'
                    } else {
                        byte
                    };
                    session.data(channel, vec![echoed])?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
