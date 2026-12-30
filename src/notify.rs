//! Notifications: Discord, Telegram, ntfy and e-mail.

use crate::{
    events::Level,
    settings::{Note, Settings},
    web::App,
};
use anyhow::{Context, Result, bail, ensure};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::{Mailbox, Mailboxes, header::ContentType}, transport::smtp::authentication::Credentials};
use serde_json::{Value, json};
use std::time::Duration;

pub const TELEGRAM: &str = "https://api.telegram.org";
const WAIT: Duration = Duration::from_secs(15);

/// None of these services redirects. A secret must not travel to another address.
fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(WAIT).redirect(reqwest::redirect::Policy::none()).build()?)
}

impl App {
    /// A notification is an extra, its failure stops nothing.
    pub(crate) async fn notify(&self, s: &Settings, note: Note, text: &str) {
        let level = if ["failed", "does not work", "stuck"].iter().any(|w| text.contains(w)) { Level::Error } else { Level::Info };
        self.store.say(level, "Downloads", text).await;
        self.tell(s, note, text).await;
    }

    /// Sends a notification to every service that is set up, if this kind is turned on.
    pub(crate) async fn tell(&self, s: &Settings, note: Note, text: &str) {
        if !s.tells(note) {
            return;
        }
        let urgent = matches!(note, Note::Trouble | Note::Space);
        let one = async |on: bool, area: &str, sent: std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send + '_>>| {
            if on && let Err(e) = sent.await {
                self.store.trouble(area, &e).await;
            }
        };
        tokio::join!(
            one(!s.discord_webhook.is_empty(), "Discord", Box::pin(discord(s, text))),
            one(!s.telegram_token.is_empty() && !s.telegram_chat.is_empty(), "Telegram", Box::pin(telegram(TELEGRAM, s, text))),
            one(!s.ntfy_url.is_empty(), "ntfy", Box::pin(ntfy(s, text, urgent))),
            one(!s.mail_host.is_empty(), "E-mail", Box::pin(mail(s, text))),
        );
    }
}

pub async fn discord(s: &Settings, text: &str) -> Result<()> {
    ensure!(!s.discord_webhook.is_empty(), "The Discord webhook is not set up");
    let body = json!({"username": "Ransackarr", "content": crate::lang::tr(s.lang(), text), "allowed_mentions": {"parse": []}});
    // The webhook address is secret and must not get into an error.
    let res = client()?.post(&s.discord_webhook).json(&body).send().await.map_err(|e| e.without_url()).context("Discord does not answer")?;
    ensure!(res.status().is_success(), "Discord returned status {}", res.status().as_u16());
    Ok(())
}

/// Telegram explains an error in words. The address contains the token, so it stays out of errors.
async fn ask(base: &str, s: &Settings, method: &str, body: Value) -> Result<Value> {
    ensure!(!s.telegram_token.is_empty(), "The Telegram bot token is missing");
    let res = client()?.post(format!("{base}/bot{}/{method}", s.telegram_token)).json(&body).send().await.map_err(|e| e.without_url()).context("Telegram does not answer")?;
    let status = res.status().as_u16();
    let v: Value = res.json().await.unwrap_or_default();
    match status {
        200 if v["ok"] == true => Ok(v),
        401 | 404 => bail!("Telegram does not know this bot token"),
        _ => bail!("Telegram refused the message: {}", v["description"].as_str().map_or_else(|| status.to_string(), String::from)),
    }
}

pub async fn telegram(base: &str, s: &Settings, text: &str) -> Result<()> {
    ensure!(!s.telegram_chat.is_empty(), "The Telegram chat is not chosen");
    ask(base, s, "sendMessage", json!({"chat_id": s.telegram_chat, "text": crate::lang::tr(s.lang(), text), "link_preview_options": {"is_disabled": true}})).await?;
    Ok(())
}

/// The chat of the last message written to the bot, so that nobody has to look its number up. Returns the number and the name.
pub async fn telegram_chat(base: &str, s: &Settings) -> Result<(String, String)> {
    let v = ask(base, s, "getUpdates", json!({"allowed_updates": ["message"]})).await?;
    let chat = v["result"].as_array().into_iter().flatten().rev().map(|u| &u["message"]["chat"]).find(|c| c["id"].is_i64()).context("Write any message to your bot in Telegram first, then try again")?;
    let name = ["title", "username", "first_name"].iter().find_map(|k| chat[*k].as_str()).unwrap_or_default();
    Ok((chat["id"].to_string(), name.into()))
}

pub async fn ntfy(s: &Settings, text: &str, urgent: bool) -> Result<()> {
    ensure!(!s.ntfy_url.is_empty(), "The ntfy address is not set up");
    let mut r = client()?.post(&s.ntfy_url).header("Title", "Ransackarr").header("Priority", if urgent { "high" } else { "default" }).body(crate::lang::tr(s.lang(), text).to_string());
    if !s.ntfy_token.is_empty() {
        r = r.bearer_auth(&s.ntfy_token);
    }
    // Whoever knows the topic can read it, so the address stays out of errors.
    let res = r.send().await.map_err(|e| e.without_url()).context("ntfy does not answer")?;
    match res.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => bail!("ntfy refused access, check the token"),
        n => bail!("ntfy returned status {n}"),
    }
}

pub fn mailboxes(list: &str) -> Result<Mailboxes> {
    let list: Mailboxes = list.parse().ok().context("The e-mail address is not valid")?;
    ensure!(list.iter().next().is_some(), "The e-mail address is not valid");
    Ok(list)
}

pub async fn mail(s: &Settings, text: &str) -> Result<()> {
    ensure!(!s.mail_host.is_empty(), "The mail server is not set up");
    let text = crate::lang::tr(s.lang(), text).to_string();
    let from: Mailbox = s.mail_from.parse().ok().context("The e-mail address is not valid")?;
    let subject: String = text.lines().next().unwrap_or_default().chars().take(120).collect();
    let mut m = Message::builder().from(Mailbox::new(Some("Ransackarr".into()), from.email)).subject(subject).header(ContentType::TEXT_PLAIN);
    for to in mailboxes(&s.mail_to)? {
        m = m.to(to);
    }
    let m = m.body(text)?;
    let server = match s.mail_security.as_str() {
        "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(&s.mail_host)?,
        // Without encryption on the server side the message is not sent at all.
        "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&s.mail_host)?,
        _ => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&s.mail_host),
    };
    let mut server = server.port(s.mail_port).timeout(Some(WAIT));
    if !s.mail_user.is_empty() {
        server = server.credentials(Credentials::new(s.mail_user.clone(), s.mail_password.clone()));
    }
    match tokio::time::timeout(WAIT * 2, server.build().send(m)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) if e.is_permanent() || e.is_transient() => bail!("The mail server refused the message: {e}"),
        // An untrusted certificate is reported only as a failed connection.
        Ok(Err(e)) if e.is_tls() || ["InvalidCertificate", "InvalidMessage"].iter().any(|w| format!("{e:?}").contains(w)) => bail!("An encrypted connection to the mail server failed, check the port and encryption"),
        _ => bail!("The mail server does not answer, check the address, port and encryption"),
    }
}
