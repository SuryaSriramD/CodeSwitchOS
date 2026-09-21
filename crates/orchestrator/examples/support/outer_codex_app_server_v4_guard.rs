//! Source-defined empty system-layer compatibility, never managed-input authority.
use super::*;

pub(super) use super::frozen_guard::{configuration, environment, native_presence, requirements};

pub(super) const EMPTY_SYSTEM_VERSION: &str =
    "sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a";

// The protocol already enforces these bounds. Repeat them before cloning the
// reduced validation view so direct synthetic calls have the same allocation cap.
fn bounded_shape(value: &Value, depth: usize, nodes: &mut usize) -> Result<()> {
    if depth > 16 || *nodes >= 4096 {
        return Err(problem("Configuration structure bound").into());
    }
    *nodes += 1;
    match value {
        Value::Object(map) => {
            if map.len() > 256 || map.keys().any(|key| key.len() > 1024) {
                return Err(problem("Configuration object bound").into());
            }
            for value in map.values() {
                bounded_shape(value, depth + 1, nodes)?;
            }
        }
        Value::Array(items) => {
            if items.len() > 256 {
                return Err(problem("Configuration array bound").into());
            }
            for value in items {
                bounded_shape(value, depth + 1, nodes)?;
            }
        }
        Value::String(value) if value.len() > 32768 => {
            return Err(problem("Configuration string bound").into());
        }
        _ => {}
    }
    Ok(())
}

struct CountBytes(usize);
impl io::Write for CountBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| problem("Configuration byte bound"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn config_read(value: &Value, config_path: &Path, expected: &[u8]) -> Result<()> {
    bounded_shape(value, 0, &mut 0)?;
    serde_json::to_writer(CountBytes(protocol::LINE_CAP), value)?;
    let layers = value["layers"]
        .as_array()
        .ok_or_else(|| problem("Missing configuration layers"))?;
    if layers.len() != 3
        || layers[0]["name"]["type"] != "sessionFlags"
        || layers[1]["name"]["type"] != "user"
    {
        return Err(problem("Fixed ordered configuration layers required").into());
    }
    let system = layers[2]
        .as_object()
        .ok_or_else(|| problem("Fixed empty system layer required"))?;
    if system
        .keys()
        .any(|key| !["name", "version", "config", "disabledReason"].contains(&key.as_str()))
        || system.get("name") != Some(&json!({"type":"system","file":"/etc/codex/config.toml"}))
        || system.get("version").and_then(Value::as_str) != Some(EMPTY_SYSTEM_VERSION)
        || system.get("config") != Some(&json!({}))
        || system
            .get("disabledReason")
            .is_some_and(|reason| !reason.is_null())
    {
        return Err(problem("Fixed empty system layer differs").into());
    }
    let origins = value["origins"]
        .as_object()
        .ok_or_else(|| problem("Origins missing"))?;
    if origins
        .values()
        .any(|origin| origin["name"]["type"] == "system")
    {
        return Err(problem("Empty system layer cannot supply origins").into());
    }

    // The original raw value remains the protocol transcript/report input.
    // This bounded view removes only the authenticated empty layer, then uses
    // the immutable guard for every effective/user/session/origin predicate.
    let mut validation_view = value.clone();
    validation_view["layers"]
        .as_array_mut()
        .ok_or_else(|| problem("Configuration layers changed"))?
        .remove(2);
    frozen_guard::config_read(&validation_view, config_path, expected)
}
