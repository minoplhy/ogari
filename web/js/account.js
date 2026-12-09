// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api, el, toast, fmtBytes, fmtDate, download, param } = OGARI;
  const me = await OGARI.init();

  const notice = document.getElementById('notice');
  const ERR = {
    already_linked: 'That account is already linked to another user.',
    not_logged_in: 'Your session changed during linking; please try again.',
    provider_denied: 'Linking was cancelled at the provider.',
    invalid_state: 'The linking attempt expired; please try again.',
  };
  if (param('linked')) { notice.textContent = 'Linked your ' + param('linked') + ' account.'; notice.className = 'msg ok'; notice.hidden = false; }
  if (param('error')) { notice.textContent = ERR[param('error')] || 'Linking failed (' + param('error') + ').'; notice.className = 'msg error'; notice.hidden = false; }

  const q = me.quota;
  document.getElementById('usage').textContent = q.limit ? fmtBytes(q.used) + ' of ' + fmtBytes(q.limit) + ' used' : fmtBytes(q.used) + ' used (no limit)';
  if (q.limit) document.getElementById('meter').style.width = Math.min(100, (q.used / q.limit) * 100) + '%';

  async function sharex(kind) {
    try {
      const r = await api('POST', 'api/me/sharex', { kind });
      download(r.filename, JSON.stringify(r.config, null, 2));
      loadKeys();
    } catch (e) { toast(e.message, 'error'); }
  }
  document.getElementById('sxFiles').addEventListener('click', () => sharex('files'));
  document.getElementById('sxLinks').addEventListener('click', () => sharex('links'));

  async function loadKeys() {
    const keys = await api('GET', 'api/me/keys');
    document.getElementById('keys').replaceChildren(...keys.map((k) => el('tr', {},
      el('td', { text: k.label }), el('td', { text: fmtDate(k.created_at) }), el('td', { text: fmtDate(k.last_used_at) }),
      el('td', {}, el('button', { class: 'ghost small', type: 'button', text: 'Revoke', onclick: async () => {
        if (!window.confirm('Revoke key "' + k.label + '"? Apps using it will stop working.')) return;
        try { await api('DELETE', 'api/me/keys/' + k.id); loadKeys(); } catch (e) { toast(e.message, 'error'); }
      } })))));
  }
  document.getElementById('keyForm').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    try {
      const r = await api('POST', 'api/me/keys', { label: document.getElementById('keyLabel').value });
      document.getElementById('newKeyValue').textContent = r.key;
      document.getElementById('newKey').hidden = false;
      ev.target.reset();
      loadKeys();
    } catch (e) { toast(e.message, 'error'); }
  });

  async function loadIdentities() {
    const r = await api('GET', 'api/me/identities');
    if (!r.providers.length && !r.identities.length) return;
    document.getElementById('idSection').hidden = false;
    const names = Object.fromEntries(r.providers.map((p) => [p.id, p.name]));
    document.getElementById('identities').replaceChildren(...r.identities.map((i) => el('tr', {},
      el('td', { text: names[i.provider] || i.provider }), el('td', { text: i.display_name }), el('td', { text: fmtDate(i.last_login_at) }),
      el('td', {}, el('button', { class: 'ghost small', type: 'button', text: 'Unlink', onclick: async () => {
        try { await api('DELETE', 'api/me/identities/' + i.id); loadIdentities(); } catch (e) { toast(e.message, 'error'); }
      } })))));
    const linked = new Set(r.identities.map((i) => i.provider));
    document.getElementById('linkButtons').replaceChildren(...r.providers.filter((p) => !linked.has(p.id)).map((p) =>
      el('button', { class: 'ghost', type: 'button', text: 'Connect ' + p.name, onclick: async () => {
        try { const x = await api('POST', 'api/auth/oidc/' + encodeURIComponent(p.id) + '/link'); location.href = x.redirect; }
        catch (e) { toast(e.message, 'error'); }
      } })));
  }

  const pw = document.getElementById('pwForm');
  if (!me.hasPassword) document.getElementById('current').closest('div').hidden = true;
  pw.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    try {
      await api('POST', 'api/me/password', { current: document.getElementById('current').value, new: document.getElementById('new').value });
      toast('Password changed. Other sessions were logged out.');
      pw.reset();
    } catch (e) { toast(e.message, 'error'); }
  });

  loadKeys().catch((e) => toast(e.message, 'error'));
  loadIdentities().catch((e) => toast(e.message, 'error'));
})();
