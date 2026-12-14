//! The run routes, copied from Go's `runs` and `runAction` handlers
//! (`internal/app/server.go`): `GET`/`POST /api/projects/<pid>/runs` lists a project's
//! runs or starts a race or a relay, `GET /api/runs/<id>` is one run, and `POST
//! /api/runs/<id>/cancel` and `/keep` stop a run or merge one entry of a finished race.
//! Bodies are read on the runtime; everything else runs on a blocking thread.

use std::sync::Arc;

use super::body::read_body;
use super::data::json_list;
use super::errors::ApiError;
use super::manager::RunRequest;
use super::turns::path_id;
use super::{App, Call, MAX_BODY_BYTES, Response, blocking, write_json};
use crate::gojson::Value;
use crate::store::Run;

const RUN_FIELDS: [&str; 6] = [
    "kind",
    "prompt",
    "entrants",
    "implementer",
    "reviewer",
    "max_rounds",
];

fn run_json(run: &Run) -> Result<String, ApiError> {
    run.json().map_err(ApiError::from)
}

impl App {
    /// Go's `runs`.
    pub(super) async fn runs(
        &self,
        call: &Call<'_>,
        pid: &[u8],
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let pid = path_id(pid);
        if call.method != "POST" {
            let list = self.with_store(move |s| s.runs(&pid)).await?;
            write_json(resp, 200, json_list(&list, run_json)?);
            return Ok(());
        }
        let data = read_body(call.headers, body, &RUN_FIELDS, MAX_BODY_BYTES).await?;
        let req = RunRequest::parse(&data)?;
        let manager = Arc::clone(&self.inner.manager);
        let run = blocking(move || manager.start_run(&pid, req)).await??;
        write_json(resp, 201, run_json(&run)?);
        Ok(())
    }

    /// `GET /api/runs/<id>`.
    pub(super) async fn run(&self, id: &[u8], resp: &mut Response) -> Result<(), ApiError> {
        let id = path_id(id);
        let run = self.with_store(move |s| s.run(&id)).await?;
        write_json(resp, 200, run_json(&run)?);
        Ok(())
    }

    /// Go's `runAction`; the route only lets `cancel` and `keep` through.
    pub(super) async fn run_action(
        &self,
        call: &Call<'_>,
        id: &[u8],
        action: &[u8],
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let id = path_id(id);
        let manager = Arc::clone(&self.inner.manager);
        if action == b"cancel" {
            // Go doesn't read the body.
            blocking(move || manager.cancel_run(&id)).await??;
            write_json(resp, 200, r#"{"ok":true}"#.to_owned());
            return Ok(());
        }
        let data = read_body(call.headers, body, &["session_id"], MAX_BODY_BYTES).await?;
        let run = blocking(move || {
            let null = Value::Null;
            let sid = data.get("session_id").unwrap_or(&null);
            manager.keep_race_entry(&id, sid)
        })
        .await??;
        write_json(resp, 200, run_json(&run)?);
        Ok(())
    }
}

#[cfg(test)]
#[path = "runs_tests.rs"]
mod tests;
