// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api, el, param } = OGARI;
  const errBox = document.getElementById('error');
  const MESSAGES = {
    not_linked: 'That account is not linked to an OGARI user. Log in with your password and link it under Account.',
    provider_denied: 'Login was cancelled at the provider.',
    provider_unavailable: 'The login provider is unavailable right now.',
    provider_error: 'The login provider rejected the request.',
    invalid_state: 'Your login attempt expired. Please try again.',
    account_disabled: 'This account is disabled.',
    rate_limited: 'Too many attempts. Try again later.',
  };
  const showError = (msg) => { errBox.textContent = msg; errBox.hidden = false; };
  const e = param('error');
  if (e) showError(MESSAGES[e] || 'Login failed (' + e + ').');

  // Already logged in?
  try { await api('GET', 'api/me'); location.href = 'files'; return; } catch (_) { /* not logged in */ }

  const info = await api('GET', 'api/auth/providers');
  const form = document.getElementById('form');
  form.hidden = !info.passwordLogin;
  if (info.providers.length) {
    const box = document.getElementById('providers');
    box.hidden = false;
    for (const p of info.providers) {
      box.append(el('a', { class: 'button ghost provider', href: 'auth/' + encodeURIComponent(p.id) + '/login', text: p.name }));
    }
  }
  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    errBox.hidden = true;
    try {
      const r = await api('POST', 'api/auth/login', {
        username: document.getElementById('username').value,
        password: document.getElementById('password').value,
      });
      location.href = r.mustChangePassword ? 'password' : 'files';
    } catch (err) {
      showError(err.message);
    }
  });
})();
