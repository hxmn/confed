//! Attachments live in the page's hidden sidecar directory and are referenced
//! from the body with a relative link: `![alt](.Onboarding/diagram.png)`.

use crate::error::{ConfedError, Result};
use crate::frontmatter::AttachmentRef;
use crate::state::AttachmentRecord;
use sha2::{Digest, Sha256};
use std::path::Path;

/// Suffix on confed's own half-finished downloads. A pull that dies mid-stream
/// can leave one behind in the sidecar directory, so every reader of that
/// directory has to know it is scratch, not content.
pub use confed_api::PARTIAL_SUFFIX;

/// Is this one of confed's own scratch files rather than a page attachment?
#[must_use]
pub fn is_partial(name: &str) -> bool {
    name.ends_with(PARTIAL_SUFFIX)
}

/// Is this a name confed can keep an attachment under in a sidecar?
///
/// The name is the server's, and it becomes a path: one that would leave the
/// sidecar, or that is one of confed's own files in it, is not followed there.
#[must_use]
pub fn is_storable(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && name != crate::comments::COMMENTS_FILENAME
        && name != crate::paths::STORAGE_FILENAME
        && !is_partial(name)
        && (!cfg!(windows) || windows_allows(name))
}

/// Can Windows keep a file of this name? Not with `<>:"|?*` or a control
/// character in it, a trailing dot or space, or a device name (`CON`,
/// `aux.txt`).
#[must_use]
pub fn windows_allows(name: &str) -> bool {
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control())
        || name.ends_with(['.', ' '])
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    !device
}

/// Whether this system's files tell `A.png` from `a.png`: not on Windows or
/// macOS (by default), where two such attachments would be one file.
pub const NAMES_ARE_CASE_SENSITIVE: bool = !cfg!(any(windows, target_os = "macos"));

