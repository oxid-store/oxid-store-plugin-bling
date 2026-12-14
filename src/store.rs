//! The plugin's storage. Keys starting with `secret:` are encrypted by the core.
use extism_pdk::*;
use serde_json::{json, Value};

#[host_fn]
extern "ExtismHost" {
    fn store_get(input: String) -> String;
    fn store_set(input: String) -> String;
    fn store_delete(input: String) -> String;
    fn store_list(input: String) -> String;
}

fn reply(out: String) -> Result<Value, Error> {
    let value: Value = serde_json::from_str(&out)?;
    if value["ok"] == true {
        Ok(value)
    } else {
        Err(Error::msg(format!("storage refused: {}", value["error"].as_str().unwrap_or("unknown"))))
    }
}

pub fn get(key: &str) -> Result<Value, Error> {
    Ok(reply(unsafe { store_get(key.to_string())? })?["value"].clone())
}

pub fn set(key: &str, value: &Value) -> Result<(), Error> {
    reply(unsafe { store_set(json!({ "key": key, "value": value }).to_string())? })?;
    Ok(())
}

pub fn delete(key: &str) -> Result<(), Error> {
    reply(unsafe { store_delete(key.to_string())? })?;
    Ok(())
}

pub fn keys(prefix: &str) -> Result<Vec<String>, Error> {
    let value = reply(unsafe { store_list(prefix.to_string())? })?;
    Ok(value["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["key"].as_str().map(str::to_string))
        .collect())
}
