// Eases sections in as they scroll into view. On the downloads page it also picks the visitor's system, and fills the
// files, commands and notes from the GitHub releases.
(() => {
  'use strict';

  // The repository ID stays the same when the project changes its name.
  const RELEASES = 'https://api.github.com/repositories/1491809710/releases?per_page=6';
  const RELEASE_REPOS = ['Beelzebub2/phonedesksync', 'Beelzebub2/lumen'];

  document.documentElement.classList.add('js');

  const reveal = document.querySelectorAll('.reveal');
  if ('IntersectionObserver' in window) {
    const seen = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        entry.target.classList.add('is-in');
        seen.unobserve(entry.target);
      }
    }, { rootMargin: '0px 0px -8% 0px', threshold: 0.08 });
    reveal.forEach((element) => seen.observe(element));
  } else {
    reveal.forEach((element) => element.classList.add('is-in'));
  }

  const tabs = document.querySelector('[data-tabs]');
  if (tabs) {
    systems(tabs);
    copying();
    releases();
  }

  // ---------- The PC's system ----------
  function systems(root) {
    const list = root.querySelector('[role="tablist"]');
    const buttons = [...list.querySelectorAll('[role="tab"]')];
    const panel = (button) => document.getElementById(button.getAttribute('aria-controls'));

    function pick(button, focus) {
      for (const other of buttons) {
        const on = other === button;
        other.setAttribute('aria-selected', String(on));
        other.tabIndex = on ? 0 : -1;
        panel(other).hidden = !on;
      }
      if (focus) button.focus();
    }

    for (const button of buttons) {
      const its = panel(button);
      its.setAttribute('role', 'tabpanel');
      its.removeAttribute('aria-label');
      its.setAttribute('aria-labelledby', button.id);
      button.addEventListener('click', () => {
        pick(button);
        history.replaceState(null, '', `#${its.id}`);
      });
    }
    list.addEventListener('keydown', (event) => {
      const at = buttons.indexOf(document.activeElement);
      const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: buttons.length - 1 }[event.key];
      if (to === undefined || at < 0) return;
      event.preventDefault();
      pick(buttons[(to + buttons.length) % buttons.length], true);
    });

    const linked = () => buttons.find((button) => `#${panel(button).id}` === location.hash);
    const own = () => {
      const agent = navigator.userAgent;
      if (/Android/i.test(agent) || !/Linux/i.test(agent)) return 'windows';
      return /Fedora/i.test(agent) ? 'fedora' : 'ubuntu';
    };
    pick(linked() || buttons.find((button) => panel(button).id === own()));
    list.hidden = false;
    // The panel in the address was hidden or had no tabs above it when the browser first looked for it.
    if (linked()) document.getElementById('pc').scrollIntoView({ behavior: 'instant' });
    window.addEventListener('hashchange', () => {
      const button = linked();
      if (!button) return;
      pick(button);
      document.getElementById('pc').scrollIntoView();
    });
  }

  // ---------- Copy buttons ----------
  function copying() {
    if (!navigator.clipboard) return;
    for (const button of document.querySelectorAll('[data-copy]')) {
      let back = 0;
      button.hidden = false;
      button.addEventListener('click', async () => {
        const code = button.previousElementSibling;
        try {
          await navigator.clipboard.writeText(code.textContent);
          button.textContent = 'Copied';
        } catch {
          // The browser said no: select the text, so that Ctrl+C does it.
          getSelection().selectAllChildren(code);
          button.textContent = 'Press Ctrl+C';
        }
        clearTimeout(back);
        back = setTimeout(() => { button.textContent = 'Copy'; }, 1800);
      });
    }
  }

  // ---------- Releases ----------
  function date(text) {
    const day = new Date(text);
    return Number.isNaN(day.getTime()) ? '' : day.toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric' });
  }

  function fill(card, name, asset, version) {
    const meta = card.querySelector('[data-meta]');
    const trusted = asset && RELEASE_REPOS.some((repo) =>
      asset.browser_download_url === `https://github.com/${repo}/releases/download/v${version}/${name}`);
    if (!trusted) {
      meta.textContent = 'Not in the latest release. The button opens the releases page.';
      return;
    }
    card.querySelector('[data-link]').href = asset.browser_download_url;
    meta.textContent = `Version ${version}, ${(asset.size / 1e6).toFixed(1)} MB`;
    for (const code of card.querySelectorAll('[data-command]')) {
      // The commands on the page fit any version, with a * where the version goes.
      if (code.dataset.command !== 'sum') code.textContent = code.textContent.replace(/[\w-]+[^\s/\\]*\*[^\s]*/, name);
    }
    const sum = card.querySelector('[data-sum]');
    const digest = /^sha256:([0-9a-f]{64})$/.exec(asset.digest || '');
    if (sum && digest) {
      sum.querySelector('[data-command="sum"]').textContent = digest[1];
      sum.hidden = false;
    }
  }

  // The notes use a little Markdown: **bold**, `code` and links.
  function words(target, text) {
    for (const part of text.split(/(\*\*[^*]+\*\*|`[^`]+`|\[[^\]]+\]\([^)]+\))/)) {
      const link = /^\[([^\]]+)\]\((https:\/\/[^)]+)\)$/.exec(part);
      let element = null;
      if (link) {
        element = document.createElement('a');
        element.href = link[2];
        element.textContent = link[1];
      } else if (/^\*\*.+\*\*$/.test(part)) {
        element = document.createElement('strong');
        element.textContent = part.slice(2, -2);
      } else if (/^`.+`$/.test(part)) {
        element = document.createElement('code');
        element.textContent = part.slice(1, -1);
      }
      target.append(element || part);
    }
  }

  function notes(release, open) {
    const details = document.createElement('details');
    details.open = open;
    const summary = document.createElement('summary');
    const name = document.createElement('strong');
    name.textContent = release.name || release.tag_name;
    const day = document.createElement('span');
    day.textContent = date(release.published_at);
    const chevron = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    chevron.setAttribute('class', 'i');
    chevron.setAttribute('aria-hidden', 'true');
    const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
    use.setAttribute('href', '#i-chevron');
    chevron.append(use);
    summary.append(name, day, chevron);
    const body = document.createElement('div');
    body.className = 'notes-body';
    let list = null;
    for (const line of String(release.body || '').split(/\r?\n/)) {
      if (/^#{2,4} /.test(line)) {
        const title = document.createElement('h4');
        title.textContent = line.replace(/^#+ /, '');
        body.append(title);
        list = null;
      } else if (line.startsWith('- ')) {
        if (!list) body.append(list = document.createElement('ul'));
        const item = document.createElement('li');
        words(item, line.slice(2));
        list.append(item);
      }
    }
    if (!body.childElementCount) return null;
    details.append(summary, body);
    return details;
  }

  function releases() {
    const line = document.getElementById('release-line');
    const metas = document.querySelectorAll('[data-meta]');
    const before = [...metas].map((meta) => meta.textContent);
    for (const meta of metas) {
      const bar = document.createElement('span');
      bar.className = 'skeleton';
      meta.replaceChildren(bar);
    }
    line.textContent = 'Asking GitHub for the latest version…';

    fetch(RELEASES, { headers: { Accept: 'application/vnd.github+json' }, signal: AbortSignal.timeout ? AbortSignal.timeout(10000) : undefined })
      .then((response) => (response.ok ? response.json() : Promise.reject(new Error(String(response.status)))))
      .then((all) => {
        const out = all
          .filter((release) => !release.draft && !release.prerelease && /^v\d+\.\d+\.\d+$/.test(release.tag_name))
          .map((release) => ({ ...release, version: release.tag_name.slice(1) }));
        const latest = out[0];
        if (!latest) throw new Error('No release');
        const { version } = latest;
        const files = {
          apk: `lumen-${version}.apk`,
          setup: `Lumen-Setup-${version}.exe`,
          deb: `lumen-desktop_${version}_amd64.deb`,
          rpm: `lumen-desktop-${version}-1.x86_64.rpm`,
          arch: `lumen-desktop-${version}-1-x86_64.pkg.tar.zst`,
        };
        for (const card of document.querySelectorAll('[data-asset]')) {
          const name = files[card.dataset.asset];
          fill(card, name, (latest.assets || []).find((asset) => asset.name === name), version);
        }
        const day = date(latest.published_at);
        line.textContent = `The latest version is ${version}${day ? `, from ${day}` : ''}.`;
        document.getElementById('notes-list').append(...out.slice(0, 5).map((release, index) => notes(release, index === 0)).filter(Boolean));
      })
      .catch(() => {
        line.textContent = 'GitHub didn’t answer, so the buttons open its releases page.';
        metas.forEach((meta, index) => { if (meta.querySelector('.skeleton')) meta.textContent = before[index]; });
      });
  }
})();
