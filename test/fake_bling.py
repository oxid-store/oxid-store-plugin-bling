#!/usr/bin/env python3
"""A fake Bling API v3, written from the public documentation. It is not Bling.

It checks the OAuth2 flow (Basic auth on /oauth/token, JWT header, bearer token) and the limit of
3 requests a second, and keeps what it receives. `GET /_state` shows it, `POST /_set` changes it.
"""
import base64, json, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

CLIENT_ID, CLIENT_SECRET, CODE = "fake-client", "fake-secret", "fake-code"
KEY = "35260111222333000181550010000000421000000427"
state = {"requests": [], "contacts": {}, "products": {}, "sales": {}, "nfe": {}, "tokens": 0,
         "rate_limited": 0, "situation": 5, "expire_access": False}
recent = []
# Ids differ between test runs, as they would in a real account.
FIRST_ID = int(time.time()) % 1_000_000 * 100


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.handle_any("GET")

    def do_POST(self):
        self.handle_any("POST")

    def do_PATCH(self):
        self.handle_any("PATCH")

    def handle_any(self, method):
        url = urlparse(self.path)
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
        if url.path == "/_state":
            return self.reply(200, state)
        if url.path == "/_set":
            state.update(json.loads(raw))
            return self.reply(200, {})
        path, query = url.path.removeprefix("/Api/v3"), parse_qs(url.query)
        now = time.monotonic()
        recent[:] = [t for t in recent if now - t < 1.0]
        if len(recent) >= 3:
            state["rate_limited"] += 1
            return self.reply(429, {"error": {"type": "TOO_MANY_REQUESTS"}})
        recent.append(now)
        state["requests"].append({"method": method, "path": path, "at": now})
        if self.headers.get("enable-jwt") != "1":
            return self.reply(400, {"error": {"type": "NO_JWT_HEADER"}})
        if path == "/oauth/token":
            return self.token(parse_qs(raw))
        if self.headers.get("Authorization") != f"Bearer access-{state['tokens']}" or state["expire_access"]:
            return self.reply(401, {"error": {"type": "invalid_token"}})
        self.api(method, path, query, json.loads(raw) if raw else None)

    def token(self, form):
        basic = "Basic " + base64.b64encode(f"{CLIENT_ID}:{CLIENT_SECRET}".encode()).decode()
        grant = form.get("grant_type", [""])[0]
        ok = (grant == "authorization_code" and form.get("code") == [CODE]) or (
            grant == "refresh_token" and form.get("refresh_token") == [f"refresh-{state['tokens']}"])
        if self.headers.get("Authorization") != basic or not ok:
            return self.reply(400, {"error": {"type": "invalid_grant"}})
        state["tokens"] += 1
        state["expire_access"] = False
        self.reply(200, {"access_token": f"access-{state['tokens']}", "expires_in": 21600,
                         "token_type": "Bearer", "refresh_token": f"refresh-{state['tokens']}"})

    def new(self, table, body):
        number = FIRST_ID + sum(len(state[t]) for t in ("contacts", "products", "sales", "nfe"))
        state[table][str(number)] = body
        return number

    def api(self, method, path, query, body):
        parts = path.strip("/").split("/")
        if path == "/contatos" and method == "GET":
            found = [{"id": int(i)} for i, c in state["contacts"].items()
                     if c.get("numeroDocumento") == query.get("numeroDocumento", [None])[0]]
            return self.reply(200, {"data": found})
        if path == "/contatos":
            return self.reply(201, {"data": {"id": self.new("contacts", body)}})
        if path == "/produtos" and method == "GET":
            codes = query.get("codigos[]", [])
            return self.reply(200, {"data": [{"id": int(i), "codigo": p.get("codigo")}
                                             for i, p in state["products"].items() if p.get("codigo") in codes]})
        if path == "/produtos":
            return self.reply(201, {"data": {"id": self.new("products", body)}})
        if path == "/formas-pagamentos":
            # Only the static Pix (20), as a new Bling account has, and the catch-all (99) that the
            # harness payment falls in.
            found = {"20", "99"} & set(query.get("tiposPagamentos[]", []))
            return self.reply(200, {"data": [{"id": 77, "descricao": "Pix"}] if found else []})
        if path == "/pedidos/vendas" and method == "GET":
            numbers = query.get("numerosLojas[]", [])
            return self.reply(200, {"data": [{"id": int(i)} for i, s in state["sales"].items()
                                             if s.get("numeroLoja") in numbers]})
        if path == "/pedidos/vendas":
            missing = [f for f in ("data", "dataSaida", "dataPrevista", "contato", "itens", "parcelas") if not body.get(f)]
            total = sum(i["valor"] * i["quantidade"] for i in body.get("itens", []))
            total += body.get("transporte", {}).get("frete", 0) + body.get("outrasDespesas", 0)
            total -= body.get("desconto", {}).get("valor", 0)
            if missing or abs(total - sum(p["valor"] for p in body["parcelas"])) > 0.005:
                return self.reply(400, {"error": {"type": "VALIDATION_ERROR", "fields": [{"element": f} for f in missing or ["parcelas"]]}})
            return self.reply(201, {"data": {"id": self.new("sales", body)}})
        if path == "/situacoes/modulos":
            return self.reply(200, {"data": [{"id": 5, "nome": "Compras"}, {"id": 8, "nome": "Vendas"}]})
        if path == "/situacoes/modulos/8":
            return self.reply(200, {"data": [{"id": 6, "nome": "Em aberto"}, {"id": 12, "nome": "Cancelado"}]})
        if method == "PATCH" and len(parts) == 5 and parts[3] == "situacoes":
            state["sales"][parts[2]]["situacao"] = int(parts[4])
            return self.reply(200, {})
        if len(parts) == 4 and parts[3] == "gerar-nfe":
            number = self.new("nfe", {"sale": parts[2], "sent": False})
            return self.reply(201, {"idNotaFiscal": number})
        if len(parts) == 3 and parts[0] == "nfe" and parts[2] == "enviar":
            state["nfe"][parts[1]]["sent"] = True
            return self.reply(200, {"data": {"xml": "https://fake-bling.invalid/x.xml"}})
        if len(parts) == 2 and parts[0] == "nfe":
            nfe = state["nfe"].get(parts[1])
            if not nfe:
                return self.reply(404, {"error": {"type": "RESOURCE_NOT_FOUND"}})
            situation = state["situation"] if nfe["sent"] else 1
            return self.reply(200, {"data": {
                "id": int(parts[1]), "situacao": situation, "numero": "000042", "serie": 1,
                "chaveAcesso": KEY if situation in (2, 5, 6) else "",
                "linkDanfe": "https://fake-bling.invalid/danfe.pdf", "xml": "https://fake-bling.invalid/nfe.xml",
                "numeroPedidoLoja": state["sales"][nfe["sale"]]["numeroLoja"]}})
        if len(parts) == 3 and parts[0] == "pedidos":
            found = [int(i) for i, n in state["nfe"].items() if n["sale"] == parts[2]]
            situation = state["sales"][parts[2]].get("situacao", 6)
            return self.reply(200, {"data": {"id": int(parts[2]), "situacao": {"id": situation},
                                             "notaFiscal": {"id": found[0] if found else 0}}})
        self.reply(404, {"error": {"type": "RESOURCE_NOT_FOUND"}})


ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
