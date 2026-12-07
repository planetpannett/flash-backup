//! Messages when a task finishes: email, Home Assistant, ntfy, Discord and Telegram.

use std::time::Duration;

use chrono::Local;
use serde_json::json;

use crate::model::*;
use crate::secret::unprotect;
use crate::util::*;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent(&format!("FlashBackup/{VERSION}")).build()
}

fn http_error(e: ureq::Error, refused: &str) -> Error {
    match e {
        ureq::Error::Status(401 | 403, _) => Error::msg(refused),
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            Error::msg(format!("The server answered {code}. {}", body.chars().take(200).collect::<String>()))
        }
        ureq::Error::Transport(t) => {
            if t.kind() == ureq::ErrorKind::Io && t.to_string().to_lowercase().contains("timed out") {
                Error::msg("No answer within 20 seconds. Check the address and that this PC can reach it.")
            } else {
                Error::msg(format!("Couldn't connect: {t}"))
            }
        }
    }
}

fn short_text(r: &BackupRecord) -> String {
    let at = r.finished.unwrap_or_else(Local::now).format("%H:%M");
    let took = r.duration_secs().map(|d| format!(" (took {})", fmt_duration(d))).unwrap_or_default();
    let msg = if r.message.trim().is_empty() { ".".to_string() } else { format!(".\n{}", r.message) };
    format!("{} at {at} on {}{took}{msg}", r.status.label(), machine_name())
}

fn long_text(r: &BackupRecord) -> String {
    let mut s = format!("{} \"{}\" on {}: {}\n\n", r.kind.noun(), r.display_name(), machine_name(), r.status.label());
    s.push_str(&format!("Started:  {}\n", r.started.format("%a %-d %b %Y %H:%M:%S")));
    if let Some(f) = r.finished {
        s.push_str(&format!("Finished: {}\n", f.format("%a %-d %b %Y %H:%M:%S")));
    }
    if let Some(d) = r.duration_secs() {
        s.push_str(&format!("Took:     {}\n", fmt_duration(d)));
    }
    if !r.source.is_empty() {
        s.push_str(&format!("Source:   {}\n", r.source));
    }
    if !r.output.is_empty() {
        s.push_str(&format!("Output:   {}\n", r.output));
    }
    s.push_str(&format!("\n{}\n", r.message));
    s
}

fn title_of(r: &BackupRecord) -> String {
    format!("{} {}: {}", r.kind.noun(), r.status.label().to_lowercase(), r.display_name())
}

/// Sends the messages for a finished run (in the background; failures are only logged).
pub fn notify(s: NotificationSettings, r: BackupRecord) {
    std::thread::spawn(move || {
        let wanted = match r.status {
            RunStatus::Succeeded => s.on_success,
            RunStatus::CompletedWithWarnings | RunStatus::Partial => s.on_warning,
            RunStatus::Failed => s.on_failure,
            _ => false,
        };
        let title = title_of(&r);
        let text = short_text(&r);
        let attempt = |what: &str, enabled: bool, f: &dyn Fn() -> Res<()>| {
            if enabled {
                if let Err(e) = f() {
                    crate::log::warn(&format!("Couldn't send the {what} notification: {e}"));
                }
            }
        };
        attempt("Home Assistant", s.ha_enabled, &|| send_home_assistant(&s, &r));
        if !wanted {
            return;
        }
        attempt("email", s.enabled && !s.smtp_host.trim().is_empty() && !s.to.trim().is_empty(), &|| {
            send_email(&s, &format!("[Flash Backup] {title}"), &long_text(&r))
        });
        attempt("ntfy", s.ntfy_enabled, &|| send_ntfy(&s, &title, &text, r.status));
        attempt("Discord", s.discord_enabled, &|| send_discord(&s, &title, &text, r.status));
        attempt("Telegram", s.telegram_enabled, &|| send_telegram(&s, &title, &text));
    });
}

/// Sends a test message on one channel and reports any problem.
pub fn send_test(channel: NotifyChannel, s: &NotificationSettings) -> Res<()> {
    let sample = BackupRecord {
        kind: RunKind::Backup,
        job_name: "Test from Flash Backup".into(),
        status: RunStatus::Succeeded,
        started: Local::now() - chrono::Duration::minutes(3),
        finished: Some(Local::now()),
        file_count: 1234,
        source_bytes: 5_368_709_120,
        message: format!("This is a test from Flash Backup on {}. Notifications are working.", machine_name()),
        ..Default::default()
    };
    let title = "Flash Backup test";
    match channel {
        NotifyChannel::Email => send_email(s, "[Flash Backup] Test email", &sample.message),
        NotifyChannel::HomeAssistant => send_home_assistant(s, &sample),
        NotifyChannel::Ntfy => send_ntfy(s, title, &sample.message, RunStatus::Succeeded),
        NotifyChannel::Discord => send_discord(s, title, &sample.message, RunStatus::Succeeded),
        NotifyChannel::Telegram => send_telegram(s, title, &sample.message),
    }
}

