# ADR-0002: Session rotation

## Status

Accepted

## Context

SkinHolderAPI revokes an active session on reuse of an old refresh token.
A lost response or competing writers can cause this even with correct credentials.

## Decision

Login uses client `cli`. The server enforces 30 idle and 365 absolute days.
Never persist username, password or access token. Keep access only for the
current attempt. No idle keepalive. Never parse the opaque refresh value.

- API login and every run own `run.lock` via File::try_lock. This also prevents
  switching accounts mid-record. Contention means Busy, other lock errors Storage.
- Login validates the base before sending credentials. On rejection leave disk
  untouched. On success take File::lock on `token.lock`, reread settings, preserve
  hours, persist the validated base then its bound token. Any mismatch fails
  closed. No URL change outside successful login.
- To obtain access at run start or renew after a protected 401, lock
  `token.lock`, reread settings and token, require identical bases. Atomically
  mark the credential pending **before** sending. Abort if that write fails.
  On success persist the rotated refresh value with pending false before
  releasing the lock or using access. Finish this step even during stop.
- Keep the token on network errors, 429 and 5xx. Clear pending on proven
  non-delivery or explicit rate rejection. If rotation cannot be ruled out
  leave pending set, including on a lost response or failed replacement.
  Never resend an uncertain token. On refresh 400/401 or repeated protected
  401 remove the secret under lock (null, pending false). Replay a protected
  call once only after renewal. Never replay an uncertain submission.
- A locked token read for status may use try_lock and return Busy while rotating.
  Never expose a temporary marker as final during rotation.

## Consequences

A crash during renewal may require fresh login. The old secret cannot be
automatically resent after uncertain delivery. Show “Sesión caducada” for
expiry and “Renovación sin confirmar” for uncertainty. Both require login.
