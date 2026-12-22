# API and market contract

Frozen contract for the `api`, `prices` and `registro` modules. It mirrors how SkinHolderDesktop creates a registro today (`SkinHolderDesktop/SkinHolderDesktop/ViewModels/RegistrosViewModel.cs` and its services) and the SkinHolderAPI endpoints. Do not add endpoints or fields that are not listed here.

## SkinHolder API

- Default base URL: `https://shapi.jagoba.dev` (Desktop Release value). Configurable in the settings file.
- JSON bodies: `Content-Type: application/json; charset=utf-8`, camelCase property names. Read responses case-insensitively where the JSON library allows it; the API emits camelCase.
- Authenticated calls send `Authorization: Bearer <accessToken>`. Timeout 15 s for auth calls.
- All endpoints can return `401` and `429`. Errors use ProblemDetails with a `code` such as `validation_failed`, `invalid_credentials`, `locked_out`, `rate_limited`, `invalid_refresh_token`, `registro_precios_invalid`, `registro_not_found`. `locked_out` and `rate_limited` carry `Retry-After`.

### Auth

| Request | Body | Response |
|---|---|---|
| `POST /auth/login` | `{"username":"<1-30 chars after trim>","password":"<1-128 chars>","client":"cli","deviceName":"<host name, max 100 UTF-16 units, or null>"}` | `200` TokenResponse. `400 validation_failed`, `401 invalid_credentials`, `429 locked_out` / `rate_limited`. No Turnstile for `cli`. |
| `POST /auth/refresh` | `{"refreshToken":"<current refresh token>"}` | `200` TokenResponse with the same `sessionId` and both tokens rotated. `400 validation_failed`, `401 invalid_refresh_token`, `429 rate_limited`. |
| `POST /auth/logout` | `{"refreshToken":"<current refresh token>"}` | `204` without body, also for an unknown or closed session. |

TokenResponse:

```json
{
  "accessToken": "<JWT>",
  "accessTokenExpiresAt": "2026-12-21T12:10:00Z",
  "refreshToken": "<opaque>",
  "refreshTokenExpiresAt": "2027-01-20T12:00:00Z",
  "sessionId": "231282ff-4208-435a-82fe-ba264942c2bf",
  "user": { "id": 42, "username": "usuario" }
}
```

- `cli` sessions: 30 days idle, 365 days absolute from login. Each refresh moves the idle expiry, never past the absolute one.
- Rotation: every successful refresh invalidates the previous refresh token. Presenting an old refresh token for an active session revokes the whole session (`token_reuse`). Two processes refreshing with the same token, or a lost refresh response followed by a retry with the old token, end the session. The CLI never retries a refresh with a token it already sent; it persists the new token before using the new access token.
- On `401` from a protected call: refresh once under the token lock (reuse a token another process already rotated if the file changed), then repeat the call once. A `400`/`401` from refresh, or a second `401`, means the session is over: delete the stored token and report `session expired` (the service stops trying until a new login). Network errors, `429` and `5xx` on refresh keep the token, as ADR-0002 states: `pending` is cleared only on proven non-delivery or an explicit `429`; otherwise it stays set and the session needs a new login, because the old token is never sent twice.
- The password is only used for the login request and is never stored, logged or written to the status file.

### Registro endpoints

| Request | Body | Response |
|---|---|---|
| `GET /UserItems` | none | `200` array ordered by `marketHashName`: `[{"userItemId":18,"itemId":42,"marketHashName":"AK-47 | Redline (Field-Tested)","cantidad":2,"precioMedioCompra":null}]`. `userItemId` int64, `itemId` int32, `cantidad` int32, `precioMedioCompra` decimal or null. |
| `POST /Registros` | `{"precios":[{"itemId":42,"precioSteam":12.34,"precioCsFloat":null,"precioBuff":11.25}]}` | `201` `{"registroId":1001,"fechaHora":"2026-12-21T13:03:00+01:00","totalSteam":24.68,"totalCsFloat":null,"totalBuff":22.50}`. `400 validation_failed` or `400 registro_precios_invalid` with `errors.precios`. |
| `GET /Registros/last` | none | `200` one object with the `201` shape, or `404 registro_not_found`. |

