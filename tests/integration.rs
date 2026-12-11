//! Integration tests for localtable daemon.
//!
//! These tests spin up a real in-process daemon (HTTP + Unix socket sharing
//! one AppState) and exercise both transports end-to-end. No real Airtable
//! API calls are made — we only test the cache layer itself. Cache-miss paths
//! that would hit the Airtable API are tested for correct 500 error propagation
//! (no API key).

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use localtable::{
    adapters::{
        airtable::Record,
        http,
        unix::{self, protocol::Request},
    },
    application::{build_cache_key, AppState, ParsedQueryParams},
    testing::test_config,
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn make_state(dir: &std::path::Path) -> Arc<AppState> {
    Arc::new(AppState::new(test_config(dir)).unwrap())
}

/// Spawn an HTTP server on a random free port; returns the base URL.
async fn spawn_http_server(state: Arc<AppState>) -> String {
    // Bind on port 0 to get an OS-assigned free port.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        http::serve_listener(state, listener).await.unwrap();
    });

    // Give the server a moment to be ready.
    tokio::time::sleep(Duration::from_millis(30)).await;
    format!("http://127.0.0.1:{}", port)
}

/// Spawn a Unix socket server; returns the socket path.
async fn spawn_unix_server(state: Arc<AppState>, socket_path: std::path::PathBuf) {
    tokio::spawn(async move {
        unix::serve(socket_path, state).await.unwrap();
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// Send a MessagePack request over a UnixStream and read back the response body.
async fn unix_round_trip(stream: &mut UnixStream, req: &Request) -> serde_json::Value {
    let data = rmp_serde::to_vec(req).unwrap();
    let len = (data.len() as u32).to_be_bytes();
    stream.write_all(&len).await.unwrap();
    stream.write_all(&data).await.unwrap();

    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await.unwrap();
    let resp_len = u32::from_be_bytes(len_buf) as usize;
    let mut resp_buf = vec![0u8; resp_len];
    stream.read_exact(&mut resp_buf).await.unwrap();

    let resp: localtable::adapters::unix::protocol::Response =
        rmp_serde::from_slice(&resp_buf).unwrap();
    assert_eq!(resp.id, req.id, "Response ID must echo request ID");
    resp.body.into_json_value().unwrap()
}

/// Send an HTTP request; return (status_u16, body_json).
async fn http(
    base_url: &str,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let client = reqwest::Client::new();
    let url = format!("{}{}", base_url, path);
    let mut req = match method {
        "GET" => client.get(&url),
        "POST" => client.post(&url),
        "PATCH" => client.patch(&url),
        "DELETE" => client.delete(&url),
        _ => panic!("unsupported method"),
    };
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    let json: serde_json::Value = resp.json().await.unwrap_or(serde_json::json!({}));
    (status, json)
}

fn sample_records() -> serde_json::Value {
    serde_json::json!([
        {
            "id": "rec1",
            "fields": {"Name": "Alice", "Status": "Active"},
            "createdTime": "2024-01-01T00:00:00.000Z"
        },
        {
            "id": "rec2",
            "fields": {"Name": "Bob", "Status": "Pending"},
            "createdTime": "2024-01-02T00:00:00.000Z"
        }
    ])
}

fn sample_airtable_records() -> Vec<Record> {
    serde_json::from_value(sample_records()).expect("sample records should deserialize")
}

async fn seed_cached_variant(
    state: &Arc<AppState>,
    base_id: &str,
    table_id: &str,
    params: &ParsedQueryParams,
    records: Vec<Record>,
) {
    let cache_key = build_cache_key(base_id, table_id, params);
    let data = rmp_serde::to_vec(&records).expect("records should encode");
    state.cache.set(cache_key, data, 3600).await.unwrap();
}

// ---------------------------------------------------------------------------
// HTTP Transport Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn http_health_returns_ok() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (status, body) = http(&base, "GET", "/_local/health", None).await;
    assert_eq!(status, 200);
    assert_eq!(body["status"], "ok");
    assert!(body["version"].is_string());
}

#[tokio::test]
async fn http_stats_returns_valid_shape() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (status, body) = http(&base, "GET", "/_local/stats", None).await;
    assert_eq!(status, 200);
    assert!(body["memory"].is_object(), "stats.memory must be object");
    assert!(body["storage"].is_object(), "stats.storage must be object");
    assert!(body["hit_rate"].is_number());
    assert!(body["total_requests"].is_number());
}

#[tokio::test]
async fn http_post_then_get_roundtrip() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, b) = http(
        &base,
        "POST",
        "/_local/cache/bases/appTEST/tables/tblTEST",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["success"], true);

    tokio::time::sleep(Duration::from_millis(50)).await;

    let (s2, b2) = http(&base, "GET", "/v0/appTEST/tblTEST", None).await;
    assert_eq!(s2, 200);
    let records = b2["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["id"], "rec1");
    assert_eq!(records[1]["id"], "rec2");
    assert!(
        b2.get("offset").is_none(),
        "Airtable omits offset on the final page; localtable must not emit null"
    );
}

