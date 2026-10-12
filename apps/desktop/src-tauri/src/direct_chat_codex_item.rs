//! Shared pure mapping of pinned Codex completed items. Callers must first
//! authenticate their original session/turn and retain the source frame. These
//! are provider claims; no command tracking, permission, reply or settlement is
//! performed here. Both live and retained-batch consumers use this mapping.
use super::*;

pub(in crate::direct_chat) fn completed(root: &Path, item: &Value) -> Option<Effect> {
    match item["type"].as_str() {
        Some("agentMessage") => {
            let text = item["text"].as_str()?.to_owned();
            Some(match item["id"].as_str() {
                Some(id) => Effect::StreamMessage {
                    id: id.into(),
                    text,
                    complete: true,
                },
                None => Effect::Event(DemoEventKind::Message, text),
            })
        }
        Some("commandExecution") => Some(Effect::CommandCompleted {
            command: item["command"].as_str().unwrap_or("Command").into(),
            output: item["aggregatedOutput"].as_str().unwrap_or("").into(),
            exit_code: item["exitCode"].as_i64(),
        }),
        Some("fileChange") => {
            let paths = item["changes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v["path"].as_str())
                        .filter_map(|p| relative_changed_path(root, p))
                        .take(64)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let text = if paths.is_empty() {
                "Provider reported file changes; no in-project paths were available.".into()
            } else {
                paths.join("\n")
            };
            Some(Effect::FilesChanged { text, paths })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_claims_preserve_absent_and_negative_command_status() {
        for status in [Value::Null, json!(-1), json!(0), json!(23)] {
            let item = json!({"type":"commandExecution","command":"cargo check","aggregatedOutput":"reported output","exitCode":status});
            let Some(Effect::CommandCompleted {
                command,
                output,
                exit_code,
            }) = completed(Path::new("/workspace"), &item)
            else {
                panic!("command claim missing")
            };
            assert_eq!(command, "cargo check");
            assert_eq!(output, "reported output");
            assert_eq!(exit_code, status.as_i64());
        }
    }
    #[test]
    fn completed_text_and_files_keep_existing_projection_without_tool_dispatch() {
        let Some(Effect::StreamMessage { id, text, complete }) = completed(
            Path::new("/workspace"),
            &json!({"type":"agentMessage","id":"item-1","text":"Done"}),
        ) else {
            panic!("message missing")
        };
        assert_eq!(
            (id.as_str(), text.as_str(), complete),
            ("item-1", "Done", true)
        );
        let Some(Effect::FilesChanged { text, paths }) = completed(
            Path::new("/workspace"),
            &json!({"type":"fileChange","changes":[{"path":"src/main.rs"},{"path":"/foreign/file"},{"path":"../outside"}]}),
        ) else {
            panic!("file claim missing")
        };
        assert_eq!(paths, ["src/main.rs"]);
        assert_eq!(text, "src/main.rs");
        assert!(completed(
            Path::new("/workspace"),
            &json!({"type":"dynamicToolCall","arguments":{"command":"write"}})
        )
        .is_none());
    }
}