- Prices are JSON numbers in EUR or `null`; null properties are serialized explicitly.
- The API takes `cantidad` and `precioMedioCompra` from the holdings at write time and computes the totals (`Round(price × cantidad, 2, AwayFromZero)` per row, `null` when every row of a market is `null`). The CLI uses the totals from the `201` response.
- `POST /Registros` has no idempotency key: never retry it automatically after the request may have reached the server (timeout or connection lost after sending). Only the single replay after a `401` refresh is allowed, as Desktop does.

## Registro run

1. `GET /UserItems`. An empty array, a load failure or more than 250 holdings abort the run without saving.
2. Fetch in parallel (one thread each) the exchange rate, the CSFloat price list and the Buff list; wait for the three.
3. Query Steam sequentially for every holding, in `/UserItems` order.
4. Build one `precios` entry per holding, even when its three prices are `null`, and send `POST /Registros`. If every market failed, the registro is still saved with three `null` totals. Cancellation (service stop) or a holdings load failure prevents saving.
5. Record the outcome in the status file: time, registro id and totals, per-market counts of priced and missing items, and warnings.

## Steam priceoverview

- `GET https://steamcommunity.com/market/priceoverview/?country=ES&currency=3&appid=730&market_hash_name=<percent-encoded UTF-8 name>` (space as `%20`, `+` as `%2B`).
- Send `Accept-Language: es-ES,es;q=0.9` exactly once on every Steam request, including retries. It is the only application header. Omit `User-Agent`, `Accept`, `Accept-Encoding` and `Authorization`. Never send `Accept-Language` to the API, CSFloat or Buff. See [ADR-0013](adr/ADR-0013-steam-fingerprint.md) for measurements.
- Timeout 15 s. At least 3400 ms between request starts, retries included, measured with a monotonic clock. This leaves a margin below the limit of 20 requests per IP per 60 s observed on 2026-12-06.
- `429`: wait 65 s and retry the same item, up to three waits; the fourth `429` ends the item.
- Other non-2xx statuses, network errors and timeouts are transient: wait 5 s and retry; the third transient failure ends the item. The `429` and transient counters are independent and per item.
- Parse a `2xx` body: use `lowest_price` when it is a positive string that parses; otherwise `median_price` (warning). Keep ASCII digits, `,`, `.` and `-`; replace `--` with `00`; remove `.` thousands separators; turn the decimal `,` into `.`; parse invariantly. `1.234,56€` → `1234.56`, `1,--€` → `1.00`. The `success` field is ignored. Invalid JSON, a non-object root or both prices missing give a warning and no price, without retry.
- A failed item gets `precioSteam: null` and the run continues.
- After two consecutive items whose four attempts all got `429`, stop querying Steam: the remaining items get `precioSteam: null`. See [ADR-0016](adr/ADR-0016-steam-cutoff-and-progress.md) for which items reset the count.

## CSFloat and Buff

| Source | URL and fields | Attempts |
|---|---|---|
| Exchange rate | `GET https://csfloat.com/api/v1/meta/exchange-rates` → `{"data":{"eur":0.92}}`, positive number | One. Missing or failed: CSFloat and Buff prices are all `null`. |
| CSFloat | `GET https://csfloat.com/api/v1/listings/price-list` → array of `{"market_hash_name":"…","min_price":1234}`, `min_price` in USD cents | One. |
| Buff | `GET https://prices.csgotrader.app/latest/buff163.json` → object keyed by name with `starting_at.price` in USD | Up to two; wait 5 s after a network error, timeout or `5xx`. `4xx` and invalid JSON end it at once. |

- Timeout 30 s per request including body; at most 32 MiB decompressed per response; drop a list that has more than 200 000 valid entries. Entries with missing or wrongly typed fields are skipped.
- CSFloat price = `min_price / 100 × eur`; Buff price = `starting_at.price × eur`.
- Lookup by `marketHashName`: trim both ends, exact ordinal match first, else a unique case-insensitive match; ambiguous or missing gives `null`. The first valid entry wins for duplicate names.

## Normalization

Every market price (Steam already in EUR) is rounded to 2 decimals half-to-even, then kept only if it lies in `[0.01, 99999999.99]`; otherwise it becomes `null`.
