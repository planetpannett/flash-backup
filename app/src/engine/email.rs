//! Email backups: downloads every message over IMAP into a zip of .eml files (one folder per
//! mail folder). Uses a small IMAP client of its own (TLS through rustls).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local};
use zip::write::SimpleFileOptions;
use zip::{AesMode, ZipWriter};

use super::progress::Warnings;
use super::RunCtx;
use crate::model::*;
use crate::util::*;

// ------------------------------------------------------------------ connection

enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

pub fn tls_config() -> Arc<rustls::ClientConfig> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

fn wrap_tls(tcp: TcpStream, host: &str) -> Res<Conn> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|_| Error::msg(format!("'{host}' isn't a valid server name.")))?;
    let conn = rustls::ClientConnection::new(tls_config(), name).map_err(|e| Error::msg(format!("TLS failed: {e}")))?;
    Ok(Conn::Tls(Box::new(rustls::StreamOwned::new(conn, tcp))))
}

/// One untagged reply line, with any {literal} data it carried.
struct Untagged {
    line: String,
    literals: Vec<Vec<u8>>,
}

struct Imap {
    r: BufReader<Conn>,
    tag: u32,
}

impl Imap {
    fn connect(host: &str, port: u16, ssl: bool) -> Res<Imap> {
        let addr = format!("{host}:{port}");
        let tcp = std::net::ToSocketAddrs::to_socket_addrs(&addr)
            .map_err(|e| Error::msg(format!("Couldn't find {host}: {e}")))?
            .find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(20)).ok())
            .ok_or_else(|| Error::msg(format!("Couldn't connect to {host}:{port}.")))?;
        tcp.set_read_timeout(Some(Duration::from_secs(90)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(90)))?;
        let conn = if ssl { wrap_tls(tcp, host)? } else { Conn::Plain(tcp) };
        let mut imap = Imap { r: BufReader::with_capacity(1 << 16, conn), tag: 0 };
        let greeting = imap.read_line()?;
        if !greeting.starts_with("* OK") && !greeting.starts_with("* PREAUTH") {
            bail!("The server didn't greet as an IMAP server: {}", greeting.trim());
        }
        if !ssl && imap.command("STARTTLS").is_ok() {
            // Upgrade to TLS when the server offers it.
            let tag = imap.tag;
            imap = match imap.r.into_inner() {
                Conn::Plain(tcp) => Imap { r: BufReader::with_capacity(1 << 16, wrap_tls(tcp, host)?), tag },
                other => Imap { r: BufReader::with_capacity(1 << 16, other), tag },
            };
        }
        Ok(imap)
    }

    fn read_line(&mut self) -> Res<String> {
        let mut buf = Vec::new();
        let n = self.r.read_until(b'\n', &mut buf)?;
        if n == 0 {
            bail!("The mail server closed the connection.");
        }
        Ok(String::from_utf8_lossy(&buf).to_string())
    }

    /// Sends a command and collects the untagged replies until the tagged result.
    fn command(&mut self, cmd: &str) -> Res<Vec<Untagged>> {
        self.tag += 1;
        let tag = format!("A{:04}", self.tag);
        self.r.get_mut().write_all(format!("{tag} {cmd}\r\n").as_bytes())?;
        self.r.get_mut().flush()?;
        let mut out = Vec::new();
        loop {
            let mut line = self.read_line()?;
            let mut literals = Vec::new();
            // A line ending in {n} is followed by n bytes of data, then the rest of the line.
            loop {
                let t = line.trim_end();
                let Some(open) = t.rfind('{') else { break };
                if !t.ends_with('}') {
                    break;
                }
                let Ok(n) = t[open + 1..t.len() - 1].trim_end_matches('+').parse::<usize>() else { break };
                let mut data = vec![0u8; n];
                self.r.read_exact(&mut data)?;
                literals.push(data);
                line = format!("{}{}", &t[..open], "\u{0}");
                let rest = self.read_line()?;
                line.push_str(&rest);
            }
            if let Some(rest) = line.strip_prefix(&tag) {
                let rest = rest.trim();
                if rest.starts_with("OK") {
                    return Ok(out);
                }
                let msg = rest.trim_start_matches("NO").trim_start_matches("BAD").trim().to_string();
                return Err(Error::msg(msg));
            }
            if line.starts_with('*') {
                out.push(Untagged { line, literals });
            }
        }
    }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Folder names use "modified UTF-7" (RFC 3501): turns "Envoy&AOk-s" into "Envoyés".