#[tokio::test]
async fn http_record_format_is_objects_not_arrays() {
    // Records stored via HTTP POST must come back as {id, fields, createdTime}
    // objects, never bare arrays — regression guard for wire format issue.
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    http(
        &base,
        "POST",
        "/_local/cache/bases/appFMT/tables/tblFMT",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let (_, body) = http(&base, "GET", "/v0/appFMT/tblFMT", None).await;
    let records = body["records"].as_array().unwrap();
    for rec in records {
        assert!(
            rec.is_object(),
            "Each record must be an object, got: {:?}",
            rec
        );
        assert!(rec["id"].is_string(), "record.id must be string");
        assert!(rec["fields"].is_object(), "record.fields must be object");
        assert!(
            rec["createdTime"].is_string(),
            "record.createdTime must be string"
        );
    }
}

#[tokio::test]
async fn http_records_fields_projection_query_parses() {
    let dir = TempDir::new().unwrap();

    let state = make_state(dir.path());
    let base = spawn_http_server(state.clone()).await;

    let params = ParsedQueryParams::from_pairs(&[
        ("fields[]".into(), "Name".into()),
        ("fields[]".into(), "Status".into()),
        ("returnFieldsByFieldId".into(), "1".into()),
    ]);
    seed_cached_variant(&state, "appQP", "tblQP", &params, sample_airtable_records()).await;

    let (status, body) = http(
        &base,
        "GET",
        "/v0/appQP/tblQP?fields%5B%5D=Name&fields%5B%5D=Status&returnFieldsByFieldId=1",
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["records"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn http_records_sort_query_affects_cache_variant_selection() {
    let dir = TempDir::new().unwrap();

    let state = make_state(dir.path());
    let base = spawn_http_server(state.clone()).await;

    let asc_params = ParsedQueryParams::from_pairs(&[
        ("sort[0][field]".into(), "Name".into()),
        ("sort[0][direction]".into(), "asc".into()),
    ]);
    let desc_params = ParsedQueryParams::from_pairs(&[
        ("sort[0][field]".into(), "Name".into()),
        ("sort[0][direction]".into(), "desc".into()),
    ]);

    let asc_records = sample_airtable_records();
    let mut desc_records = sample_airtable_records();
    desc_records.reverse();

    seed_cached_variant(&state, "appSORT", "tblSORT", &asc_params, asc_records).await;
    seed_cached_variant(&state, "appSORT", "tblSORT", &desc_params, desc_records).await;

    let (asc_status, asc_body) = http(
        &base,
        "GET",
        "/v0/appSORT/tblSORT?sort%5B0%5D%5Bfield%5D=Name&sort%5B0%5D%5Bdirection%5D=asc",
        None,
    )
    .await;
    assert_eq!(asc_status, 200);
    assert_eq!(asc_body["records"][0]["id"], "rec1");

    let (desc_status, desc_body) = http(
        &base,
        "GET",
        "/v0/appSORT/tblSORT?sort%5B0%5D%5Bfield%5D=Name&sort%5B0%5D%5Bdirection%5D=desc",
        None,
    )
    .await;
    assert_eq!(desc_status, 200);
    assert_eq!(desc_body["records"][0]["id"], "rec2");
}

#[tokio::test]
async fn http_delete_invalidates_cache() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    http(
        &base,
        "POST",
        "/_local/cache/bases/appDEL/tables/tblDEL",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Confirm cached.
    let (_, b1) = http(&base, "GET", "/v0/appDEL/tblDEL", None).await;
    assert_eq!(b1["records"].as_array().unwrap().len(), 2);

    // Delete.
    let (s_del, b_del) = http(
        &base,
        "DELETE",
        "/_local/cache/bases/appDEL/tables/tblDEL",
        None,
    )
    .await;
    assert_eq!(s_del, 200);
    assert_eq!(b_del["success"], true);

    // After delete, cache miss → API call without credentials → 500.
    let (s2, _) = http(&base, "GET", "/v0/appDEL/tblDEL", None).await;
    assert_eq!(s2, 500, "Cache miss without credentials must return 500");
}

#[tokio::test]
async fn http_clear_all_removes_all_entries() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    for table in &["tblA", "tblB"] {
        http(
            &base,
            "POST",
            &format!("/_local/cache/bases/appCLR/tables/{}", table),
            Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
        )
        .await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;

    let (s, b) = http(
        &base,
        "POST",
        "/_local/cache/clear",
        Some(serde_json::json!({"scope": "all"})),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["success"], true);

    for table in &["tblA", "tblB"] {
        let (s2, _) = http(&base, "GET", &format!("/v0/appCLR/{}", table), None).await;
        assert_eq!(s2, 500, "After clear, {} must be a cache miss", table);
    }
}

#[tokio::test]
async fn http_clear_base_scope_only_removes_matching() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    for app in &["appALPHA", "appBETA"] {
        http(
            &base,
            "POST",
            &format!("/_local/cache/bases/{}/tables/tblX", app),
            Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
        )
        .await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;

    http(
        &base,
        "POST",
        "/_local/cache/clear",
        Some(serde_json::json!({"scope": "base:appALPHA"})),
    )
    .await;

    let (s_alpha, _) = http(&base, "GET", "/v0/appALPHA/tblX", None).await;
    assert_eq!(s_alpha, 500, "appALPHA must be cleared");

    let (s_beta, b_beta) = http(&base, "GET", "/v0/appBETA/tblX", None).await;
    assert_eq!(s_beta, 200);
    assert_eq!(b_beta["records"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn http_stats_counters_increment_after_hits() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    http(
        &base,
        "POST",
        "/_local/cache/bases/appST/tables/tblST",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    for _ in 0..3 {
        http(&base, "GET", "/v0/appST/tblST", None).await;
    }

    let (_, stats) = http(&base, "GET", "/_local/stats", None).await;
    assert!(
        stats["total_requests"].as_u64().unwrap() >= 3,
        "total_requests must be ≥ 3"
    );
    assert!(
        stats["memory"]["hits"].as_u64().unwrap() >= 3,
        "memory hits must be ≥ 3"
    );
    assert!(
        stats["hit_rate"].as_f64().unwrap() > 0.0,
        "hit_rate must be > 0"
    );
}

#[tokio::test]
async fn http_cold_cache_without_credentials_returns_500() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(&base, "GET", "/v0/appCOLD/tblCOLD", None).await;
    assert_eq!(s, 500, "Cold cache with no API key must return 500");
}

// ---------------------------------------------------------------------------
// Unix Socket Transport Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unix_health_roundtrip() {
    let dir = TempDir::new().unwrap();

    let sock = dir.path().join("test.sock");
    spawn_unix_server(make_state(dir.path()), sock.clone()).await;

    let mut stream = UnixStream::connect(&sock).await.unwrap();
    let body = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("h1".into()),
            method: "GET".into(),
            path: "/_local/health".into(),
            body: None,
            headers: Default::default(),
        },
    )
    .await;
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn unix_set_then_get_roundtrip() {
    let dir = TempDir::new().unwrap();

    let sock = dir.path().join("test.sock");
    spawn_unix_server(make_state(dir.path()), sock.clone()).await;
    let mut stream = UnixStream::connect(&sock).await.unwrap();

    let set_body = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("s1".into()),
            method: "POST".into(),
            path: "/_local/cache/bases/appUNIX/tables/tblUNIX".into(),
            body: Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
            headers: Default::default(),
        },
    )
    .await;
    assert_eq!(set_body["success"], true);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let get_body = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("g1".into()),
            method: "GET".into(),
            path: "/v0/appUNIX/tblUNIX".into(),
            body: None,
            headers: Default::default(),
        },
    )
    .await;
    assert_eq!(get_body["records"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn unix_record_ids_preserved() {
    let dir = TempDir::new().unwrap();

    let sock = dir.path().join("test.sock");
    spawn_unix_server(make_state(dir.path()), sock.clone()).await;
    let mut stream = UnixStream::connect(&sock).await.unwrap();

    unix_round_trip(
        &mut stream,
        &Request {
            id: Some("s2".into()),
            method: "POST".into(),
            path: "/_local/cache/bases/appUID/tables/tblUID".into(),
            body: Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
            headers: Default::default(),
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let body = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("g2".into()),
            method: "GET".into(),
            path: "/v0/appUID/tblUID".into(),
            body: None,
            headers: Default::default(),
        },
    )
    .await;
    let ids: Vec<&str> = body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["rec1", "rec2"]);
}

#[tokio::test]
async fn unix_request_id_echoed() {
    let dir = TempDir::new().unwrap();

    let sock = dir.path().join("test.sock");
    spawn_unix_server(make_state(dir.path()), sock.clone()).await;
    let mut stream = UnixStream::connect(&sock).await.unwrap();

    for id in &["req_abc", "req_xyz_999", "unique-correlation-id-123"] {
        let req = Request {
            id: Some(id.to_string()),
            method: "GET".into(),
            path: "/_local/health".into(),
            body: None,
            headers: Default::default(),
        };
        let data = rmp_serde::to_vec(&req).unwrap();
        let len = (data.len() as u32).to_be_bytes();
        stream.write_all(&len).await.unwrap();
        stream.write_all(&data).await.unwrap();

        let mut len_buf = [0u8; 4];
        stream.read_exact(&mut len_buf).await.unwrap();
        let resp_len = u32::from_be_bytes(len_buf) as usize;
        let mut resp_buf = vec![0u8; resp_len];
        stream.read_exact(&mut resp_buf).await.unwrap();
        let resp: localtable::adapters::unix::protocol::Response =
            rmp_serde::from_slice(&resp_buf).unwrap();

        assert_eq!(resp.id, Some(id.to_string()), "ID must echo for {}", id);
    }
}

#[tokio::test]
async fn unix_multiple_requests_same_connection() {
    let dir = TempDir::new().unwrap();

    let sock = dir.path().join("test.sock");
    spawn_unix_server(make_state(dir.path()), sock.clone()).await;
    let mut stream = UnixStream::connect(&sock).await.unwrap();

    unix_round_trip(
        &mut stream,
        &Request {
            id: Some("m1".into()),
            method: "POST".into(),
            path: "/_local/cache/bases/appMULTI/tables/tblMULTI".into(),
            body: Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
            headers: Default::default(),
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    for i in 2..=4 {
        let body = unix_round_trip(
            &mut stream,
            &Request {
                id: Some(format!("m{}", i)),
                method: "GET".into(),
                path: "/v0/appMULTI/tblMULTI".into(),
                body: None,
                headers: Default::default(),
            },
        )
        .await;
        assert_eq!(
            body["records"].as_array().unwrap().len(),
            2,
            "req m{} must return cached records",
            i
        );
    }
}

#[tokio::test]
async fn unix_large_payload_frame_reassembly() {
    // Store 500 records to produce a payload well over typical socket buffer sizes,
    // ensuring the server and client correctly handle multi-chunk reads.
    let dir = TempDir::new().unwrap();

    let sock = dir.path().join("test.sock");
    spawn_unix_server(make_state(dir.path()), sock.clone()).await;
    let mut stream = UnixStream::connect(&sock).await.unwrap();

    let big_records: Vec<serde_json::Value> = (0..500)
        .map(|i| {
            serde_json::json!({
                "id": format!("rec{:04}", i),
                "fields": {
                    "Name": format!("Record {}", i),
                    "Description": "A".repeat(200),
                    "Index": i
                },
                "createdTime": "2024-01-01T00:00:00.000Z"
            })
        })
        .collect();

    let set_body = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("big1".into()),
            method: "POST".into(),
            path: "/_local/cache/bases/appBIG/tables/tblBIG".into(),
            body: Some(serde_json::json!({"records": big_records, "ttl": 3600})),
            headers: Default::default(),
        },
    )
    .await;
    assert_eq!(set_body["success"], true);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let get_body = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("big2".into()),
            method: "GET".into(),
            path: "/v0/appBIG/tblBIG".into(),
            body: None,
            headers: Default::default(),
        },
    )
    .await;
    assert_eq!(
        get_body["records"].as_array().unwrap().len(),
        500,
        "All 500 records must survive the round trip"
    );
}

