#!/usr/bin/env bash
# The plugin inside a throwaway OxidStore, against the fake Bling of this folder.
#   ./build.sh
#   OXIDSTORE=../oxid-store   # a checkout with invoice support, harness up with HARNESS_ENV=development
#   $OXIDSTORE/scripts/harness/seed.sh
#   OXIDSTORE=$OXIDSTORE bash test/e2e.sh
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
: "${OXIDSTORE:?set OXIDSTORE to an oxid-store checkout with the harness running}"
SCEN_DIR="$(cd "$OXIDSTORE/scripts/harness/scenarios" && pwd)"
. "$SCEN_DIR/../lib.sh"
harness_load || exit 2
admin_login || exit 2
SUF="$(rand 5)"

PORT="${FAKE_PORT:-8765}"
FAKE="http://127.0.0.1:$PORT"
WORK="$(mktemp -d)"
python3 "$HERE/fake_bling.py" "$PORT" & FAKE_PID=$!
trap 'kill $FAKE_PID 2>/dev/null; rm -rf "$WORK"' EXIT

# The released manifest only reaches api.bling.com.br: the test copy also reaches the fake.
unzip -q "$HERE/../dist/bling.oxid" -d "$WORK"
jq '.permissions += ["127.0.0.1"]' "$WORK/manifest.json" > "$WORK/m" && mv "$WORK/m" "$WORK/manifest.json"
(cd "$WORK" && python3 -m zipfile -c bling-test.oxid manifest.json plugin.wasm AGENTS.md)

sql() { printf '%s' "$1" | docker exec -i "$PG_CONTAINER" sh -c 'psql -U "$POSTGRES_USER" -d "$0" -tA' "$DB_NAME"; }
fake() { curl -s "$FAKE/_state" | jq -r "$1"; }
wait_for() { local i; for i in $(seq 1 60); do "$@" && return 0; sleep 1; done; return 1; }
run_schedule() { sql "DELETE FROM plugin_schedules WHERE plugin_slug='bling'" >/dev/null; }
invoice_is() { api GET "/api/v1/admin/orders/$1"; [ "$(jqb '.invoice.status // "none"')" = "$2" ]; }
external_is_set() { api GET "/api/v1/admin/orders/$1"; [[ "$(jqb '.external_id // ""')" == bling-* ]]; }
config() { jq -nc --arg u "$FAKE/Api/v3" --arg n "$1" '{client_id:"fake-client",client_secret:"fake-secret",
  oauth_state:"state-0123456789abcdef",request_nfe:$n,api_url:$u}'; }
callback() { api_as "" GET "/api/v1/webhooks/plugins/bling?code=fake-code&state=$1"; }
place_paid() { # sets ORDER and NUMBER
  mk_cart "$VARIANT_ID" 2 "$CUSTOMER_TOKEN" || return 1
  api_as "$CUSTOMER_TOKEN" POST /api/v1/storefront/checkout "$(checkout_body "$CART_ID" "$CUSTOMER_EMAIL" \
    '{"payment_plugin_id":"pix-mock","customer_document":"529.982.247-25"}')"
  ORDER="$(jqb '.id // empty')"; NUMBER="$(jqb '.order_number')"
  api PATCH "/api/v1/admin/orders/$ORDER/status" '{"status":"paid"}'
}

remove_all_plugins
api PUT /api/v1/admin/settings '{"require_customer_document":true}'
mk_product "Bling $SUF" 4990 30 '{"ncm":"61091000"}' || finish
mk_customer || finish
install_plugin "$WORK/bling-test.oxid" bling "$(config yes)" || { fail "install bling"; finish; }

callback wrong-state-0123456789
expect_status "a return with the wrong state is refused" 403
[ "$(fake '.tokens')" = 0 ] && pass "no token asked for it" || fail "no token asked for it"
callback state-0123456789abcdef
expect_status "the authorization connects" 200

place_paid
wait_for invoice_is "$ORDER" authorized && pass "paid order: invoice recorded" || fail "paid order: invoice recorded: $BODY"
expect_jq "the invoice carries number, series, key and links" \
  '.invoice.number=="000042" and .invoice.series=="1" and (.invoice.access_key|length)==44 and (.invoice.danfe_url|startswith("https://")) and (.invoice.xml_url|startswith("https://"))'
