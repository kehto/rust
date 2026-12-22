//! An in-memory Git fixture. Git object IDs cover the type and byte length
//! header as well as the uncompressed body.

use crate::{decode_base64, encode_base64, linux_distros, store::text};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, BTreeSet};

/// Author, committer and tagger header used by the NAP-GIT draft vectors.
pub const DEFAULT_GIT_IDENTITY: &str = "Example <example@example.org> 0 +0000";

/// Kind of an immutable Git object.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GitObjectKind {
    /// Raw file contents.
    Blob,
    /// Directory entries.
    Tree,
    /// A snapshot and its parent history.
    Commit,
    /// An annotated reference to another object.
    Tag,
}

impl GitObjectKind {
    fn name(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Commit => "commit",
            Self::Tag => "tag",
        }
    }

    pub(super) fn oid(self, body: &[u8]) -> String {
        let header = format!("{} {}\0", self.name(), body.len());
        hex::encode(
            Sha1::new()
                .chain_update(header)
                .chain_update(body)
                .finalize(),
        )
    }
}

/// One object in a [GitObjectStore]. Its body omits the Git hash header.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GitStoredObject {
    /// Type recorded in the object header.
    pub kind: GitObjectKind,
    /// Uncompressed body, encoded as standard base64 in JSON snapshots.
    #[serde(with = "body")]
    pub body: Vec<u8>,
}

mod body {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode_base64(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        decode_base64(&String::deserialize(d)?)
            .ok_or_else(|| D::Error::custom("invalid Git object body"))
    }
}

/// Immutable Git objects keyed by their full SHA-1 object IDs.
///
/// ```
/// use kehto_mocks::{GitObjectKind, GitObjectStore};
/// let mut store = GitObjectStore::new();
/// let id = store.put(GitObjectKind::Blob, b"Hello\n");
/// assert_eq!(id, "e965047ad7c57865823c7d992b1d046ea66edf78");
/// assert_eq!(store.get(&id).unwrap().body, b"Hello\n");
/// ```
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct GitObjectStore {
    objects: BTreeMap<String, GitStoredObject>,
}

impl GitObjectStore {
    /// Start with an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert an object once. Identical input yields the same ID.
    pub fn put(&mut self, kind: GitObjectKind, body: impl AsRef<[u8]>) -> String {
        let body = body.as_ref();
        let oid = kind.oid(body);
        self.objects.insert(
            oid.clone(),
            GitStoredObject {
                kind,
                body: body.to_vec(),
            },
        );
        oid
    }

    /// Look up a body, verifying its Git object ID before returning it.
    pub fn get(&self, oid: &str) -> Option<&GitStoredObject> {
        self.objects
            .get(oid)
            .filter(|object| object.kind.oid(&object.body) == oid)
    }

    /// Count unique stored objects.
    pub fn size(&self) -> usize {
        self.objects.len()
    }

    /// Follow parent headers from the descendant. An ID is its own ancestor.
    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut pending = vec![descendant];
        while let Some(oid) = pending.pop() {
            if oid == ancestor {
                return true;
            }
            if seen.insert(oid)
                && let Some(obj) = self.get(oid)
                && obj.kind == GitObjectKind::Commit
            {
                pending.extend(Commit::parse(&obj.body).parents);
            }
        }
        false
    }

    pub(super) fn commit(
        &mut self,
        tree: &str,
        parent: Option<&str>,
        identity: &str,
        message: &str,
    ) -> String {
        let parent = parent
            .map(|id| format!("parent {id}\n"))
            .unwrap_or_default();
        self.put(
            GitObjectKind::Commit,
            format!("tree {tree}\n{parent}author {identity}\ncommitter {identity}\n\n{message}"),
        )
    }

    pub(super) fn tree(&mut self, mut entries: Vec<GitTreeEntryRaw>) -> String {
        // Git sorts a directory as if its name had a trailing slash.
        entries.sort_by(|a, b| a.sort_key().cmp(b.sort_key()));
        let mut body = Vec::new();
        for entry in entries {
            body.extend(entry.mode.raw());
            body.push(b' ');
            body.extend(entry.name);
            body.push(0);
            body.extend(hex::decode(entry.oid).expect("stored Git object id"));
        }
        self.put(GitObjectKind::Tree, body)
    }

    pub(super) fn byte_len(&self) -> usize {
        self.objects.values().map(|object| object.body.len()).sum()
    }
}

pub(super) struct Commit<'a> {
    pub tree: &'a str,
    pub parents: Vec<&'a str>,
    pub author: &'a str,
    pub committer: &'a str,
    pub message: &'a str,
}

impl<'a> Commit<'a> {
    pub fn parse(body: &'a [u8]) -> Self {
        let (headers, message) = std::str::from_utf8(body)
            .unwrap_or_default()
            .split_once("\n\n")
            .unwrap_or_default();
        let header = |name| {
            headers
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .unwrap_or_default()
        };
        Self {
            tree: header("tree "),
            parents: headers
                .lines()
                .filter_map(|line| line.strip_prefix("parent "))
                .collect(),
            author: header("author "),
            committer: header("committer "),
            message,
        }
    }
}

