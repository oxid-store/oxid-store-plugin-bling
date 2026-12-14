//! From the store's `invoice_data` to the bodies Bling asks for. No host calls here.
use serde_json::{json, Map, Value};

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub fn digits(value: &str) -> String {
    value.chars().filter(char::is_ascii_digit).collect()
}

/// Bling takes decimal numbers; the store keeps integer cents. The number is only built to be sent.
pub fn money(cents: i64) -> Value {
    serde_json::from_str(&format!("{}.{:02}", cents / 100, cents % 100)).unwrap_or(Value::Null)
}

/// The date in Brasília (UTC−3, no daylight saving) of an RFC 3339 UTC time.
pub fn brazil_date(rfc3339: &str) -> String {
    let date = rfc3339.get(..10).unwrap_or_default().to_string();
    let hour: u32 = rfc3339.get(11..13).and_then(|h| h.parse().ok()).unwrap_or(12);
    if hour >= 3 {
        return date;
    }
    previous_day(&date).unwrap_or(date)
}

fn previous_day(date: &str) -> Option<String> {
    let mut parts = date.split('-').map(|p| p.parse::<u32>().ok());
    let (mut y, mut m, mut d) = (parts.next()??, parts.next()??, parts.next()??);
    if d > 1 {
        d -= 1;
    } else {
        if m > 1 {
            m -= 1;
        } else {
            m = 12;
            y -= 1;
        }
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        d = match m {
            2 => 28 + u32::from(leap),
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
    }
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

fn put(map: &mut Map<String, Value>, key: &str, value: &str) {
    if !value.is_empty() {
        map.insert(key.into(), json!(value));
    }
}

fn person_type(document: &str) -> &'static str {
    if document.len() == 14 {
        "J"
    } else {
        "F"
    }
}

fn contact_name(data: &Value) -> &str {
    let name = text(&data["customer"], "name");
    if name.is_empty() {
        text(&data["shipping_address"], "recipient_name")
    } else {
        name
    }
}

pub fn contact(data: &Value) -> Value {
    let customer = &data["customer"];
    let address = &data["shipping_address"];
    let document = digits(text(customer, "document"));
    let mut body = Map::new();
    body.insert("nome".into(), json!(contact_name(data)));
    body.insert("tipo".into(), json!(person_type(&document)));
    body.insert("situacao".into(), json!("A"));
    put(&mut body, "numeroDocumento", &document);
    put(&mut body, "email", text(customer, "email"));
    put(&mut body, "emailNotaFiscal", text(customer, "email"));
    put(&mut body, "telefone", text(address, "phone"));
    if !document.is_empty() && document.len() == 11 {
        body.insert("indicadorIe".into(), json!(9));
    }
    if !text(address, "zip").is_empty() {
        let mut general = Map::new();
        put(&mut general, "endereco", text(address, "street"));
        put(&mut general, "numero", text(address, "number"));
        put(&mut general, "complemento", text(address, "complement"));
        put(&mut general, "bairro", text(address, "neighborhood"));
        put(&mut general, "municipio", text(address, "city"));
        put(&mut general, "uf", text(address, "state"));
        put(&mut general, "cep", &digits(text(address, "zip")));
        body.insert("endereco".into(), json!({ "geral": general }));
    }
    Value::Object(body)
}

pub fn items(data: &Value) -> Vec<Value> {
    data["items"].as_array().cloned().unwrap_or_default()
}

pub fn product(item: &Value) -> Value {
    let mut body = Map::new();
    body.insert("nome".into(), json!(text(item, "title")));
    put(&mut body, "codigo", text(item, "sku"));
    body.insert("preco".into(), money(item["unit_price_cents"].as_i64().unwrap_or(0)));
    body.insert("tipo".into(), json!("P"));
    body.insert("situacao".into(), json!("A"));
    body.insert("formato".into(), json!("S"));
    body.insert("unidade".into(), json!("UN"));
    put(&mut body, "gtin", text(item, "gtin"));
    if !text(item, "ncm").is_empty() {
        body.insert("tributacao".into(), json!({ "ncm": text(item, "ncm"), "origem": 0 }));
    }
    Value::Object(body)
}

/// Bling's payment type codes: 3 credit card, 15 boleto, 17 Pix, 99 other.
/// The name used in the settings and the Bling payment types that fit. Pix has two: 17 (dynamic)
/// and 20 (static), the one a new Bling account comes with.
pub fn payment_kind(method: &str) -> (&'static str, &'static [u32]) {
    match method {
        "pix" => ("pix", &[17, 20]),
        "credit_card" => ("credit_card", &[3]),
        "boleto" => ("boleto", &[15]),
        _ => ("other", &[99]),
    }
}

pub fn sales_order(data: &Value, contact_id: i64, products: &Map<String, Value>, form_id: i64) -> Value {
    let date = brazil_date(text(data, "created_at"));
    let address = &data["shipping_address"];
    let document = digits(text(&data["customer"], "document"));
    let lines: Vec<Value> = items(data)
        .iter()
        .map(|item| {
            let mut line = Map::new();
            put(&mut line, "codigo", text(item, "sku"));
            line.insert("descricao".into(), json!(text(item, "title")));
            line.insert("unidade".into(), json!("UN"));
            line.insert("quantidade".into(), item["quantity"].clone());
            line.insert("valor".into(), money(item["unit_price_cents"].as_i64().unwrap_or(0)));
            if let Some(id) = products.get(text(item, "sku")) {
                line.insert("produto".into(), json!({ "id": id }));
            }
            Value::Object(line)
        })
        .collect();
    let cents = |key: &str| data[key].as_i64().unwrap_or(0);
    let mut contact = Map::new();
    contact.insert("id".into(), json!(contact_id));
    contact.insert("nome".into(), json!(contact_name(data)));
    contact.insert("tipoPessoa".into(), json!(person_type(&document)));
    put(&mut contact, "numeroDocumento", &document);
    let mut body = json!({
        "numeroLoja": text(data, "order_number"),
        "data": date, "dataSaida": date, "dataPrevista": date,
        "contato": contact,
        "itens": lines,
        "parcelas": [{ "dataVencimento": date, "valor": money(cents("total_cents")),
                       "formaPagamento": { "id": form_id } }],
        "observacoes": format!("OxidStore {}", text(data, "order_number")),
    });
    if cents("discount_cents") > 0 {
        body["desconto"] = json!({ "valor": money(cents("discount_cents")), "unidade": "REAL" });
    }
    if cents("installment_fee_cents") > 0 {
        body["outrasDespesas"] = money(cents("installment_fee_cents"));
    }
    if !text(address, "zip").is_empty() {
        let mut label = Map::new();
        put(&mut label, "nome", text(address, "recipient_name"));
        put(&mut label, "endereco", text(address, "street"));
        put(&mut label, "numero", text(address, "number"));
        put(&mut label, "complemento", text(address, "complement"));
        put(&mut label, "bairro", text(address, "neighborhood"));
        put(&mut label, "municipio", text(address, "city"));
        put(&mut label, "uf", text(address, "state"));
        put(&mut label, "cep", &digits(text(address, "zip")));
        body["transporte"] = json!({ "fretePorConta": 0, "frete": money(cents("shipping_cents")), "etiqueta": label });
    }
    body
}

/// Why an NF-e must not be requested on its own for this order, if there is a reason.
pub fn nfe_blocker(data: &Value) -> Option<&'static str> {
    if digits(text(&data["customer"], "document")).is_empty() {
        return Some("the order has no CPF or CNPJ: turn on the setting that asks for it at checkout");
    }
    if items(data).iter().any(|item| item["digital"] == true) {
        return Some("the order has digital items: issue its invoice in Bling");
    }
    None
}

