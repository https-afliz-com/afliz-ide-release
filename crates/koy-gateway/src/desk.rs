//! The desk, in the community edition (afliz-ide-release): it's Afliz's own development desk in the official KOY IDE,
//! so here every desk call answers that it isn't available. Same interface as the official module.
use crate::context::Ctx;
use crate::errors::{forbidden, ApiResult, HttpError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Desk tokens start with this; none is ever accepted here.
pub const CLIENT_PREFIX: &str = "koy_desk_";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeskEvent {
    pub id: String,
    pub kind: String,
    pub repo: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    pub by: String,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

fn none() -> HttpError {
    forbidden("NOT_IN_COMMUNITY_EDITION", "The desk is Afliz's own development desk and isn't part of the community edition")
}
pub fn available(_ctx: &Ctx) -> bool {
    false
}
pub fn start(_ctx: &Ctx) {}
pub async fn view(_ctx: &Ctx, _since: Option<i64>) -> ApiResult<Value> {
    Ok(serde_json::json!({ "available": false }))
}
pub async fn decide(_ctx: &Ctx, _item_id: &str, _decision: &str, _by: &str) -> ApiResult<Value> {
    Err(none())
}
pub async fn pr_decide(_ctx: &Ctx, _repo: &str, _number: i64, _sha: &str, _choice: &str, _by: &str) -> ApiResult<Value> {
    Err(none())
}
pub async fn auto_pass(_ctx: &Ctx) -> ApiResult<Vec<DeskEvent>> {
    Err(none())
}
pub fn set_auto_approve(_ctx: &Ctx, _on: bool) -> ApiResult<Value> {
    Err(none())
}
pub fn pair_request(_ctx: &Ctx, _name: &str) -> ApiResult<Value> {
    Err(none())
}
pub fn pair_status(_id: &str, _secret: &str) -> Value {
    serde_json::json!({ "status": "unknown" })
}
pub fn hello(_ctx: &Ctx, _client: &str, _nonce: &str) -> ApiResult<Value> {
    Err(none())
}
pub fn pair_list(_ctx: &Ctx) -> Vec<Value> {
    vec![]
}
pub fn pair_answer(_ctx: &Ctx, _id: &str, _allow: bool) -> ApiResult<Value> {
    Err(none())
}
pub fn clients(_ctx: &Ctx) -> Vec<Value> {
    vec![]
}
pub fn revoke(_ctx: &Ctx, _id: &str) -> bool {
    false
}
pub fn accepts_client(_ctx: &Ctx, _bearer: &str) -> bool {
    false
}
pub fn client_may(_method: &str, _rel: &str) -> bool {
    false
}
/// Every desk call goes through the usual token check here (none is open).
pub fn open_path(_method: &str, _rel: &str) -> bool {
    false
}
pub fn app_only(rel: &str) -> bool {
    rel.starts_with("/desk")
}
