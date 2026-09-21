//! Strict bounded text/portable data codec. Imported origin fields are historical
//! claims only; they are never deserialized into a runtime or execution owner.
use super::*;

pub(super) const FORMAT: &str = "codeswitchos.history.v1";
pub(super) const SECTION: usize = 16 * 1024;
pub(super) const RAW: usize = 1024 * 1024;
pub(super) const INPUT: usize = 4 * 1024 * 1024;
pub(super) const DOCS: usize = 64;
pub(super) const PAGE: usize = 16;
pub(super) const MAX_REVISION: u64 = 9_007_199_254_740_991;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Portable {
    pub format: String,
    pub documents: Vec<PortableDocument>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PortableDocument {
    pub file_name: String,
    pub raw_hash: String,
    pub text: String,
    pub origin: HistoryOrigin,
    pub container: HistoryContainer,
}
#[derive(Clone)]
pub(super) struct Document {
    pub id: Uuid,
    pub file_name: String,
    pub text: String,
    pub origin: HistoryOrigin,
    pub prior_container: Option<HistoryContainer>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Section {
    pub start: usize,
    pub end: usize,
    pub hash: String,
}

pub(super) fn limits() -> HistoryLimits {
    HistoryLimits {
        source_bytes: RAW,
        input_bytes: INPUT,
        documents: DOCS,
        sections_per_read: PAGE,
        section_bytes: SECTION,
        context_sections: PAGE,
        context_bytes: PAGE * SECTION,
        page: PAGE,
    }
}
pub(super) fn text(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > RAW
        || value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(invalid());
    }
    codeswitch_storage::screen_bytes(value.as_bytes()).map_err(|_| {
        Error::InvalidInput("The selected history contains unsupported or sensitive content".into())
    })
}
pub(super) fn name(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 256
        || value.chars().any(char::is_control)
        || value.contains(['/', '\\'])
    {
        return Err(invalid());
    }
    codeswitch_storage::screen_bytes(value.as_bytes()).map_err(|_| invalid())
}
pub(super) fn origin(value: &HistoryOrigin) -> Result<()> {
    name(&value.file_name)?;
    if !hash(&value.source_hash)
        || value.provider.is_some()
        || value.runtime_version.is_some()
        || value.native_id.is_some()
    {
        return Err(invalid());
    }
    if let Some(discovery) = &value.discovery {
        super::discovery::validate_provenance(discovery)?;
        super::discovery::validate_text_binding(value, &value.source_hash)?;
    }
    Ok(())
}
pub(super) fn container(value: &HistoryContainer) -> Result<()> {
    name(&value.file_name)?;
    if !hash(&value.source_hash) {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn decode(r: &HistoryPreviewRequest) -> Result<Vec<Document>> {
    name(&r.file_name)?;
    if r.content.len() > INPUT {
        return Err(limit());
    }
    let docs = match r.format {
        HistoryInputFormat::Text => {
            text(&r.content)?;
            vec![PortableDocument {
                file_name: r.file_name.clone(),
                raw_hash: sha(r.content.as_bytes()),
                text: r.content.clone(),
                origin: HistoryOrigin {
                    source_format: HistoryInputFormat::Text,
                    file_name: r.file_name.clone(),
                    source_hash: sha(r.content.as_bytes()),
                    provider: None,
                    runtime_version: None,
                    native_id: None,
                    discovery: None,
                },
                container: HistoryContainer {
                    source_format: HistoryInputFormat::Text,
                    file_name: r.file_name.clone(),
                    source_hash: sha(r.content.as_bytes()),
                },
            }]
        }
        HistoryInputFormat::CodeswitchosHistoryV1 => {
            codeswitch_storage::screen_bytes(r.content.as_bytes()).map_err(|_| invalid())?;
            let p: Portable = serde_json::from_str(&r.content).map_err(|_| invalid())?;
            if p.format != FORMAT {
                return Err(invalid());
            }
            p.documents
        }
    };
    if docs.is_empty() || docs.len() > DOCS {
        return Err(limit());
    }
    let mut total = 0usize;
    let mut out = Vec::new();
    for d in docs {
        name(&d.file_name)?;
        origin(&d.origin)?;
        container(&d.container)?;
        text(&d.text)?;
        super::discovery::validate_text_binding(&d.origin, &d.raw_hash)?;
        total = total.checked_add(d.text.len()).ok_or_else(limit)?;
        if total > RAW || d.raw_hash != sha(d.text.as_bytes()) {
            return Err(invalid());
        }
        out.push(Document {
            id: Uuid::new_v4(),
            file_name: d.file_name,
            text: d.text,
            origin: d.origin,
            prior_container: (r.format == HistoryInputFormat::CodeswitchosHistoryV1)
                .then_some(d.container),
        });
    }
    Ok(out)
}
pub(super) fn sections(value: &str) -> Vec<Section> {
    let mut out = vec![];
    let mut start = 0;
    while start < value.len() {
        let mut end = (start + SECTION).min(value.len());
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        out.push(Section {
            start,
            end,
            hash: sha(&value.as_bytes()[start..end]),
        });
        start = end;
    }
    out
}
pub(super) fn excerpt(value: &str) -> String {
    let mut end = value.len().min(512);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}
pub(super) fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
