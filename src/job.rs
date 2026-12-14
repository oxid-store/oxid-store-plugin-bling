//! One paid order on its way to Bling. The state is saved after each answer from Bling, so a run
//! that stops (rate limit, error or time limit) goes on where it was.
use crate::bling::{encode, id_of, Client, Failure};
use crate::mapping::{self, digits, text};
use crate::store;
use extism_pdk::*;
use serde_json::{json, Map, Value};

/// Runs, one every five minutes, before an order that keeps failing is dropped.
const MAX_FAILURES: i64 = 200;

pub fn key(order_id: &str) -> String {
    format!("secret:job:{order_id}")
}

/// `map:20260301` holds the orders of a day, to find the order of an NF-e or of a cancellation.
pub fn map_key(order_number: &str) -> String {
    format!("map:{}", order_number.split('-').nth(1).unwrap_or("other"))
}

/// What is kept about an order after its job ends: `{ "id", "sale", "nfe" }` by order number.
pub fn entry(order_number: &str) -> Result<Value, Error> {
    Ok(store::get(&map_key(order_number))?[order_number].clone())
}

pub fn remember(order_number: &str, field: &str, value: impl serde::Serialize) -> Result<(), Error> {
    let key = map_key(order_number);
    let mut map = store::get(&key)?;
    if !map.is_object() {
        map = json!({});
    }
    map[order_number][field] = json!(value);
    store::set(&key, &map)
}

struct Job<'a> {
    key: String,
    order_id: String,
    state: Value,
    config: &'a Value,
}

