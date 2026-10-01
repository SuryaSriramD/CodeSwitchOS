//! Stop the pinned runtime's command sessions before closing its app-server.
//! These are provider-scoped handles, never operating-system process IDs.
use super::{frame, valid_id, Frame, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_COMMANDS: usize = 512;

#[derive(Default)]
pub(super) struct Commands {
    known: BTreeMap<String, String>,
    running: BTreeSet<String>,
    uncertain: bool,
}

impl Commands {
    pub fn start(&mut self, item: &Value) -> Result<()> {
        let id = item["id"].as_str().ok_or("Command identity is missing")?;
        valid_id(id)?;
        let command = item["command"].as_str().ok_or("Command text is missing")?;
        if self.known.len() >= MAX_COMMANDS || self.known.contains_key(id) {
            return Err("Command identity was repeated or exceeded the turn limit".into());
        }
        self.known.insert(id.into(), command.into());
        self.running.insert(id.into());
        Ok(())
    }

    pub fn finish(&mut self, item: &Value) -> Result<()> {
        let id = item["id"]
            .as_str()
            .ok_or("Command completion identity is missing")?;
        if self.known.get(id).map(String::as_str) != item["command"].as_str()
            || !self.running.remove(id)
        {
            return Err("Command completion does not match an active command".into());
        }
        // The pinned runtime can synthesize -1 while terminating a PTY, before
        // its OS waiter has confirmed exit. Do not turn that into writer release.
        match item["status"].as_str() {
            Some("declined") => {}
            Some("completed" | "failed") => {
                self.uncertain |= !item["exitCode"].as_i64().is_some_and(|code| code >= 0);
            }
            _ => return Err("Command completion has no terminal status".into()),
        }
        Ok(())
    }

    pub fn active(&self) -> bool {
        !self.running.is_empty()
    }

    pub fn settled(&self) -> bool {
        !self.active() && !self.uncertain
    }
}

enum Pending {
    List,
    Terminate,
}

#[derive(Default)]
pub(super) struct Cleanup {
    pending: Option<(String, Pending)>,
    serial: u64,
    cursor: Option<String>,
    cursors: BTreeSet<String>,
    handles: VecDeque<String>,
    seen: BTreeSet<String>,
    empty: bool,
}

impl Cleanup {
    pub fn confirmed_empty(&self) -> bool {
        self.empty && self.pending.is_none()
    }

    pub fn next(&mut self, thread: &str) -> Option<Frame> {
        if self.pending.is_some() {
            return None;
        }
        self.empty = false;
        self.serial += 1;
        let id = format!("codeswitch-stop-{}", self.serial);
        if let Some(process) = self.handles.front().filter(|_| self.cursor.is_none()) {
            self.pending = Some((id.clone(), Pending::Terminate));
            Some(frame(
                json!({"id":id,"method":"thread/backgroundTerminals/terminate","params":{"threadId":thread,"processId":process}}),
                false,
                None,
            ))
        } else {
            self.pending = Some((id.clone(), Pending::List));
            Some(frame(
                json!({"id":id,"method":"thread/backgroundTerminals/list","params":{"threadId":thread,"cursor":self.cursor,"limit":128}}),
                false,
                None,
            ))
        }
    }

    pub fn expects(&self, id: &Value) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|(expected, _)| id.as_str() == Some(expected))
    }

    pub fn response(&mut self, id: &Value, result: &Value, commands: &Commands) -> Result<()> {
        if !self.expects(id) {
            return Err("Command cleanup reply does not match its request".into());
        }
        match self.pending.take().expect("matched cleanup request").1 {
            Pending::List => {
                let entries = result["data"]
                    .as_array()
                    .ok_or("Command cleanup listing is invalid")?;
                if entries.len() > 128 {
                    return Err("Command cleanup listing exceeded its page limit".into());
                }
                for entry in entries {
                    let item = entry["itemId"]
                        .as_str()
                        .ok_or("Cleanup command identity is missing")?;
                    let process = entry["processId"]
                        .as_str()
                        .ok_or("Cleanup process handle is missing")?;
                    valid_id(process)?;
                    // Never terminate a handle from another turn, even within
                    // the resumed native conversation. Retain uncertainty.
                    if !commands.known.contains_key(item)
                        || self.seen.len() >= MAX_COMMANDS
                        || !self.seen.insert(process.into())
                    {
                        return Err("Command cleanup identity is unknown or repeated".into());
                    }
                    self.handles.push_back(process.into());
                }
                self.cursor = match result.get("nextCursor") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(cursor)) if !cursor.is_empty() && cursor.len() <= 4096 => {
                        if self.cursors.len() >= 16 || !self.cursors.insert(cursor.clone()) {
                            return Err("Command cleanup pagination did not converge".into());
                        }
                        Some(cursor.clone())
                    }
                    _ => return Err("Command cleanup cursor is invalid".into()),
                };
                // Finish the bounded listing before issuing any termination.
                if self.cursor.is_none() && self.handles.is_empty() {
                    self.empty = true;
                    self.seen.clear();
                    self.cursors.clear();
                }
            }
            Pending::Terminate => {
                if result["terminated"] != true {
                    return Err("The runtime did not confirm command cleanup".into());
                }
                self.handles.pop_front();
                if self.handles.is_empty() {
                    self.seen.clear();
                    self.cursors.clear();
                    self.cursor = None;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, code: Value) -> Value {
        json!({"id":id,"command":"fixture command","status":"completed","exitCode":code})
    }
    fn request(cleanup: &mut Cleanup) -> Value {
        serde_json::from_slice(&cleanup.next("owned-thread").unwrap().bytes).unwrap()
    }
    fn list(
        cleanup: &mut Cleanup,
        commands: &Commands,
        data: Value,
        cursor: Value,
    ) -> Result<Value> {
        let request = request(cleanup);
        assert_eq!(request["method"], "thread/backgroundTerminals/list");
        cleanup.response(
            &request["id"],
            &json!({"data":data,"nextCursor":cursor}),
            commands,
        )?;
        Ok(request)
    }

    #[test]
    fn cleanup_collects_all_pages_then_reconciles_each_scoped_handle() {
        let mut commands = Commands::default();
        for id in ["a", "b"] {
            commands.start(&item(id, Value::Null)).unwrap();
        }
        let mut cleanup = Cleanup::default();
        let first = list(
            &mut cleanup,
            &commands,
            json!([{"itemId":"a","processId":"handle-a"}]),
            json!("page-2"),
        )
        .unwrap();
        let second = list(
            &mut cleanup,
            &commands,
            json!([{"itemId":"b","processId":"handle-b"}]),
            Value::Null,
        )
        .unwrap();
        assert_eq!(second["params"]["cursor"], "page-2");
        assert_ne!(first["id"], second["id"]);
        assert!(!cleanup.expects(&first["id"]));
        for process in ["handle-a", "handle-b"] {
            let request = request(&mut cleanup);
            assert_eq!(request["method"], "thread/backgroundTerminals/terminate");
            assert_eq!(
                request["params"],
                json!({"threadId":"owned-thread","processId":process})
            );
            cleanup
                .response(&request["id"], &json!({"terminated":true}), &commands)
                .unwrap();
        }
        assert!(!cleanup.confirmed_empty());
        list(&mut cleanup, &commands, json!([]), Value::Null).unwrap();
        assert!(cleanup.confirmed_empty());
        assert!(
            !commands.settled(),
            "RPC cleanup cannot manufacture command exit evidence"
        );
    }

    #[test]
    fn cleanup_rejects_foreign_duplicate_and_oversized_handles() {
        let mut commands = Commands::default();
        commands.start(&item("owned", Value::Null)).unwrap();
        for data in [
            json!([{"itemId":"foreign","processId":"a"}]),
            json!([{"itemId":"owned","processId":"a"},{"itemId":"owned","processId":"a"}]),
            Value::Array(vec![json!({"itemId":"owned","processId":"a"}); 129]),
        ] {
            assert!(list(&mut Cleanup::default(), &commands, data, Value::Null).is_err());
        }
    }

    #[test]
    fn cleanup_rejects_repeated_or_excessive_cursors_and_stale_replies() {
        let commands = Commands::default();
        let mut cleanup = Cleanup::default();
        let original = list(&mut cleanup, &commands, json!([]), json!("same")).unwrap();
        let next = request(&mut cleanup);
        assert!(cleanup
            .response(&original["id"], &json!({"data":[]}), &commands)
            .is_err());
        assert!(cleanup
            .response(
                &next["id"],
                &json!({"data":[],"nextCursor":"same"}),
                &commands
            )
            .is_err());
        let mut cleanup = Cleanup::default();
        for i in 0..16 {
            list(
                &mut cleanup,
                &commands,
                json!([]),
                json!(format!("cursor-{i}")),
            )
            .unwrap();
        }
        assert!(list(&mut cleanup, &commands, json!([]), json!("excess")).is_err());
    }

    #[test]
    fn command_exit_uncertainty_is_sticky_and_completions_are_identity_bound() {
        for status in ["completed", "failed"] {
            for code in [json!(0), json!(143), json!(-1), json!(-15), Value::Null] {
                let mut commands = Commands::default();
                let mut first = item("a", code.clone());
                first["status"] = json!(status);
                commands.start(&first).unwrap();
                commands.finish(&first).unwrap();
                let second = item("b", json!(0));
                commands.start(&second).unwrap();
                commands.finish(&second).unwrap();
                assert_eq!(
                    commands.settled(),
                    code.as_i64().is_some_and(|value| value >= 0)
                );
                assert!(commands.finish(&second).is_err());
            }
        }
        let mut commands = Commands::default();
        commands.start(&item("a", Value::Null)).unwrap();
        assert!(commands.finish(&item("other", json!(0))).is_err());
        assert!(commands.active());
    }
}
