// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api, el, fmtBytes } = OGARI;
  const token = location.pathname.split('/').filter(Boolean).pop();
  const errBox = document.getElementById('error');
  const fail = (m) => { errBox.textContent = m; errBox.hidden = false; document.getElementById('card').hidden = true; };
  try {
    const f = await api('GET', 'delete/' + encodeURIComponent(token) + '/info');
    document.getElementById('name').textContent = f.name;
    document.getElementById('original').textContent = f.original;
    document.getElementById('size').textContent = fmtBytes(f.size);
    const prev = document.getElementById('preview');
    if (f.thumbnailUrl) prev.append(el('img', { src: f.thumbnailUrl, alt: '' })); else prev.hidden = true;
    document.getElementById('card').hidden = false;
  } catch (e) { fail(e.message); return; }
  document.getElementById('confirm').addEventListener('click', async () => {
    try {
      await api('POST', 'delete/' + encodeURIComponent(token));
      document.getElementById('card').hidden = true;
      document.getElementById('done').hidden = false;
    } catch (e) { fail(e.message); }
  });
})();
