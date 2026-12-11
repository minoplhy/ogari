// SPDX-License-Identifier: MIT
// @ts-check
// Per-browser preferences. Storage can be missing or throw (private mode, blocked site
// data), so every access falls back quietly.

/** @param {string} key @param {string} fallback */
export function getPref(key, fallback) {
  try { return localStorage.getItem(key) || fallback; } catch (_) { return fallback; }
}

/** @param {string} key @param {string} value */
export function setPref(key, value) {
  try { localStorage.setItem(key, value); } catch (_) { /* not stored; fine */ }
}