pub fn send_email(s: &NotificationSettings, subject: &str, body: &str) -> Res<()> {
    use lettre::message::Mailbox;
    use lettre::transport::smtp::authentication::Credentials;
    use lettre::transport::smtp::client::{Tls, TlsParameters};
    use lettre::{Message, SmtpTransport, Transport};

    let host = s.smtp_host.trim();
    if host.is_empty() {
        bail!("Enter the outgoing mail (SMTP) server.");
    }
    let recipients: Vec<&str> = s.to.split([',', ';']).map(str::trim).filter(|x| !x.is_empty()).collect();
    if recipients.is_empty() {
        bail!("Enter the address to send notifications to.");
    }
    let from = if s.from.trim().is_empty() { s.user.trim() } else { s.from.trim() };
    if from.is_empty() {
        bail!("Enter the address to send from.");
    }
    let parse = |a: &str| a.parse::<Mailbox>().map_err(|_| Error::msg(format!("'{a}' isn't a valid email address.")));
    let mut builder = Message::builder().from(parse(from)?).subject(subject);
    for to in &recipients {
        builder = builder.to(parse(to)?);
    }
    let msg = builder.body(body.to_string()).map_err(|e| Error::msg(format!("Couldn't build the email: {e}")))?;

    let port = s.smtp_port.clamp(1, 65535) as u16;
    let tls_params = || TlsParameters::new(host.to_string()).map_err(|e| Error::msg(format!("TLS setup failed: {e}")));
    let tls = match s.security {
        SmtpSecurity::SslOnConnect => Tls::Wrapper(tls_params()?),
        SmtpSecurity::StartTls => Tls::Required(tls_params()?),
        SmtpSecurity::None => Tls::None,
        SmtpSecurity::Auto => {
            if port == 465 {
                Tls::Wrapper(tls_params()?)
            } else {
                Tls::Opportunistic(tls_params()?)
            }
        }
    };
    let mut transport = SmtpTransport::builder_dangerous(host).port(port).tls(tls).timeout(Some(Duration::from_secs(30)));
    if !s.user.trim().is_empty() {
        let pw = match &s.password {
            Some(p) if !p.is_empty() => p.clone(),
            _ => unprotect(s.password_protected.as_deref())?,
        };
        transport = transport.credentials(Credentials::new(s.user.trim().to_string(), pw));
    }
    transport.build().send(&msg).map_err(|e| {
        let t = e.to_string();
        if t.contains("535") || t.to_lowercase().contains("authentication") {
            Error::msg("The mail server rejected the username or password. Gmail and Outlook.com need an app password.")
        } else {
            Error::msg(format!("Couldn't send the email: {t}"))
        }
    })?;
    Ok(())
}

fn secret(plain: &Option<String>, protected: &Option<String>) -> Res<String> {
    match plain {
        Some(p) if !p.is_empty() => Ok(p.clone()),
        _ => unprotect(protected.as_deref()),
    }
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut last_us = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    let s = out.trim_matches('_').to_string();
    if s.is_empty() {
        "task".into()
    } else {
        s
    }
}

