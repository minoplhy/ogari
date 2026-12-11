// SPDX-License-Identifier: MIT
// @ts-check
// Storage health page (admins): compare the bucket with the database (read-only).

import { bootApp } from '../boot.js';
import { api } from '../core/api.js';
import { byId, el } from '../core/dom.js';
import { icon } from '../core/icons.js';
import { fmtBytes, fmtDate } from '../core/format.js';
import { busy } from '../ui/forms.js';
import { toast, toastError } from '../ui/toast.js';

const me = await bootApp();
if (!me.user.is_admin) location.href = 'files';
const out = byId('result');
const uploadsBox = byId('uploads');
const LIST_LIMIT = 200;

/** @param {'ok' | 'warn'} kind @param {string} text */
const box = (kind, text) => el('div', { class: 'msg ' + kind }, icon(kind === 'ok' ? 'ok' : 'alert'), el('div', { class: 'body', text }));

/** @param {[string, string][]} pairs @param {string} label */
const kvCard = (pairs, label) => el('section', { class: 'card', 'aria-label': label },
  el('dl', { class: 'kv' }, pairs.flatMap(([k, v]) => [el('dt', { text: k }), el('dd', { text: v })])));

/** @param {any} u */
function renderUploads(u) {
  if (!u) return;
  /** @type {[string, string][]} */
  const pairs = [
    ['Dashboard uploads', u.mode === 'direct' ? 'direct (browser → bucket)' : 'through the server'],
    ['Thumbnails stored', u.thumbStorage === 'local' ? 'locally (served by the panel)' : 'in the bucket'],
  ];
  if (u.mode === 'direct') pairs.push(['Direct uploads in progress', String(u.inProgress)]);
  uploadsBox.replaceChildren(kvCard(pairs, 'Upload settings'),
    u.mode === 'direct' && u.corsProblem ? box('warn', 'Direct uploads are not possible yet: ' + u.corsProblem +
      '. Dashboard uploads fall back to the server until the bucket CORS rule is added (see docs/deploy.md).') : '');
}

/** @template T @param {string} title @param {T[] | undefined} items @param {(x: T) => string} fmt */
function list(title, items, fmt) {
  if (!items || !items.length) return null;
  return el('section', { class: 'card' }, el('h2', { text: title + ' (' + items.length + ')' }),
    el('ul', { class: 'list-mono' }, items.slice(0, LIST_LIMIT).map((i) => el('li', { text: fmt(i) }))),
    items.length > LIST_LIMIT ? el('p', { class: 'muted small', text: '…and ' + (items.length - LIST_LIMIT) + ' more (use ogari reconcile --json)' }) : null);
}

/** @param {any} r */
function render(r) {
  if (!r) { out.replaceChildren(el('p', { class: 'muted', text: 'No check has run yet.' })); return; }
  byId('when').textContent = 'Last check: ' + fmtDate(r.generated_at);
  const danglingLocal = r.dangling_local_thumbnails || [];
  const problems = [r.missing, r.size_mismatches, r.orphans, r.dangling_thumbnails, danglingLocal, r.missing_thumbnails, r.quarantine_unmapped];
  const clean = problems.every((p) => !p.length);
  /** @type {[string, string][]} */
  const summary = [
    ['Objects in bucket', String(r.bucket_objects)],
    ['Files in database', String(r.db_files)],
    ['Mapped', String(r.mapped)],
    ['Thumbnails', r.thumbnails + ' in bucket, ' + (r.local_thumbnails || 0) + ' local (files without: ' + r.files_without_thumbnail + ')'],
    ...Object.entries(r.legacy || {}).map(([k, v]) => /** @type {[string, string]} */ (['Legacy ' + k, v + ' (left over from chibisafe v7)'])),
  ];
  const versions = r.versions && (r.versions.noncurrent_versions || r.versions.delete_markers)
    ? box('warn', 'The bucket keeps old file versions (' + r.versions.noncurrent_versions + ' non-current, ' + r.versions.delete_markers +
      ' delete markers in a sample). Deleted files are only hidden: set the B2 lifecycle rule to "Keep only the last version".')
    : null;
  out.replaceChildren(...[
    box(clean ? 'ok' : 'warn', clean ? 'Bucket and database match.' : 'Problems found, see below.'),
    kvCard(summary, 'Summary'),
    versions,
    list('Missing objects (row without object)', r.missing, (/** @type {string} */ x) => x),
    list('Size mismatches', r.size_mismatches, (/** @type {any} */ x) => x.key + ': db ' + fmtBytes(x.db_size) + ', bucket ' + fmtBytes(x.bucket_size)),
    list('Orphans (object without row)', r.orphans, (/** @type {any} */ x) => x.key + ', ' + fmtBytes(x.size)),
    list('Unmapped quarantine objects', r.quarantine_unmapped, (/** @type {any} */ x) => x.key),
    list('Dangling thumbnails (bucket)', r.dangling_thumbnails, (/** @type {string} */ x) => x),
    list('Dangling thumbnails (local)', danglingLocal, (/** @type {string} */ x) => x),
    list('Files whose thumbnail is missing', r.missing_thumbnails, (/** @type {string} */ x) => x),
  ].filter((x) => x !== null));
}

try {
  const r = await api('GET', 'api/admin/storage');
  renderUploads(r.uploads); render(r.report);
} catch (e) { toastError(e); }

const run = byId('run');
const runLabel = byId('runLabel');
run.addEventListener('click', () => busy(run, async () => {
  runLabel.textContent = 'Checking…';
  out.setAttribute('aria-busy', 'true');
  try {
    const r = await api('POST', 'api/admin/storage/check');
    renderUploads(r.uploads); render(r.report);
    toast('Check finished');
  } catch (e) { toastError(e); }
  runLabel.textContent = 'Run check now';
  out.removeAttribute('aria-busy');
}));
