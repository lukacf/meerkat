/**
 * `reason_type` of a failed turn whose sign-in must be made again (see
 * `signInRequired`).
 */
export const AUTH_REAUTH_REQUIRED_REASON = 'auth_reauth_required';

/**
 * A turn failed because its binding's sign-in must be made again.
 * `bindingKey` names the binding the session runs on, as
 * `<realm>/<binding>`: make the sign-in again through the host's login flow
 * for it, then send the turn again. `message` states the same facts in one
 * line; it holds none of the provider's own words.
 */
export interface SignInRequired {
  readonly bindingKey: string;
  readonly message: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/**
 * The binding whose sign-in must be made again, for a failed turn.
 *
 * A turn that ends because the runtime holds that its credential requires a
 * new sign-in is rejected with a `MeerkatError` whose `data` is `{error:
 * {kind: 'llm_failure', reason: {reason_type: 'auth_reauth_required',
 * binding_key, message}, ...}}`. Branch on it, never on the error text.
 * `undefined` for any other error: a credential the provider refuses while
 * the runtime requires no new sign-in keeps the reason `llm_auth_error`.
 */
export function signInRequired(error: unknown): SignInRequired | undefined {
  if (typeof error !== 'object' || error === null) return undefined;
  const data = (error as { data?: unknown }).data;
  if (!isRecord(data) || !isRecord(data.error)) return undefined;
  const reason = data.error.reason;
  if (!isRecord(reason) || reason.reason_type !== AUTH_REAUTH_REQUIRED_REASON) return undefined;
  const bindingKey = reason.binding_key;
  const message = reason.message;
  if (typeof bindingKey !== 'string' || typeof message !== 'string') return undefined;
  return { bindingKey, message };
}
