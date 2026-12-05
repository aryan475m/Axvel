use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axvel_inference::hw::probe_vulkan_loader_in;
use axvel_inference::models::{
    DownloadRequest, FitVerdict, GgufMetadata, ModelCandidate, ModelError, ModelRole,
    compute_file_sha256, download_with_resume, estimate_kv_bytes, fetch_remote_gguf_header,
    parse_gguf_header, rank_candidates,
};
use axvel_inference::runtime::{
    KvCacheProfile, RestartPolicy, RuntimeKind, RuntimeLaunchSpec, RuntimeState, RuntimeSupervisor,
    allocate_ephemeral_port, build_launch_args, parse_llama_help, resolve_kv_fallback,
};
use axvel_protocol::hw::{
    ComputeBackend, CpuInfo, GpuInfo, GpuVendor, HardwareSnapshot, MemoryInfo, SimdFeatures,
};
use chrono::Utc;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn build_test_gguf_bytes() -> Vec<u8> {
    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    fn push_kv_str(buf: &mut Vec<u8>, k: &str, v: &str) {
        push_str(buf, k);
        buf.extend_from_slice(&8_u32.to_le_bytes()); // STRING
        push_str(buf, v);
    }
    fn push_kv_u32(buf: &mut Vec<u8>, k: &str, v: u32) {
        push_str(buf, k);
        buf.extend_from_slice(&4_u32.to_le_bytes()); // UINT32
        buf.extend_from_slice(&v.to_le_bytes());
    }

    let mut buf = Vec::new();
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3_u32.to_le_bytes()); // version 3
    buf.extend_from_slice(&128_u64.to_le_bytes()); // tensor_count
    buf.extend_from_slice(&8_u64.to_le_bytes()); // kv_count

    push_kv_str(&mut buf, "general.architecture", "qwen2");
    push_kv_str(&mut buf, "general.name", "Qwen2.5-Coder-7B");
    push_kv_u32(&mut buf, "general.file_type", 15);
    push_kv_u32(&mut buf, "qwen2.block_count", 28);
    push_kv_u32(&mut buf, "qwen2.attention.head_count", 28);
    push_kv_u32(&mut buf, "qwen2.attention.head_count_kv", 4);
    push_kv_u32(&mut buf, "qwen2.embedding_length", 3584);
    push_kv_u32(&mut buf, "qwen2.context_length", 32768);
    buf
}

#[test]
fn runtime_capability_probe_kv_fallback_and_launch_args() {
    let help_turbo = "options:\n  --flash-attn\n  --kv-unified\n  --cache-reuse\n  --jinja\n  --cache-type-k {f32,f16,q8_0,q4_0,turbo4}";
    let caps = parse_llama_help(help_turbo);
    assert!(caps.supports_flash_attn);
    assert!(caps.supports_kv_unified);
    assert!(caps.supported_cache_types.contains("turbo4"));

    // Requested turbo4 works when supported + flash_attn present.
    let res = resolve_kv_fallback(&KvCacheProfile::TurboQuant("turbo4".into()), &caps);
    assert_eq!(res.effective, KvCacheProfile::TurboQuant("turbo4".into()));
    assert!(res.flash_attn);
    assert!(res.fallback_reason.is_none());

    // Unsupported turbo8 falls back to q8_0.
    let res_q8 = resolve_kv_fallback(&KvCacheProfile::TurboQuant("turbo8".into()), &caps);
    assert_eq!(res_q8.effective, KvCacheProfile::Q8_0);
    assert!(res_q8.fallback_reason.is_some());

    // Without flash attention, quantized KV falls back all the way to f16.
    let mut no_fa = caps.clone();
    no_fa.supports_flash_attn = false;
    let res_f16 = resolve_kv_fallback(&KvCacheProfile::Q8_0, &no_fa);
    assert_eq!(res_f16.effective, KvCacheProfile::F16);
    assert!(!res_f16.flash_attn);
    assert!(res_f16.fallback_reason.is_some());

    // Verify launch args for both llama-server and OVMS.
    let llama_spec = RuntimeLaunchSpec {
        id: "llama-1".into(),
        kind: RuntimeKind::LlamaServer,
        binary_path: "llama-server".into(),
        model_path: "model.gguf".into(),
        model_name: "qwen".into(),
        host: "127.0.0.1".into(),
        port: 9001,
        ctx_size: 8192,
        parallel_slots: 4,
        kv_profile: KvCacheProfile::Q8_0,
        extra_args: vec![],
    };
    let args = build_launch_args(&llama_spec, &res);
    assert!(args.contains(&"--kv-unified".into()));
    assert!(args.contains(&"--cache-reuse".into()));
    assert!(args.contains(&"--flash-attn".into()));
    assert!(args.contains(&"turbo4".into()));

    let mut ovms_spec = llama_spec;
    ovms_spec.kind = RuntimeKind::Ovms;
    let ovms_args = build_launch_args(&ovms_spec, &res_f16);
    assert!(ovms_args.contains(&"--rest_port".into()));
    assert!(ovms_args.contains(&"--model_name".into()));
}

