'use strict';

// The phone list. Rust finds the phones (see discovery.rs) and sends the whole list on every change.
(() => {
  const $ = (id) => document.getElementById(id);
  const tauri = window.__TAURI__;
  const { invoke } = tauri.core;
  const { listen } = tauri.event;
  const win = tauri.window.getCurrentWindow();

  const list = $('phones');
  const empty = $('empty');
  const subtitle = $('subtitle');
  const scan = $('scan');
  const searchButton = $('search');
  const autoOpen = $('auto-open');
  const addForm = $('add-form');
  const addToggle = $('add-toggle');
  const addFields = $('add-fields');
  const addInput = $('add-input');
  const addSubmit = $('add-submit');
  const addMessage = $('add-message');

  const OPEN_SAVED_KEY = 'lumen.openSaved';
  const ADDRESSES_KEY = 'lumen.addresses';
  // Written by the phone windows (viewer/app.js) once a phone saves this PC: its key, and the phone's name.
  const SAVED_KEY_PREFIX = 'lumen.key.';
  const SAVED_NAME_PREFIX = 'lumen.name.';

  const storage = {
    get(key) { try { return localStorage.getItem(key); } catch { return null; } },
    set(key, value) { try { localStorage.setItem(key, value); } catch { /* storage off */ } },
    remove(key) { try { localStorage.removeItem(key); } catch { /* storage off */ } },
  };

  let phones = [];
  let searching = false;
  let firstList = true;
  // Phones opened automatically while they stay on the network; a phone that leaves and comes back opens again.
  const autoOpened = new Set();

  /** Phones that have saved this PC, by id, with the name each had when last seen. */
  function savedPhones() {
    const saved = new Map();
    try {
      for (let index = 0; index < localStorage.length; index++) {
        const key = localStorage.key(index);
        if (!key || !key.startsWith(SAVED_KEY_PREFIX)) continue;
        const id = key.slice(SAVED_KEY_PREFIX.length);
        if (!/^[0-9a-f]{64}$/.test(localStorage.getItem(key) || '')) continue;
        saved.set(id, localStorage.getItem(SAVED_NAME_PREFIX + id) || 'Saved phone');
      }
    } catch {
      // Storage off: nothing is saved.
    }
    return saved;
  }

  function forget(id) {
    storage.remove(SAVED_KEY_PREFIX + id);
    storage.remove(SAVED_NAME_PREFIX + id);
    render();
  }

  // ------------------------------------------------------------ window

  $('tb-min').addEventListener('click', () => win.minimize());
  $('tb-close').addEventListener('click', () => win.close());

  // ------------------------------------------------------------ list

  function update(next) {
    const before = new Set(phones.map((phone) => phone.id));
    const wasFirst = firstList;
    firstList = false;
    phones = Array.isArray(next) ? next : [];
    render();
    const present = new Set(phones.map((phone) => phone.id));
    for (const id of autoOpened) if (!present.has(id)) autoOpened.delete(id);
    if (!autoOpen.checked) return;
    const saved = savedPhones();
    for (const phone of phones) {
      const isNew = wasFirst || !before.has(phone.id);
      if (isNew && saved.has(phone.id)) openOnce(phone);
    }
  }

  function openOnce(phone) {
    if (phone.open || autoOpened.has(phone.id)) return;
    autoOpened.add(phone.id);
    open(phone.id);
  }

  // Phones on the network first, then saved phones that are away, which open by themselves when they return.
  function render() {
    const saved = savedPhones();
    const present = new Set(phones.map((phone) => phone.id));
    const away = Array.from(saved, ([id, name]) => ({ id, name, away: true })).filter((phone) => !present.has(phone.id));
    const shown = [...phones, ...away];
    const rows = new Map(Array.from(list.children).filter((row) => !row.classList.contains('leaving')).map((row) => [row.dataset.id, row]));
    shown.forEach((phone, index) => {
      let row = rows.get(phone.id);
      if (row) rows.delete(phone.id);
      else row = createRow(phone.id);
      fillRow(row, phone, saved.has(phone.id));
      const current = list.children[index];
      if (current !== row) list.insertBefore(row, current || null);
    });
    for (const row of rows.values()) leave(row);
    empty.hidden = shown.length > 0;
    renderSubtitle();
  }

  function createRow(id) {
    const row = document.createElement('li');
    row.className = 'phone';
    row.dataset.id = id;

    const glyph = document.createElement('span');
    glyph.className = 'phone-glyph';
    glyph.setAttribute('aria-hidden', 'true');
    glyph.innerHTML = '<svg viewBox="0 0 24 24"><rect x="7" y="2.8" width="10" height="18.4" rx="2.4"/><path d="M10.8 18h2.4"/></svg><span class="live"></span>';

    const text = document.createElement('div');
    text.className = 'phone-text';
    const name = document.createElement('p');
    name.className = 'phone-name';
    const meta = document.createElement('p');
    meta.className = 'phone-meta';
    text.append(name, meta);

    const button = document.createElement('button');
    button.type = 'button';
    button.addEventListener('click', () => (row.classList.contains('is-away') ? forget(id) : open(id)));

    row.append(glyph, text, button);
    return row;
  }

  const VIA = { nearby: 'nearby', search: 'found by search', added: 'added by address' };

  function fillRow(row, phone, saved) {
    const name = row.querySelector('.phone-name');
    const meta = row.querySelector('.phone-meta');
    const button = row.querySelector('button');
    name.textContent = phone.name;
    row.classList.toggle('is-away', Boolean(phone.away));
    row.classList.toggle('is-saved', saved);
    row.classList.toggle('is-open', Boolean(phone.open));
    if (phone.away) {
      meta.textContent = autoOpen.checked ? 'Saved · opens when it goes live' : 'Saved · not sharing';
      button.textContent = 'Forget';
      button.className = 'ghost small';
      button.setAttribute('aria-label', `Forget ${phone.name}`);
      return;
    }
    meta.textContent = [phone.address, VIA[phone.via] || phone.via, saved ? 'saved' : ''].filter(Boolean).join(' · ');
    button.textContent = phone.open ? 'Show' : 'Open';
    button.className = phone.open ? 'ghost small' : 'primary small';
    button.setAttribute('aria-label', `${phone.open ? 'Show' : 'Open'} ${phone.name}`);
  }

  function leave(row) {
    if (row.classList.contains('leaving')) return;
    row.classList.add('leaving');
    row.addEventListener('animationend', () => row.remove(), { once: true });
    setTimeout(() => row.remove(), 600);
  }

  function renderSubtitle() {
    const count = phones.length;
    if (count > 0) {
      subtitle.textContent = `${count} ${count === 1 ? 'phone is' : 'phones are'} sharing on this network`;
    } else {
      subtitle.textContent = searching ? 'Looking on your Wi-⁠Fi…' : 'Watching your Wi-⁠Fi for phones';
    }
  }

  function setSearching(value) {
    searching = Boolean(value);
    scan.classList.toggle('running', searching);
    searchButton.disabled = searching;
    searchButton.classList.toggle('spinning', searching);
    renderSubtitle();
  }

  async function open(id) {
    try {
      await invoke('open_phone', { id });
    } catch (error) {
      flash(String(error));
    }
  }

  function flash(message) {
    addMessage.textContent = message;
    addMessage.classList.add('error');
    clearTimeout(flash.timer);
    flash.timer = setTimeout(() => {
      addMessage.textContent = '';
      addMessage.classList.remove('error');
    }, 5000);
  }

  searchButton.addEventListener('click', () => invoke('search').catch(() => {}));

  // ------------------------------------------------------------ automatic opening

  // Saved phones open by themselves unless this is turned off. Phones that aren't saved always wait for Open:
  // anyone's phone on the same Wi-Fi can show up here.
  autoOpen.checked = storage.get(OPEN_SAVED_KEY) !== '0';
  autoOpen.addEventListener('change', () => {
    storage.set(OPEN_SAVED_KEY, autoOpen.checked ? '1' : '0');
    render();
    if (!autoOpen.checked) return;
    const saved = savedPhones();
    for (const phone of phones) if (saved.has(phone.id)) openOnce(phone);
  });

  // A phone window saved or forgot its phone.
  window.addEventListener('storage', (event) => {
    if (event.key === null || event.key.startsWith(SAVED_KEY_PREFIX) || event.key.startsWith(SAVED_NAME_PREFIX)) render();
  });

  // ------------------------------------------------------------ typed addresses

  function savedAddresses() {
    try {
      const value = JSON.parse(storage.get(ADDRESSES_KEY) || '[]');
      return Array.isArray(value) ? value.filter((item) => typeof item === 'string').slice(0, 8) : [];
    } catch {
      return [];
    }
  }

  function saveAddress(address) {
    const next = [address, ...savedAddresses().filter((item) => item !== address)].slice(0, 8);
    storage.set(ADDRESSES_KEY, JSON.stringify(next));
  }

  addToggle.addEventListener('click', () => {
    const show = addFields.hidden;
    addFields.hidden = !show;
    addToggle.setAttribute('aria-expanded', String(show));
    if (show) addInput.focus();
    else addMessage.textContent = '';
  });

  addForm.addEventListener('submit', async (event) => {
    event.preventDefault();
    const address = addInput.value.trim();
    if (!address) {
      addInput.focus();
      return;
    }
    addSubmit.disabled = true;
    addMessage.classList.remove('error');
    addMessage.textContent = 'Checking…';
    try {
      const phone = await invoke('add_phone', { address });
      saveAddress(phone.address);
      addInput.value = '';
      addMessage.textContent = `Added ${phone.name}.`;
      setTimeout(() => { if (addMessage.textContent.startsWith('Added')) addMessage.textContent = ''; }, 3000);
    } catch (error) {
      addMessage.textContent = String(error);
      addMessage.classList.add('error');
    } finally {
      addSubmit.disabled = false;
    }
  });

  // Phones added by hand are looked for again while they are away; mDNS may never see them.
  function recheckSaved() {
    const listed = new Set(phones.map((phone) => phone.address));
    for (const address of savedAddresses()) {
      if (!listed.has(address)) invoke('add_phone', { address }).catch(() => {});
    }
  }

  // ------------------------------------------------------------ updates

  // An installed Lumen downloads newer releases by itself (see update.rs); this offers the restart.
  const updateBox = $('update');
  const updateButton = $('update-button');

  function showUpdate(update) {
    if (!update || update.state !== 'ready') return;
    $('update-title').textContent = `Lumen ${update.version} is ready`;
    updateBox.hidden = false;
  }

  updateButton.addEventListener('click', async () => {
    updateButton.disabled = true;
    updateButton.textContent = 'Restarting…';
    try {
      await invoke('install_update');
    } catch (error) {
      updateButton.disabled = false;
      updateButton.textContent = 'Restart';
      flash(String(error));
    }
  });

  listen('update', (event) => showUpdate(event.payload));
  invoke('update_state').then(showUpdate).catch(() => {});

  // ------------------------------------------------------------ start

  // The first answer can arrive after a newer list from an event; keep whichever is newest.
  let revision = -1;
  function receive(snapshot) {
    if (!snapshot || typeof snapshot.revision !== 'number' || snapshot.revision < revision) return;
    revision = snapshot.revision;
    update(snapshot.phones);
  }

  listen('phones', (event) => receive(event.payload));
  listen('searching', (event) => setSearching(event.payload));
  invoke('searching').then(setSearching).catch(() => {});
  invoke('phones').then(receive).catch(() => {});
  recheckSaved();
  setInterval(recheckSaved, 10000);
})();