#[tokio::test]
async fn unix_stats_and_clear() {
    let dir = TempDir::new().unwrap();

    let sock = dir.path().join("test.sock");
    spawn_unix_server(make_state(dir.path()), sock.clone()).await;
    let mut stream = UnixStream::connect(&sock).await.unwrap();

    let stats = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("st1".into()),
            method: "GET".into(),
            path: "/_local/stats".into(),
            body: None,
            headers: Default::default(),
        },
    )
    .await;
    assert!(stats["memory"].is_object());
    assert!(stats["hit_rate"].is_number());

    let clear = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("cl1".into()),
            method: "POST".into(),
            path: "/_local/cache/clear".into(),
            body: Some(serde_json::json!({"scope": "all"})),
            headers: Default::default(),
        },
    )
    .await;
    assert_eq!(clear["success"], true);
}

// ---------------------------------------------------------------------------
// Cross-Transport Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn set_via_http_get_via_unix() {
    let dir = TempDir::new().unwrap();

    let state = make_state(dir.path());
    let sock = dir.path().join("test.sock");
    let base = spawn_http_server(state.clone()).await;
    spawn_unix_server(state, sock.clone()).await;

    http(
        &base,
        "POST",
        "/_local/cache/bases/appCROSS1/tables/tblCROSS1",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut stream = UnixStream::connect(&sock).await.unwrap();
    let body = unix_round_trip(
        &mut stream,
        &Request {
            id: Some("cx1".into()),
            method: "GET".into(),
            path: "/v0/appCROSS1/tblCROSS1".into(),
            body: None,
            headers: Default::default(),
        },
    )
    .await;
    assert_eq!(body["records"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn set_via_unix_get_via_http() {
    let dir = TempDir::new().unwrap();

    let state = make_state(dir.path());
    let sock = dir.path().join("test.sock");
    let base = spawn_http_server(state.clone()).await;
    spawn_unix_server(state, sock.clone()).await;

    let mut stream = UnixStream::connect(&sock).await.unwrap();
    unix_round_trip(
        &mut stream,
        &Request {
            id: Some("cx2".into()),
            method: "POST".into(),
            path: "/_local/cache/bases/appCROSS2/tables/tblCROSS2".into(),
            body: Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
            headers: Default::default(),
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let (s, body) = http(&base, "GET", "/v0/appCROSS2/tblCROSS2", None).await;
    assert_eq!(s, 200);
    assert_eq!(body["records"].as_array().unwrap().len(), 2);

    // Records must be objects, not arrays — regression guard for wire format.
    for rec in body["records"].as_array().unwrap() {
        assert!(
            rec.is_object(),
            "Record from Unix-seeded cache must be object: {:?}",
            rec
        );
        assert!(rec["id"].is_string());
        assert!(rec["fields"].is_object());
    }
}

// ---------------------------------------------------------------------------
// Search Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn http_search_returns_matching_records() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    // Seed the cache.
    http(
        &base,
        "POST",
        "/_local/cache/bases/appSRCH/tables/tblSRCH",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Search for "alice" — should hit rec1 only.
    let (s, b) = http(
        &base,
        "GET",
        "/_local/search/bases/appSRCH/tables/tblSRCH?q=alice",
        None,
    )
    .await;
    assert_eq!(s, 200, "Search must return 200");
    let records = b["records"].as_array().expect("records array");
    assert_eq!(records.len(), 1, "Only Alice should match");
    assert_eq!(records[0]["id"], "rec1");
    assert_eq!(b["total"], 1);
    assert_eq!(b["query"], "alice");
}

#[tokio::test]
async fn http_search_fields_projection_query_parses() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    http(
        &base,
        "POST",
        "/_local/cache/bases/appSRCHF/tables/tblSRCHF",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let (status, body) = http(
        &base,
        "GET",
        "/_local/search/bases/appSRCHF/tables/tblSRCHF?q=alice&fields%5B%5D=Name&fields%5B%5D=Status",
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["records"].as_array().unwrap().len(), 1);
    assert_eq!(body["records"][0]["id"], "rec1");
}

#[tokio::test]
async fn http_search_empty_query_returns_all() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    http(
        &base,
        "POST",
        "/_local/cache/bases/appSRCH2/tables/tblSRCH2",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Empty query string returns everything cached.
    let (s, b) = http(
        &base,
        "GET",
        "/_local/search/bases/appSRCH2/tables/tblSRCH2?q=",
        None,
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        b["records"].as_array().unwrap().len(),
        2,
        "Empty query must return all records"
    );
}

#[tokio::test]
async fn http_search_no_match_returns_empty_array() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    http(
        &base,
        "POST",
        "/_local/cache/bases/appSRCH3/tables/tblSRCH3",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let (s, b) = http(
        &base,
        "GET",
        "/_local/search/bases/appSRCH3/tables/tblSRCH3?q=zzznomatch",
        None,
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        b["records"].as_array().unwrap().len(),
        0,
        "No matches expected"
    );
    assert_eq!(b["total"], 0);
}

#[tokio::test]
async fn http_search_missing_q_returns_400() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(
        &base,
        "GET",
        "/_local/search/bases/appSRCH4/tables/tblSRCH4",
        None,
    )
    .await;
    assert_eq!(s, 400, "Missing ?q= must return 400");
}

// ---------------------------------------------------------------------------
// CRUD Proxy Tests (missing credentials → daemon propagates error)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn http_create_record_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(
        &base,
        "POST",
        "/v0/appCRUD/tblCRUD",
        Some(serde_json::json!({"fields": {"Name": "Test"}})),
    )
    .await;
    // Missing credentials prevent the upstream request → daemon must NOT return 200.
    assert_ne!(s, 200, "create without credentials must not succeed");
}

#[tokio::test]
async fn http_update_record_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(
        &base,
        "PATCH",
        "/v0/appCRUD/tblCRUD/recFAKE",
        Some(serde_json::json!({"fields": {"Name": "Updated"}})),
    )
    .await;
    assert_ne!(s, 200, "update without credentials must not succeed");
}

#[tokio::test]
async fn http_delete_airtable_record_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(&base, "DELETE", "/v0/appCRUD/tblCRUD/recFAKE", None).await;
    assert_ne!(s, 200, "delete without credentials must not succeed");
}

