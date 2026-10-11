//! Structured immutable commit inspection. User filters and commit messages are
//! data; only validated full object IDs become revision arguments.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryCursor {
    pub refs_token: String,
    pub offset: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryCommit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub authored_at: String,
    pub subject: String,
    pub refs: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryPage {
    pub refs_token: String,
    pub commits: Vec<HistoryCommit>,
    pub next_cursor: Option<HistoryCursor>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitFiles {
    pub commit: String,
    pub parent: Option<String>,
    pub parents: Vec<String>,
    pub files: Vec<CommitFile>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitDiff {
    pub commit: String,
    pub parent: Option<String>,
    pub path: String,
    pub patch: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub binary: bool,
    pub truncated: bool,
}
fn oid(value: &str) -> ScmResult<()> {
    if !matches!(value.len(), 40 | 64) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ScmError::Invalid("Choose a full commit object ID".into()));
    }
    Ok(())
}
impl GitEngine {
    fn history_refs(&self, repo: &GitRepository) -> ScmResult<(String, bool)> {
        self.verify_repository(repo)?;
        let refs = self.read(
            repo.root(),
            &["for-each-ref", "--format=%(refname)%00%(objectname)"],
        )?;
        let head = self.command(
            repo.root(),
            &argv(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]),
            &[],
            false,
        )?;
        if head.uncertain {
            return Err(ScmError::OutputLimit);
        }
        let has_head = match head.code {
            Some(0) => {
                oid(line(&head.stdout)?.as_str())?;
                true
            }
            Some(1) if head.stdout.is_empty() => false,
            _ => {
                return Err(ScmError::GitFailed(
                    String::from_utf8_lossy(&head.stderr).into_owned(),
                ))
            }
        };
        let mut digest = Sha256::new();
        digest_part(&mut digest, &refs);
        digest_part(&mut digest, &head.stdout);
        Ok((format!("{:x}", digest.finalize()), has_head))
    }
    pub fn history_page(
        &self,
        repo: &GitRepository,
        cursor: Option<&HistoryCursor>,
        limit: usize,
    ) -> ScmResult<HistoryPage> {
        if !(1..=100).contains(&limit) || cursor.is_some_and(|c| c.offset > 100_000) {
            return Err(ScmError::Invalid("History page exceeds its limit".into()));
        }
        let (token, has_head) = self.history_refs(repo)?;
        if cursor.is_some_and(|c| c.refs_token != token) {
            return Err(ScmError::Changed);
        }
        let offset = cursor.map_or(0, |c| c.offset);
        let skip = format!("--skip={offset}");
        let count = format!("-n{}", limit + 1);
        let mut args = vec![
            "log",
            "--all",
            "--topo-order",
            "-z",
            "--format=%H%x00%P%x00%an%x00%aI%x00%s%x00%D",
            &skip,
            &count,
        ];
        if has_head {
            args.push("HEAD");
        }
        args.push("--");
        let data = self.read(repo.root(), &args)?;
        let mut fields = data.split(|b| *b == 0).collect::<Vec<_>>();
        if fields.last() == Some(&&[][..]) {
            fields.pop();
        }
        if fields.len() % 6 != 0 {
            return Err(ScmError::Protocol);
        }
        let mut commits = vec![];
        for values in fields.as_chunks::<6>().0 {
            let text = values
                .iter()
                .map(|v| {
                    std::str::from_utf8(v)
                        .map(str::to_owned)
                        .map_err(|_| ScmError::Protocol)
                })
                .collect::<ScmResult<Vec<_>>>()?;
            oid(&text[0])?;
            let parents = text[1]
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            for parent in &parents {
                oid(parent)?;
            }
            commits.push(HistoryCommit {
                id: text[0].clone(),
                parents,
                author: text[2].clone(),
                authored_at: text[3].clone(),
                subject: text[4].clone(),
                refs: text[5]
                    .split(", ")
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
            });
        }
        let next_cursor = (commits.len() > limit).then(|| HistoryCursor {
            refs_token: token.clone(),
            offset: offset + limit,
        });
        commits.truncate(limit);
        if self.history_refs(repo)?.0 != token {
            return Err(ScmError::Changed);
        }
        Ok(HistoryPage {
            refs_token: token,
            commits,
            next_cursor,
        })
    }
    pub fn commit_files(
        &self,
        repo: &GitRepository,
        commit: &str,
        selected_parent: Option<&str>,
    ) -> ScmResult<CommitFiles> {
        oid(commit)?;
        self.verify_repository(repo)?;
        let parents = line(&self.read(
            repo.root(),
            &["rev-list", "--parents", "-n", "1", commit, "--"],
        )?)?
        .split_whitespace()
        .skip(1)
        .map(str::to_owned)
        .collect::<Vec<_>>();
        let parent = selected_parent
            .map(str::to_owned)
            .or_else(|| parents.first().cloned());
        if parent.as_ref().is_some_and(|p| !parents.contains(p)) {
            return Err(ScmError::Invalid(
                "Select an actual parent of this commit".into(),
            ));
        }
        let data = if let Some(parent) = &parent {
            self.read(
                repo.root(),
                &[
                    "diff-tree",
                    "--no-commit-id",
                    "--name-status",
                    "-z",
                    "-r",
                    "-M",
                    parent,
                    commit,
                    "--",
                ],
            )?
        } else {
            self.read(
                repo.root(),
                &[
                    "diff-tree",
                    "--root",
                    "--no-commit-id",
                    "--name-status",
                    "-z",
                    "-r",
                    "-M",
                    commit,
                    "--",
                ],
            )?
        };
        let mut fields = data.split(|b| *b == 0).filter(|v| !v.is_empty());
        let mut files = vec![];
        while let Some(status) = fields.next() {
            let status = std::str::from_utf8(status)
                .map_err(|_| ScmError::Protocol)?
                .to_owned();
            let first = std::str::from_utf8(fields.next().ok_or(ScmError::Protocol)?)
                .map_err(|_| ScmError::Protocol)?
                .to_owned();
            valid_path(&first)?;
            let renamed = status.starts_with('R') || status.starts_with('C');
            let (path, old_path) = if renamed {
                let next = std::str::from_utf8(fields.next().ok_or(ScmError::Protocol)?)
                    .map_err(|_| ScmError::Protocol)?
                    .to_owned();
                valid_path(&next)?;
                (next, Some(first))
            } else {
                (first, None)
            };
            files.push(CommitFile {
                path,
                old_path,
                status,
            });
            if files.len() > MAX_FILES {
                return Err(ScmError::OutputLimit);
            }
        }
        self.verify_repository(repo)?;
        Ok(CommitFiles {
            commit: commit.into(),
            parent,
            parents,
            files,
        })
    }
    pub fn commit_diff(
        &self,
        repo: &GitRepository,
        commit: &str,
        parent: Option<&str>,
        path: &str,
    ) -> ScmResult<CommitDiff> {
        valid_path(path)?;
        let detail = self.commit_files(repo, commit, parent)?;
        let file = detail
            .files
            .iter()
            .find(|f| f.path == path)
            .ok_or_else(|| ScmError::Invalid("File is not changed by this commit".into()))?;
        let old = file.old_path.as_deref().unwrap_or(path);
        let before = detail
            .parent
            .as_ref()
            .map(|p| self.blob(repo, &format!("{p}:{old}")))
            .transpose()?
            .flatten();
        let after = self.blob(repo, &format!("{commit}:{path}"))?;
        let mut args = if let Some(parent) = &detail.parent {
            argv(&[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                parent,
                commit,
                "--",
                path,
            ])
        } else {
            argv(&[
                "show",
                "--format=",
                "--root",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                commit,
                "--",
                path,
            ])
        };
        if old != path {
            args.push(old.into());
        }
        let result = self.command(repo.root(), &args, &[], false)?;
        if result.uncertain {
            return Err(ScmError::OutputLimit);
        }
        if result.code != Some(0) {
            return Err(ScmError::GitFailed(bounded_text(&result.stderr, 2048)));
        }
        let binary = before
            .iter()
            .chain(after.iter())
            .any(|b| b.contains(&0) || std::str::from_utf8(b).is_err());
        let truncated = result.stdout.len() > MAX_PREVIEW
            || before
                .iter()
                .chain(after.iter())
                .any(|b| b.len() > MAX_PREVIEW);
        self.verify_repository(repo)?;
        Ok(CommitDiff {
            commit: commit.into(),
            parent: detail.parent,
            path: path.into(),
            patch: bounded_text(&result.stdout, MAX_PREVIEW),
            before: before.and_then(|b| (!binary).then(|| bounded_text(&b, MAX_PREVIEW))),
            after: after.and_then(|b| (!binary).then(|| bounded_text(&b, MAX_PREVIEW))),
            binary,
            truncated,
        })
    }
}