/// Allowed entry modes. The mock never follows links or opens submodules.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum GitTreeMode {
    /// Directory.
    #[serde(rename = "040000")]
    Tree,
    /// Regular file.
    #[serde(rename = "100644")]
    File,
    /// Executable file.
    #[serde(rename = "100755")]
    Executable,
    /// Symbolic link stored as data.
    #[serde(rename = "120000")]
    Symlink,
    /// Commit in another repository.
    #[serde(rename = "160000")]
    Gitlink,
}

impl GitTreeMode {
    /// Byte representation at the start of a Git tree entry.
    pub fn raw(self) -> &'static [u8] {
        match self {
            Self::Tree => b"40000",
            Self::File => b"100644",
            Self::Executable => b"100755",
            Self::Symlink => b"120000",
            Self::Gitlink => b"160000",
        }
    }
}

/// A tree entry keeps its original name bytes, including non-UTF-8 names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitTreeEntryRaw {
    /// One path component.
    pub name: Vec<u8>,
    /// Mode stored in this tree.
    pub mode: GitTreeMode,
    /// Lowercase hexadecimal ID.
    pub oid: String,
}

impl GitTreeEntryRaw {
    fn sort_key(&self) -> impl Iterator<Item = u8> + '_ {
        self.name
            .iter()
            .copied()
            .chain((self.mode == GitTreeMode::Tree).then_some(b'/'))
    }

    /// Decode an uncompressed tree body, preserving the stored ordering.
    pub fn decode_tree(mut body: &[u8]) -> Option<Vec<Self>> {
        let mut entries = Vec::new();
        while !body.is_empty() {
            let space = body.iter().position(|&b| b == b' ')?;
            let mode = [
                GitTreeMode::Tree,
                GitTreeMode::File,
                GitTreeMode::Executable,
                GitTreeMode::Symlink,
                GitTreeMode::Gitlink,
            ]
            .into_iter()
            .find(|mode| mode.raw() == &body[..space])?;
            let rest = &body[space + 1..];
            let nul = rest.iter().position(|&b| b == 0)?;
            let name = &rest[..nul];
            if name.is_empty() || name.contains(&b'/') {
                return None;
            }
            let (oid, tail) = rest[nul + 1..].split_at_checked(20)?;
            entries.push(Self {
                name: name.to_vec(),
                mode,
                oid: hex::encode(oid),
            });
            body = tail;
        }
        Some(entries)
    }
}

/// Seeded repository with two commits and the annotated `v0.1` tag.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeededGitRepo {
    /// Object store containing both revisions.
    pub store: GitObjectStore,
    /// Initial branch and tag values.
    pub refs: BTreeMap<String, String>,
    /// Root commit followed by the tip of `main`.
    pub commits: [String; 2],
}

/// Rebuild the web mock's `distro-notes` fixture using a host-selected identity.
///
/// ```
/// let repo = kehto_mocks::seed_distro_notes_repo(None);
/// assert_eq!(repo.refs["refs/heads/main"], repo.commits[1]);
/// assert!(repo.store.is_ancestor(&repo.commits[0], &repo.commits[1]));
/// ```
pub fn seed_distro_notes_repo(identity: Option<&str>) -> SeededGitRepo {
    let identity = identity.unwrap_or(DEFAULT_GIT_IDENTITY);
    let mut store = GitObjectStore::new();
    let file = |name: &str, oid: String| GitTreeEntryRaw {
        name: name.as_bytes().to_vec(),
        mode: GitTreeMode::File,
        oid,
    };
    let notes = |oid: String| GitTreeEntryRaw {
        name: b"notes".to_vec(),
        mode: GitTreeMode::Tree,
        oid,
    };
    let readme = file(
        "README.md",
        store.put(
            GitObjectKind::Blob,
            "# distro-notes\n\nNotes on Linux distribution images.\n",
        ),
    );
    let debian = file(
        "debian.md",
        store.put(
            GitObjectKind::Blob,
            "# Debian 12.7.0\n\nFile: debian-12.7.0-amd64-netinst.iso\n",
        ),
    );
    let folder = store.tree(vec![debian.clone()]);
    let root = store.tree(vec![readme.clone(), notes(folder)]);
    let first = store.commit(&root, None, identity, "Add distro notes\n");
    let arch = file(
        "arch.md",
        store.put(
            GitObjectKind::Blob,
            "# Arch Linux 2024.11.01\n\nFile: archlinux-2024.11.01-x86_64.iso\n",
        ),
    );
    let sums: String = linux_distros()
        .iter()
        .map(|image| format!("{}  {}\n", text(&image["sha256"]), text(&image["fileName"])))
        .collect();
    let checksum = file("SHA256SUMS", store.put(GitObjectKind::Blob, sums));
    let folder = store.tree(vec![debian, arch]);
    let root = store.tree(vec![readme, checksum, notes(folder)]);
    let second = store.commit(&root, Some(&first), identity, "Add SHA256SUMS\n");
    let tag = store.put(
        GitObjectKind::Tag,
        format!("object {first}\ntype commit\ntag v0.1\ntagger {identity}\n\nFirst notes\n"),
    );
    SeededGitRepo {
        store,
        refs: BTreeMap::from([
            ("refs/heads/main".into(), second.clone()),
            ("refs/tags/v0.1".into(), tag),
        ]),
        commits: [first, second],
    }
}