fn decode_mutf7(s: &str) -> String {
    use base64::Engine as _;
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('-') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let enc = &after[..j];
        if enc.is_empty() {
            out.push('&');
        } else {
            let b64 = enc.replace(',', "/");
            let padded = format!("{b64}{}", "=".repeat((4 - b64.len() % 4) % 4));
            match base64::engine::general_purpose::STANDARD.decode(padded) {
                Ok(bytes) => {
                    let units: Vec<u16> = bytes.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                    out.push_str(&String::from_utf16_lossy(&units));
                }
                Err(_) => out.push_str(&format!("&{enc}-")),
            }
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

struct Folder {
    raw: String,
    name: String,
    sep: char,
}

/// Parses `* LIST (\HasNoChildren) "/" "INBOX"`.
fn parse_list(u: &Untagged) -> Option<(Vec<String>, char, String)> {
    let line = u.line.trim();
    let rest = line.strip_prefix("* LIST")?.trim();
    let close = rest.find(')')?;
    let flags: Vec<String> = rest[1..close].split_whitespace().map(|f| f.to_lowercase()).collect();
    let rest = rest[close + 1..].trim();
    let (sep, rest) = if let Some(r) = rest.strip_prefix("NIL") {
        ('/', r.trim())
    } else if rest.starts_with('"') {
        let c = rest[1..].chars().next().unwrap_or('/');
        let c = if c == '\\' { rest[2..].chars().next().unwrap_or('/') } else { c };
        let end = rest[1..].find('"').map(|e| e + 2).unwrap_or(rest.len());
        let end = if c == '\\' || c == '"' { rest[1..].find("\" ").map(|e| e + 2).unwrap_or(end) } else { end };
        (c, rest[end.min(rest.len())..].trim())
    } else {
        ('/', rest)
    };
    let name = if rest.starts_with('\u{0}') || rest.is_empty() {
        u.literals.first().map(|l| String::from_utf8_lossy(l).to_string())?
    } else if rest.starts_with('"') {
        rest.trim_matches('"').replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        rest.to_string()
    };
    Some((flags, sep, name))
}

fn login(job: &BackupJob, password: &str) -> Res<Imap> {
    let port = job.imap_port.clamp(1, 65535) as u16;
    let mut imap = Imap::connect(job.imap_host.trim(), port, job.imap_ssl)
        .map_err(|e| Error::msg(format!("Couldn't connect to {}:{}: {e}", job.imap_host, job.imap_port)))?;
    imap.command(&format!("LOGIN {} {}", quote(job.imap_user.trim()), quote(password))).map_err(|_| {
        Error::msg("The mail server rejected the username or password. Gmail, Outlook.com, iCloud and Yahoo need an app password rather than your normal password.")
    })?;
    Ok(imap)
}

fn list_folders(imap: &mut Imap, job: &BackupJob) -> Res<Vec<Folder>> {
    let replies = imap.command("LIST \"\" \"*\"")?;
    let wanted: Vec<String> = job.email_folders.iter().map(|f| f.trim().to_lowercase()).filter(|f| !f.is_empty()).collect();
    let mut out = Vec::new();
    for u in &replies {
        let Some((flags, sep, raw)) = parse_list(u) else { continue };
        if flags.iter().any(|f| f == "\\noselect" || f == "\\nonexistent") {
            continue;
        }
        let name = decode_mutf7(&raw);
        let lower = name.to_lowercase();
        if !wanted.is_empty() {
            if !wanted.iter().any(|w| lower == *w || lower.starts_with(&format!("{w}{sep}"))) {
                continue;
            }
        } else if flags.iter().any(|f| f == "\\all") {
            continue; // Gmail's "All Mail" repeats every other folder
        }
        out.push(Folder { raw, name, sep });
    }
    if out.is_empty() {
        bail!("{}", if wanted.is_empty() { "The mailbox has no folders to back up." } else { "None of the chosen mail folders exist on the server." });
    }
    Ok(out)
}

fn count_messages(imap: &mut Imap, f: &Folder) -> i64 {
    imap.command(&format!("STATUS {} (MESSAGES)", quote(&f.raw)))
        .ok()
        .and_then(|r| {
            r.iter().find_map(|u| {
                let up = u.line.to_uppercase();
                let i = up.find("MESSAGES ")?;
                up[i + 9..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
            })
        })
        .unwrap_or(0)
}

/// Checks the account and says how much would be backed up.
pub fn test(job: &BackupJob, password: &str) -> Res<String> {
    let mut imap = login(job, password)?;
    let folders = list_folders(&mut imap, job)?;
    let total: i64 = folders.iter().map(|f| count_messages(&mut imap, f)).sum();
    let _ = imap.command("LOGOUT");
    Ok(format!("Connected. {} folder(s) and about {} messages will be backed up.", folders.len(), group(total)))
}

/// Decodes RFC 2047 words like =?UTF-8?B?...?= in a header.
fn decode_header(s: &str) -> String {
    use base64::Engine as _;
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("=?") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let parts: Vec<&str> = after.splitn(3, '?').collect();
        if parts.len() < 3 {
            out.push_str(&rest[i..]);
            return out;
        }
        let Some(end) = parts[2].find("?=") else {
            out.push_str(&rest[i..]);
            return out;
        };
        let (charset, enc, text) = (parts[0].to_lowercase(), parts[1].to_uppercase(), &parts[2][..end]);
        let bytes = if enc == "B" {
            base64::engine::general_purpose::STANDARD.decode(text).unwrap_or_default()
        } else {
            let mut b = Vec::new();
            let t = text.replace('_', " ");
            let tb = t.as_bytes();
            let mut k = 0;
            while k < tb.len() {
                if tb[k] == b'=' && k + 2 < tb.len() {
                    if let Ok(v) = u8::from_str_radix(&t[k + 1..k + 3], 16) {
                        b.push(v);
                        k += 3;
                        continue;
                    }
                }
                b.push(tb[k]);
                k += 1;
            }
            b
        };
        if charset.contains("8859-1") || charset.contains("1252") {
            out.extend(bytes.iter().map(|&c| c as char));
        } else {
            out.push_str(&String::from_utf8_lossy(&bytes));
        }
        let consumed = 2 + parts[0].len() + 1 + parts[1].len() + 1 + end + 2;
        rest = rest[i..].get(consumed..).unwrap_or("");
        // Whitespace between two encoded words is dropped.
        if rest.trim_start().starts_with("=?") {
            rest = rest.trim_start();
        }
    }
    out.push_str(rest);
    out
}

fn subject_of(message: &[u8]) -> String {
    let head_end = message.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(message.len().min(64 << 10));
    let head = String::from_utf8_lossy(&message[..head_end]);
    let mut subject = None;
    let mut lines = head.split("\r\n").peekable();
    while let Some(l) = lines.next() {
        if l.len() >= 8 && l[..8].eq_ignore_ascii_case("subject:") {
            let mut v = l[8..].trim().to_string();
            while let Some(next) = lines.peek() {
                if next.starts_with(' ') || next.starts_with('\t') {
                    v.push(' ');
                    v.push_str(next.trim());
                    lines.next();
                } else {
                    break;
                }
            }
            subject = Some(decode_header(&v));
            break;
        }
    }
    let s = subject.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "(no subject)".into());
    let s: String = safe_file_name(&s).chars().map(|c| if c.is_control() { '_' } else { c }).collect();
    s.chars().take(80).collect::<String>().trim().to_string()
}

fn internal_date(line: &str) -> Option<DateTime<Local>> {
    let i = line.find("INTERNALDATE \"")? + 14;
    let end = line[i..].find('"')? + i;
    DateTime::parse_from_str(&line[i..end], "%d-%b-%Y %H:%M:%S %z").ok().map(|d| d.with_timezone(&Local))
}

pub fn run(job: &BackupJob, record: &mut BackupRecord, ctx: &RunCtx) -> Res<()> {
    let warnings = Warnings::new(&ctx.progress);
    let password = crate::secret::unprotect(job.imap_password_protected.as_deref())?;
    if password.is_empty() {
        bail!("Enter the email password in this task's settings.");
    }
    let zip_password = super::zipb::password_for(job)?;
    let (job_dir, safe) = super::zipb::prepare_job_folder(job)?;
    let stamp = record.started.format("%Y-%m-%d_%H-%M-%S").to_string();
    let final_path = job_dir.join(format!("{safe}_{stamp}.zip"));
    let partial = std::path::PathBuf::from(format!("{}{}", final_path.display(), PARTIAL_SUFFIX));
    record.source = format!("{} on {}", job.imap_user, job.imap_host);
    record.encrypted = zip_password.is_some();
    record.backup_type = "Full".into();

    ctx.progress.phase("Connecting");
    let mut imap = login(job, &password)?;
    let folders = list_folders(&mut imap, job)?;
    ctx.progress.phase("Counting messages");
    let total: i64 = folders.iter().map(|f| count_messages(&mut imap, f)).sum();
    ctx.progress.update(|p| {
        p.files_total = total;
        p.phase = "Downloading mail".into();
        p.transfer_started = Some(Local::now());
        p.percent = 0.0;
    });

    let (method, level) = super::zipb::compression_for(".eml", job.compression);
    let (mut messages, mut bytes) = (0i64, 0i64);
    let result: Res<()> = (|| {
        let mut zip = ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&partial)?));
        for folder in &folders {
            ctx.cancel.check()?;
            let path: String = folder.name.split(folder.sep).map(safe_file_name).collect::<Vec<_>>().join("/");
            if let Err(e) = imap.command(&format!("EXAMINE {}", quote(&folder.raw))) {
                warnings.add(&format!("Couldn't open the mail folder '{}': {e}", folder.name));
                continue;
            }
            let uids: Vec<u64> = imap
                .command("UID SEARCH ALL")?
                .iter()
                .filter(|u| u.line.starts_with("* SEARCH"))
                .flat_map(|u| u.line[8..].split_whitespace().filter_map(|x| x.parse().ok()).collect::<Vec<u64>>())
                .collect();
            zip.add_directory(format!("{path}/"), SimpleFileOptions::default())?;
            for uid in uids {
                ctx.cancel.check()?;
                match imap.command(&format!("UID FETCH {uid} (INTERNALDATE BODY.PEEK[])")) {
                    Ok(replies) => {
                        if let Some(u) = replies.iter().find(|u| !u.literals.is_empty()) {
                            let data = u.literals.last().unwrap();
                            let when = internal_date(&u.line).unwrap_or_else(Local::now);
                            let opts = SimpleFileOptions::default()
                                .compression_method(method)
                                .compression_level(level)
                                .last_modified_time(super::archive::to_zip_time(when.into()));
                            let name = format!("{path}/{uid:08} {}.eml", subject_of(data));
                            match &zip_password {
                                Some(pw) => zip.start_file(name, opts.with_aes_encryption(AesMode::Aes256, pw))?,
                                None => zip.start_file(name, opts)?,
                            }
                            zip.write_all(data)?;
                            bytes += data.len() as i64;
                            ctx.throttle.consumed(data.len());
                        }
                    }
                    Err(e) => warnings.add(&format!("Couldn't download message {uid} in '{}': {e}", folder.name)),
                }
                messages += 1;
                let (m, b, name) = (messages, bytes, folder.name.clone());
                ctx.progress.update(|p| {
                    p.files_done = m;
                    p.bytes_done = b;
                    p.current_item = name;
                    p.percent = if total > 0 { (m as f64 * 100.0 / total as f64).min(100.0) } else { -1.0 };
                });
            }
        }
        zip.set_comment(super::archive::make_comment("Full", &[]));
        zip.finish()?.flush()?;
        Ok(())
    })();
    let _ = imap.command("LOGOUT");
    if let Err(e) = result {
        try_delete(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, &final_path)?;

    record.output = final_path.to_string_lossy().to_string();
    record.file_count = messages;
    record.source_bytes = bytes;
    record.output_bytes = std::fs::metadata(&final_path).map(|m| m.len() as i64).unwrap_or(0);
    let w = warnings.count();
    record.warnings = w;
    record.message = format!(
        "{} messages from {} folder(s), {} → {} zip{}",
        group(messages),
        folders.len(),
        fmt_bytes(bytes),
        fmt_bytes(record.output_bytes),
        if w > 0 { format!(", {} warning(s) (see log)", group(w as i64)) } else { String::new() }
    );
    record.status = if w > 0 { RunStatus::CompletedWithWarnings } else { RunStatus::Succeeded };
    super::retention::apply(job, &job_dir, &safe, &ctx.history, false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutf7() {
        assert_eq!(decode_mutf7("Envoy&AOk-s"), "Envoyés");
        assert_eq!(decode_mutf7("A&-B"), "A&B");
    }

    #[test]
    fn headers() {
        assert_eq!(decode_header("=?UTF-8?B?SGVsbG8=?= world"), "Hello world");
        assert_eq!(decode_header("=?iso-8859-1?Q?caf=E9?="), "café");
    }
}
