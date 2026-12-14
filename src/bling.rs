//! Calls to Bling: OAuth2 tokens, rate limit and errors that carry no personal data.
use crate::mapping::text;
use crate::store;
use base64::Engine;
use extism_pdk::*;
use serde_json::{json, Value};
use std::time::Duration;

/// Bling allows 3 requests a second; one call to the plugin lasts at most 10 seconds.
const PAUSE: Duration = Duration::from_millis(350);
pub const REQUESTS_PER_RUN: u32 = 9;
const TOKENS: &str = "secret:oauth";

pub enum Failure {
    /// This run has no more requests, or Bling asked us to slow down: go on later.
    Later,
    Error(String),
}

impl From<Error> for Failure {
    fn from(err: Error) -> Self {
        Failure::Error(err.to_string())
    }
}

pub struct Client<'a> {
    config: &'a Value,
    today: String,
    left: u32,
    sent: bool,
}

impl<'a> Client<'a> {
    pub fn new(config: &'a Value, today: &str) -> Self {
        Client { config, today: today.to_string(), left: REQUESTS_PER_RUN, sent: false }
    }

    fn base(&self) -> String {
        let url = text(self.config, "api_url").trim_end_matches('/');
        if url.is_empty() {
            "https://api.bling.com.br/Api/v3".to_string()
        } else {
            url.to_string()
        }
    }

    fn send(&mut self, request: HttpRequest, body: Option<String>) -> Result<(u16, Value), Failure> {
        if self.left == 0 {
            return Err(Failure::Later);
        }
        self.left -= 1;
        if self.sent {
            std::thread::sleep(PAUSE);
        }
        self.sent = true;
        let response = http::request::<Vec<u8>>(&request, body.map(String::into_bytes))
            .map_err(|_| Failure::Error("could not reach Bling".into()))?;
        let status = response.status_code();
        let value = serde_json::from_slice(&response.body()).unwrap_or(Value::Null);
        Ok((status, value))
    }

    /// Asks `/oauth/token` and keeps what it returns.
    fn token(&mut self, form: String) -> Result<(), Failure> {
        let credentials = format!("{}:{}", text(self.config, "client_id"), text(self.config, "client_secret"));
        let request = HttpRequest::new(format!("{}/oauth/token", self.base()))
            .with_method("POST")
            .with_header("Authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(credentials)))
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_header("Accept", "application/json")
            .with_header("enable-jwt", "1");
        let (status, body) = self.send(request, Some(form))?;
        if status == 429 {
            return Err(Failure::Later);
        }
        let (access, refresh) = (text(&body, "access_token"), text(&body, "refresh_token"));
        if status != 200 || access.is_empty() || refresh.is_empty() {
            return Err(Failure::Error(format!("Bling refused the authorization (HTTP {status}): authorize the plugin again")));
        }
        store::set(TOKENS, &json!({ "access_token": access, "refresh_token": refresh, "refreshed_on": self.today }))?;
        Ok(())
    }

    pub fn exchange(&mut self, code: &str) -> Result<(), Failure> {
        self.token(format!("grant_type=authorization_code&code={}", encode(code)))
    }

    fn refresh(&mut self) -> Result<(), Failure> {
        let tokens = store::get(TOKENS)?;
        let refresh = text(&tokens, "refresh_token");
        if refresh.is_empty() {
            return Err(Failure::Error("the plugin is not authorized in Bling yet".into()));
        }
        self.token(format!("grant_type=refresh_token&refresh_token={}", encode(refresh)))
    }

    /// The refresh token dies after 30 days without use: renew it once a day.
    pub fn keep_alive(&mut self) -> Result<(), Failure> {
        let tokens = store::get(TOKENS)?;
        if !text(&tokens, "refresh_token").is_empty() && text(&tokens, "refreshed_on") != self.today {
            self.refresh()?;
        }
        Ok(())
    }

    pub fn call(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Failure> {
        let mut renewed = false;
        loop {
            let tokens = store::get(TOKENS)?;
            let access = text(&tokens, "access_token");
            if access.is_empty() {
                return Err(Failure::Error("the plugin is not authorized in Bling yet".into()));
            }
            let mut request = HttpRequest::new(format!("{}{path}", self.base()))
                .with_method(method)
                .with_header("Authorization", format!("Bearer {access}"))
                .with_header("Accept", "application/json")
                .with_header("enable-jwt", "1");
            if body.is_some() {
                request = request.with_header("Content-Type", "application/json");
            }
            let (status, reply) = self.send(request, body.map(Value::to_string))?;
            match status {
                200..=299 => return Ok(reply),
                401 if !renewed => {
                    renewed = true;
                    self.refresh()?;
                }
                429 => return Err(Failure::Later),
                _ => return Err(Failure::Error(explain(method, path, status, &reply))),
            }
        }
    }
}

/// Method, path without its query, status and the names of the refused fields. Never the values:
/// Bling's messages may repeat a name or a CPF.
pub fn explain(method: &str, path: &str, status: u16, reply: &Value) -> String {
    let path = path.split('?').next().unwrap_or_default();
    let fields: Vec<String> = reply["error"]["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["element"].as_str().map(str::to_string))
        .collect();
    let kind = reply["error"]["type"].as_str().unwrap_or_default();
    let mut out = format!("Bling {method} {path}: HTTP {status} {kind}");
    if !fields.is_empty() {
        out.push_str(&format!(" (fields: {})", fields.join(", ")));
    }
    out
}

pub fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn id_of(reply: &Value) -> Result<i64, Failure> {
    reply["data"]["id"]
        .as_i64()
        .or_else(|| reply["data"][0]["id"].as_i64())
        .ok_or_else(|| Failure::Error("Bling answered without an id".into()))
}
