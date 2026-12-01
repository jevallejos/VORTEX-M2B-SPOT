use std::fmt;
use std::time::Duration;

use serde::Serialize;

use crate::domain::error::InfraError;
use crate::domain::ports::NotifierPort;

#[derive(Clone)]
pub struct TelegramNotifier {
    agent: ureq::Agent,
    bot_token: String,
    chat_id: String,
    base_url: String,
}

impl fmt::Debug for TelegramNotifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelegramNotifier")
            .field(
                "bot_token",
                &if self.bot_token.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field("chat_id", &self.chat_id)
            .field("base_url", &self.base_url)
            .finish()
    }
}

#[derive(Serialize)]
struct SendMessageBody<'a> {
    chat_id: &'a str,
    text: &'a str,
}

const TELEGRAM_ERR_MAX_CHARS: usize = 240;

impl TelegramNotifier {
    pub fn new(bot_token: impl Into<String>, chat_id: impl Into<String>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout_read(Duration::from_secs(5))
            .build();
        Self {
            agent,
            bot_token: bot_token.into().trim().to_string(),
            chat_id: chat_id.into().trim().to_string(),
            base_url: "https://api.telegram.org".to_string(),
        }
    }

    fn redact_and_sanitize(&self, raw: &str) -> String {
        let redacted = if self.bot_token.is_empty() {
            raw.to_string()
        } else {
            raw.replace(&self.bot_token, "[REDACTED]")
        };

        let mut out = String::new();
        for ch in redacted.chars().take(TELEGRAM_ERR_MAX_CHARS) {
            if ch.is_control() {
                out.push(' ');
            } else {
                out.push(ch);
            }
        }
        out.trim().to_string()
    }
}

impl NotifierPort for TelegramNotifier {
    fn send_message(&self, text: &str) -> Result<(), InfraError> {
        if self.bot_token.is_empty() || self.chat_id.is_empty() {
            return Ok(());
        }

        let url = format!("{}/bot{}/sendMessage", self.base_url, self.bot_token);
        let body = SendMessageBody {
            chat_id: &self.chat_id,
            text,
        };
        let payload = serde_json::to_string(&body)
            .map_err(|e| InfraError::Notifier(format!("failed to serialize telegram body: {e}")))?;

        match self
            .agent
            .post(&url)
            .set("Content-Type", "application/json")
            .send_string(&payload)
        {
            Ok(resp) => {
                let status = resp.status();
                if (200..300).contains(&status) {
                    Ok(())
                } else {
                    Err(InfraError::Notifier(format!(
                        "telegram unexpected HTTP status {status}"
                    )))
                }
            }
            Err(ureq::Error::Status(code, resp)) => {
                let raw = resp.into_string().unwrap_or_default();
                let msg = self.redact_and_sanitize(&raw);
                Err(InfraError::Notifier(format!("telegram HTTP {code}: {msg}")))
            }
            Err(ureq::Error::Transport(t)) => {
                let msg = self.redact_and_sanitize(&t.to_string());
                Err(InfraError::Notifier(format!(
                    "telegram transport error: {msg}"
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_and_sanitize_hides_bot_token_strips_controls_and_caps_length() {
        let token = format!("{}:{}", "123456789", "AAH_super_secret_bot_token_XYZ");
        let notifier = TelegramNotifier::new(&token, "987654321");

        let transport_msg =
            format!("https://api.telegram.org/bot{token}/sendMessage: Dns Failed\r\nsecond\tline");
        let sanitized = notifier.redact_and_sanitize(&transport_msg);
        assert!(sanitized.contains("[REDACTED]"));
        assert!(!sanitized.contains(&token));
        assert!(!sanitized.contains("AAH_super_secret"));
        assert!(!sanitized.contains('\r'));
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains('\t'));

        let long_with_boundary_token = format!("{}bot{token}/sendMessage", "a".repeat(230));
        let capped = notifier.redact_and_sanitize(&long_with_boundary_token);
        assert!(capped.chars().count() <= TELEGRAM_ERR_MAX_CHARS);
        assert!(!capped.contains("123456789"));
        assert!(!capped.contains(&token));
    }
}
