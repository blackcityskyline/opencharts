# Accounts and synced settings (owner's decision, 2026-12-14)

Binding for steps 69.x. Decisions of the owner: **one owner today, schema ready for many**; **login and password,
the PIN stays the separate barrier for money**; the account holds and syncs between devices: layouts, themes, hotkeys,
panels; drawings, templates, favorites, alerts; data providers and broker accounts (encrypted); journal, notes and
plans (the future Journal, `docs/design/WORKSPACE.md`).

## Model

- `users(id, name, password_hash, created_at, disabled)`. Today exactly one row, made from the existing owner
  (`OCD_OWNER`, the current password). A second user cannot be created until the multi-user flag (69.10) exists.
- **Every owned row carries `user_id`**: settings, drawings, templates, favorites, alerts, provider configs, broker
  accounts, secrets, API tokens, journal rows, notes, plans, layouts. A new table without `user_id` fails review.
  Existing data is assigned to the owner by one migration with a test over a populated database.
- The session cookie, an API token and an MCP token each resolve to a `user_id` in the one admission layer
  (`agents::admit` and the owner-session gate of 51.12). A handler never reads a user id from a request body.
- Passwords are hashed with a memory-hard hash (argon2id) and compared in constant time. The PIN is stored the same
  way, per user, and keeps its rules (39.3, 51.9): money commands need session, mode, PIN; the PIN is never synced to
  other surfaces as text.
- Secrets (broker passwords, tokens, vendor keys) stay in the encrypted store; the key hierarchy is per user, so one
  user's rows cannot be decrypted with another's. Secrets never appear in settings documents, exports, logs or
  fixtures.

## Settings documents

Namespaced JSON documents per user: `layouts`, `themes`, `hotkeys`, `panels`, `drawing-templates`, `favorites`,
`ui`, later `journal-ui`, `dashboards`. Each has `version` (schema), `rev` (counter) and `updatedAt`.
`PUT` with a stale `rev` is refused with `409 stale_rev` and the current document; the client merges per document
(last-writer-wins per key inside a namespace, never a silent overwrite of the whole document).
`GET /api/settings/:ns`, `PUT /api/settings/:ns`, `GET /api/settings` (list with revs). An unknown namespace or a
document over 256 KB is refused by name.

## Clients

- `localStorage` stays as a **cache and offline copy**, never the source of truth. First run after the upgrade
  imports the existing local values to the server once (per namespace, only when the server has none) and says so.
- A change on one device reaches the others by a `settings.changed {ns, rev}` event on the existing `/ws`; the client
  fetches the document, so a device that was closed catches up at start.
- A layout, hotkey set or theme is applied from the document; the chart never blocks on the network.

## Out of scope here

Registration, invites, roles, quotas and password reset by email are the multi-user mode (69.10) and wait for the
owner. Passkeys wait for trusted TLS and a domain. Sharing between users is not designed.

## Tests that bind the design

1. A user cannot read, write or list another user's row on any route (a table-driven test over the route table of 51.12,
   with a second user created directly in the test database).
2. Migration: a database with pre-account rows gets exactly one owner and every row has that `user_id`.
3. Stale `rev` is refused and the stored document is unchanged.
4. A token's `user_id` is the token's owner's, whatever the request body says.
5. Secrets of user A do not decrypt with user B's key (unit test on the store).
6. A settings document never contains a field named like a secret (a guard test over the serializer).
