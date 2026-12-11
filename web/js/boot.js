// SPDX-License-Identifier: MIT
// @ts-check
// Page start-up. bootApp() for signed-in pages: loads the session, enforces the login
// and forced-password redirects, sets up navigation. bootPublic() for pages anyone can
// open (login, delete).

import { api, session } from './core/api.js';
import { paintIcons } from './core/icons.js';
import { installSkipLink, setupNav } from './ui/nav.js';

const page = document.body.dataset.page || '';

/** @returns {Promise<import('./core/types.js').Me>} */
export async function bootApp() {
  paintIcons();
  installSkipLink();
  let me;
  try {
    me = await api('GET', 'api/me');
  } catch (e) {
    const status = /** @type {{ status?: number }} */ (e).status;
    if (status === 401 || status === 403) location.href = 'login';
    throw e;
  }
  session.me = me;
  session.csrf = me.csrf;
  if (me.user.must_change_password && page !== 'password') {
    location.href = 'password';
    throw new Error('password change required');
  }
  setupNav(me, page);
  return me;
}

export function bootPublic() {
  paintIcons();
  installSkipLink();
}