#[tokio::test]
async fn http_batch_create_records_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(
        &base,
        "POST",
        "/v0/appCRUD/tblCRUD",
        Some(
            serde_json::json!({"records": [{"fields": {"Name": "A"}}, {"fields": {"Name": "B"}}]}),
        ),
    )
    .await;
    assert_ne!(s, 200, "batch create without credentials must not succeed");
}

#[tokio::test]
async fn http_batch_update_records_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(
        &base,
        "PATCH",
        "/v0/appCRUD/tblCRUD",
        Some(serde_json::json!({"records": [{"id": "recFAKE", "fields": {"Name": "X"}}]})),
    )
    .await;
    assert_ne!(s, 200, "batch update without credentials must not succeed");
}

#[tokio::test]
async fn http_create_record_with_options_payload_parses() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(
        &base,
        "POST",
        "/v0/appCRUD/tblCRUD",
        Some(serde_json::json!({
            "fields": {"Name": "Test"},
            "typecast": true,
            "returnFieldsByFieldId": true
        })),
    )
    .await;
    assert_ne!(s, 400, "mutation options payload must parse");
}

#[tokio::test]
async fn http_get_single_record_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(&base, "GET", "/v0/appCRUD/tblCRUD/recFAKE", None).await;
    assert_ne!(
        s, 200,
        "single-record read without credentials must not succeed"
    );
}