external_is_set "$ORDER" && pass "the Bling order id is on the order" || fail "the Bling order id is on the order: $BODY"
[ "$(fake '.sales|length')" = 1 ] && [ "$(fake '.contacts|length')" = 1 ] && pass "one contact and one sale in Bling" || fail "one contact and one sale: $(fake .)"
[ "$(fake '[.products[].tributacao.ncm]|join(",")')" = 61091000 ] && pass "the product is created with its NCM" || fail "product NCM: $(fake .products)"
[ "$(fake .rate_limited)" = 0 ] && pass "3 requests a second were never passed" || fail "rate limited: $(fake '[.requests[] | "\(.at) \(.method) \(.path)"] | join("; ")')"

# Cancel in Bling: the signed webhook brings it back.
NFE="$(fake '.nfe|keys[0]')"
curl -s -X POST "$FAKE/_set" -d '{"situation":2}' >/dev/null
EVENT="$(jq -nc --argjson id "$NFE" '{eventId:"e1",event:"invoice.updated",data:{id:$id}}')"
notify() { curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE_URL/api/v1/webhooks/plugins/bling" \
  -H 'Content-Type: application/json' -H "X-Bling-Signature-256: sha256=$1" --data-binary "$EVENT"; }
[ "$(notify 00)" = 401 ] && pass "a webhook with a bad signature is refused" || fail "bad signature: HTTP $(notify 00)"
SIG="$(printf '%s' "$EVENT" | openssl dgst -sha256 -hmac fake-secret -r | cut -d' ' -f1)"
sleep 1
[ "$(notify "$SIG")" = 200 ] && wait_for invoice_is "$ORDER" canceled && pass "a canceled NF-e reaches the order" || fail "webhook cancel: $BODY"

# NF-e off (the default), an expired access token, and the same customer and product again.
api PUT /api/v1/admin/plugins/bling/config "$(config no)"
curl -s -X POST "$FAKE/_set" -d '{"expire_access":true,"situation":5}' >/dev/null
place_paid
wait_for external_is_set "$ORDER" || { run_schedule; wait_for external_is_set "$ORDER"; }
external_is_set "$ORDER" && pass "expired token: renewed, sale created" || fail "expired token: $(fake '.requests[-6:]')"
[ "$(fake '.sales|length')" = 2 ] && [ "$(fake '.nfe|length')" = 1 ] && pass "NF-e off: none requested" || fail "NF-e off: $(fake .nfe)"
[ "$(fake '.contacts|length')" = 1 ] && [ "$(fake '.products|length')" = 1 ] && pass "contact and product are reused" || fail "duplicates: $(fake '[.contacts,.products]')"

# A rate-limited Bling: the job waits for the schedule.
curl -s -X POST "$FAKE/_set" -d '{"expire_access":true}' >/dev/null
sql "UPDATE plugin_schedules SET last_run_at=now() WHERE plugin_slug='bling'" >/dev/null
api PUT /api/v1/admin/plugins/bling/config "$(config yes)"
curl -s -X POST "$FAKE/_set" -d '{"situation":3}' >/dev/null
place_paid
wait_for invoice_is "$ORDER" pending && pass "NF-e waiting for Sefaz shows as pending" || { run_schedule; wait_for invoice_is "$ORDER" pending && pass "NF-e waiting for Sefaz shows as pending" || fail "pending: $BODY"; }
curl -s -X POST "$FAKE/_set" -d '{"situation":5}' >/dev/null
sleep 1; run_schedule
wait_for invoice_is "$ORDER" authorized && pass "the schedule brings the authorization" || fail "schedule: $BODY"

# Cancellations: from the Admin with an NF-e, from the customer without one.
note_of() { api GET /api/v1/admin/plugin-jobs/bling; jqb '[.[]|select(.event_type=="order.canceled")|.last_error // ""]|join(" ")'; }
situations() { fake '[.sales[].situacao // 6]|map(select(.==12))|length'; }
canceled_in_bling() { [ "$(situations)" = "$1" ]; }
WITH_NFE="$ORDER"
api PATCH "/api/v1/admin/orders/$WITH_NFE/status" '{"status":"canceled","refund":false}'
expect_status "the Admin cancels the order" "2??"
wait_for canceled_in_bling 1 || run_schedule
wait_for canceled_in_bling 1 && pass "the sales order is canceled in Bling" || fail "cancel: $(fake '.requests[-6:]')"
[[ "$(note_of)" == *"already has an NF-e"* ]] && pass "the owner reads that the NF-e is left to them" || fail "note: $(note_of)"
invoice_is "$WITH_NFE" authorized && pass "the NF-e is not touched" || fail "invoice changed: $BODY"

api PUT /api/v1/admin/plugins/bling/config "$(config no)"
sleep 1; place_paid
wait_for external_is_set "$ORDER" || { run_schedule; wait_for external_is_set "$ORDER"; }
api_as "$CUSTOMER_TOKEN" POST "/api/v1/storefront/orders/$ORDER/cancel" '{}'
expect_status "the customer cancels a paid order" "2??"
wait_for canceled_in_bling 2 || run_schedule
wait_for canceled_in_bling 2 && pass "the customer's cancellation reaches Bling" || fail "cancel: $(fake '.requests[-6:]')"

# The same event again: nothing changes in Bling.
PATCHES="$(fake '[.requests[]|select(.method=="PATCH")]|length')"
sql "UPDATE plugin_jobs SET status='pending', next_attempt_at=now(), payload=jsonb_build_object('type','order.canceled','entity_type','order','entity_id','$ORDER') WHERE plugin_slug='bling' AND event_type='order.canceled' AND created_at=(SELECT MAX(created_at) FROM plugin_jobs WHERE plugin_slug='bling' AND event_type='order.canceled')" >/dev/null
requeued_done() { [ "$(sql "SELECT COUNT(*) FROM plugin_jobs WHERE plugin_slug='bling' AND status='pending'")" = 0 ]; }
wait_for requeued_done; sleep 2
[ "$(fake '[.requests[]|select(.method=="PATCH")]|length')" = "$PATCHES" ] && canceled_in_bling 2 && pass "a repeated cancel event changes nothing" || fail "repeated cancel: $(fake '.requests[-6:]')"

# Canceled before the payment event reaches the plugin: nothing is created.
SALES="$(fake '.sales|length')"
# Hold the payment event back until the order is canceled.
sql "CREATE FUNCTION e2e_hold() RETURNS trigger LANGUAGE plpgsql AS \$\$ BEGIN IF NEW.event_type='order.paid' THEN NEW.next_attempt_at := now() + interval '1 hour'; END IF; RETURN NEW; END \$\$;
CREATE TRIGGER e2e_hold BEFORE INSERT ON plugin_jobs FOR EACH ROW EXECUTE FUNCTION e2e_hold();" >/dev/null
place_paid
held() { [ "$(sql "SELECT COUNT(*) FROM plugin_jobs WHERE plugin_slug='bling' AND event_type='order.paid' AND status='pending'")" = "$1" ]; }
wait_for held 1
api PATCH "/api/v1/admin/orders/$ORDER/status" '{"status":"canceled","refund":false}'
sql "DROP TRIGGER e2e_hold ON plugin_jobs; DROP FUNCTION e2e_hold(); UPDATE plugin_jobs SET next_attempt_at=now() WHERE plugin_slug='bling' AND status='pending'" >/dev/null
wait_for held 0 && [ "$(fake '.sales|length')" = "$SALES" ] && pass "an order canceled before it reaches Bling creates nothing" || fail "created: $(fake '.requests[-6:]')"
[ "$(fake '.rate_limited')" = 0 ] && pass "still within 3 requests a second" || fail "rate limited $(fake .rate_limited)"

[ "$(sql "SELECT COUNT(*) FROM plugin_data WHERE value::text ~ '52998224725|access-[0-9]|refresh-[0-9]'")" = 0 ] \
  && pass "no document or token readable in the plugin storage" || fail "readable secrets in plugin storage"
grep -qE '52998224725|fake-code|fake-secret' "$HARNESS_DIR/core.log" && fail "document or credential in the core log" || pass "no document or credential in the core log"

remove_all_plugins
api PUT /api/v1/admin/settings '{"require_customer_document":false}'
finish
