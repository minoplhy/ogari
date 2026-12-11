// SPDX-License-Identifier: MIT
// @ts-check
// Forced password change (temporary password after creation, reset or v6 import).

import { bootApp } from '../boot.js';
import { api } from '../core/api.js';
import { byId } from '../core/dom.js';
import { onSubmit } from '../ui/forms.js';
import { showMsg } from '../ui/widgets.js';

await bootApp();
const errBox = byId('error');
const fresh = /** @type {HTMLInputElement} */ (byId('new'));
const repeat = /** @type {HTMLInputElement} */ (byId('confirm'));

onSubmit(/** @type {HTMLFormElement} */ (byId('form')), async () => {
  errBox.hidden = true;
  repeat.removeAttribute('aria-invalid');
  if (fresh.value !== repeat.value) {
    showMsg(errBox, 'error', 'The new passwords do not match.');
    repeat.setAttribute('aria-invalid', 'true');
    repeat.focus();
    return;
  }
  await api('POST', 'api/me/password', { current: /** @type {HTMLInputElement} */ (byId('current')).value, new: fresh.value });
  location.href = 'files';
}, { onError: (e) => showMsg(errBox, 'error', e instanceof Error ? e.message : String(e)) });