fn https(value: &str) -> Option<&str> {
    value.starts_with("https://").then_some(value)
}

fn number_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// The `record_invoice` action for an NF-e as `GET /nfe/{id}` returns it.
pub fn invoice_action(order_id: &str, nfe: &Value) -> Value {
    let status = match nfe["situacao"].as_i64().unwrap_or(1) {
        5 | 6 => "authorized",
        2 => "canceled",
        4 | 9 => "rejected",
        _ => "pending",
    };
    let key = digits(text(nfe, "chaveAcesso"));
    let number = number_text(&nfe["numero"]);
    let status = if status == "authorized" && (key.len() != 44 || number.is_empty()) {
        "pending"
    } else {
        status
    };
    let mut action = json!({ "type": "record_invoice", "order_id": order_id, "status": status });
    if status == "authorized" || status == "canceled" {
        if !number.is_empty() {
            action["number"] = json!(number);
        }
        let series = number_text(&nfe["serie"]);
        if !series.is_empty() {
            action["series"] = json!(series);
        }
        if key.len() == 44 {
            action["access_key"] = json!(key);
        }
        if let Some(url) = https(text(nfe, "linkDanfe")).or_else(|| https(text(nfe, "linkPDF"))) {
            action["danfe_url"] = json!(url);
        }
        if let Some(url) = https(text(nfe, "xml")) {
            action["xml_url"] = json!(url);
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> Value {
        json!({
            "order_id": "o1", "order_number": "OX-1", "created_at": "2026-03-01T01:00:00+00:00",
            "customer": { "name": "Ana", "email": "a@x.test", "document": "529.982.247-25" },
            "shipping_address": { "zip": "01310-100", "street": "Paulista", "number": "1", "city": "São Paulo", "state": "SP" },
            "payment_method": "pix", "installment_fee_cents": 0, "shipping_cents": 1500,
            "discount_cents": 5, "total_cents": 11475,
            "items": [{ "sku": "A", "title": "Camiseta", "quantity": 2, "unit_price_cents": 4990, "ncm": "61091000", "digital": false }]
        })
    }

    #[test]
    fn pix_accepts_the_dynamic_and_the_static_form() {
        assert_eq!(payment_kind("pix"), ("pix", &[17u32, 20][..]));
    }

    #[test]
    fn money_keeps_the_cents() {
        for (cents, out) in [(0, "0.0"), (5, "0.05"), (4990, "49.9"), (11475, "114.75")] {
            assert_eq!(money(cents).to_string(), out);
        }
    }

    #[test]
    fn dates_are_in_brasilia() {
        assert_eq!(brazil_date("2026-03-01T01:00:00Z"), "2026-02-28");
        assert_eq!(brazil_date("2024-03-01T02:59:59Z"), "2024-02-29");
        assert_eq!(brazil_date("2026-01-01T00:00:00Z"), "2025-12-31");
        assert_eq!(brazil_date("2026-03-01T03:00:00Z"), "2026-03-01");
    }

    #[test]
    fn contact_and_order() {
        let data = data();
        let contact = contact(&data);
        assert_eq!(contact["numeroDocumento"], "52998224725");
        assert_eq!(contact["tipo"], "F");
        assert_eq!(contact["endereco"]["geral"]["cep"], "01310100");
        let mut products = Map::new();
        products.insert("A".into(), json!(7));
        let order = sales_order(&data, 1, &products, 9);
        assert_eq!(order["numeroLoja"], "OX-1");
        assert_eq!(order["itens"][0]["produto"]["id"], 7);
        assert_eq!(order["parcelas"][0]["valor"].to_string(), "114.75");
        assert_eq!(order["desconto"]["valor"].to_string(), "0.05");
        assert!(order.get("outrasDespesas").is_none());
    }

    #[test]
    fn nfe_is_blocked_without_document_or_with_digital_items() {
        let mut data = data();
        assert!(nfe_blocker(&data).is_none());
        data["items"][0]["digital"] = json!(true);
        assert!(nfe_blocker(&data).is_some());
        data["customer"]["document"] = Value::Null;
        assert!(nfe_blocker(&data).unwrap().contains("CPF"));
    }

    #[test]
    fn invoice_action_maps_the_situation() {
        let key = "35260111222333000181550010000000421000000427";
        let nfe = json!({ "situacao": 5, "numero": "000042", "serie": 1, "chaveAcesso": key,
                          "linkDanfe": "https://bling.test/d", "xml": "http://plain.test/x" });
        let action = invoice_action("o1", &nfe);
        assert_eq!(action["status"], "authorized");
        assert_eq!(action["series"], "1");
        assert_eq!(action["danfe_url"], "https://bling.test/d");
        assert!(action.get("xml_url").is_none());
        assert_eq!(invoice_action("o1", &json!({ "situacao": 5 }))["status"], "pending");
        assert_eq!(invoice_action("o1", &json!({ "situacao": 4 }))["status"], "rejected");
        assert_eq!(invoice_action("o1", &json!({ "situacao": 2 }))["status"], "canceled");
    }
}