impl Job<'_> {
    fn save(&self) -> Result<(), Failure> {
        store::set(&self.key, &self.state)?;
        Ok(())
    }

    fn keep(&mut self, field: &str, value: Value) -> Result<(), Failure> {
        self.state[field] = value;
        self.save()
    }

    fn number(&self) -> String {
        match self.state["number"].as_str() {
            Some(number) => number.to_string(),
            None => text(&self.state["data"], "order_number").to_string(),
        }
    }

    fn canceled_situation(&self, client: &mut Client) -> Result<i64, Failure> {
        if let Ok(id) = text(self.config, "canceled_situation_id").trim().parse() {
            return Ok(id);
        }
        if let Some(id) = store::get("situation:canceled")?.as_i64() {
            return Ok(id);
        }
        let named = |reply: &Value, name: &str| {
            reply["data"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| text(row, "nome").eq_ignore_ascii_case(name))
                .and_then(|row| row["id"].as_i64())
        };
        let missing = || Failure::Error("no Cancelado situation found in Bling: set its id in the plugin settings".into());
        let module = named(&client.call("GET", "/situacoes/modulos", None)?, "Vendas").ok_or_else(missing)?;
        let reply = client.call("GET", &format!("/situacoes/modulos/{module}"), None)?;
        let id = named(&reply, "Cancelado").ok_or_else(missing)?;
        store::set("situation:canceled", &json!(id))?;
        Ok(id)
    }

    /// The store canceled the order: cancel the sales order. An NF-e is left to the owner.
    fn cancel(&mut self, client: &mut Client) -> Result<bool, Failure> {
        let number = self.number();
        let mut sale = self.state["sale_id"].as_i64();
        // The POST of the sales order may have arrived without its answer.
        if sale.is_none() && self.state["sale_tried"] == true {
            let reply = client.call("GET", &format!("/pedidos/vendas?numerosLojas%5B%5D={}", encode(&number)), None)?;
            sale = reply["data"][0]["id"].as_i64();
            if let Some(id) = sale {
                self.keep("sale_id", json!(id))?;
            }
        }
        let Some(sale) = sale else {
            return Ok(true);
        };
        let situation = self.canceled_situation(client)?;
        let reply = client.call("GET", &format!("/pedidos/vendas/{sale}"), None)?;
        if reply["data"]["notaFiscal"]["id"].as_i64().is_some_and(|id| id > 0) {
            warn!("order {number} canceled: it has an NF-e, which the plugin leaves as it is");
        }
        if reply["data"]["situacao"]["id"].as_i64() != Some(situation) {
            client.call("PATCH", &format!("/pedidos/vendas/{sale}/situacoes/{situation}"), None)?;
        }
        Ok(true)
    }

    fn contact(&mut self, client: &mut Client) -> Result<i64, Failure> {
        if let Some(id) = self.state["contact_id"].as_i64() {
            return Ok(id);
        }
        let document = digits(text(&self.state["data"]["customer"], "document"));
        let mut found = None;
        if !document.is_empty() {
            let reply = client.call("GET", &format!("/contatos?numeroDocumento={document}"), None)?;
            found = reply["data"][0]["id"].as_i64();
        }
        let id = match found {
            Some(id) => id,
            None => id_of(&client.call("POST", "/contatos", Some(&mapping::contact(&self.state["data"])))?)?,
        };
        self.keep("contact_id", json!(id))?;
        Ok(id)
    }

    /// The Bling product of each SKU, creating the missing ones with their NCM and GTIN.
    fn products(&mut self, client: &mut Client) -> Result<Map<String, Value>, Failure> {
        let mut known = self.state["products"].as_object().cloned().unwrap_or_default();
        let items = mapping::items(&self.state["data"]);
        let missing: Vec<&Value> = items
            .iter()
            .filter(|item| !text(item, "sku").is_empty() && !known.contains_key(text(item, "sku")))
            .collect();
        if missing.is_empty() {
            return Ok(known);
        }
        let query: Vec<String> = missing
            .iter()
            .map(|item| format!("codigos%5B%5D={}", encode(text(item, "sku"))))
            .collect();
        let reply = client.call("GET", &format!("/produtos?{}", query.join("&")), None)?;
        for found in reply["data"].as_array().into_iter().flatten() {
            if let Some(id) = found["id"].as_i64() {
                if missing.iter().any(|item| text(item, "sku") == text(found, "codigo")) {
                    known.insert(text(found, "codigo").to_string(), json!(id));
                }
            }
        }
        self.keep("products", json!(known))?;
        for item in missing {
            let sku = text(item, "sku");
            if known.contains_key(sku) {
                continue;
            }
            let id = id_of(&client.call("POST", "/produtos", Some(&mapping::product(item)))?)?;
            known.insert(sku.to_string(), json!(id));
            self.keep("products", json!(known))?;
        }
        Ok(known)
    }

    fn payment_form(&self, client: &mut Client) -> Result<i64, Failure> {
        let (name, codes) = mapping::payment_kind(text(&self.state["data"], "payment_method"));
        if let Ok(id) = text(self.config, &format!("payment_form_{name}")).trim().parse() {
            return Ok(id);
        }
        let cache = format!("form:{name}");
        if let Some(id) = store::get(&cache)?.as_i64() {
            return Ok(id);
        }
        let types: String = codes.iter().map(|code| format!("tiposPagamentos%5B%5D={code}&")).collect();
        let reply = client.call("GET", &format!("/formas-pagamentos?{types}situacao=1"), None)?;
        let id = reply["data"][0]["id"].as_i64().ok_or_else(|| {
            Failure::Error(format!("Bling has no active payment form for {name}: set its id in the plugin settings"))
        })?;
        store::set(&cache, &json!(id))?;
        Ok(id)
    }

    fn sale(&mut self, client: &mut Client) -> Result<i64, Failure> {
        if let Some(id) = self.state["sale_id"].as_i64() {
            return Ok(id);
        }
        let contact = self.contact(client)?;
        let products = self.products(client)?;
        let form = self.payment_form(client)?;
        let number = text(&self.state["data"], "order_number").to_string();
        let mut found = None;
        // A POST whose answer was lost must not create the order twice.
        if self.state["sale_tried"] == true {
            let reply = client.call("GET", &format!("/pedidos/vendas?numerosLojas%5B%5D={}", encode(&number)), None)?;
            found = reply["data"][0]["id"].as_i64();
        }
        let id = match found {
            Some(id) => id,
            None => {
                let body = mapping::sales_order(&self.state["data"], contact, &products, form);
                self.keep("sale_tried", json!(true))?;
                id_of(&client.call("POST", "/pedidos/vendas", Some(&body))?)?
            }
        };
        let blocker = mapping::nfe_blocker(&self.state["data"]);
        let wanted = self.config["request_nfe"] == "yes";
        if let (true, Some(reason)) = (wanted, blocker) {
            warn!("NF-e of {number} not requested: {reason}");
        }
        // From here on the customer's data is no longer needed.
        self.state = json!({ "number": number, "sale_id": id, "want_nfe": wanted && blocker.is_none() });
        self.save()?;
        remember(&number, "sale", id)?;
        Ok(id)
    }

    /// `true` when there is nothing left to do for this order.
    fn advance(&mut self, client: &mut Client, actions: &mut Vec<Value>) -> Result<bool, Failure> {
        if self.state["canceled"] == true {
            return self.cancel(client);
        }
        let sale = self.sale(client)?;
        if self.state["want_nfe"] != true {
            return Ok(true);
        }
        let nfe = match self.state["nfe_id"].as_i64() {
            Some(id) => id,
            None => {
                let mut found = None;
                if self.state["nfe_tried"] == true {
                    let reply = client.call("GET", &format!("/pedidos/vendas/{sale}"), None)?;
                    found = reply["data"]["notaFiscal"]["id"].as_i64().filter(|id| *id > 0);
                }
                let id = match found {
                    Some(id) => id,
                    None => {
                        self.keep("nfe_tried", json!(true))?;
                        let reply = client.call("POST", &format!("/pedidos/vendas/{sale}/gerar-nfe"), None)?;
                        reply["idNotaFiscal"]
                            .as_i64()
                            .or_else(|| reply["data"]["idNotaFiscal"].as_i64())
                            .ok_or_else(|| Failure::Error("Bling created no NF-e".into()))?
                    }
                };
                self.keep("nfe_id", json!(id))?;
                remember(&self.number(), "nfe", id)?;
                id
            }
        };
        if self.state["nfe_sent"] != true {
            let mut pending = true;
            if self.state["send_tried"] == true {
                let reply = client.call("GET", &format!("/nfe/{nfe}"), None)?;
                pending = reply["data"]["situacao"].as_i64() == Some(1);
            }
            if pending {
                self.keep("send_tried", json!(true))?;
                client.call("POST", &format!("/nfe/{nfe}/enviar"), None)?;
            }
            self.keep("nfe_sent", json!(true))?;
        }
        let reply = client.call("GET", &format!("/nfe/{nfe}"), None)?;
        let action = mapping::invoice_action(&self.order_id, &reply["data"]);
        let done = action["status"] != "pending";
        actions.push(action);
        Ok(done)
    }
}

