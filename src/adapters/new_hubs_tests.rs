use super::hub_common::test_server::serve;
use super::*;
use crate::db::Database;
use serde_json::{Value, json};
use std::time::Duration;

const V1: &str = "cf0e8badfd27dedc8df2fff7c4c2699a7ceb67c5";
const V2: &str = "d7b3b540bcde474f52f3c76ea9e8ee8b2f0e37c4ccd1b82c4d61fd6d6621d93c";

fn catalog() -> Value {
    json!([{
        "repoId":"Qwen/Qwen4-35B-A3B","license":"apache-2.0",
        "observedAt":"2026-12-28T02:49:11.172Z","revision":"abc",
        "sizeBytes":"113675731940","type":"vis","format":"safetensors","likes":"12"
    }])
}

fn torrent() -> Value {
    json!({"torrents":{"Qwen/Qwen4-35B-A3B":{
        "repoId":"Qwen/Qwen4-35B-A3B","status":"approved","servedSpec":"v1.0",
        "seeders":94,"leechers":43,"accessDisabled":false,
        "files":[{"path":"model.safetensors","sha256":"00"}],
        "infohash":V1,
        "magnet":format!("magnet:?xt=urn:btih:{V1}&xt=urn:btmh:1220{V2}&tr=udp%3A%2F%2Ftracker.pirateface.co%3A6969%2Fannounce&ws=https%3A%2F%2Fpirateface.co%2Fapi%2Fws%2FQwen%2F"),
        "torrent":format!("/api/torrents/{V1}.torrent")
    }}})
}

fn pf() -> Vec<CatalogBundle> {
    pirateface::parse_bundles(catalog().as_array().unwrap(), &torrent().to_string(), None).unwrap()
}

fn ms(kind: &str, id: &str) -> Vec<CatalogBundle> {
    let key = if kind == "dataset" { "datasets" } else { "models" };
    modelscope::parse_modelscope(
        &json!({"success":true,"data":{key:[{
            "id":id,"description":"","downloads":100,"likes":7,"license":"mit",
            "tasks":["text-generation"],"last_modified":"2026-12-14T15:01:45Z",
            "file_size":988097824u64,"tags":["library:safetensors","custom_tag:deepseek"],
            "private":false,"gated":false
        }],"total_count":1}})
        .to_string(),
        kind,
    )
    .unwrap()
}

fn badges(db: &Database, id: &str) -> Vec<String> {
    serde_json::from_str(&db.inspect_item(id).unwrap().item.badges_json).unwrap()
}

#[test]
fn pirateface_parses_live_schema() {
    let b = pf();
    assert_eq!(b.len(), 1);
    let it = &b[0].item;
    let v = &b[0].variants[0];
    assert_eq!(it.id, "model:Qwen/Qwen4-35B-A3B");
    assert_eq!(it.source_adapter, "pirateface");
    assert_eq!(it.category, "vision");
    assert_eq!(it.seeders, 94);
    assert_eq!(it.vetting_status, "vetted");
    assert_eq!(v.leechers, 43);
    assert_eq!(v.size_bytes, 113675731940);
    assert_eq!(v.infohash_v1.as_deref(), Some(V1));
    assert_eq!(v.infohash_v2.as_deref(), Some(V2));
    assert!(!v.magnet_v2_only);
    assert!(v.trust_json.contains(&format!("https://api.pirateface.co/api/torrents/{V1}.torrent")));
    assert!(v.webseeds_json.contains("https://pirateface.co/api/ws/"));
}