#[test]
fn vulkan_loader_probe_detects_fixture_library() {
    let dir = TempDir::new().expect("tempdir");
    let lib_name = if cfg!(target_os = "windows") {
        "vulkan-1.dll"
    } else if cfg!(target_os = "macos") {
        "libvulkan.1.dylib"
    } else {
        "libvulkan.so.1"
    };
    std::fs::write(dir.path().join(lib_name), b"stub").expect("write stub");
    let info = probe_vulkan_loader_in(&[dir.path().to_path_buf()]);
    assert!(info.available);
    assert!(info.loader_path.is_some());
}

#[tokio::test]
async fn runtime_supervisor_health_check_and_clean_stop() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": "ok"})))
        .mount(&server)
        .await;

    let port = server.address().port();
    let (bin, args) = if cfg!(windows) {
        (
            "cmd".into(),
            vec![
                "/C".into(),
                "echo starting-sidecar && ping -n 6 127.0.0.1 > nul".into(),
            ],
        )
    } else {
        (
            "sh".into(),
            vec!["-c".into(), "echo starting-sidecar; sleep 5".into()],
        )
    };

    let spec = RuntimeLaunchSpec {
        id: "test-sidecar".into(),
        kind: RuntimeKind::LlamaServer,
        binary_path: bin,
        model_path: "unused.gguf".into(),
        model_name: "unused".into(),
        host: "127.0.0.1".into(),
        port,
        ctx_size: 4096,
        parallel_slots: 1,
        kv_profile: KvCacheProfile::F16,
        extra_args: vec![],
    };

    let mut sup = RuntimeSupervisor::new(100)
        .with_health_timeout(Duration::from_secs(3))
        .with_restart_policy(RestartPolicy {
            max_restarts: 0,
            ..RestartPolicy::default()
        });
    assert_eq!(sup.state(), RuntimeState::Stopped);

    let url = sup
        .start_with_explicit_args(spec, args)
        .await
        .expect("start supervisor");
    assert_eq!(url, format!("http://127.0.0.1:{port}"));
    assert!(matches!(sup.state(), RuntimeState::Ready { .. }));

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(sup.logs().iter().any(|l| l.contains("starting-sidecar")));

    sup.stop().await;
    assert_eq!(sup.state(), RuntimeState::Stopped);
    assert!(allocate_ephemeral_port().expect("ephemeral port") > 0);
}