/// Goes on with the order's job and adds the actions for the store. `false`: stop this run, there
/// are no requests left.
pub fn run(order_id: &str, config: &Value, client: &mut Client, actions: &mut Vec<Value>) -> Result<bool, Error> {
    let key = key(order_id);
    let state = store::get(&key)?;
    if state.is_null() {
        return Ok(true);
    }
    // Finished in an earlier run: its actions are sent once more, in case that run was cut short.
    if state["done"] == true {
        actions.extend(state["actions"].as_array().cloned().unwrap_or_default());
        store::delete(&key)?;
        return Ok(true);
    }
    let mut job = Job { key, order_id: order_id.to_string(), state, config };
    let mut own = Vec::new();
    let outcome = job.advance(client, &mut own);
    if let Some(sale) = job.state["sale_id"].as_i64() {
        own.insert(0, json!({ "type": "set_order_external_id", "order_id": order_id, "external_id": format!("bling-{sale}") }));
    }
    actions.extend(own.iter().cloned());
    match outcome {
        Ok(true) => store::set(&job.key, &json!({ "done": true, "actions": own }))?,
        Ok(false) => {}
        Err(Failure::Later) => return Ok(false),
        Err(Failure::Error(message)) => {
            warn!("order {order_id}: {message}");
            if !message.contains("authoriz") {
                let failures = job.state["failures"].as_i64().unwrap_or(0) + 1;
                if failures >= MAX_FAILURES {
                    error!("order {order_id}: given up after {failures} failures");
                    store::delete(&job.key)?;
                    return Ok(true);
                }
                job.state["failures"] = json!(failures);
                store::set(&job.key, &job.state)?;
            }
        }
    }
    Ok(true)
}