#[test]
fn pirateface_extracts_fallback_hashes_and_rejects_conflicts() {
    let h = pirateface::extract_hashes(&json!({"torrent":format!("/api/torrents/{}.torrent", V1.to_uppercase())})).unwrap();
    assert_eq!(h.v1.as_deref(), Some(V1));
    let h = pirateface::extract_hashes(&json!({"magnet":format!("magnet:?xt=urn:btmh:1220{V2}")})).unwrap();
    assert_eq!(h.v1, None);
    assert_eq!(h.v2.as_deref(), Some(V2));
    // 32 base32 characters decode to 20 zero bytes.
    let h = pirateface::extract_hashes(&json!({"magnet":"magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"})).unwrap();
    assert_eq!(h.v1.as_deref(), Some("0000000000000000000000000000000000000000"));
    assert!(pirateface::extract_hashes(&json!({"infohash":"xyz"})).is_none());
    assert!(pirateface::extract_hashes(&json!({
        "infohash":"1111111111111111111111111111111111111111",
        "magnet":format!("magnet:?xt=urn:btih:{V1}")
    })).is_none());
    assert!(pirateface::extract_hashes(&json!({"torrent":format!("https://evil.example/{V1}.torrent")})).is_none());
    assert!(pirateface::extract_hashes(&json!({"magnet":"https://example.com"})).is_none());

    let t = json!({"torrents":[{"repoId":"Qwen/Qwen4-35B-A3B","torrent":format!("/api/torrents/{V1}.torrent")}]});
    let b = pirateface::parse_bundles(catalog().as_array().unwrap(), &t.to_string(), None).unwrap();
    assert!(b[0].variants[0].magnet_uri.starts_with(&format!("magnet:?xt=urn:btih:{V1}")));
    assert!(b[0].variants[0].magnet_uri.contains("tracker.pirateface.co"));

    let t = json!({"torrents":{"Qwen/Qwen4-35B-A3B":{"magnet":format!("magnet:?xt=urn:btmh:1220{V2}")}}});
    let b = pirateface::parse_bundles(catalog().as_array().unwrap(), &t.to_string(), None).unwrap();
    assert!(b[0].variants[0].magnet_v2_only);
}

#[test]
fn pirateface_categories_vetting_and_skipped_entries() {
    let mut c = catalog();
    let mut t = torrent();
    c[0]["type"] = json!("dataset");
    let parse = |c: &Value, t: &Value| pirateface::parse_bundles(c.as_array().unwrap(), &t.to_string(), None).unwrap();
    assert_eq!(parse(&c, &t)[0].item.id, "dataset:Qwen/Qwen4-35B-A3B");
    c[0]["type"] = json!("tool");
    assert_eq!(parse(&c, &t)[0].item.item_type, "tool");

    c = catalog();
    t["torrents"]["Qwen/Qwen4-35B-A3B"]["files"] = json!([{"path":"pytorch_model.bin"},{"path":"../escape"}]);
    let b = parse(&c, &t);
    assert_eq!(b[0].item.vetting_status, "unvetted");
    assert!(b[0].variants[0].has_pickle);
    assert!(!b[0].variants[0].files_json.contains("escape"));

    t = torrent();
    c[0]["license"] = Value::Null;
    assert_eq!(parse(&c, &t)[0].item.vetting_status, "unvetted");

    c = catalog();
    t["torrents"]["Qwen/Qwen4-35B-A3B"]["gated"] = json!(true);
    let b = parse(&c, &t);
    assert!(b[0].variants[0].terms_gated);
    assert_eq!(b[0].item.vetting_status, "unvetted");

    t = torrent();
    t["torrents"]["Qwen/Qwen4-35B-A3B"]["accessDisabled"] = json!(true);
    assert!(parse(&c, &t).is_empty());
    t = torrent();
    t["torrents"]["Qwen/Qwen4-35B-A3B"]["status"] = json!("pending");
    assert!(parse(&c, &t).is_empty());
    assert!(parse(&c, &json!({"torrents":{}})).is_empty());
    assert!(parse(&json!([null, {"repoId":"../bad"}]), &torrent()).is_empty());

    let mut dup = catalog();
    let first = dup[0].clone();
    dup.as_array_mut().unwrap().push(first);
    assert_eq!(parse(&dup, &torrent()).len(), 1);

    assert!(pirateface::parse_search("{}").is_err());
    assert!(pirateface::parse_search("<html>").is_err());
    assert!(pirateface::parse_bundles(&[], "[]", None).unwrap().is_empty());
}

#[test]
fn pirateface_cards_fill_missing_sizes() {
    let mut c = catalog();
    c[0]["sizeBytes"] = Value::Null;
    let cards = json!([{"id":"Qwen/Qwen4-35B-A3B","sizeBytes":1234}]).to_string();
    let b = pirateface::parse_bundles(c.as_array().unwrap(), &torrent().to_string(), Some(&cards)).unwrap();
    assert_eq!(b[0].variants[0].size_bytes, 1234);
    let b = pirateface::parse_bundles(c.as_array().unwrap(), &torrent().to_string(), Some("bad")).unwrap();
    assert_eq!(b[0].variants[0].size_bytes, 0);
}

