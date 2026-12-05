use std::path::PathBuf;
use std::time::Instant;

use axvel_code::{RepoMapIndex, SearchOptions, search_workspace};
use tempfile::TempDir;

fn create_fixture_repo() -> TempDir {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();

    std::fs::write(root.join(".gitignore"), "ignored_dir/\n*.bin\n").expect("write gitignore");

    std::fs::create_dir_all(root.join("src")).expect("mkdir src");
    std::fs::create_dir_all(root.join("ignored_dir")).expect("mkdir ignored");

    std::fs::write(
        root.join("src/core.rs"),
        r#"
pub struct Engine {
    pub slots: usize,
}

impl Engine {
    pub fn run_step(&self) -> usize {
        self.slots
    }
}
"#,
    )
    .expect("write core.rs");

    std::fs::write(
        root.join("src/app.rs"),
        r#"
use crate::core::Engine;

pub fn bootstrap(engine: &Engine) -> usize {
    engine.run_step()
}
"#,
    )
    .expect("write app.rs");

    std::fs::write(
        root.join("src/worker.py"),
        r#"
class WorkerPool:
    def dispatch(self, task_id: str) -> bool:
        return True
"#,
    )
    .expect("write worker.py");

    std::fs::write(
        root.join("src/client.ts"),
        r#"
export interface ClientConfig {
  endpoint: string;
}

export function createClient(cfg: ClientConfig): string {
  return cfg.endpoint;
}
"#,
    )
    .expect("write client.ts");

    std::fs::write(
        root.join("src/App.tsx"),
        r#"
export function AppView(): string {
  return "ok";
}
"#,
    )
    .expect("write App.tsx");

    std::fs::write(
        root.join("src/helper.js"),
        r#"
export function formatBytes(n) {
  return String(n);
}
"#,
    )
    .expect("write helper.js");

    std::fs::write(
        root.join("src/native.c"),
        r#"
struct Buffer {
    int len;
};

int calc_checksum(struct Buffer* buf) {
    return buf->len;
}
"#,
    )
    .expect("write native.c");

    std::fs::write(
        root.join("src/fast.cpp"),
        r#"
class FastRunner {
public:
    int execute(int n) { return n * 2; }
};
"#,
    )
    .expect("write fast.cpp");

    std::fs::write(
        root.join("ignored_dir/secret.rs"),
        "pub fn should_be_ignored() {}\n",
    )
    .expect("write ignored");
    std::fs::write(root.join("src/blob.bin"), b"\x00\x01\x02Engine\x00").expect("write binary");

    dir
}

#[test]
fn repo_map_snapshot_pagerank_and_incremental_cache() {
    let dir = create_fixture_repo();
    let (mut index, stats) = RepoMapIndex::build(dir.path()).expect("build repo map");

    assert_eq!(stats.total_files, 8);
    assert_eq!(stats.reparsed, 8);
    assert_eq!(stats.cache_hits, 0);

    // Focusing `src/app.rs` (which references `Engine` in `src/core.rs`) keeps `app.rs` & `core.rs` top-ranked.
    let rendered = index.render(&[PathBuf::from("src/app.rs")], 2000);
    insta::assert_snapshot!(rendered, @r"
    src/app.rs:
      L4: pub fn bootstrap(engine: &Engine) -> usize
    src/core.rs:
      L2: pub struct Engine
      L6: impl Engine
      L7: pub fn run_step(&self) -> usize
    src/App.tsx:
      L2: function AppView(): string
    src/client.ts:
      L2: interface ClientConfig
      L6: function createClient(cfg: ClientConfig): string
    src/fast.cpp:
      L2: class FastRunner
      L4: int execute(int n) { return n * 2; }
    src/helper.js:
      L2: function formatBytes(n)
    src/native.c:
      L2: struct Buffer
      L6: int calc_checksum(struct Buffer* buf)
    src/worker.py:
      L2: class WorkerPool:
      L3: def dispatch(self, task_id: str) -> bool:
    ");

    // Second incremental refresh with no changes hits BLAKE3 cache for all 8 files quickly.
    let t0 = Instant::now();
    let stats2 = index.refresh().expect("refresh");
    assert!(t0.elapsed().as_millis() < 250);
    assert_eq!(stats2.total_files, 8);
    assert_eq!(stats2.cache_hits, 8);
    assert_eq!(stats2.reparsed, 0);

    // Modifying one file re-parses only that file.
    std::fs::write(
        dir.path().join("src/helper.js"),
        "export function formatBytes(n) { return `${n}B`; }\nexport function extra() {}\n",
    )
    .expect("modify helper.js");
    let stats3 = index.refresh().expect("refresh 3");
    assert_eq!(stats3.cache_hits, 7);
    assert_eq!(stats3.reparsed, 1);

    // Budget cap truncates cleanly.
    let tiny = index.render(&[PathBuf::from("src/app.rs")], 15);
    assert!(tiny.len() <= 60);
    assert!(!tiny.is_empty());
}

#[test]
fn search_workspace_respects_gitignore_glob_and_skips_binary() {
    let dir = create_fixture_repo();

    let all_engine = search_workspace(dir.path(), &SearchOptions::new("Engine|should_be_ignored"))
        .expect("search");
    assert!(
        all_engine
            .iter()
            .all(|m| !m.path.to_string_lossy().contains("ignored_dir"))
    );
    assert!(
        all_engine
            .iter()
            .all(|m| !m.path.to_string_lossy().ends_with(".bin"))
    );
    assert!(all_engine.iter().any(|m| m.path.ends_with("core.rs")));

    let mut ts_opts = SearchOptions::new("ClientConfig");
    ts_opts.glob = Some("*.ts".into());
    let ts_matches = search_workspace(dir.path(), &ts_opts).expect("glob search");
    assert_eq!(ts_matches.len(), 2);
    assert!(ts_matches.iter().all(|m| m.path.ends_with("client.ts")));
}
