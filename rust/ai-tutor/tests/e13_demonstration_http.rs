//! Real Workstation HTTP segment/display and persisted demonstration report.
#[path = "support/e13_scene.rs"]
mod scene;
use ai_tutor::store::s;
use anyhow::{Context, Result};
use scene::Room;
use serde_json::{Value, json};

fn record<'a>(page: &'a Value, id: &str) -> Result<&'a Value> {
    page["records"]
        .as_array()
        .context("records")?
        .iter()
        .find(|r| r["event_id"] == id)
        .context("active report record")
}
#[tokio::test]
async fn actual_segment_display_route_links_only_the_shown_text_that_cited_both_sources()
-> Result<()> {
    use ai_tutor::server::{Workstation, router};
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::Request,
    };
    use rusqlite::{Connection, params};
    use tower::ServiceExt;

    async fn post(api: &Router, path: &str, body: Value) -> Result<Value> {
        let request = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "127.0.0.1:8080")
            .header("cookie", "ai_tutor_local=e13-synthetic")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body)?))?;
        let response = api.clone().oneshot(request).await?;
        let status = response.status();
        let value: Value = serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await?)?;
        anyhow::ensure!(status.is_success(), "{path} returned {status}: {value}");
        Ok(value)
    }

    let mut room = Room::new("simulator", "near", false)?;
    let question = room.question("Segment-bound question")?;
    room.complete_spatial_task()?;
    let demo = room.project()?.context("Core accepted task")?;
    let root = tempfile::tempdir()?;
    let data = root.path().join("runtime/data");
    std::fs::create_dir_all(&data)?;
    let path = data.join("simulator.sqlite3");
    room.store
        .db
        .execute("VACUUM INTO ?", [path.to_str().context("fixture path")?])?;
    let app = Workstation::new(root.path().into(), "e13-synthetic".into())?;
    let api = router(app.clone());
    let selected = post(
        &api,
        "/api/sessions",
        json!({"learner_id":room.identity.learner_id,"resume":true}),
    )
    .await?;
    let sid = &room.identity.session_id;
    assert_eq!(selected["session_id"], *sid);
    let mut id = room.identity.clone();
    id.generation += 1;
    // Seed the synthetic producer's three *undelivered* validated segments. Only
    // the actual Workstation HTTP handler supplies the display receipt below.
    // No audio owner, source association, shown bit or learner input is seeded.
    {
        let mut db = Connection::open(&path)?;
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE sessions SET generation=?,status='idle' WHERE session_id=?",
            params![id.generation, sid],
        )?;
        tx.execute("INSERT INTO turns VALUES('seg-turn',?,?,'seg-request',?,'assistant','','generating','[]','2026-01-01T00:00:00Z')",
            params![id.learner_id,sid,id.generation])?;
        tx.execute("INSERT INTO tutor_streams(request_id,turn_id,session_id,learner_id,generation,learner_epoch,phase,created_at) VALUES('seg-request','seg-turn',?,?,?,0,'generating','2026-01-01T00:00:00Z')",
            params![sid,id.learner_id,id.generation])?;
        for (n, words, cites) in [
            (0, "Unaffiliated introduction.", json!([demo["event_id"]])),
            (
                1,
                "The shown red-block clue.",
                json!([demo["event_id"], question.event_id]),
            ),
            (
                2,
                "Unseen tail canary.",
                json!([demo["event_id"], question.event_id]),
            ),
        ] {
            tx.execute("INSERT INTO tutor_segments(request_id,sequence,text,evidence) VALUES('seg-request',?,?,?)",params![n,words,cites.to_string()])?;
        }
        tx.commit()?;
    }
    let stream = format!("/api/sessions/{sid}/streams/seg-request/display");
    let query = json!({"schema_version":2,"identity":id,"before":null,"limit":32});
    let first = post(
        &api,
        &stream,
        json!({"generation":id.generation,"sequence":0}),
    )
    .await?;
    assert_eq!(first["shown_through"], 0);
    let p0 = post(&api, "/api/learning/evidence", query.clone()).await?;
    assert_eq!(
        record(&p0["demonstrations"], s(&demo, "event_id"))?["links"]["items"],
        json!([])
    );
    for _ in 0..2 {
        let reply = post(
            &api,
            &stream,
            json!({"generation":id.generation,"sequence":1}),
        )
        .await?;
        assert_eq!(reply["shown_through"], 1);
    }
    let report = post(&api, "/api/learning/evidence", query).await?;
    let links = record(&report["demonstrations"], s(&demo, "event_id"))?["links"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["hint"]["sequence"], 1);
    assert_eq!(links[0]["hint"]["generation"], id.generation);
    assert_eq!(links[0]["hint"]["source"], "shown_segment");
    assert_eq!(links[0]["hint"]["text"], "The shown red-block clue.");
    assert!(links[0]["playback"].is_null());
    assert!(!report.to_string().contains("Unseen tail canary."));
    let audit = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(audit.query_row("SELECT group_concat(shown,'') FROM (SELECT shown FROM tutor_segments WHERE request_id='seg-request' ORDER BY sequence)",[],|r|r.get::<_,String>(0))?,"110");
    assert_eq!(
        audit.query_row("SELECT COUNT(*) FROM learner_answer_records", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    app.close().await;
    Ok(())
}