fn send_home_assistant(s: &NotificationSettings, r: &BackupRecord) -> Res<()> {
    let base = s.ha_url.trim().trim_end_matches('/');
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        bail!("Enter your Home Assistant address, such as http://homeassistant.local:8123");
    }
    let token = secret(&s.ha_token, &s.ha_token_protected)?;
    if token.is_empty() && s.ha_webhook_id.trim().is_empty() {
        bail!("Enter a long-lived access token (for the sensor) or a webhook ID (for automations).");
    }
    let mut attrs = json!({
        "friendly_name": "Flash Backup last result",
        "icon": if r.status == RunStatus::Failed { "mdi:backup-restore" } else { "mdi:shield-check" },
        "task": r.display_name(),
        "type": r.kind.noun(),
        "result": r.status.label(),
        "started": r.started.to_rfc3339(),
        "finished": r.finished.unwrap_or_else(Local::now).to_rfc3339(),
        "duration_seconds": r.duration_secs().unwrap_or(0),
        "files": r.file_count,
        "size_bytes": r.source_bytes,
        "output_bytes": r.output_bytes,
        "warnings": r.warnings,
        "message": r.message,
        "computer": machine_name(),
    });
    let a = agent();
    if !token.is_empty() {
        for entity in ["sensor.flash_backup_last_result".to_string(), format!("sensor.flash_backup_{}", slug(r.display_name()))] {
            let mut at = attrs.clone();
            if !entity.ends_with("last_result") {
                at["friendly_name"] = json!(format!("Flash Backup: {}", r.display_name()));
            }
            a.post(&format!("{base}/api/states/{entity}"))
                .set("Authorization", &format!("Bearer {token}"))
                .send_json(json!({ "state": format!("{:?}", r.status), "attributes": at }))
                .map_err(|e| http_error(e, "Home Assistant rejected the access token. Create a long-lived token in your Home Assistant profile."))?;
        }
    }
    if !s.ha_webhook_id.trim().is_empty() {
        attrs["status"] = json!(format!("{:?}", r.status));
        let id: String = s.ha_webhook_id.trim().chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect();
        a.post(&format!("{base}/api/webhook/{id}")).send_json(attrs).map_err(|e| http_error(e, "Home Assistant refused the webhook."))?;
    }
    Ok(())
}

fn send_ntfy(s: &NotificationSettings, title: &str, text: &str, status: RunStatus) -> Res<()> {
    let topic = s.ntfy_topic.trim().trim_matches('/');
    if topic.is_empty() {
        bail!("Enter the ntfy topic you subscribed to in the app.");
    }
    let server = if s.ntfy_server.trim().is_empty() { "https://ntfy.sh".to_string() } else { s.ntfy_server.trim().trim_end_matches('/').to_string() };
    let ascii_title: String = title.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect();
    let tags = match status {
        RunStatus::Succeeded => "white_check_mark",
        RunStatus::CompletedWithWarnings | RunStatus::Partial => "warning",
        RunStatus::Failed => "x",
        _ => "information_source",
    };
    let mut req = agent()
        .post(&format!("{server}/{topic}"))
        .set("Title", &ascii_title)
        .set("Tags", tags)
        .set("Priority", if status == RunStatus::Failed { "high" } else { "default" })
        .set("Content-Type", "text/plain; charset=utf-8");
    let token = secret(&s.ntfy_token, &s.ntfy_token_protected)?;
    if !token.is_empty() {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    req.send_string(text).map_err(|e| http_error(e, "ntfy refused the message: check the access token for this topic."))?;
    Ok(())
}

fn send_discord(s: &NotificationSettings, title: &str, text: &str, status: RunStatus) -> Res<()> {
    let url = secret(&s.discord_webhook, &s.discord_webhook_protected)?;
    if !url.to_lowercase().starts_with("https://") {
        bail!("Paste the channel's webhook URL (Channel settings → Integrations → Webhooks).");
    }
    let color = match status {
        RunStatus::Succeeded => 0x34D399,
        RunStatus::CompletedWithWarnings | RunStatus::Partial => 0xF59E0B,
        RunStatus::Failed => 0xF43F5E,
        _ => 0x3B82F6,
    };
    agent()
        .post(&url)
        .send_json(json!({ "username": "Flash Backup", "embeds": [{ "title": title, "description": text, "color": color }] }))
        .map_err(|e| http_error(e, "Discord refused the message: check the webhook URL."))?;
    Ok(())
}

fn send_telegram(s: &NotificationSettings, title: &str, text: &str) -> Res<()> {
    let token = secret(&s.telegram_token, &s.telegram_token_protected)?;
    if token.is_empty() {
        bail!("Enter your bot's token (from @BotFather).");
    }
    if s.telegram_chat_id.trim().is_empty() {
        bail!("Enter the chat ID to send to.");
    }
    agent()
        .post(&format!("https://api.telegram.org/bot{token}/sendMessage"))
        .send_json(json!({ "chat_id": s.telegram_chat_id.trim(), "text": format!("{title}\n{text}") }))
        .map_err(|e| match e {
            ureq::Error::Status(400 | 401 | 403 | 404, _) => {
                Error::msg("Telegram refused the message: check the bot token and chat ID, and send your bot a message first.")
            }
            other => http_error(other, "Telegram refused the message."),
        })?;
    Ok(())
}
