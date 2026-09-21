//! A conservative known-pattern screen, not a general secret-detection guarantee.
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

fn patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| [
        r"\bsk-(?:proj-|ant-api\d+-|ant-oat\d+-)?[A-Za-z0-9_-]{16,}",
        r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})",
        r"\bAKIA[0-9A-Z]{16}\b",
        r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
        r"(?i)Bearer\s+[A-Za-z0-9._~+/-]{8,}=*",
        r"(?s)-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----.*?-----END (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----",
        r#"(?i)(?:access_token|refresh_token|api_key|authorization|client_secret)[\s"'=:\\]+[A-Za-z0-9._~+/-]{8,}=*"#,
    ].into_iter().map(|pattern| Regex::new(pattern).expect("static redaction expression")).collect())
}

pub(crate) fn contains_sensitive(value: &str) -> bool {
    patterns().iter().any(|pattern| pattern.is_match(value))
}

/// Reject recognizable plaintext credentials without changing any bytes. Lossy UTF-8 preserves
/// ASCII patterns inside binary assets. This is a known-pattern screen, not general secret detection.
pub fn screen_bytes(value: &[u8]) -> crate::Result<()> {
    if contains_sensitive(&String::from_utf8_lossy(value)) {
        return Err(crate::Error::SensitiveData);
    }
    Ok(())
}

/// Explicitly screen text before persistence or provider-bound compilation.
pub fn redact_text(value: &str) -> String {
    patterns().iter().fold(value.to_owned(), |text, pattern| {
        pattern.replace_all(&text, "[REDACTED]").into_owned()
    })
}

/// Redact string values recursively; recognized credential fields are redacted in full.
pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_text(text)),
        Value::Array(values) => Value::Array(values.iter().map(redact_value).collect()),
        Value::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, value)| {
                    let sensitive_field = matches!(
                        key.to_ascii_lowercase().as_str(),
                        "access_token"
                            | "refresh_token"
                            | "api_key"
                            | "authorization"
                            | "client_secret"
                            | "password"
                    );
                    (
                        redact_text(key),
                        if sensitive_field {
                            Value::String("[REDACTED]".into())
                        } else {
                            redact_value(value)
                        },
                    )
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::screen_bytes;

    #[test]
    fn binary_screen_preserves_bytes_and_detects_embedded_plaintext_credentials() {
        let safe = [0xff, 0x80, 0, 0x23, b'a'];
        assert!(screen_bytes(&safe).is_ok());
        assert_eq!(safe, [0xff, 0x80, 0, 0x23, b'a']);
        for credential in [
            "sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890",
            "Bearer abcdef1234567890",
            "api_key=abcdefghijklmnopqrstuvwxyz",
        ] {
            let mut bytes = vec![0xff, 0];
            bytes.extend_from_slice(credential.as_bytes());
            bytes.push(0xfe);
            assert!(matches!(
                screen_bytes(&bytes),
                Err(crate::Error::SensitiveData)
            ));
            assert!(bytes
                .windows(credential.len())
                .any(|window| window == credential.as_bytes()));
        }
    }
}
