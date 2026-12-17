# Sweep batch B — identity and secrets (70.5, by 70.3)

Reviewer: a read-only subagent that did not write the code, given the module
list (including `secrets.rs`, the 69.7 rekey and `migrations/0043_secret_keys.sql`)
and the five questions of 70.3(a); it did not see the author's notes. Every
reported blocker was re-checked against the source before a test was written.

## Lines

| Batch files | Production | Tests |
|---|---|---|
| before | 4 738 | 463 |
| after | 4 732 (-6) | 560 (+97) |

Separate test-file addition (not in the module count): `tests/api_tokens.rs`
+55 (one test).

Commits: `aaf914b refactor: sweep batch B` (70.3(c)); fixes below.

## Bug fixes (each its own red test first, own commit)

| Commit | Bug |
|---|---|
| `c9cdf9f` | The 69.7 forward rekey filtered rows by the passed user id (the owner) and derived every destination key from it, while the reverse covered all users. After one `OCD_SECRET_KEY_MODE=master` run a second user's rows stayed master-keyed forever. Both directions now take every row on the source `key_version`, each forward row keyed to its own `user_id`. |
| `9f7b149` | `oauth::exchange` logged the raw `reqwest::Error`, whose `Display` embeds the token URL query carrying `client_secret` and the code. It logs `error.without_url()`. |
| `af7d647` | `api_tokens::lookup` did not join `users`, unlike `auth::session_valid`; disabling an account ended its cookies but not its tokens. |
| `7a157a5` | `oauth::random_hex` fell back to `state-{nanos}-{pid}` when `/dev/urandom` failed (guessable CSRF state); it now reuses `api_tokens::random_hex::<16>` and fails the request. It also held the states mutex twice; now once. |

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `oauth.rs:308-320` | security-bug | blocker | Token URL with `client_secret` in the logged reqwest error. | **fixed** `9f7b149` |
| 2 | `api_tokens.rs:674-681` | security-bug | major | Lookup ignored a disabled user. | **fixed** `af7d647` |
| 3 | `auth.rs:687-696` + `api_tokens.rs:687-690` | security-bug | major | Two `Authorization: Bearer` parsers; an empty bearer falls through. | **fixed** `e1a8180`; open-network leg `d3990f3` |
| 4 | `secrets.rs:263-283` + `main.rs:96-108` | other | major | Forward rekey only moved the owner's rows; reverse moved all. | **fixed** `c9cdf9f` |
| 5 | `settings.rs:243` | defensive | major | 409 winner `unwrap_or` reports the caller's doc if the row vanished. | **open** — race-only, not reachable without deleting the conflicting row between INSERT and SELECT; fix is an internal error, needs fault injection to test. |
| 6 | `auth.rs:709` | defensive | minor | `resolve_owner(..).unwrap_or(None)` turns a DB error into "no user". | **open** |
| 7 | `auth.rs:355-501` | duplicated | minor | Session cookie string written three times. | **open** |
| 8 | `auth.rs:405-420` | duplicated | minor | `session_of` builds the same error twice. | **open** |
| 9 | `auth.rs:773-802` | other | minor | Failure map pruned only on success from the same IP. | **open** |
| 10 | `auth.rs:386-397` | other | nit | Session id truncated to 8 bytes. | **open** |
| 11 | `api_tokens.rs:35,622-634` | dead | minor | `admin` scope is unreachable. | **kept** — removing it is an owner decision about what it should gate. |
| 12 | `api_tokens.rs:550-598` | other | minor | Revocation does three statements outside a transaction. | **open** |
| 13 | `api_tokens.rs:50-73` vs `agents.rs:218-285` | duplicated | minor | Two refusal-audit helpers. | **kept** — they write to different concerns (api call audit vs agent refusal); merging needs a shared signature first. |
| 14 | `api_tokens.rs:291`, `kv.rs:31`, `settings.rs:87` | duplicated | minor | Three one-line wrappers over `acting_user`. | **open** |
| 15 | `kv.rs:26-28` vs `api_tokens.rs:629` | duplicated | minor | Admin-key list written twice. | **open** |
| 16 | `sessions.rs:46` | weak-test | minor | Asserts a value against itself. | **kept** — not deleted without removing the code it exercises. |
| 17 | `users.rs:374-387` | dead | minor | `create_user` only used by tests. | **kept** (tests use it) |
| 18 | `users.rs:107-119`, `db.rs:58`, `main.rs:89` | other | minor | `ensure_owner` runs twice per start. | **open** |
| 19 | `users.rs:215-313` | duplicated | minor | Rebuild transaction repeated for kv. | **open** |
| 20 | `users.rs:480-483` | defensive | nit | `let _ = computed.is_empty()`. | **open** |
| 21 | `oauth.rs:116-130` | defensive | major | Guessable CSRF state fallback. | **fixed** `7a157a5` |
| 22 | `oauth.rs:90-106` | defensive | nit | Double mutex lock in `States::insert`. | **fixed** `7a157a5` |
| 23 | `oauth.rs:179-184` vs `271-278` | duplicated | minor | Inline trimmed-field rule duplicating `field()`. | **fixed** `aaf914b` (sweep) |
| 24 | `settings.rs:153,254,310` | defensive | minor | Corrupt document served as `null`. | **open** |
| 25 | `settings.rs:192-205` | other | minor | `PUT` without `baseRev` overwrites unconditionally. | **kept** — documented client contract; changing it changes the settings API. |
| 26 | `settings.rs:35-57` | other | minor | Secret-field guard is an 11-name denylist. | **kept** — a blocklist by design; a schema allowlist is a feature. |
| 27 | `kv.rs:133-143` | dead | nit | `OR user_id IS NULL` unreachable after rebuild. | **kept** — `db::open_memory` relies on it. |
| 28 | `agents.rs:291-297` | weak-test | minor | Asserts constants about `KINDS`. | **kept** |
| 29 | `capabilities.rs:957-969` | weak-test | major | Test claims to pin `tools/list` but compares `names` with its own copy. | **kept** — the replacement must call `tools/list`; tracked, not deleted. |
| 30 | `capabilities.rs:974-993` | weak-test | nit | Asserts constants. | **kept** |
| 31 | `capabilities.rs:64,564-710` | dead | minor | `scope` always `"ui"`; `destructive` set by a far `find`. | **open** |
| 32 | `api_tokens.rs:864-871` | weak-test | nit | Shape assertions on a random token. | **kept** |