#[tokio::test]
async fn gguf_parser_remote_range_and_kv_fit_scoring() {
    let gguf_bytes = build_test_gguf_bytes();
    let parsed = parse_gguf_header(&gguf_bytes).expect("parse gguf");
    assert_eq!(parsed.version, 3);
    assert_eq!(parsed.architecture, "qwen2");
    assert_eq!(parsed.name.as_deref(), Some("Qwen2.5-Coder-7B"));
    assert_eq!(parsed.block_count, Some(28));
    assert_eq!(parsed.head_count, Some(28));
    assert_eq!(parsed.head_count_kv, Some(4));
    assert_eq!(parsed.head_dim, Some(128));
    assert_eq!(parsed.context_length, Some(32768));

    // Verify HTTP Range header fetch via wiremock.
    let server = MockServer::start().await;
    let body_clone = gguf_bytes.clone();
    Mock::given(method("GET"))
        .and(path("/model.gguf"))
        .respond_with(move |req: &Request| {
            assert!(req.headers.contains_key("range"));
            ResponseTemplate::new(206).set_body_bytes(body_clone.clone())
        })
        .mount(&server)
        .await;

    let remote = fetch_remote_gguf_header(
        &reqwest::Client::new(),
        &format!("{}/model.gguf", server.uri()),
        4096,
    )
    .await
    .expect("remote gguf");
    assert_eq!(remote, parsed);

    // Exact KV cache formula check:
    // 2 * 28 * 4 * 128 * 8192 * 2.0 (f16) = 469,762,048 bytes
    let kv_f16 = estimate_kv_bytes(&parsed, 8192, &KvCacheProfile::F16);
    assert_eq!(kv_f16, 469_762_048);
    let kv_q8 = estimate_kv_bytes(&parsed, 8192, &KvCacheProfile::Q8_0);
    assert_eq!(kv_q8, 234_881_024);

    let hw = HardwareSnapshot {
        captured_at: Utc::now(),
        os: "windows".into(),
        arch: "x86_64".into(),
        cpu: CpuInfo {
            brand: "Test CPU".into(),
            physical_cores: Some(8),
            logical_cores: 16,
            simd: SimdFeatures::default(),
        },
        memory: MemoryInfo {
            total_bytes: 32 * 1024 * 1024 * 1024,
            available_bytes: 24 * 1024 * 1024 * 1024,
        },
        gpus: vec![GpuInfo {
            index: 0,
            name: "RTX 4070".into(),
            vendor: GpuVendor::Nvidia,
            pci_vendor_id: Some(0x10DE),
            pci_device_id: Some(0x2786),
            vram_total_bytes: 12 * 1024 * 1024 * 1024,
            shared_memory_bytes: 0,
            compute_capability: Some("8.9".into()),
            driver_version: None,
            rocm_available: false,
            integrated: false,
        }],
        npus: vec![],
        recommended_backend: ComputeBackend::Cuda,
    };

    let candidates = vec![
        ModelCandidate {
            id: "coder-32b".into(),
            role: ModelRole::Coder,
            quality_tier: 9,
            weights_bytes: 18 * 1024 * 1024 * 1024,
            gguf: parsed.clone(),
        },
        ModelCandidate {
            id: "coder-7b".into(),
            role: ModelRole::Coder,
            quality_tier: 7,
            weights_bytes: 4_500_000_000,
            gguf: parsed.clone(),
        },
        ModelCandidate {
            id: "router-2b".into(),
            role: ModelRole::Router,
            quality_tier: 5,
            weights_bytes: 1_500_000_000,
            gguf: GgufMetadata { ..parsed },
        },
    ];

    let ranked = rank_candidates(
        &hw,
        &candidates,
        Some(ModelRole::Coder),
        8192,
        &KvCacheProfile::Q8_0,
    );
    assert_eq!(ranked[0].id, "coder-7b");
    assert_eq!(ranked[0].verdict, FitVerdict::FitsGpu);
    assert_eq!(ranked[1].id, "coder-32b");
    assert_eq!(ranked[1].verdict, FitVerdict::FitsOffload);
    assert_eq!(ranked[2].id, "router-2b");
}

struct RangeFileResponder {
    data: Vec<u8>,
    fail_after_first_chunk: bool,
    calls: Arc<AtomicUsize>,
}

impl Respond for RangeFileResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let n = self.calls.fetch_add(1, Ordering::Relaxed);
        if req.method == "HEAD" {
            return ResponseTemplate::new(200)
                .insert_header("content-length", self.data.len().to_string())
                .insert_header("accept-ranges", "bytes");
        }

        if self.fail_after_first_chunk && n == 2 {
            return ResponseTemplate::new(500).set_body_string("simulated kill");
        }

        let range_hdr = req
            .headers
            .get("range")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if let Some(spec) = range_hdr.strip_prefix("bytes=")
            && let Some((a, b)) = spec.split_once('-')
            && let (Ok(start), Ok(end)) = (a.parse::<usize>(), b.parse::<usize>())
        {
            let end_clamped = end.min(self.data.len().saturating_sub(1));
            let slice = self.data[start..=end_clamped].to_vec();
            return ResponseTemplate::new(206)
                .insert_header(
                    "content-range",
                    format!("bytes {start}-{end_clamped}/{}", self.data.len()),
                )
                .set_body_bytes(slice);
        }

        ResponseTemplate::new(200).set_body_bytes(self.data.clone())
    }
}

