// SPDX-License-Identifier: MIT
// @ts-check
// Login page: password form and/or single sign-on buttons.

import { bootPublic } from '../boot.js';
import { api, param } from '../core/api.js';
import { byId, el } from '../core/dom.js';
import { onSubmit } from '../ui/forms.js';
import { showMsg } from '../ui/widgets.js';

const MESSAGES = {
  not_linked: 'That account is not linked to an OGARI user. Log in with your password and link it under Account.',
  provider_denied: 'Login was cancelled at the provider.',
  provider_unavailable: 'The login provider is unavailable right now.',
  provider_error: 'The login provider rejected the request.',
  invalid_state: 'Your login attempt expired. Please try again.',
  account_disabled: 'This account is disabled.',
  rate_limited: 'Too many attempts. Try again later.',
};

bootPublic();
const errBox = byId('error');
/** @param {string} message */
const showError = (message) => showMsg(errBox, 'error', message);
const code = param('error');
if (code) showError(/** @type {Record<string, string>} */ (MESSAGES)[code] || 'Login failed (' + code + ').');

let signedIn = false;
try { await api('GET', 'api/me'); signedIn = true; } catch (_) { /* not logged in */ }
if (signedIn) {
  location.href = 'files';
} else {
  const info = await api('GET', 'api/auth/providers');
  const form = /** @type {HTMLFormElement} */ (byId('form'));
  form.hidden = !info.passwordLogin;
  if (info.providers.length) {
    byId('providers').hidden = false;
    byId('providersDivider').hidden = !info.passwordLogin;
    byId('providerList').append(...info.providers.map((/** @type {{ id: string, name: string }} */ p) =>
      el('a', { class: 'btn ghost', href: 'auth/' + encodeURIComponent(p.id) + '/login', text: 'Continue with ' + p.name })));
  }
  const password = /** @type {HTMLInputElement} */ (byId('password'));
  if (info.passwordLogin) byId('username').focus();
  onSubmit(form, async () => {
    errBox.hidden = true;
    const r = await api('POST', 'api/auth/login', {
      username: /** @type {HTMLInputElement} */ (byId('username')).value,
      password: password.value,
    });
    location.href = r.mustChangePassword ? 'password' : 'files';
  }, {
    onError(e) {
      showError(e instanceof Error ? e.message : String(e));
      password.select();
    },
  });
}
