// SPDX-License-Identifier: MIT
// @ts-check
// Account page: storage, ShareX configs, API keys, single sign-on, password.

import { bootApp } from '../boot.js';
import { api, param } from '../core/api.js';
import { byId, downloadText, el, setMeter } from '../core/dom.js';
import { icon } from '../core/icons.js';
import { fmtDate, fmtQuota, fmtRel } from '../core/format.js';
import { confirmDialog } from '../ui/dialog.js';
import { busy, onSubmit } from '../ui/forms.js';
import { toast, toastError } from '../ui/toast.js';
import { secretBox, showMsg } from '../ui/widgets.js';

const me = await bootApp();

// --- Return from SSO linking ---------------------------------------------------------
const LINK_ERRORS = {
  already_linked: 'That account is already linked to another user.',
  not_logged_in: 'Your session changed during linking; please try again.',
  provider_denied: 'Linking was cancelled at the provider.',
  invalid_state: 'The linking attempt expired; please try again.',
};
const notice = byId('notice');
const linked = param('linked');
const linkError = param('error');
if (linked) showMsg(notice, 'ok', 'Linked your ' + linked + ' account.');
if (linkError) showMsg(notice, 'error', /** @type {Record<string, string>} */ (LINK_ERRORS)[linkError] || 'Linking failed (' + linkError + ').');

// --- Storage -------------------------------------------------------------------------
byId('usage').textContent = fmtQuota(me.quota) + (me.quota.limit ? '' : ' (no limit)');
setMeter(byId('meter'), me.quota.used, me.quota.limit);

/** Relative time, with the exact time as a tooltip. @param {string} label @param {number | null} ts @param {string} [never] */
const timeCell = (label, ts, never) => el('td', { 'data-label': label, title: ts ? fmtDate(ts) : null, text: ts ? fmtRel(ts) : (never || '—') });

// --- ShareX --------------------------------------------------------------------------
for (const [id, kind] of [['sxFiles', 'files'], ['sxLinks', 'links']]) {
  const btn = byId(id);
  btn.addEventListener('click', () => busy(btn, async () => {
    try {
      const r = await api('POST', 'api/me/sharex', { kind });
      downloadText(r.filename, JSON.stringify(r.config, null, 2));
      toast('Config downloaded');
      loadKeys();
    } catch (e) { toastError(e); }
  }));
}

// --- API keys ------------------------------------------------------------------------
/** @param {{ id: number, label: string, created_at: number, last_used_at: number | null }} k */
function keyRow(k) {
  const name = k.label || 'unnamed';
  return el('tr', {},
    el('td', { class: 'wide', 'data-label': 'Label' }, el('strong', { text: k.label || '(no label)' })),
    timeCell('Created', k.created_at),
    timeCell('Last used', k.last_used_at, 'never'),
    el('td', { class: 'acts' }, el('button', { class: 'btn danger-ghost small', type: 'button', 'aria-label': 'Revoke key ' + name, onclick: async () => {
      const ok = await confirmDialog({ title: 'Revoke key “' + name + '”?', body: 'Apps and ShareX configs using it stop working.', confirmText: 'Revoke' });
      if (!ok) return;
      try { await api('DELETE', 'api/me/keys/' + k.id); toast('Key revoked'); loadKeys(); } catch (e) { toastError(e); }
    } }, icon('trash'), 'Revoke')));
}

async function loadKeys() {
  const keys = await api('GET', 'api/me/keys');
  byId('keysWrap').hidden = !keys.length;
  byId('keys').replaceChildren(...keys.map(keyRow));
}

onSubmit(/** @type {HTMLFormElement} */ (byId('keyForm')), async (form) => {
  const r = await api('POST', 'api/me/keys', { label: /** @type {HTMLInputElement} */ (byId('keyLabel')).value });
  showMsg(byId('newKey'), 'warn', ...secretBox('Copy this key now — it will not be shown again:', r.key, 'key'));
  form.reset();
  loadKeys();
});

// --- Single sign-on ------------------------------------------------------------------
async function loadIdentities() {
  const r = await api('GET', 'api/me/identities');
  if (!r.providers.length && !r.identities.length) return;
  byId('idSection').hidden = false;
  /** @type {Record<string, string>} */
  const names = Object.fromEntries(r.providers.map((/** @type {{ id: string, name: string }} */ p) => [p.id, p.name]));
  const tbody = byId('identities');
  /** @type {HTMLElement} */ (tbody.closest('.table-wrap')).hidden = !r.identities.length;
  tbody.replaceChildren(...r.identities.map((/** @type {{ id: number, provider: string, display_name: string, last_login_at: number | null }} */ i) => {
    const provider = names[i.provider] || i.provider;
    return el('tr', {},
      el('td', { 'data-label': 'Provider' }, el('strong', { text: provider })),
      el('td', { 'data-label': 'Account', text: i.display_name }),
      Object.assign(timeCell('Last login', i.last_login_at), { className: 'wide' }),
      el('td', { class: 'acts' }, el('button', { class: 'btn ghost small', type: 'button', 'aria-label': 'Unlink ' + provider, onclick: async () => {
        const ok = await confirmDialog({ title: 'Unlink ' + provider + '?', body: 'You can no longer log in with this account until you connect it again.', confirmText: 'Unlink' });
        if (!ok) return;
        try { await api('DELETE', 'api/me/identities/' + i.id); toast('Unlinked'); loadIdentities(); } catch (e) { toastError(e); }
      } }, 'Unlink')));
  }));
  const linkedIds = new Set(r.identities.map((/** @type {{ provider: string }} */ i) => i.provider));
  byId('linkButtons').replaceChildren(...r.providers.filter((/** @type {{ id: string }} */ p) => !linkedIds.has(p.id)).map((/** @type {{ id: string, name: string }} */ p) => {
    const btn = el('button', { class: 'btn ghost', type: 'button' }, icon('link'), 'Connect ' + p.name);
    btn.addEventListener('click', () => busy(btn, async () => {
      try { const x = await api('POST', 'api/auth/oidc/' + encodeURIComponent(p.id) + '/link'); location.href = x.redirect; }
      catch (e) { toastError(e); }
    }));
    return btn;
  }));
}

// --- Password ------------------------------------------------------------------------
if (!me.hasPassword) /** @type {HTMLElement} */ (byId('current').closest('div')).hidden = true;
onSubmit(/** @type {HTMLFormElement} */ (byId('pwForm')), async (form) => {
  await api('POST', 'api/me/password', {
    current: /** @type {HTMLInputElement} */ (byId('current')).value,
    new: /** @type {HTMLInputElement} */ (byId('new')).value,
  });
  toast('Password changed. Other sessions were logged out.');
  form.reset();
});

loadKeys().catch(toastError);
loadIdentities().catch(toastError);
