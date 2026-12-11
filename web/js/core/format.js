// SPDX-License-Identifier: MIT
// @ts-check
// Human-readable sizes, dates and durations.

/** @param {number | null | undefined} n */
export function fmtBytes(n) {
  if (n === null || n === undefined) return '';
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let i = 0; let v = Number(n);
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return i === 0 ? v + ' B' : v.toFixed(1) + ' ' + units[i];
}

/** @param {number | null | undefined} ts  unix seconds */
export function fmtDate(ts) {
  if (!ts) return '—';
  return new Date(ts * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/** "5 minutes ago", "yesterday", "3 months ago". @param {number | null | undefined} ts */
export function fmtRel(ts) {
  if (!ts) return '—';
  const s = Date.now() / 1000 - ts;
  let rtf;
  try { rtf = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' }); } catch (_) { return fmtDate(ts); }
  /** @type {[number, Intl.RelativeTimeFormatUnit, number][]} */
  const steps = [[60, 'second', 1], [3600, 'minute', 60], [86400, 'hour', 3600], [86400 * 30, 'day', 86400], [86400 * 365, 'month', 86400 * 30]];
  for (const [limit, unit, div] of steps) if (Math.abs(s) < limit) return rtf.format(-Math.round(s / div), unit);
  return rtf.format(-Math.round(s / (86400 * 365)), 'year');
}

/** 0:51, 12:04, 1:02:03. @param {number} seconds */
export function fmtDuration(seconds) {
  if (!Number.isFinite(seconds)) return '';
  const s = Math.round(seconds);
  const h = Math.floor(s / 3600); const m = Math.floor((s % 3600) / 60); const sec = String(s % 60).padStart(2, '0');
  return h ? h + ':' + String(m).padStart(2, '0') + ':' + sec : m + ':' + sec;
}

/** "1.2 GiB of 10.0 GiB used" or "1.2 GiB used". @param {import('./types.js').Quota} q */
export function fmtQuota(q) {
  return q.limit ? fmtBytes(q.used) + ' of ' + fmtBytes(q.limit) + ' used' : fmtBytes(q.used) + ' used';
}

/** "1 file", "3 files". @param {number} n @param {string} word */
export function plural(n, word) {
  return n + ' ' + word + (n === 1 ? '' : 's');
}