#[tokio::test]
async fn http_get_base_metadata_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(&base, "GET", "/v0/meta/bases/appCRUD", None).await;
    assert_ne!(s, 200, "base metadata without credentials must not succeed");
}

#[tokio::test]
async fn http_create_field_without_credentials_returns_error() {
    let dir = TempDir::new().unwrap();

    let base = spawn_http_server(make_state(dir.path())).await;

    let (s, _) = http(
        &base,
        "POST",
        "/v0/meta/bases/appCRUD/tables/tblCRUD/fields",
        Some(serde_json::json!({
            "name": "Reference URL",
            "type": "url",
            "description": "Link to the note"
        })),
    )
    .await;
    assert_ne!(
        s, 200,
        "field creation without credentials must not succeed"
    );
}

#[tokio::test]
async fn clear_cli_invalidates_memory_and_storage_through_the_daemon() {
    let dir = TempDir::new().unwrap();
    let state = make_state(dir.path());
    let base = spawn_http_server(state.clone()).await;
    let port = base.rsplit(':').next().unwrap();
    std::fs::write(dir.path().join("daemon.port"), port).unwrap();
    http(
        &base,
        "POST",
        "/_local/cache/bases/appTEST/tables/tblTEST",
        Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
    )
    .await;

    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_localtable"))
        .args(["clear", "--scope", "all"])
        .env_clear()
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("LOCALTABLE_CACHE_DIR", dir.path())
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stats = state.cache.stats().await.unwrap();
    assert_eq!(stats.memory.entries, 0);
    assert_eq!(stats.storage.entries, 0);
    let (status, _) = http(&base, "GET", "/v0/appTEST/tblTEST", None).await;
    assert_eq!(status, 500, "The request must miss the cleared cache");
}