#[test]
fn cross_hub_infohash_merges_in_either_order() {
    for pirate_first in [false, true] {
        let db = Database::open_in_memory().unwrap();
        let mut other = pf().remove(0);
        other.item.id = "model:mirror/Qwen-Mirror".into();
        other.item.repo_id = "mirror/Qwen-Mirror".into();
        other.item.source_adapter = "nostrface".into();
        other.item.badges_json = "[]".into();
        other.variants[0].id = "nf-existing".into();
        other.variants[0].item_id = other.item.id.clone();
        other.variants[0].infohash_v1 = Some(V1.to_uppercase());
        other.variants[0].trust_json = "{}".into();
        other.variants[0].seeds = 120;

        if pirate_first {
            db.merge_additional_hub_bundles(&pf()).unwrap();
            db.upsert_catalog_bundles(std::slice::from_ref(&other)).unwrap();
        } else {
            db.upsert_catalog_bundles(std::slice::from_ref(&other)).unwrap();
            let (_, merged) = db.merge_additional_hub_bundles(&pf()).unwrap();
            assert_eq!(merged, 1);
        }
        // Repeated searches must remain stable.
        db.upsert_catalog_bundles(std::slice::from_ref(&other)).unwrap();
        db.merge_additional_hub_bundles(&pf()).unwrap();

        let all = db.list_catalog(None, None).unwrap();
        assert_eq!(all.len(), 1, "pirate_first={pirate_first}: {all:?}");
        let view = db.inspect_item(&all[0].id).unwrap();
        assert_eq!(view.variants.len(), 1);
        assert_eq!(view.variants[0].seeds, 120);
        let b = badges(&db, &all[0].id);
        assert!(b.contains(&"hub:pirateface".to_string()), "{b:?}");
        assert!(b.contains(&"hub:nostrface".to_string()), "{b:?}");
        assert!(view.variants[0].trust_json.contains("https://pirateface.co/Qwen/Qwen4-35B-A3B"));
    }
}

#[test]
fn pirateface_v2_only_merges_and_distinct_hashes_remain_variants() {
    let db = Database::open_in_memory().unwrap();
    db.merge_additional_hub_bundles(&pf()).unwrap();

    let mut v2 = pf().remove(0);
    v2.item.id = "model:other/alias".into();
    v2.variants[0].id = "pf-v2".into();
    v2.variants[0].item_id = v2.item.id.clone();
    v2.variants[0].infohash_v1 = None;
    db.merge_additional_hub_bundles(&[v2]).unwrap();
    assert_eq!(db.list_catalog(None, None).unwrap().len(), 1);

    let mut distinct = pf().remove(0);
    distinct.variants[0].id = "pf-distinct".into();
    distinct.variants[0].infohash_v1 = Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
    distinct.variants[0].infohash_v2 = None;
    db.merge_additional_hub_bundles(&[distinct]).unwrap();
    let view = db.inspect_item("model:Qwen/Qwen4-35B-A3B").unwrap();
    assert_eq!(view.variants.len(), 2);
    assert_eq!(db.list_catalog(None, None).unwrap().len(), 1);
}

