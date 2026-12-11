// SPDX-License-Identifier: MIT
// @ts-check
// Users page (admins): create users, quotas, flags, password resets.

import { bootApp } from '../boot.js';
import { api } from '../core/api.js';
import { byId, el, inlineList } from '../core/dom.js';
import { icon } from '../core/icons.js';
import { fmtBytes, plural } from '../core/format.js';
import { confirmDialog } from '../ui/dialog.js';
import { onSubmit } from '../ui/forms.js';
import { toast, toastError } from '../ui/toast.js';
import { secretBox, showMsg } from '../ui/widgets.js';

/**
 * @typedef {object} AdminUser
 * @property {number} id
 * @property {string} username
 * @property {boolean} is_admin
 * @property {boolean} enabled
 * @property {boolean} must_change_password
 * @property {boolean} has_password
 * @property {number} identity_count
 * @property {number | null} quota_bytes
 * @property {number} used_bytes
 * @property {number} file_count
 * @property {number} link_count
 */

const me = await bootApp();
if (!me.user.is_admin) location.href = 'files';

/** @param {string} label @param {string} value */
function showSecret(label, value) {
  const box = byId('secret');
  showMsg(box, 'ok', ...secretBox(label, value, 'password'));
  box.scrollIntoView({ block: 'nearest' });
}

// --- Quota text: exact and re-parseable (10G, 500M, plain bytes) --------------------
/** @type {[string, number][]} */
const UNITS = [['T', 1024 ** 4], ['G', 1024 ** 3], ['M', 1024 ** 2], ['K', 1024]];

/** @param {string} s @returns {number | null} */
function parseSize(s) {
  const m = /^\s*(\d+(?:\.\d+)?)\s*([kmgt]?)i?b?\s*$/i.exec(s);
  if (!m) return null;
  const unit = UNITS.find(([u]) => u === m[2].toUpperCase());
  return Math.round(Number(m[1]) * (unit ? unit[1] : 1));
}

/** @param {number | null} n */
function quotaText(n) {
  if (n === null) return '';
  if (n === 0) return '0';
  const unit = UNITS.find(([, size]) => n % size === 0);
  return unit ? (n / unit[1]) + unit[0] : String(n);
}

/** @param {number} id @param {Record<string, unknown>} body @param {string} okMessage */
async function patch(id, body, okMessage) {
  try { await api('PATCH', 'api/admin/users/' + id, body); toast(okMessage); }
  catch (e) { toastError(e); }
  load();
}

// --- Rows ----------------------------------------------------------------------------
/** @param {AdminUser} u @param {'isAdmin' | 'enabled'} key @param {string} label @param {boolean} value */
function flag(u, key, label, value) {
  const c = /** @type {HTMLInputElement} */ (el('input', { type: 'checkbox' }));
  c.checked = value;
  c.addEventListener('change', () => patch(u.id, { [key]: c.checked }, label + (c.checked ? ' on' : ' off') + ' for ' + u.username));
  return el('label', { class: 'check' }, c, label);
}

/** @param {AdminUser} u */
function quotaInput(u) {
  const input = /** @type {HTMLInputElement} */ (el('input', { type: 'text', placeholder: 'default', value: quotaText(u.quota_bytes),
    'aria-label': 'Quota for ' + u.username, 'aria-describedby': 'quotaHelp', autocomplete: 'off' }));
  input.addEventListener('change', () => {
    const v = input.value.trim();
    if (v === '') { patch(u.id, { quota: null }, 'Quota reset to default'); return; }
    const n = parseSize(v);
    if (n === null) { input.setAttribute('aria-invalid', 'true'); toast('Bad size, use e.g. 10G', 'error'); return; }
    input.removeAttribute('aria-invalid');
    patch(u.id, { quota: n }, 'Quota saved');
  });
  return input;
}

/** @param {AdminUser} u */
async function resetPassword(u) {
  const ok = await confirmDialog({ title: 'Reset the password of ' + u.username + '?',
    body: 'They are logged out and get a temporary password that you hand over.', confirmText: 'Reset password' });
  if (!ok) return;
  try {
    const r = await api('POST', 'api/admin/users/' + u.id + '/reset');
    showSecret('Temporary password for ' + u.username + ':', r.tempPassword);
    load();
  } catch (e) { toastError(e); }
}

/** @param {AdminUser} u @param {number | null} defQuota */
function row(u, defQuota) {
  const limit = u.quota_bytes === null ? defQuota : u.quota_bytes;
  return el('tr', {},
    el('td', { class: 'wide', 'data-label': 'User' }, el('strong', { text: u.username }),
      u.must_change_password ? el('span', { class: 'badge warn', text: 'temp password' }) : null,
      u.enabled ? null : el('span', { class: 'badge bad', text: 'disabled' })),
    el('td', { 'data-label': 'Usage' }, fmtBytes(u.used_bytes) + (limit ? ' / ' + fmtBytes(limit) : ''),
      el('span', { class: 'stack-sm' }, inlineList(plural(u.file_count, 'file'), plural(u.link_count, 'link')))),
    el('td', { 'data-label': 'Quota' }, quotaInput(u)),
    el('td', { 'data-label': 'Login' }, (u.has_password ? 'Password' : 'No password') + (u.identity_count ? ' + ' + u.identity_count + ' SSO' : '')),
    el('td', { 'data-label': 'Flags' }, el('div', { class: 'flags' },
      flag(u, 'isAdmin', 'Admin', u.is_admin), flag(u, 'enabled', 'Enabled', u.enabled))),
    el('td', { class: 'acts' }, el('button', { class: 'btn ghost small', type: 'button', 'aria-label': 'Reset password of ' + u.username,
      onclick: () => resetPassword(u) }, icon('key'), 'Reset password')));
}

async function load() {
  try {
    const r = await api('GET', 'api/admin/users');
    byId('defQuota').textContent = r.defaultQuota ? fmtBytes(r.defaultQuota) : 'unlimited';
    byId('count').textContent = plural(r.users.length, 'user');
    byId('rows').replaceChildren(...r.users.map((/** @type {AdminUser} */ u) => row(u, r.defaultQuota)));
  } catch (e) { toastError(e); }
}

onSubmit(/** @type {HTMLFormElement} */ (byId('create')), async (form) => {
  const r = await api('POST', 'api/admin/users', {
    username: /** @type {HTMLInputElement} */ (byId('username')).value,
    isAdmin: /** @type {HTMLInputElement} */ (byId('isAdmin')).checked,
  });
  showSecret('Created ' + r.username + '. Temporary password (shown once):', r.tempPassword);
  form.reset();
  load();
});
load();
