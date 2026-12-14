//! Bling for OxidStore: paid orders become sales orders in Bling, the NF-e comes back.
mod bling;
mod job;
mod mapping;
mod store;

use bling::{Client, Failure};
use extism_pdk::*;
use hmac::{Hmac, Mac};
use mapping::text;
use serde_json::{json, Value};
use sha2::Sha256;

#[plugin_fn]
pub fn on_event(input: String) -> FnResult<String> {
    let input: Value = serde_json::from_str(&input)?;
    let kind = text(&input["event"], "type");
    let data = &input["invoice_data"];
    if text(data, "order_id").is_empty() {
        return Ok(json!({ "ok": true }).to_string());
    }
    Ok(match kind {
        "order.paid" => paid(&input)?,
        "order.canceled" => canceled(&input)?,
        _ => json!({ "ok": true }),
    }
    .to_string())
}

fn paid(input: &Value) -> Result<Value, Error> {
    let data = &input["invoice_data"];
    let (order_id, number) = (text(data, "order_id"), text(data, "order_number"));
    // Canceled before this event was delivered: nothing goes to Bling.
    // The same event may arrive twice: an order already in the map is not sent again.
    if job::entry(number)?.is_null() {
        if text(data, "status") == "canceled" {
            return Ok(json!({ "ok": true }));
        }
        store::set(&job::key(order_id), &json!({ "data": data }))?;
        job::remember(number, "id", order_id)?;
    }
    work(input, order_id, None)
}

fn canceled(input: &Value) -> Result<Value, Error> {
    let data = &input["invoice_data"];
    let (order_id, number) = (text(data, "order_id"), text(data, "order_number"));
    let entry = job::entry(number)?;
    // Never sent to Bling.
    if entry.is_null() {
        return Ok(json!({ "ok": true }));
    }
    let note = (!entry["nfe"].is_null() || !data["invoice"].is_null()).then(|| {
        warn!("order {number} canceled: it has an NF-e, which the plugin leaves as it is");
        "This order already has an NF-e. The plugin does not cancel or return it: do it in Bling."
    });
    let key = job::key(order_id);
    let mut state = store::get(&key)?;
    if state.is_null() || state["done"] == true {
        state = match entry["sale"].as_i64() {
            Some(sale) => json!({ "number": number, "sale_id": sale }),
            None => return Ok(json!({ "ok": true, "note": note })),
        };
    }
    state["canceled"] = json!(true);
    store::set(&key, &state)?;
    work(input, order_id, note)
}

/// Goes on with the order's job now; what does not fit continues on the schedule.
fn work(input: &Value, order_id: &str, note: Option<&str>) -> Result<Value, Error> {
    let config = &input["config"];
    let mut actions = Vec::new();
    let mut client = Client::new(config, today(&input["event"]["created_at"]));
    job::run(order_id, config, &mut client, &mut actions)?;
    Ok(json!({ "ok": true, "actions": actions, "note": note }))
}

fn today(rfc3339: &Value) -> &str {
    rfc3339.as_str().and_then(|s| s.get(..10)).unwrap_or_default()
}

#[plugin_fn]
pub fn on_schedule(input: String) -> FnResult<String> {
    let input: Value = serde_json::from_str(&input)?;
    let config = &input["config"];
    let mut client = Client::new(config, today(&input["now"]));
    if let Err(Failure::Error(message)) = client.keep_alive() {
        warn!("{message}");
    }
    let mut actions = Vec::new();
    for key in store::keys("secret:job:")? {
        let order_id = key.trim_start_matches("secret:job:");
        // The core takes at most 50 actions from a call.
        if actions.len() > 40 || !job::run(order_id, config, &mut client, &mut actions)? {
            break;
        }
    }
    Ok(json!({ "actions": actions }).to_string())
}

fn refuse(status: u16, error: &str) -> String {
    json!({ "ok": false, "status": status, "response": { "error": error } }).to_string()
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

fn signed(body: &str, secret: &str, header: &str) -> bool {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body.as_bytes());
    let expected: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    !secret.is_empty() && same(header.trim_start_matches("sha256="), &expected)
}

/// The browser coming back from Bling's authorization page. The code lasts 30 seconds.
fn authorized(input: &Value) -> Result<String, Error> {
    let config = &input["config"];
    let state = text(config, "oauth_state");
    if state.len() < 16 || !same(text(&input["query"], "state"), state) {
        return Ok(refuse(403, "the state does not match the plugin settings"));
    }
    let code = text(&input["query"], "code");
    if code.is_empty() {
        return Ok(refuse(400, "no code"));
    }
    match Client::new(config, "").exchange(code) {
        Ok(()) => Ok(json!({ "ok": true, "response": { "message": "Bling connected. You can close this page." } }).to_string()),
        Err(Failure::Later) => Ok(refuse(503, "try again")),
        Err(Failure::Error(message)) => Ok(refuse(400, &message)),
    }
}

#[plugin_fn]
pub fn on_webhook(input: String) -> FnResult<String> {
    let input: Value = serde_json::from_str(&input)?;
    if input["method"] == "GET" {
        return Ok(authorized(&input)?);
    }
    let config = &input["config"];
    let body = text(&input, "body");
    if !signed(body, text(config, "client_secret"), text(&input["headers"], "x-bling-signature-256")) {
        return Ok(refuse(401, "bad signature"));
    }
    let event: Value = serde_json::from_str(body)?;
    let kind = text(&event, "event");
    let Some(nfe) = event["data"]["id"].as_i64().filter(|_| kind.starts_with("invoice.") && kind != "invoice.deleted") else {
        return Ok(json!({ "ok": true }).to_string());
    };
    // Only the id is taken from the notice: the invoice is read from Bling.
    let reply = match Client::new(config, "").call("GET", &format!("/nfe/{nfe}"), None) {
        Ok(reply) => reply,
        Err(Failure::Later) => return Ok(refuse(503, "try again")),
        Err(Failure::Error(message)) => {
            warn!("{message}");
            return Ok(refuse(502, "could not read the invoice"));
        }
    };
    let number = text(&reply["data"], "numeroPedidoLoja");
    let order_id = if number.is_empty() { Value::Null } else { job::entry(number)?["id"].clone() };
    let actions: Vec<Value> = order_id
        .as_str()
        .map(|id| mapping::invoice_action(id, &reply["data"]))
        .into_iter()
        .collect();
    Ok(json!({ "ok": true, "actions": actions }).to_string())
}