Counts by kind: security-bug 3, other 7, dead 4, duplicated 7, defensive 6,
weak-test 5 (32 findings). By severity: blocker 1, major 6, minor 19, nit 6.

## Deliberately kept

- The 69.7 rekey was not reviewed before this batch; the per-user key
  derivation, AAD, nonce and `key_version` column were checked and are sound.
  The one defect was the asymmetric row selection, fixed in `c9cdf9f`.
- Items marked **kept** are recorded, not quietly dropped; weak tests are not
  deleted because 70.3(c) allows removing a test only when it tests removed
  code.

## Gate

Full gate output is in the step report; targeted tests run per commit.

## 70.18 review round (2026-12-17)

Reviewer: a read-only subagent that did not write the code, given `e1a8180`
and `7e1cab6` and the step's four claims; it did not see the author's notes.
It could not build in its own scratch copy (cold build over the limit), so the
findings are from reading plus two scratch checks (`sqlite3` for `IS ?`,
`http`-crate header duplication); every one was reproduced before the fix.

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `tests/route_admission.rs:382-432` | weak-test | major | The loop never reaches the open-network branch: no `open_nets`, probe IP loopback. Reverting the bearer-before-network order kept the test green. | **fixed** `d3990f3`: the same junk headers are walked against a state with `127.0.0.0/8` open, all 401. |
| 2 | `trading.rs:176,373,493` | defensive | minor | `IS ?` is correct SQLite but cannot differ from `=` in production; the NULL branch is unreachable and unexpressible. | **fixed** `d3990f3`: back to `=`, which matches exactly one user and never another's NULL row. |
| 3 | `settings.rs:331-348` | weak-test | minor | The 409 test never asserts the revision or the document, so the name overclaims. | **fixed** `d3990f3`: asserts `rev` 4 and the winner's doc. |
| 4 | `settings.rs:107-118` | defensive | nit | The vanished-winner branch cannot occur (`delete` tombstones, no `DELETE`). | **kept** — the step asked for the guard; the unit test is its only expression. |
| 5 | `auth.rs:699` + `api_tokens.rs:686` | duplicated | nit | The header is parsed twice per request. | **kept** — two small allocations beat a new extension type. |
| 6 | `tests/route_admission.rs:434-452` vs `:26-44` | duplicated | nit | `raw()` rebuilds `request()`. | **kept** — the raw form is what multiple headers need. |
| 7 | `tests/trading.rs:487-545` | weak-test | nit | Cannot distinguish `=` from `IS ?`, and would pass if `token_seen` always returned `None`. | **kept** — the positive own-token case is pinned by the unlock test. |
| 8 | `ui_bridge.rs:334` and 13 other sites | other | minor | Fourteen `(? IS NULL OR user_id = ?)` predicates remain and match every user's row with a NULL principal. | **open** — a follow-up step; unreachable today because `ensure_owner` backfills, and not part of this diff. |
| 9 | `auth.rs:659-686` | other | nit | Any non-Bearer scheme now 401s instead of falling through. | **kept** — intended; no `auth_basic` in `deploy/`. |
| 10 | `tests/trading.rs:181-184` | other | nit | The helper resolves an owner for a token principal too, which production does not. | **kept** — no test constructs a token through `guarded`. |

Counts by kind: weak-test 2, defensive 1, duplicated 1, other 2 (plus the fixed weak-test 1).
By severity: major 1, minor 3, nit 3.
