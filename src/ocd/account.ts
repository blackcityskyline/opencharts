/**
 * The account screen's API (docs/ROADMAP.md → 69.9). Who this session is, the
 * live sessions of the user, the password and the PIN.
 *
 * The server owns every rule, including "revoking a session ends it at once";
 * the screen only shows what `GET /api/account` returned and sends the intent.
 */

import { call } from "./trading.ts";

export interface AccountSession {
  /** A hash of the session token, never the token itself. */
  id: string;
  /** Seconds. */
  created: number;
  expires: number;
  current: boolean;
}

export interface AccountInfo {
  name: string;
  user_id: number;
  sessions: AccountSession[];
}

export const accountApi = {
  get: (baseUrl: string) => call<AccountInfo>(baseUrl, "/account"),
  revoke: (baseUrl: string, id: string) =>
    call<null>(baseUrl, `/sessions/${encodeURIComponent(id)}`, { method: "DELETE" }),
  changePassword: (baseUrl: string, currentPassword: string, newPassword: string) =>
    call<{ ok: true }>(baseUrl, "/account/password", {
      method: "POST",
      body: JSON.stringify({ currentPassword, newPassword }),
    }),
};