#[tokio::test]
async fn table_invalidation_does_not_match_other_table_prefixes() {
    let dir = TempDir::new().unwrap();
    let state = make_state(dir.path());
    let base = spawn_http_server(state.clone()).await;
    for table in ["tblA", "tblAB"] {
        http(
            &base,
            "POST",
            &format!("/_local/cache/bases/appTEST/tables/{table}"),
            Some(serde_json::json!({"records": sample_records(), "ttl": 3600})),
        )
        .await;
    }
    let (status, body) = http(
        &base,
        "POST",
        "/_local/cache/clear",
        Some(serde_json::json!({"scope": "table:appTEST:tblA"})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["deleted_entries"], 1);
    let (status, _) = http(&base, "GET", "/v0/appTEST/tblAB", None).await;
    assert_eq!(status, 200);
    let (status, _) = http(&base, "GET", "/v0/appTEST/tblA", None).await;
    assert_eq!(status, 500);
}

#[tokio::test]
async fn invalid_scope_is_rejected_without_clearing_the_cache() {
    let dir = TempDir::new().unwrap();
    let state = make_state(dir.path());
    let base = spawn_http_server(state.clone()).await;
    state.cache.set("key".into(), vec![1], 60).await.unwrap();
    let (status, _) = http(
        &base,
        "POST",
        "/_local/cache/clear",
        Some(serde_json::json!({"scope": "typo"})),
    )
    .await;
    assert_eq!(status, 400);
    assert!(state.cache.get("key").await.unwrap().is_some());
}
