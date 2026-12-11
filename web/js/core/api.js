// SPDX-License-Identifier: MIT
// @ts-check
// JSON API client and session state. Paths are relative to <base href>, so the panel
// works under any sub-path.

/** @type {{ csrf: string | null, me: import('./types.js').Me | null }} */
export const session = { csrf: null, me: null };

export class ApiError extends Error {
  /** @param {string} message @param {number} status @param {string | undefined} code */
  constructor(message, status, code) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

/**
 * @param {string} method
 * @param {string} path
 * @param {unknown} [body]  FormData is sent as-is, anything else as JSON
 * @param {{ signal?: AbortSignal, priority?: 'high' | 'low' }} [opts]
 * @returns {Promise<any>}
 */
export async function api(method, path, body, opts = {}) {
  /** @type {Record<string, string>} */
  const headers = { Accept: 'application/json' };
  /** @type {RequestInit & { priority?: string }} */
  const init = { method, headers, credentials: 'same-origin' };
  if (opts.signal) init.signal = opts.signal;
  if (opts.priority) init.priority = opts.priority; // a hint; ignored where unsupported
  if (body instanceof FormData) {
    init.body = body;
  } else if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(body);
  }
  if (session.csrf && method !== 'GET') headers['X-CSRF-Token'] = session.csrf;
  const res = await fetch(path, init);
  let data = null;
  try { data = await res.json(); } catch (_) { data = null; }
  if (!res.ok) {
    const e = data && data.error;
    throw new ApiError((e && e.message) || 'HTTP ' + res.status, res.status, e && e.code);
  }
  return data;
}

/** @param {string} name */
export function param(name) {
  return new URLSearchParams(location.search).get(name);
}
