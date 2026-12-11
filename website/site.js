// Fills the download buttons from the latest GitHub release, and eases sections in as they scroll into view.
(() => {
  'use strict';

  const RELEASES = 'https://github.com/Beelzebub2/lumen/releases/latest';
  const LATEST = 'https://api.github.com/repos/Beelzebub2/lumen/releases/latest';
  const DOWNLOADS = 'https://github.com/Beelzebub2/lumen/releases/download/';

  document.documentElement.classList.add('js');

  const reveal = document.querySelectorAll('.reveal');
  if ('IntersectionObserver' in window) {
    const seen = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        entry.target.classList.add('is-in');
        seen.unobserve(entry.target);
      }
    }, { rootMargin: '0px 0px -8% 0px', threshold: 0.12 });
    reveal.forEach((element) => seen.observe(element));
  } else {
    reveal.forEach((element) => element.classList.add('is-in'));
  }

  const line = document.getElementById('release-line');
  const cards = {
    apk: document.querySelector('[data-asset="apk"]'),
    setup: document.querySelector('[data-asset="setup"]'),
  };

  function megabytes(bytes) {
    return `${(bytes / 1e6).toFixed(1)} MB`;
  }

  function fill(card, asset, version, checksum) {
    const meta = card.querySelector('[data-meta]');
    meta.replaceChildren();
    if (!asset || !asset.browser_download_url.startsWith(DOWNLOADS)) {
      meta.textContent = 'Not in this release. The button opens the releases page.';
      return;
    }
    card.querySelector('[data-link]').href = asset.browser_download_url;
    meta.append(`Version ${version}, ${megabytes(asset.size)}`);
    if (checksum) {
      const link = document.createElement('a');
      link.href = checksum.browser_download_url;
      link.textContent = 'SHA-256';
      meta.append('. ', link);
    }
  }

  function offline() {
    line.textContent = 'GitHub didn’t answer, so the buttons open the releases page.';
    for (const card of Object.values(cards)) {
      card.querySelector('[data-meta]').textContent = '';
      card.querySelector('[data-link]').href = RELEASES;
    }
  }

  fetch(LATEST, { headers: { Accept: 'application/vnd.github+json' } })
    .then((response) => (response.ok ? response.json() : Promise.reject(new Error(String(response.status)))))
    .then((release) => {
      const version = String(release.tag_name || '').replace(/^v/, '');
      if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error('No version');
      const assets = release.assets || [];
      const named = (name) => assets.find((asset) => asset.name === name);
      const published = new Date(release.published_at);
      const when = Number.isNaN(published.getTime())
        ? ''
        : `, released ${published.toLocaleDateString(undefined, { day: 'numeric', month: 'long', year: 'numeric' })}`;
      line.textContent = `Lumen ${version}${when}.`;
      fill(cards.apk, named(`lumen-${version}.apk`), version, named(`lumen-${version}.apk.sha256`));
      fill(cards.setup, named(`Lumen-Setup-${version}.exe`), version, named(`Lumen-Setup-${version}.exe.sha256`));
    })
    .catch(offline);
})();