/// Delete stale partial downloads left in a sidecar directory by an interrupted
/// pull. Returns how many went. Unreadable entries are left alone.
pub fn remove_stale_partials(sidecar_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(sidecar_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.filter_map(std::result::Result::ok) {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_partial(name) && path.is_file() && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Content hash of a file on disk, used to decide whether to re-upload.
/// Streamed in chunks: an attachment can be larger than the memory confed
/// should take for it.
///
/// # Errors
///
/// Returns an error when the file cannot be read.
pub fn file_sha256(path: &Path) -> Result<String> {
    use std::io::Read;
    let read_error = |e| ConfedError::io(format!("reading {}", path.display()), e);
    let mut file = std::fs::File::open(path).map_err(read_error)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(read_error)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(crate::state::hex(&hasher.finalize()))
}

/// The size of a file in bytes, or `None` when it cannot be read.
#[must_use]
pub fn file_size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

/// What push should do with one attachment.
#[derive(Clone, Debug, PartialEq)]
pub enum AttachmentAction {
    /// New file in the sidecar directory.
    Upload {
        /// The name of the file.
        filename: String,
    },
    /// Existing attachment whose bytes changed.
    Reupload {
        /// The id of the attachment on the server.
        attachment_id: String,
        /// The name of the file.
        filename: String,
    },
    /// Recorded on the server but gone locally.
    Delete {
        /// The id of the attachment on the server.
        attachment_id: String,
        /// The name of the file.
        filename: String,
    },
    /// The file is the same on both sides.
    Unchanged {
        /// The name of the file.
        filename: String,
    },
}

impl AttachmentAction {
    /// The name of the file it concerns.
    #[must_use]
    pub fn filename(&self) -> &str {
        match self {
            AttachmentAction::Upload { filename }
            | AttachmentAction::Reupload { filename, .. }
            | AttachmentAction::Delete { filename, .. }
            | AttachmentAction::Unchanged { filename } => filename,
        }
    }

    /// Whether there is anything to send.
    #[must_use]
    pub fn is_change(&self) -> bool {
        !matches!(self, AttachmentAction::Unchanged { .. })
    }
}

/// Compare the sidecar directory against what the server has.
///
/// Files whose hash matches the recorded one are left alone; changed files are
/// re-uploaded as a new version; recorded attachments with no local file are
/// deletions — once their current version has been here to delete. One the
/// server has that was never downloaded, or has replaced since, is missing
/// because no pull brought it, not because anybody removed it. Files confed
/// cannot read are skipped rather than fatal.
/// What a push of the sidecar would send: [`diff_attachments`] less the
/// files that are as they were pulled.
///
/// # Errors
///
/// Returns an error when the sidecar directory cannot be read.
pub fn unpushed_attachments(
    sidecar_dir: &Path,
    recorded: &[AttachmentRecord],
) -> Result<Vec<AttachmentAction>> {
    Ok(diff_attachments(sidecar_dir, recorded)?
        .into_iter()
        .filter(|a| !matches!(a, AttachmentAction::Unchanged { .. }))
        .collect())
}

/// Compare the files in a sidecar directory with the attachments recorded at the last
/// sync.
///
/// # Errors
///
/// Returns an error when the sidecar directory cannot be read.
pub fn diff_attachments(
    sidecar_dir: &Path,
    recorded: &[AttachmentRecord],
) -> Result<Vec<AttachmentAction>> {
    let mut actions = Vec::new();
    let mut local: Vec<(String, std::path::PathBuf)> = Vec::new();

    if sidecar_dir.is_dir() {
        let entries = std::fs::read_dir(sidecar_dir)
            .map_err(|e| ConfedError::io(format!("reading {}", sidecar_dir.display()), e))?;
        for entry in entries.filter_map(std::result::Result::ok) {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // confed's own files and partial downloads are never attachments (ADR-0013#d145)
            if name == crate::comments::COMMENTS_FILENAME
                || name == crate::paths::STORAGE_FILENAME
                || name.starts_with('.')
                || is_partial(name)
            {
                continue;
            }
            local.push((name.to_string(), path));
        }
    }
    local.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in &local {
        match recorded.iter().find(|r| &r.filename == name) {
            Some(record) => {
                let hash = file_sha256(path)?;
                if record.sha256.as_deref() == Some(hash.as_str()) {
                    actions.push(AttachmentAction::Unchanged {
                        filename: name.clone(),
                    });
                } else {
                    actions.push(AttachmentAction::Reupload {
                        attachment_id: record.attachment_id.clone(),
                        filename: name.clone(),
                    });
                }
            }
            None => actions.push(AttachmentAction::Upload {
                filename: name.clone(),
            }),
        }
    }

    for record in recorded {
        // Asked of the disk: the scan leaves out dot-files (ADR-0013#d146)
        if record.downloaded && !sidecar_dir.join(&record.filename).is_file() {
            actions.push(AttachmentAction::Delete {
                attachment_id: record.attachment_id.clone(),
                filename: record.filename.clone(),
            });
        }
    }

    Ok(actions)
}

/// Frontmatter entries for a page's attachments.
///
/// The hash is given once the copy in the sidecar is the server's current
/// version: until then the recorded one describes an older file than the size
/// beside it.
#[must_use]
pub fn to_refs(records: &[AttachmentRecord]) -> Vec<AttachmentRef> {
    records
        .iter()
        .map(|r| AttachmentRef {
            id: r.attachment_id.clone(),
            file: r.filename.clone(),
            size: r.file_size,
            sha256: r.sha256.clone().filter(|_| r.downloaded),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The streamed hash is the hash of the whole file, across chunk edges.
    #[test]
    fn a_file_is_hashed_whole_in_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diagram.bin");
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        assert_eq!(
            file_sha256(&path).unwrap(),
            crate::state::hex(&hasher.finalize())
        );
    }

    fn record(id: &str, filename: &str, sha: &str) -> AttachmentRecord {
        AttachmentRecord {
            attachment_id: id.into(),
            page_id: "1".into(),
            filename: filename.into(),
            media_type: None,
            file_size: Some(3),
            version: 1,
            sha256: Some(sha.into()),
            downloaded: true,
        }
    }

    #[test]
    fn a_name_that_is_not_a_plain_file_in_the_sidecar_is_not_storable() {
        for name in [
            "diagram.png",
            "quarterly report (final).pdf",
            "Отчёт.txt",
            ".hidden",
        ] {
            assert!(is_storable(name), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            "../Other.md",
            "nested/file.png",
            "nested\\file.png",
            crate::comments::COMMENTS_FILENAME,
            crate::paths::STORAGE_FILENAME,
            ".video.webm.confed-part",
        ] {
            assert!(!is_storable(name), "{name:?}");
        }
    }

    #[test]
    fn names_windows_cannot_keep_are_known() {
        for name in [
            "a:b.png",
            "what?.txt",
            "CON",
            "aux.txt",
            "com1.log",
            "trailing.",
            "trailing ",
        ] {
            assert!(!windows_allows(name), "{name:?}");
        }
        for name in ["diagram.png", "con-call.txt", "COM0.txt", "Фото.jpg"] {
            assert!(windows_allows(name), "{name:?}");
        }
    }

    /// A file as it was pulled is nothing to push.
    #[test]
    fn a_pulled_file_is_not_unpushed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"abc").unwrap();
        let sha = file_sha256(&dir.path().join("a.txt")).unwrap();
        let recorded = [record("9", "a.txt", &sha)];
        assert_eq!(
            diff_attachments(dir.path(), &recorded).unwrap().len(),
            1,
            "listed unchanged"
        );
        assert!(
            unpushed_attachments(dir.path(), &recorded)
                .unwrap()
                .is_empty(),
            "{:?}",
            unpushed_attachments(dir.path(), &recorded).unwrap()
        );
        std::fs::write(dir.path().join("b.txt"), b"new").unwrap();
        assert_eq!(
            unpushed_attachments(dir.path(), &recorded).unwrap().len(),
            1
        );
    }

    #[test]
    fn unchanged_files_are_not_reuploaded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("diagram.png");
        std::fs::write(&file, b"abc").unwrap();
        let hash = file_sha256(&file).unwrap();

        let actions =
            diff_attachments(dir.path(), &[record("att1", "diagram.png", &hash)]).unwrap();
        assert_eq!(
            actions,
            vec![AttachmentAction::Unchanged {
                filename: "diagram.png".into()
            }]
        );
        assert!(!actions[0].is_change());
    }

    #[test]
    fn changed_bytes_become_a_new_version_of_the_same_attachment() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("diagram.png"), b"new content").unwrap();

        let actions =
            diff_attachments(dir.path(), &[record("att1", "diagram.png", "stale-hash")]).unwrap();
        assert_eq!(
            actions,
            vec![AttachmentAction::Reupload {
                attachment_id: "att1".into(),
                filename: "diagram.png".into()
            }]
        );
    }

    #[test]
    fn new_files_are_uploaded_and_missing_ones_deleted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("fresh.png"), b"x").unwrap();

        let actions = diff_attachments(dir.path(), &[record("att1", "gone.png", "h")]).unwrap();
        assert!(actions.contains(&AttachmentAction::Upload {
            filename: "fresh.png".into()
        }));
        assert!(actions.contains(&AttachmentAction::Delete {
            attachment_id: "att1".into(),
            filename: "gone.png".into()
        }));
    }

    #[test]
    fn an_attachment_that_never_came_down_is_not_one_somebody_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let mut unseen = record("att1", "new.png", "h");
        unseen.sha256 = None;
        unseen.downloaded = false;
        let mut replaced = record("att2", "replaced.png", "h");
        replaced.downloaded = false;

        let actions = diff_attachments(dir.path(), &[unseen, replaced]).unwrap();
        assert!(
            actions.is_empty(),
            "neither is a deletion to push: {actions:?}"
        );
    }

    #[test]
    fn a_dot_named_attachment_that_is_here_is_not_one_somebody_deleted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".editorconfig"), b"root = true").unwrap();
        let actions =
            diff_attachments(dir.path(), &[record("att1", ".editorconfig", "h")]).unwrap();
        assert!(actions.is_empty(), "{actions:?}");

        std::fs::remove_file(dir.path().join(".editorconfig")).unwrap();
        let actions =
            diff_attachments(dir.path(), &[record("att1", ".editorconfig", "h")]).unwrap();
        assert!(
            matches!(actions[..], [AttachmentAction::Delete { .. }]),
            "{actions:?}"
        );
    }

    #[test]
    fn the_frontmatter_gives_a_hash_only_for_the_copy_it_describes() {
        let current = record("att1", "a.png", "abc");
        let mut stale = record("att2", "b.png", "old");
        stale.downloaded = false;
        let refs = to_refs(&[current, stale]);
        assert_eq!(refs[0].sha256.as_deref(), Some("abc"));
        assert_eq!(
            refs[1].sha256, None,
            "the size beside it is the new version's"
        );
        assert_eq!(refs[1].file, "b.png");
    }

    #[test]
    fn confeds_own_sidecar_files_are_never_treated_as_attachments() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(crate::comments::COMMENTS_FILENAME),
            "# Comments\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join(crate::paths::STORAGE_FILENAME),
            "<p>body</p>",
        )
        .unwrap();
        std::fs::write(dir.path().join(".hidden"), "x").unwrap();

        assert!(
            diff_attachments(dir.path(), &[]).unwrap().is_empty(),
            "uploading these back to Confluence would be nonsense"
        );
    }

    #[test]
    fn a_partial_download_is_never_a_push_candidate() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("video.webm"), b"the whole thing").unwrap();
        std::fs::write(dir.path().join(".video.webm.confed-part"), b"the whole").unwrap();
        std::fs::write(dir.path().join("video.webm.confed-part"), b"the whole").unwrap();

        let actions = diff_attachments(dir.path(), &[]).unwrap();
        assert_eq!(
            actions,
            vec![AttachmentAction::Upload {
                filename: "video.webm".into()
            }],
            "only the completed download is content"
        );
    }

    #[test]
    fn stale_partials_are_swept_and_real_attachments_are_not() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("video.webm"), b"keep me").unwrap();
        std::fs::write(dir.path().join(".video.webm.confed-part"), b"scratch").unwrap();
        std::fs::write(dir.path().join("video.webm.confed-part"), b"scratch").unwrap();

        assert_eq!(remove_stale_partials(dir.path()), 2);
        assert!(
            dir.path().join("video.webm").exists(),
            "the attachment survives"
        );
        assert!(!dir.path().join(".video.webm.confed-part").exists());
        assert!(!dir.path().join("video.webm.confed-part").exists());

        assert_eq!(remove_stale_partials(&dir.path().join("nope")), 0);
    }

    #[test]
    fn a_page_with_no_sidecar_directory_has_no_attachments() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        assert!(
            diff_attachments(&missing, &[]).unwrap().is_empty(),
            "{:?}",
            diff_attachments(&missing, &[]).unwrap()
        );

        let actions = diff_attachments(&missing, &[record("att1", "gone.png", "h")]).unwrap();
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], AttachmentAction::Delete { .. }));
    }

    #[test]
    fn hashes_are_stable_and_content_sensitive() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, b"same").unwrap();
        std::fs::write(&b, b"same").unwrap();
        assert_eq!(file_sha256(&a).unwrap(), file_sha256(&b).unwrap());

        std::fs::write(&b, b"different").unwrap();
        assert_ne!(file_sha256(&a).unwrap(), file_sha256(&b).unwrap());
    }
}
