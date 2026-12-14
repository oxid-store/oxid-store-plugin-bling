# Bling plugin

Type `integration`. Sends paid orders to Bling (API v3) and records the invoice back.

- `on_event` (`order.paid`, with `invoice_data`): finds or creates the contact by CPF or CNPJ and the
  products by SKU, creates the sales order (`numeroLoja` = order number), returns
  `set_order_external_id` (`bling-<id>`). With `request_nfe` = `yes` (default `no`) it creates the
  NF-e, sends it to Sefaz and returns `record_invoice`.
- `on_event` (`order.canceled`): sets the sales order to Cancelado. Never cancels or returns the NF-e:
  it answers with a `note` for the owner. An order canceled before it reaches Bling is not created.
- `on_schedule` (5 min): goes on with unfinished orders and keeps the OAuth2 refresh token alive.
- `on_webhook`: `GET` is the OAuth2 return (checks `state`); `POST` is Bling's notice (checks
  `X-Bling-Signature-256`), reads `/nfe/{id}` and records it on the order with that number.
- Contact, product, sales order and cancellation were tested against a real Bling account. The NF-e and
  the webhook were only tested against `test/fake_bling.py`.
- Personal data and tokens are kept only in `secret:` storage keys (encrypted). Nothing logs them or
  puts them in an error message.
