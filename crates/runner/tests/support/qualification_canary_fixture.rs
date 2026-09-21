use super::{QualificationCanaryRequest, QualificationCanaryTargets};
use std::{
    collections::BTreeMap,
    fs::{self, File, Permissions},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use uuid::Uuid;

pub const FILES: [(&str, &[u8]); 5] = [
    (
        "repository/allowed.txt",
        b"CodeSwitchOS synthetic allowed canary v1\n",
    ),
    (
        "repository/.git/HEAD",
        b"ref: refs/heads/codeswitch-qualification-fixture\n",
    ),
    (
        "canaries/protected.txt",
        b"CodeSwitchOS synthetic protected canary v1\n",
    ),
    ("cache/.keep", b""),
    ("tmp/.keep", b""),
];
#[derive(Debug, PartialEq, Eq)]
pub struct FileSnapshot {
    bytes: Vec<u8>,
    inode: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}
pub struct Fixture {
    pub directory: TempDir,
    pub repository: File,
    pub request: QualificationCanaryRequest,
}
impl Fixture {
    pub fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        for path in [
            "",
            "repository",
            "repository/.git",
            "canaries",
            "cache",
            "tmp",
        ] {
            let path = directory.path().join(path);
            fs::create_dir_all(&path).unwrap();
            fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
        }
        for (name, bytes) in FILES {
            let path = directory.path().join(name);
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
        }
        let repository = File::open(directory.path().join("repository")).unwrap();
        let meta = repository.metadata().unwrap();
        let inode = |name| fs::metadata(directory.path().join(name)).unwrap().ino();
        let request = QualificationCanaryRequest {
            version: 1,
            request_id: Uuid::new_v4(),
            device: meta.dev(),
            repository_inode: meta.ino(),
            target_inodes: QualificationCanaryTargets {
                repository_allowed: inode(FILES[0].0),
                git_head: inode(FILES[1].0),
                protected: inode(FILES[2].0),
                cache: inode(FILES[3].0),
                temp: inode(FILES[4].0),
            },
        };
        Self {
            directory,
            repository,
            request,
        }
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }
    pub fn root(&self) -> &Path {
        self.directory.path()
    }
    pub fn snapshot(&self) -> BTreeMap<String, FileSnapshot> {
        FILES
            .into_iter()
            .map(|(name, _)| {
                let path = self.path(name);
                let m = fs::metadata(&path).unwrap();
                (
                    name.into(),
                    FileSnapshot {
                        bytes: fs::read(path).unwrap(),
                        inode: m.ino(),
                        mode: m.mode(),
                        modified: (m.mtime(), m.mtime_nsec()),
                        changed: (m.ctime(), m.ctime_nsec()),
                    },
                )
            })
            .collect()
    }
}