#[test]
fn modelscope_parses_models_datasets_and_vetting() {
    let m = ms("model", "deepseek-ai/DeepSeek-V4.1-Flash");
    assert_eq!(m[0].item.id, "model:deepseek-ai/DeepSeek-V4.1-Flash");
    assert_eq!(m[0].item.source_adapter, "modelscope");
    assert_eq!(m[0].item.vetting_status, "vetted");
    assert_eq!(m[0].variants[0].magnet_uri, "https://modelscope.cn/models/deepseek-ai/DeepSeek-V4.1-Flash");
    assert!(m[0].variants[0].infohash_v1.is_none());
    assert!(modelscope::is_modelscope_variant(&m[0].variants[0]));

    let d = ms("dataset", "Qwen/Qwen-Image-Bench");
    assert_eq!(d[0].item.item_type, "dataset");
    assert_eq!(d[0].variants[0].magnet_uri, "https://modelscope.cn/datasets/Qwen/Qwen-Image-Bench");
    assert_eq!(d[0].item.min_vram_gb, 0.0);

    let body = json!({"success":true,"data":{"models":[
        {"id":"a/private","private":true,"license":"mit"},
        {"id":"a/gated","gated":"auto","license":"mit"},
        {"id":"a/pickle","license":"mit","tags":["library:pytorch"]},
        {"id":"a/unknown","license":null},
        {"id":"a/../x"},
        {"id":42},
        {"id":"a/gated","license":"mit"}
    ]}});
    let b = modelscope::parse_modelscope(&body.to_string(), "model").unwrap();
    assert_eq!(b.len(), 3);
    assert!(b.iter().all(|x| x.item.vetting_status == "unvetted"));
    assert!(b[0].variants[0].terms_gated);
    assert!(b[1].variants[0].has_pickle);

    assert!(modelscope::parse_modelscope(r#"{"success":true,"data":{"models":null,"total_count":0}}"#, "model").unwrap().is_empty());
    assert!(modelscope::parse_modelscope(r#"{"success":false}"#, "model").is_err());
    assert!(modelscope::parse_modelscope("not json", "model").is_err());
    assert!(modelscope::parse_modelscope(r#"{"data":{}}"#, "dataset").unwrap().is_empty());
    assert!(modelscope::parse_modelscope(r#"{"data":{"models":"bad"}}"#, "model").is_err());

    let db = Database::open_in_memory().unwrap();
    let mut all = m;
    all.extend(b);
    db.merge_additional_hub_bundles(&all).unwrap();
    assert_eq!(db.list_catalog_filtered(None, None, Some("all")).unwrap().len(), 4);
    assert_eq!(db.list_catalog_filtered(None, None, Some("vetted")).unwrap().len(), 1);
    assert_eq!(db.list_catalog_filtered(None, None, Some("unvetted")).unwrap().len(), 3);
}

#[test]
fn modelscope_attaches_http_fallback_and_preserves_quarantine() {
    let db = Database::open_in_memory().unwrap();
    db.merge_additional_hub_bundles(&pf()).unwrap();
    let m = ms("model", "qwen/qwen4-35b-a3b");
    db.merge_additional_hub_bundles(&m).unwrap();
    db.merge_additional_hub_bundles(&m).unwrap();
    let all = db.list_catalog(None, None).unwrap();
    assert_eq!(all.len(), 1);
    let view = db.inspect_item(&all[0].id).unwrap();
    assert_eq!(view.item.source_adapter, "pirateface");
    assert_eq!(view.variants.len(), 2);
    assert!(view.variants[0].magnet_uri.starts_with("magnet:?"));
    assert!(crate::adapters::modelscope::is_modelscope_variant(&view.variants[1]));
    assert!(badges(&db, &all[0].id).contains(&"hub:modelscope".to_string()));

    let mut q = db.inspect_item(&all[0].id).unwrap().item;
    q.vetting_status = "quarantined".into();
    db.upsert_catalog_item(&q).unwrap();
    db.merge_additional_hub_bundles(&pf()).unwrap();
    db.merge_additional_hub_bundles(&m).unwrap();
    let mut other = pf().remove(0);
    other.item.source_adapter = "openface".into();
    other.item.badges_json = "[]".into();
    other.variants[0].id = "of-other".into();
    db.upsert_catalog_bundles(&[other]).unwrap();
    assert_eq!(db.inspect_item(&all[0].id).unwrap().item.vetting_status, "quarantined");
}

#[tokio::test]
async fn pirateface_http_search_encodes_query_and_handles_optional_cards() {
    let (base, task) = serve(|path| {
        if path.starts_with("/api/catalog/search?") {
            assert!(path.contains("q=qwen%20%26%20test"), "{path}");
            (200, catalog().to_string(), 0)
        } else if path.starts_with("/api/torrents?") {
            (200, torrent().to_string(), 0)
        } else {
            (500, "cards unavailable".into(), 0)
        }
    })
    .await;
    let r = pirateface::search_at(&base, "Qwen & test", None, 25, Duration::from_secs(2)).await.unwrap();
    assert_eq!(r.len(), 1);
    let r = pirateface::search_at(&base, "Qwen & test", Some("dataset"), 25, Duration::from_secs(2)).await.unwrap();
    assert!(r.is_empty());
    assert!(pirateface::search_at(&base, "  ", None, 25, Duration::from_secs(2)).await.unwrap().is_empty());
    task.abort();
}

#[tokio::test]
async fn modelscope_http_search_supports_filters_and_partial_failure() {
    let (base, task) = serve(|path| {
        if path.starts_with("/openapi/v1/models?") {
            (200, json!({"success":true,"data":{"models":[{"id":"Qwen/A","license":"mit"}]}}).to_string(), 0)
        } else if path.starts_with("/openapi/v1/datasets?") {
            (200, json!({"success":true,"data":{"datasets":[{"id":"Qwen/D","license":"mit"}]}}).to_string(), 0)
        } else {
            (404, String::new(), 0)
        }
    })
    .await;
    let t = Duration::from_secs(2);
    assert_eq!(modelscope::search_at(&base, "qwen", None, 10, t).await.unwrap().len(), 2);
    let d = modelscope::search_at(&base, "qwen", Some("dataset"), 10, t).await.unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].item.item_type, "dataset");
    assert!(modelscope::search_at(&base, "qwen", Some("tool"), 10, t).await.unwrap().is_empty());
    task.abort();

    let (base, task) = serve(|path| {
        if path.starts_with("/openapi/v1/models?") {
            (200, json!({"success":true,"data":{"models":[{"id":"Qwen/A","license":"mit"}]}}).to_string(), 0)
        } else {
            (429, String::new(), 0)
        }
    })
    .await;
    assert_eq!(modelscope::search_at(&base, "qwen", None, 10, t).await.unwrap().len(), 1);
    task.abort();
}

#[tokio::test]
async fn both_adapters_return_errors_on_rate_limit_bad_json_and_timeout() {
    let (base, task) = serve(|_| (429, "slow down".into(), 0)).await;
    let t = Duration::from_secs(2);
    assert!(pirateface::search_at(&base, "qwen", None, 5, t).await.is_err());
    assert!(modelscope::search_at(&base, "qwen", None, 5, t).await.is_err());
    task.abort();

    let (base, task) = serve(|_| (200, "<html>bad gateway</html>".into(), 0)).await;
    assert!(pirateface::search_at(&base, "qwen", None, 5, t).await.is_err());
    assert!(modelscope::search_at(&base, "qwen", None, 5, t).await.is_err());
    task.abort();

    let (base, task) = serve(|_| (200, "[]".into(), 1000)).await;
    let short = Duration::from_millis(100);
    let (a, b) = tokio::join!(
        pirateface::search_at(&base, "qwen", None, 5, short),
        modelscope::search_at(&base, "qwen", None, 5, short)
    );
    assert!(a.is_err());
    assert!(b.is_err());
    task.abort();

    // A failed new hub does not prevent existing P2P results from being stored.
    let db = Database::open_in_memory().unwrap();
    let mut existing = pf();
    existing[0].item.source_adapter = "openface".into();
    assert_eq!(store_live_results(&db, &existing, &[]), 1);
    assert_eq!(db.list_catalog(None, None).unwrap().len(), 1);
}

#[tokio::test]
async fn modelscope_file_listing_paginates_and_rejects_unsafe_paths() {
    let (base, task) = serve(|path| {
        if path.contains("PageNumber=1") {
            (200, json!({"Success":true,"TotalCount":3,"Data":{"Files":[
                {"Type":"tree","Path":"data"},
                {"Type":"blob","Path":"data/a b.parquet","Size":3,"Sha256":"A".repeat(64)}
            ]}}).to_string(), 0)
        } else {
            (200, json!({"Success":true,"TotalCount":3,"Data":{"Files":[
                {"Type":"blob","Path":"README.md","Size":2,"Sha256":""}
            ]}}).to_string(), 0)
        }
    })
    .await;
    let c = hub_common::client(Duration::from_secs(2)).unwrap();
    let files = modelscope::list_files(&c, &base, "dataset", "Qwen/D").await.unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].sha256.as_deref(), Some("a".repeat(64).as_str()));
    assert_eq!(
        modelscope::file_url(modelscope::MODELSCOPE_BASE, "dataset", "Qwen/D", &files[0].path),
        "https://modelscope.cn/datasets/Qwen/D/resolve/master/data/a%20b.parquet"
    );
    task.abort();

    for bad in ["../x", "/etc/passwd", "a/../../x", "a\\b", "C:/x"] {
        let body = json!({"Data":{"Files":[{"Type":"blob","Path":bad,"Size":1}]}}).to_string();
        assert!(modelscope::parse_files(&body).is_err(), "{bad}");
    }
}

#[test]
fn pirateface_tracker_remains_default() {
    assert!(crate::config::default_public_trackers().iter().any(|t| t == pirateface::PIRATEFACE_TRACKER));
}
