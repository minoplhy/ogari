// SPDX-License-Identifier: MIT
// @ts-check
// Public delete link (from ShareX "deletion URL"): show the file, delete on confirm.
// No login needed; the token in the URL is the permission.

import { bootPublic } from '../boot.js';
import { api } from '../core/api.js';
import { byId, el } from '../core/dom.js';
import { fmtBytes } from '../core/format.js';
import { confirmDialog } from '../ui/dialog.js';
import { busy } from '../ui/forms.js';
import { showMsg } from '../ui/widgets.js';

bootPublic();
const token = location.pathname.split('/').filter(Boolean).pop() || '';
const path = 'delete/' + encodeURIComponent(token);
const card = byId('card');
/** @param {unknown} e */
const fail = (e) => { showMsg(byId('error'), 'error', e instanceof Error ? e.message : String(e)); card.hidden = true; };

let f = null;
try { f = await api('GET', path + '/info'); } catch (e) { fail(e); }

if (f) {
  const file = f;
  byId('name').textContent = file.name;
  byId('original').textContent = file.original;
  byId('size').textContent = fmtBytes(file.size);
  const preview = byId('preview');
  if (file.thumbnailUrl) preview.append(el('img', { src: file.thumbnailUrl, alt: 'Preview of ' + file.original }));
  else preview.hidden = true;
  card.hidden = false;

  const btn = byId('confirm');
  btn.addEventListener('click', async () => {
    const ok = await confirmDialog({ title: 'Delete “' + file.original + '”?', body: 'This cannot be undone.' });
    if (!ok) return;
    await busy(btn, async () => {
      try {
        await api('POST', path);
        card.hidden = true;
        showMsg(byId('done'), 'ok', 'The file was deleted.');
      } catch (e) { fail(e); }
    });
  });
}
