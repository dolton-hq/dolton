//! The mail that the door sends: the link of a sign-in by e-mail
//! (`crate::signin`). The door sends through an SMTP server that its owner
//! sets; it keeps no copy of a mail.
//!
//! | variable | what |
//! |---|---|
//! | `DOLTON_SMTP_URL` | the SMTP server, with its user and password: `smtps://user:password@host:465` (TLS from the start) or `smtp://user:password@host:587?tls=required` (STARTTLS) |
//! | `DOLTON_MAIL_FROM` | who the mail is from: `Dolton <signin@example.com>` |
//!
//! Both are needed, and `DOLTON_GATEWAY_URL` with them: the link in a mail
//! starts with the address that the owner set, never with the name that a
//! request gave.

use anyhow::{bail, Context, Result};
use lettre::message::header::ContentType;
use lettre::message::Mailbox;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use std::sync::{Arc, Mutex};

/// One mail, as text.
#[derive(Clone, Debug)]
pub struct Sent {
    pub to: String,
    pub subject: String,
    pub text: String,
}

enum Way {
    Smtp(Box<AsyncSmtpTransport<Tokio1Executor>>, Mailbox),
    /// The mails are kept and not sent: the tests read them.
    Kept(Arc<Mutex<Vec<Sent>>>),
}

pub struct Mailer {
    way: Way,
    /// The address that a link in a mail starts with, with no slash at the end.
    base: String,
}

/// An e-mail address in lower case, when the text is one: one `@`, a name
/// before it, a domain with a dot after it, and no character that could
/// start another header or another address.
pub fn address(text: &str) -> Option<String> {
    let a = text.trim().to_lowercase();
    let (local, domain) = a.split_once('@')?;
    let plain = |s: &str, extra: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    let ok = a.len() <= 200
        && plain(local, ".+-_")
        && !local.starts_with('.')
        && !local.ends_with('.')
        && plain(domain, ".-")
        && domain.contains('.')
        && domain
            .split('.')
            .all(|l| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-'));
    ok.then_some(a)
}

fn setting(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl Mailer {
    /// The mailer that the environment sets; none: no setting of the mail is there.
    /// A part of the settings without the rest is an error that says which is missing.
    pub fn from_env(public_url: Option<&str>) -> Result<Option<Mailer>> {
        let (url, from) = (setting("DOLTON_SMTP_URL"), setting("DOLTON_MAIL_FROM"));
        let (url, from) = match (url, from) {
            (None, None) => return Ok(None),
            (Some(u), Some(f)) => (u, f),
            (Some(_), None) => bail!("DOLTON_SMTP_URL is set and DOLTON_MAIL_FROM is not: set who the mail is from, as `Dolton <signin@example.com>`"),
            (None, Some(_)) => bail!("DOLTON_MAIL_FROM is set and DOLTON_SMTP_URL is not: set the SMTP server, as `smtps://user:password@host:465`"),
        };
        let Some(base) = public_url else {
            bail!(
                "the sign-in by e-mail needs DOLTON_GATEWAY_URL: the link in a mail starts with it"
            );
        };
        let from: Mailbox = from.parse().ok().context(
            "DOLTON_MAIL_FROM is not an address: write it as `Dolton <signin@example.com>`",
        )?;
        // the address holds the password: an error never shows it
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(&url)
            .ok()
            .context("DOLTON_SMTP_URL is not the address of an SMTP server: write it as `smtps://user:password@host:465`")?
            .timeout(Some(std::time::Duration::from_secs(15)))
            .build();
        Ok(Some(Mailer {
            way: Way::Smtp(Box::new(transport), from),
            base: base.trim_end_matches('/').to_string(),
        }))
    }

    /// A mailer that keeps each mail in the list and sends none (the tests).
    pub fn kept(base: &str) -> (Mailer, Arc<Mutex<Vec<Sent>>>) {
        let list = Arc::new(Mutex::new(Vec::new()));
        let mailer = Mailer {
            way: Way::Kept(list.clone()),
            base: base.trim_end_matches('/').to_string(),
        };
        (mailer, list)
    }

    /// The address that a link in a mail starts with.
    pub fn base(&self) -> &str {
        &self.base
    }

    pub async fn send(&self, to: &str, subject: &str, text: &str) -> Result<()> {
        let Some(to) = address(to) else {
            bail!("not an e-mail address");
        };
        match &self.way {
            Way::Kept(list) => {
                list.lock().unwrap().push(Sent {
                    to,
                    subject: subject.to_string(),
                    text: text.to_string(),
                });
            }
            Way::Smtp(transport, from) => {
                let mail = Message::builder()
                    .from(from.clone())
                    .to(Mailbox::new(None, to.parse()?))
                    .subject(subject)
                    .header(ContentType::TEXT_PLAIN)
                    .body(text.to_string())?;
                transport.send(mail).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_one_name_and_one_domain() {
        assert_eq!(
            address(" Zed.Tan+work@Example.com ").as_deref(),
            Some("zed.tan+work@example.com")
        );
        for bad in [
            "",
            "zed",
            "zed@",
            "@example.com",
            "zed@example",
            "zed@@example.com",
            "zed@example..com",
            "zed@-example.com",
            ".zed@example.com",
            "zed tan@example.com",
            "zed@example.com, eve@example.org",
            "zed@example.com\r\nBcc: eve@example.org",
            "Zed <zed@example.com>",
            "zed@exämple.com",
        ] {
            assert_eq!(address(bad), None, "{bad:?}");
        }
        assert_eq!(address(&format!("{}@example.com", "a".repeat(200))), None);
    }

    #[tokio::test]
    async fn a_kept_mail_is_in_the_list_and_a_bad_address_is_refused() {
        let (mailer, list) = Mailer::kept("https://door.example/");
        assert_eq!(mailer.base(), "https://door.example");
        mailer.send("Zed@Example.com", "s", "t").await.unwrap();
        assert!(mailer.send("zed", "s", "t").await.is_err());
        let list = list.lock().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].to, "zed@example.com");
    }
}
