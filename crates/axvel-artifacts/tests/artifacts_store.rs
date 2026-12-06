use std::fs;

use axvel_artifacts::{
    AddCommentRequest, ArtifactError, ArtifactKind, ArtifactStatus, ArtifactStore,
    CreateArtifactRequest,
};
use axvel_core::{BlobStore, Store};
use tempfile::TempDir;

async fn setup_store() -> (TempDir, ArtifactStore, BlobStore) {
    let tmp = TempDir::new().expect("tempdir");
    let store = Store::open_in_memory().await.expect("open in-memory store");
    let blobs = BlobStore::new(tmp.path().join("blobs")).expect("create blob store");
    let artifacts = ArtifactStore::new(store, blobs.clone())
        .await
        .expect("init artifact store");
    (tmp, artifacts, blobs)
}

fn count_blob_files(blobs_dir: &std::path::Path) -> usize {
    let mut count = 0;
    if let Ok(entries) = fs::read_dir(blobs_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if let Ok(sub) = fs::read_dir(p) {
                    count += sub.flatten().filter(|e| e.path().is_file()).count();
                }
            } else if p.is_file() {
                count += 1;
            }
        }
    }
    count
}

#[tokio::test]
async fn version_lineage_and_blake3_deduplication() {
    let (tmp, artifacts, blobs) = setup_store().await;
    let body_v1 = "# Plan v1\n\n- Step 1: Scaffold crate\n";
    let doc_v1 = artifacts
        .create_artifact(CreateArtifactRequest {
            session_id: "s_01".to_owned(),
            run_id: Some("run_01".to_owned()),
            node_id: Some("plan".to_owned()),
            kind: ArtifactKind::Plan,
            title: "Execution Plan".to_owned(),
            content: body_v1.to_owned(),
            status: ArtifactStatus::PendingReview,
        })
        .await
        .expect("create v1");

    assert_eq!(doc_v1.version, 1);
    assert_eq!(doc_v1.latest_version, 1);
    assert_eq!(doc_v1.content, body_v1);
    assert_eq!(doc_v1.versions.len(), 1);

    let body_v2 = "# Plan v2\n\n- Step 1: Scaffold crate\n- Step 2: Add unit tests\n";
    let doc_v2 = artifacts
        .add_version(&doc_v1.artifact_id, body_v2, None, None)
        .await
        .expect("add v2");
    assert_eq!(doc_v2.version, 2);
    assert_eq!(doc_v2.latest_version, 2);
    assert_eq!(doc_v2.content, body_v2);
    assert_eq!(doc_v2.versions.len(), 2);
    assert_ne!(doc_v1.body_hash, doc_v2.body_hash);

    // v1 remains immutable and readable by explicit version.
    let fetched_v1 = artifacts
        .get_artifact(&doc_v1.artifact_id, Some(1))
        .await
        .expect("fetch v1");
    assert_eq!(fetched_v1.version, 1);
    assert_eq!(fetched_v1.latest_version, 2);
    assert_eq!(fetched_v1.content, body_v1);
    assert_eq!(fetched_v1.body_hash, doc_v1.body_hash);

    // Identical content across a new version and a second artifact deduplicates on BLAKE3.
    let doc_v3 = artifacts
        .add_version(&doc_v1.artifact_id, body_v1, None, None)
        .await
        .expect("add v3 with v1 content");
    assert_eq!(doc_v3.version, 3);
    assert_eq!(doc_v3.body_hash, doc_v1.body_hash);

    let other = artifacts
        .create_artifact(CreateArtifactRequest {
            session_id: "s_02".to_owned(),
            run_id: None,
            node_id: None,
            kind: ArtifactKind::Spec,
            title: "Duplicate Spec".to_owned(),
            content: body_v2.to_owned(),
            status: ArtifactStatus::Draft,
        })
        .await
        .expect("create other artifact");
    assert_eq!(other.body_hash, doc_v2.body_hash);
    assert!(blobs.exists(&doc_v1.body_hash).expect("exists v1"));
    assert!(blobs.exists(&doc_v2.body_hash).expect("exists v2"));
    assert_eq!(count_blob_files(&tmp.path().join("blobs")), 2);

    let err = artifacts
        .get_artifact(&doc_v1.artifact_id, Some(99))
        .await
        .expect_err("missing version should error");
    assert!(matches!(err, ArtifactError::InvalidVersion { .. }));
}

#[tokio::test]
async fn inline_comments_resolution_and_status_transitions() {
    let (_tmp, artifacts, _blobs) = setup_store().await;

    let doc = artifacts
        .create_artifact(CreateArtifactRequest {
            session_id: "s_10".to_owned(),
            run_id: Some("run_10".to_owned()),
            node_id: Some("plan".to_owned()),
            kind: ArtifactKind::Plan,
            title: "Refactor Plan".to_owned(),
            content: "Line 1\nLine 2\nLine 3\n".to_owned(),
            status: ArtifactStatus::Draft,
        })
        .await
        .expect("create artifact");

    let s1 = artifacts
        .set_status(&doc.artifact_id, ArtifactStatus::PendingReview)
        .await
        .expect("pending_review");
    assert_eq!(s1.status, ArtifactStatus::PendingReview);

    let c1 = artifacts
        .add_comment(AddCommentRequest {
            artifact_id: doc.artifact_id.clone(),
            version: None,
            line_start: Some(2),
            line_end: Some(3),
            section: Some("Scope".to_owned()),
            author: "user".to_owned(),
            body: "Split step 2 into two parallel coder nodes.".to_owned(),
        })
        .await
        .expect("add comment");
    assert_eq!(c1.version, 1);
    assert!(!c1.resolved);

    let listed = artifacts
        .list_artifacts(Some("s_10"), Some("run_10"))
        .await
        .expect("list artifacts");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].unresolved_comments, 1);

    let unresolved = artifacts
        .unresolved_comments_for_revision(&doc.artifact_id, Some(1))
        .await
        .expect("unresolved");
    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].comment_id, c1.comment_id);

    let s2 = artifacts
        .set_status(&doc.artifact_id, ArtifactStatus::ChangesRequested)
        .await
        .expect("changes_requested");
    assert_eq!(s2.status, ArtifactStatus::ChangesRequested);

    let resolved = artifacts
        .resolve_comment(&c1.comment_id, Some(true))
        .await
        .expect("resolve comment");
    assert!(resolved.resolved);

    let unresolved_after = artifacts
        .unresolved_comments_for_revision(&doc.artifact_id, Some(1))
        .await
        .expect("unresolved after");
    assert!(unresolved_after.is_empty());

    // Reopen comment, verify unresolved count updates, then approve.
    let reopened = artifacts
        .resolve_comment(&c1.comment_id, Some(false))
        .await
        .expect("reopen comment");
    assert!(!reopened.resolved);

    let listed_reopened = artifacts
        .list_artifacts(Some("s_10"), None)
        .await
        .expect("list after reopen");
    assert_eq!(listed_reopened[0].unresolved_comments, 1);

    let s3 = artifacts
        .set_status(&doc.artifact_id, ArtifactStatus::Approved)
        .await
        .expect("approve");
    assert_eq!(s3.status, ArtifactStatus::Approved);
}
