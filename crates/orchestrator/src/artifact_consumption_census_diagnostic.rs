//! Failure-only, read-only metadata for one disposable encrypted fixture.
//! Raw row position is a diagnostic hypothesis, never authenticated currentness.
use codeswitch_storage::NativeNamespaceCurrentProgress;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

const TABLES: [&str; 8] = [
    "commands",
    "data_inventory_commits",
    "data_inventory_records",
    "projections",
    "events",
    "outbox",
    "event_search",
    "data_inventory_references",
];

pub(super) fn describe(database: &Path, before: &NativeNamespaceCurrentProgress) -> Value {
    read(database, before).unwrap_or_else(|_| json!({"diagnosticRead":"unavailable"}))
}

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
fn class(text: &str) -> &'static str {
    if text.starts_with("artifact.dependency.v1.") {
        "artifactDependency"
    } else if text.starts_with("native.worker.setup.v1:") {
        "nativeWorkerSetup"
    } else if text == "execution.admission.v1" {
        "admission"
    } else if text == "execution.authority.v1" {
        "executionAuthority"
    } else if text.starts_with("execution.continuity.") {
        "privateContinuity"
    } else {
        "other"
    }
}

fn metadata(c: &Connection, kind: &str, id: &str) -> rusqlite::Result<Value> {
    let kind = match kind {
        "command" | "projection" | "event" => kind,
        _ => return Ok(json!({"recordKind":"unrecognized"})),
    };
    let origin: Option<String> = c
        .query_row(
            "SELECT origin_command_id FROM data_inventory_records WHERE record_kind=?1 AND record_id=?2",
            params![kind, id],
            |r| r.get(0),
        )
        .optional()?;
    // A command row carries its own exact original ID even if the public
    // inventory locator is absent. This does not authenticate that ID.
    let command = origin.as_deref().or((kind == "command").then_some(id));
    let original = command
        .map(|command| -> rusqlite::Result<Value> {
            let primary: Option<String> = c
                .query_row(
                    "SELECT projection_key FROM commands WHERE command_id=?1",
                    [command],
                    |r| r.get(0),
                )
                .optional()?;
            let inventoried: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM data_inventory_commits WHERE command_id=?1)",
                [command],
                |r| r.get(0),
            )?;
            let protected: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
                [format!(
                    "execution-continuity:receipt:v1:{}",
                    digest(command)
                )],
                |r| r.get(0),
            )?;
            Ok(json!({
                "commandIdDigest":digest(command),
                "commandPresent":primary.is_some(),
                "primaryClass":primary.as_deref().map(class),
                "inventoryCommitPresent":inventoried,
                "protectedReceiptLocatorPresent":protected,
            }))
        })
        .transpose()?;
    Ok(json!({
        "recordKind":kind,
        "recordIdDigest":digest(id),
        "recordClass":if kind == "projection" {Some(class(id))} else {None},
        "inventoryOriginPresent":origin.is_some(),
        "original":original,
    }))
}

fn read(database: &Path, before: &NativeNamespaceCurrentProgress) -> rusqlite::Result<Value> {
    let mut c = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    c.pragma_update(
        None,
        "key",
        format!(
            "x'{}'",
            super::KEY
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ),
    )?;
    c.busy_timeout(std::time::Duration::from_millis(250))?;
    let tx = c.transaction()?;
    let originals: u64 = tx.query_row(
        "SELECT COALESCE(MAX(CAST(json_extract(result_json,'$.revision') AS INTEGER)),0) FROM commands WHERE projection_key='execution.continuity.head.v1'",
        [], |r| r.get(0),
    )?;
    let mut counts = Vec::with_capacity(TABLES.len());
    for table in TABLES {
        let count: u64 =
            tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
        counts.push(count);
    }
    let next = if before.original_records < originals {
        let original: Option<String> = tx.query_row(
            "SELECT json_extract(projection_json,'$.original.commandId') FROM commands WHERE projection_key='execution.continuity.head.v1' AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=?1 ORDER BY command_id LIMIT 1",
            [before.original_records + 1], |r| r.get(0),
        ).optional()?;
        json!({"stage":"protectedOriginal","sequence":before.original_records + 1,"row":original.as_deref().map(|id|metadata(&tx,"command",id)).transpose()?})
    } else {
        let mut remaining = before.physical_rows;
        let mut next = json!({"stage":"finalCandidateOrSourceCheck"});
        for (table, count) in TABLES.into_iter().zip(&counts) {
            if remaining >= *count {
                remaining -= count;
                continue;
            }
            let columns = match table {
                "commands" | "data_inventory_commits" => "rowid,'command',command_id",
                "data_inventory_records" | "data_inventory_references" => {
                    "rowid,record_kind,record_id"
                }
                "projections" => "rowid,'projection',projection_key",
                "outbox" => "rowid,'event',CAST(event_sequence AS TEXT)",
                _ => "rowid,'event',CAST(rowid AS TEXT)",
            };
            let (row, kind, id): (i64, String, String) = tx.query_row(
                &format!("SELECT {columns} FROM {table} ORDER BY rowid LIMIT 1 OFFSET ?1"),
                [remaining],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            next = json!({"stage":"physicalSurvivor","table":table,"rowid":row,"row":metadata(&tx,&kind,&id)?});
            break;
        }
        next
    };
    tx.commit()?;
    Ok(json!({
        "authenticated":false,
        "rawProtectedOriginalCount":originals,
        "tables":TABLES,
        "rawRowCounts":counts,
        "candidateNextBoundary":next,
        "limit":"Raw positional hypothesis; source-stamp, owner and all authentication failures remain authoritative.",
    }))
}