#[tokio::test]
async fn downloader_multi_range_sha256_rejection_and_resume() {
    let payload: Vec<u8> = (0..65_536).map(|i| (i % 251) as u8).collect();
    let expected_sha = sha256_hex(&payload);
    let client = reqwest::Client::new();

    // 1. Happy path multi-range download + progress events.
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("HEAD"))
        .and(path("/weights.gguf"))
        .respond_with(RangeFileResponder {
            data: payload.clone(),
            fail_after_first_chunk: false,
            calls: Arc::clone(&calls),
        })
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/weights.gguf"))
        .respond_with(RangeFileResponder {
            data: payload.clone(),
            fail_after_first_chunk: false,
            calls: Arc::clone(&calls),
        })
        .mount(&server)
        .await;

    let dir = TempDir::new().expect("tempdir");
    let dest = dir.path().join("weights.gguf");
    let (tx, mut rx) = mpsc::channel(32);

    let out_path = download_with_resume(
        &client,
        DownloadRequest {
            url: format!("{}/weights.gguf", server.uri()),
            dest_path: dest.clone(),
            expected_sha256: expected_sha.clone(),
            chunks: 4,
            progress_tx: Some(tx),
        },
        CancellationToken::new(),
    )
    .await
    .expect("download succeeds");

    assert_eq!(out_path, dest);
    assert_eq!(compute_file_sha256(&dest).await.expect("sha"), expected_sha);
    let mut last_bytes = 0;
    while let Ok(p) = rx.try_recv() {
        last_bytes = p.bytes_done;
    }
    assert_eq!(last_bytes, payload.len() as u64);

    // 2. SHA-256 mismatch must reject and NOT leave destination file.
    let bad_dest = dir.path().join("bad.gguf");
    let err = download_with_resume(
        &client,
        DownloadRequest {
            url: format!("{}/weights.gguf", server.uri()),
            dest_path: bad_dest.clone(),
            expected_sha256: "0".repeat(64),
            chunks: 4,
            progress_tx: None,
        },
        CancellationToken::new(),
    )
    .await
    .expect_err("must reject sha256 mismatch");
    assert!(matches!(err, ModelError::Sha256Mismatch { .. }));
    assert!(!bad_dest.exists());

    // 3. Resume after forced failure mid-download.
    let flakey_server = MockServer::start().await;
    let flakey_calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("HEAD"))
        .and(path("/resume.gguf"))
        .respond_with(RangeFileResponder {
            data: payload.clone(),
            fail_after_first_chunk: false,
            calls: Arc::clone(&flakey_calls),
        })
        .mount(&flakey_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/resume.gguf"))
        .respond_with(RangeFileResponder {
            data: payload.clone(),
            fail_after_first_chunk: true,
            calls: Arc::clone(&flakey_calls),
        })
        .mount(&flakey_server)
        .await;

    let resume_dest = dir.path().join("resume.gguf");
    let first_attempt = download_with_resume(
        &client,
        DownloadRequest {
            url: format!("{}/resume.gguf", flakey_server.uri()),
            dest_path: resume_dest.clone(),
            expected_sha256: expected_sha.clone(),
            chunks: 4,
            progress_tx: None,
        },
        CancellationToken::new(),
    )
    .await;
    assert!(first_attempt.is_err(), "first attempt must fail on chunk 2");
    assert!(!resume_dest.exists());

    // Second attempt succeeds cleanly using persisted .part + .part.json.
    let resumed = download_with_resume(
        &client,
        DownloadRequest {
            url: format!("{}/resume.gguf", flakey_server.uri()),
            dest_path: resume_dest.clone(),
            expected_sha256: expected_sha.clone(),
            chunks: 4,
            progress_tx: None,
        },
        CancellationToken::new(),
    )
    .await
    .expect("resumed download must succeed");
    assert_eq!(
        compute_file_sha256(&resumed).await.expect("sha"),
        expected_sha
    );
}
