// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api } = OGARI;
  await OGARI.init();
  const errBox = document.getElementById('error');
  document.getElementById('form').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    errBox.hidden = true;
    const nw = document.getElementById('new').value;
    if (nw !== document.getElementById('confirm').value) {
      errBox.textContent = 'The new passwords do not match.';
      errBox.hidden = false;
      return;
    }
    try {
      await api('POST', 'api/me/password', { current: document.getElementById('current').value, new: nw });
      location.href = 'files';
    } catch (err) {
      errBox.textContent = err.message;
      errBox.hidden = false;
    }
  });
})();
